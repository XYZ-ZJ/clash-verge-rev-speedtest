//! IP risk aggregation across five sources with BYOK support.
//!
//! Design notes (see 2612审查结果/Clash-Verge-IP风控与解锁重构设计-2026-12-14.md):
//! - Native scores and native semantics per source; never average across sources
//!   and never fabricate defaults for missing data.
//! - DB-IP has no reliable aggregator source and is only queried when the user
//!   saves a BYOK key for it.
//! - Aggregator calls go through `ipinfo.check.place`; BYOK calls hit the
//!   official APIs directly with the user's own key.

use std::{
    collections::HashMap,
    net::IpAddr,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::{
    config::{decrypt_data, encrypt_data},
    utils::dirs,
};

/// Upper bound for a single source response body; a hostile or hijacked
/// endpoint must not be able to OOM the app with an endless body.
const MAX_SOURCE_BODY_BYTES: usize = 256 * 1024;
/// Per-source request timeout.
const SOURCE_TIMEOUT: Duration = Duration::from_secs(5);
/// Cache lifetime for a per-IP report.
const REPORT_TTL: Duration = Duration::from_secs(30 * 60);
/// Maximum number of cached per-IP reports (LRU eviction).
const REPORT_CACHE_CAPACITY: usize = 128;
/// Cooldown after a per-source HTTP 429 before that source is retried.
const RATE_LIMIT_COOLDOWN: Duration = Duration::from_secs(15 * 60);
/// Maximum accepted BYOK key length.
const MAX_API_KEY_LEN: usize = 256;

const KEY_FILE_NAME: &str = "ip-risk-keys.json";

/// Domain allowlist for every outbound risk request.
const ALLOWED_HOSTS: [&str; 7] = [
    "ipinfo.check.place",
    "api.ip2location.io",
    "api11.scamalytics.com",
    "api.scamalytics.com",
    "api.ipapi.is",
    "api.abuseipdb.com",
    "api.db-ip.com",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RiskSourceId {
    Ip2location,
    Scamalytics,
    Ipapi,
    Abuseipdb,
    Dbip,
}

impl RiskSourceId {
    /// The default aggregator lineup; DB-IP joins only with a BYOK key.
    pub const fn default_aggregator_sources() -> [Self; 4] {
        [Self::Ip2location, Self::Scamalytics, Self::Ipapi, Self::Abuseipdb]
    }

    /// All known sources, for status listings.
    pub const fn all() -> [Self; 5] {
        [
            Self::Ip2location,
            Self::Scamalytics,
            Self::Ipapi,
            Self::Abuseipdb,
            Self::Dbip,
        ]
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    #[default]
    Unknown,
    Low,
    Medium,
    High,
    Critical,
}

impl RiskLevel {
    /// Numeric rank used for headline and disagreement math; `Unknown` ranks lowest.
    pub const fn rank(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
            Self::Critical => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RiskOrigin {
    /// Fetched via the IP.Check.Place aggregator.
    Aggregator,
    /// Fetched directly from the official API with a user-supplied key.
    OfficialDirect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RiskSourceFetchStatus {
    Ok,
    Timeout,
    RateLimited,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum IpUsageType {
    Residential,
    Datacenter,
    Mobile,
    Business,
    Education,
    Government,
    Unknown,
}

/// Risk factor matrix cells; `None` means the source does not report the field
/// and the UI must render an em dash instead of guessing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct RiskFlags {
    pub proxy: Option<bool>,
    pub vpn: Option<bool>,
    pub tor: Option<bool>,
    pub datacenter: Option<bool>,
    pub abuser: Option<bool>,
    pub robot: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct IpRiskSourceResult {
    pub source: RiskSourceId,
    pub origin: RiskOrigin,
    pub status: RiskSourceFetchStatus,
    pub level: RiskLevel,
    /// Native score in the source's own scale; `None` when the source has no
    /// numeric score (e.g. DB-IP threat labels).
    pub native_score: Option<f64>,
    /// Native display string, e.g. `"75% (12 reports)"` or `"high"`.
    pub native_display: Option<String>,
    pub flags: RiskFlags,
    pub usage_type: Option<IpUsageType>,
    /// Failure reason or extra context when the source did not return `Ok`.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct IpRiskReport {
    pub ip: String,
    pub sources: Vec<IpRiskSourceResult>,
    pub headline_level: RiskLevel,
    pub high_disagreement: bool,
    pub returned_count: usize,
    pub enabled_count: usize,
    pub from_cache: bool,
    pub aggregator_unreachable: bool,
    pub fetched_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct IpRiskKeyStatus {
    pub source: RiskSourceId,
    pub configured: bool,
    /// Masked key for display, e.g. `"abcd****7890"`; `None` when unconfigured.
    pub masked: Option<String>,
}

// ---------------------------------------------------------------------------
// Threshold mapping (native semantics, no cross-source rescaling)
// ---------------------------------------------------------------------------

pub const fn ip2location_level(score: f64) -> RiskLevel {
    if score < 33.0 {
        RiskLevel::Low
    } else if score <= 65.0 {
        RiskLevel::Medium
    } else {
        RiskLevel::High
    }
}

pub const fn scamalytics_level(score: f64) -> RiskLevel {
    if score < 20.0 {
        RiskLevel::Low
    } else if score < 60.0 {
        RiskLevel::Medium
    } else if score < 90.0 {
        RiskLevel::High
    } else {
        RiskLevel::Critical
    }
}

pub const fn abuseipdb_level(score: f64) -> RiskLevel {
    if score < 25.0 {
        RiskLevel::Low
    } else if score < 50.0 {
        RiskLevel::Medium
    } else if score < 75.0 {
        RiskLevel::High
    } else {
        RiskLevel::Critical
    }
}

/// ipapi `abuser_score` is an abuse ratio, not a 0-100 fraud score. Ratios
/// above 1 are already percentages.
pub const fn ipapi_ratio_level(ratio: f64) -> RiskLevel {
    if ratio > 1.0 {
        if ratio <= 5.0 {
            RiskLevel::Medium
        } else {
            RiskLevel::High
        }
    } else if ratio < 0.01 {
        RiskLevel::Low
    } else if ratio <= 0.05 {
        RiskLevel::Medium
    } else {
        RiskLevel::High
    }
}

pub fn ipapi_tag_level(tag: &str) -> Option<RiskLevel> {
    match tag.to_lowercase().as_str() {
        "very low" | "low" => Some(RiskLevel::Low),
        "elevated" => Some(RiskLevel::Medium),
        "high" => Some(RiskLevel::High),
        "very high" => Some(RiskLevel::Critical),
        _ => None,
    }
}

pub fn dbip_level(threat: &str) -> Option<RiskLevel> {
    match threat.to_lowercase().as_str() {
        "low" => Some(RiskLevel::Low),
        "medium" => Some(RiskLevel::Medium),
        "high" => Some(RiskLevel::High),
        _ => None,
    }
}

/// Maps one usage-type token (already lowercased and trimmed) to a category.
fn single_usage_type(value: &str) -> Option<IpUsageType> {
    match value {
        "dch" | "data center" | "datacenter" | "data_center" | "web hosting" | "hosting" | "transit" | "cdn"
        | "content delivery" => Some(IpUsageType::Datacenter),
        "mob" | "mobile" | "cellular" => Some(IpUsageType::Mobile),
        "isp" | "fixed line isp" | "residential" => Some(IpUsageType::Residential),
        "com" | "business" | "commercial" => Some(IpUsageType::Business),
        "edu" | "university" | "college" | "school" | "education" => Some(IpUsageType::Education),
        "gov" | "government" => Some(IpUsageType::Government),
        _ => None,
    }
}

/// Parses provider usage-type strings case-insensitively, including composite
/// values such as `"ISP/MOB"` or `"Data Center/Web Hosting/Transit"`. For
/// composites the most specific category wins (mobile beats a plain ISP
/// segment, datacenter beats residential).
pub fn parse_usage_type(value: &str) -> IpUsageType {
    let normalized = value.trim().to_lowercase();
    if let Some(kind) = single_usage_type(&normalized) {
        return kind;
    }
    let mut best: Option<IpUsageType> = None;
    for segment in normalized.split('/') {
        if let Some(kind) = single_usage_type(segment.trim()) {
            best = Some(match best {
                Some(current) if usage_type_priority(current) >= usage_type_priority(kind) => current,
                _ => kind,
            });
        }
    }
    best.unwrap_or(IpUsageType::Unknown)
}

/// Specificity ranking for composite usage types: mobile and datacenter beat
/// a plain residential/ISP segment.
const fn usage_type_priority(kind: IpUsageType) -> u8 {
    match kind {
        IpUsageType::Mobile => 5,
        IpUsageType::Datacenter => 4,
        IpUsageType::Business => 3,
        IpUsageType::Education => 2,
        IpUsageType::Government => 1,
        IpUsageType::Residential | IpUsageType::Unknown => 0,
    }
}

// ---------------------------------------------------------------------------
// Payload parsing (pure, fixture-testable)
// ---------------------------------------------------------------------------

fn json_str(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    }
}

fn json_bool(value: Option<&Value>) -> Option<bool> {
    match value {
        Some(Value::Bool(flag)) => Some(*flag),
        Some(Value::String(text)) => match text.trim().to_lowercase().as_str() {
            "1" | "true" | "yes" => Some(true),
            "0" | "false" | "no" => Some(false),
            _ => None,
        },
        Some(Value::Number(number)) => number.as_i64().map(|value| value != 0),
        _ => None,
    }
}

fn json_f64(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Collects the six factor flags from one JSON object, accepting the
/// snake_case and camelCase spellings used by aggregator and official
/// payloads plus provider-specific aliases (e.g. `is_public_proxy`,
/// `is_web_crawler`, `is_spammer`). The first key present wins per factor.
fn collect_flags(value: &Value) -> RiskFlags {
    let pick = |keys: &[&str]| -> Option<bool> { keys.iter().filter_map(|key| json_bool(value.get(*key))).next() };
    let mut flags = RiskFlags::default();
    if let Some(flag) = pick(&["is_proxy", "isProxy", "is_public_proxy", "is_web_proxy"]) {
        flags.proxy = Some(flag);
    }
    if let Some(flag) = pick(&["is_vpn", "isVpn"]) {
        flags.vpn = Some(flag);
    }
    if let Some(flag) = pick(&["is_tor", "isTor"]) {
        flags.tor = Some(flag);
    }
    if let Some(flag) = pick(&["is_datacenter", "isDatacenter", "is_data_center", "isDataCenter"]) {
        flags.datacenter = Some(flag);
    }
    if let Some(flag) = pick(&["is_abuser", "isAbuser", "is_spammer", "is_scanner", "is_botnet"]) {
        flags.abuser = Some(flag);
    }
    if let Some(flag) = pick(&[
        "is_robot",
        "isRobot",
        "is_web_crawler",
        "is_webCrawler",
        "is_crawler",
        "isCrawler",
    ]) {
        flags.robot = Some(flag);
    }
    flags
}

/// Fills only the factors that `base` does not report yet from `nested`,
/// so top-level values win over nested provider objects.
const fn merge_flags(base: &mut RiskFlags, nested: RiskFlags) {
    if base.proxy.is_none() {
        base.proxy = nested.proxy;
    }
    if base.vpn.is_none() {
        base.vpn = nested.vpn;
    }
    if base.tor.is_none() {
        base.tor = nested.tor;
    }
    if base.datacenter.is_none() {
        base.datacenter = nested.datacenter;
    }
    if base.abuser.is_none() {
        base.abuser = nested.abuser;
    }
    if base.robot.is_none() {
        base.robot = nested.robot;
    }
}

fn usage_type_from(value: &Value) -> Option<IpUsageType> {
    let direct = json_str(value.get("usage_type")).or_else(|| json_str(value.get("usageType")))?;
    Some(parse_usage_type(&direct))
}

/// Parses one source payload. `official` selects the BYOK payload shape.
pub fn parse_source_payload(source: RiskSourceId, payload: &Value, official: bool) -> Result<IpRiskSourceResult> {
    match source {
        RiskSourceId::Ip2location => parse_ip2location(payload, official),
        RiskSourceId::Scamalytics => parse_scamalytics(payload, official),
        RiskSourceId::Ipapi => parse_ipapi(payload, official),
        RiskSourceId::Abuseipdb => parse_abuseipdb(payload, official),
        RiskSourceId::Dbip => parse_dbip(payload),
    }
}

fn parse_ip2location(payload: &Value, official: bool) -> Result<IpRiskSourceResult> {
    let score =
        json_f64(payload.get("fraud_score")).ok_or_else(|| anyhow!("ip2location payload is missing fraud_score"))?;
    // Flags are parsed in both aggregator and official modes whenever the
    // response carries them; the official payload may nest them under `proxy`.
    let mut flags = collect_flags(payload);
    if let Some(nested) = payload.get("proxy") {
        merge_flags(&mut flags, collect_flags(nested));
    }
    let usage_type = usage_type_from(payload)
        .or_else(|| {
            payload
                .get("proxy")
                .and_then(usage_type_from)
                .filter(|kind| *kind != IpUsageType::Unknown)
        })
        .or_else(|| {
            payload
                .pointer("/as_info/as_usage_type")
                .and_then(|value| json_str(Some(value)))
                .map(|kind| parse_usage_type(&kind))
                .filter(|kind| *kind != IpUsageType::Unknown)
        });
    Ok(IpRiskSourceResult {
        source: RiskSourceId::Ip2location,
        origin: if official {
            RiskOrigin::OfficialDirect
        } else {
            RiskOrigin::Aggregator
        },
        status: RiskSourceFetchStatus::Ok,
        level: ip2location_level(score),
        native_score: Some(score),
        native_display: Some(format!("{score:.2}")),
        flags,
        usage_type,
        detail: None,
    })
}

fn parse_scamalytics(payload: &Value, official: bool) -> Result<IpRiskSourceResult> {
    // Official v3 nests the score under `scamalytics.scamalytics_score`;
    // the aggregator returns a top-level `score`.
    let score = payload
        .pointer("/scamalytics/scamalytics_score")
        .or_else(|| payload.get("score"))
        .and_then(|value| json_f64(Some(value)))
        .ok_or_else(|| anyhow!("scamalytics payload is missing score"))?;
    // Flags are parsed in both modes; the official v3 payload nests them
    // under `scamalytics` and `scamalytics.proxy`.
    let mut flags = collect_flags(payload);
    if let Some(nested) = payload.get("scamalytics") {
        merge_flags(&mut flags, collect_flags(nested));
        if let Some(proxy) = nested.get("proxy") {
            merge_flags(&mut flags, collect_flags(proxy));
        }
    }
    // Scamalytics names its proxy factor `scamalytics_proxy`.
    if flags.proxy.is_none()
        && let Some(flag) = json_bool(payload.get("scamalytics_proxy"))
    {
        flags.proxy = Some(flag);
    }
    let usage_type = payload
        .pointer("/scamalytics/usage_type")
        .and_then(|value| json_str(Some(value)))
        .map(|kind| parse_usage_type(&kind))
        .filter(|kind| *kind != IpUsageType::Unknown)
        .or_else(|| usage_type_from(payload));
    Ok(IpRiskSourceResult {
        source: RiskSourceId::Scamalytics,
        origin: if official {
            RiskOrigin::OfficialDirect
        } else {
            RiskOrigin::Aggregator
        },
        status: RiskSourceFetchStatus::Ok,
        level: scamalytics_level(score),
        native_score: Some(score),
        native_display: Some(format!("{score:.0}")),
        flags,
        usage_type,
        detail: None,
    })
}

/// Parses an ipapi `abuser_score` such as `"0.0001 (Very Low)"` or a bare
/// numeric ratio. Returns (native percentage display, level).
pub fn parse_ipapi_abuser_score(raw: &str) -> Option<(String, RiskLevel)> {
    let text = raw.trim();
    let (number_part, tag) = match text.find('(') {
        Some(index) => {
            let tag = text[index + 1..].trim_end_matches(')').trim().to_owned();
            (&text[..index], Some(tag))
        }
        None => (text, None),
    };
    let ratio: f64 = number_part.trim().parse().ok()?;
    let level = tag
        .and_then(|tag| ipapi_tag_level(&tag))
        .unwrap_or_else(|| ipapi_ratio_level(ratio));
    Some((format!("{:.2}%", ratio * 100.0), level))
}

fn parse_ipapi(payload: &Value, official: bool) -> Result<IpRiskSourceResult> {
    // The official ipapi.is payload nests the score under `company` (or
    // `asn`); the aggregator returns a top-level `abuser_score`.
    let raw = payload
        .pointer("/company/abuser_score")
        .or_else(|| payload.pointer("/asn/abuser_score"))
        .or_else(|| payload.get("abuser_score"))
        .and_then(|value| json_str(Some(value)))
        .ok_or_else(|| anyhow!("ipapi payload is missing abuser_score"))?;
    let (display, level) =
        parse_ipapi_abuser_score(&raw).ok_or_else(|| anyhow!("ipapi abuser_score is not parseable: {raw}"))?;
    // Flags are parsed in both modes; the official payload may nest them
    // under `company` (including `is_crawler`).
    let mut flags = collect_flags(payload);
    if let Some(company) = payload.get("company") {
        merge_flags(&mut flags, collect_flags(company));
    }
    let usage_type = payload
        .pointer("/company/type")
        .or_else(|| payload.pointer("/asn/type"))
        .and_then(|value| json_str(Some(value)))
        .map(|kind| parse_usage_type(&kind))
        .filter(|kind| *kind != IpUsageType::Unknown)
        .or_else(|| usage_type_from(payload));
    Ok(IpRiskSourceResult {
        source: RiskSourceId::Ipapi,
        origin: if official {
            RiskOrigin::OfficialDirect
        } else {
            RiskOrigin::Aggregator
        },
        status: RiskSourceFetchStatus::Ok,
        level,
        native_score: None,
        native_display: Some(display),
        flags,
        usage_type,
        detail: None,
    })
}

fn parse_abuseipdb(payload: &Value, official: bool) -> Result<IpRiskSourceResult> {
    // Official v2 responses nest the record under `data`; the aggregator
    // returns it at the top level. Flags (isTor, isProxy, isVpn,
    // isDatacenter, isAbuser, isRobot) are parsed in both modes.
    let record = payload.get("data").unwrap_or(payload);
    let score = json_f64(record.get("abuseConfidenceScore"))
        .ok_or_else(|| anyhow!("abuseipdb payload is missing abuseConfidenceScore"))?;
    let display = match json_f64(record.get("totalReports")) {
        Some(reports) => format!("{score:.0}% ({reports} reports)"),
        None => format!("{score:.0}%"),
    };
    Ok(IpRiskSourceResult {
        source: RiskSourceId::Abuseipdb,
        origin: if official {
            RiskOrigin::OfficialDirect
        } else {
            RiskOrigin::Aggregator
        },
        status: RiskSourceFetchStatus::Ok,
        level: abuseipdb_level(score),
        native_score: Some(score),
        native_display: Some(display),
        flags: collect_flags(record),
        usage_type: usage_type_from(record),
        detail: None,
    })
}

/// DB-IP reports coarse threat labels only; never map them to fake 0/50/100
/// numeric scores.
fn parse_dbip(payload: &Value) -> Result<IpRiskSourceResult> {
    let threat = json_str(payload.get("threatLevel")).ok_or_else(|| anyhow!("db-ip payload is missing threatLevel"))?;
    let level = dbip_level(&threat).ok_or_else(|| anyhow!("db-ip threatLevel is not parseable: {threat}"))?;
    Ok(IpRiskSourceResult {
        source: RiskSourceId::Dbip,
        // DB-IP is BYOK-only, so it is always an official direct fetch.
        origin: RiskOrigin::OfficialDirect,
        status: RiskSourceFetchStatus::Ok,
        level,
        native_score: None,
        native_display: Some(threat.to_lowercase()),
        flags: RiskFlags {
            proxy: json_bool(payload.get("isProxy")),
            robot: json_bool(payload.get("isCrawler")),
            ..Default::default()
        },
        usage_type: usage_type_from(payload),
        detail: None,
    })
}

// ---------------------------------------------------------------------------
// Headline verdict
// ---------------------------------------------------------------------------

/// Highest level among returned `Ok` sources; `Unknown` when nothing returned.
pub fn headline_level(sources: &[IpRiskSourceResult]) -> RiskLevel {
    sources
        .iter()
        .filter(|source| source.status == RiskSourceFetchStatus::Ok)
        .map(|source| source.level)
        .filter(|level| *level != RiskLevel::Unknown)
        .max()
        .unwrap_or(RiskLevel::Unknown)
}

/// True when at least two returned sources disagree by two or more ranks.
pub fn high_disagreement(sources: &[IpRiskSourceResult]) -> bool {
    let levels: Vec<u8> = sources
        .iter()
        .filter(|source| source.status == RiskSourceFetchStatus::Ok)
        .map(|source| source.level)
        .filter(|level| *level != RiskLevel::Unknown)
        .map(RiskLevel::rank)
        .collect();
    levels
        .iter()
        .copied()
        .flat_map(|low| levels.iter().copied().map(move |high| low.max(high) - low.min(high)))
        .any(|span| span >= 2)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

// ---------------------------------------------------------------------------
// BYOK encrypted key store (mirrors mcp/secret.rs)
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
struct IpRiskKeyStore {
    keys: HashMap<RiskSourceId, String>,
}

fn key_file_path() -> Result<std::path::PathBuf> {
    Ok(dirs::preinit_app_data_dir()?.join(KEY_FILE_NAME))
}

fn write_private_key_store(path: &std::path::Path, store: &IpRiskKeyStore) -> Result<()> {
    let parent = path.parent().context("key store path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let payload = serde_json::to_vec(store)?;
    let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));

    #[cfg(windows)]
    let mut file = crate::core::owner_identity::create_private_current_user_file(&tmp)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true).mode(0o600);
        opts.open(&tmp)?
    };

    use std::io::Write as _;
    file.write_all(&payload)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path).context("failed to replace IP risk key store")?;
    Ok(())
}

fn read_private_key_store(path: &std::path::Path) -> Result<IpRiskKeyStore> {
    #[cfg(windows)]
    let mut file = crate::core::owner_identity::open_private_current_user_file(path)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).custom_flags(libc::O_NOFOLLOW);
        opts.open(path)?
    };
    let meta = file.metadata()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("IP risk key store is not an ordinary file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        if meta.uid() != unsafe { libc::geteuid() } || meta.permissions().mode() & 0o777 != 0o600 {
            bail!("IP risk key store permissions are invalid");
        }
    }
    use std::io::Read as _;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(serde_json::from_slice(&buf)?)
}

/// Loads and decrypts all stored BYOK keys.
pub async fn load_ip_risk_keys() -> Result<HashMap<RiskSourceId, String>> {
    let path = key_file_path()?;
    if !path.exists() {
        return Ok(HashMap::new());
    }
    tokio::task::spawn_blocking(move || {
        let store = read_private_key_store(&path)?;
        let mut keys = HashMap::new();
        for (source, encrypted) in store.keys {
            let plain =
                decrypt_data(&encrypted).map_err(|err| anyhow!("failed to decrypt key for {source:?}: {err}"))?;
            keys.insert(source, plain);
        }
        Ok(keys)
    })
    .await
    .context("IP risk key read task failed")?
}

/// Saves or deletes one BYOK key. An empty key deletes the stored entry.
pub async fn save_ip_risk_api_key(source: RiskSourceId, key: String) -> Result<()> {
    let key = key.trim().to_owned();
    if !key.is_empty() {
        if key.len() > MAX_API_KEY_LEN {
            bail!("API key exceeds the {MAX_API_KEY_LEN} character limit");
        }
        if key.contains('\r') || key.contains('\n') {
            bail!("API key must not contain line breaks");
        }
    }
    let path = key_file_path()?;
    tokio::task::spawn_blocking(move || {
        let mut store = if path.exists() {
            read_private_key_store(&path)?
        } else {
            IpRiskKeyStore::default()
        };
        if key.is_empty() {
            store.keys.remove(&source);
        } else {
            let encrypted = encrypt_data(&key).map_err(|err| anyhow!("failed to encrypt API key: {err}"))?;
            store.keys.insert(source, encrypted);
        }
        write_private_key_store(&path, &store)
    })
    .await
    .context("IP risk key write task failed")?
}

/// Masks a key for display without exposing the raw value.
pub fn mask_api_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    match chars.len() {
        0 => String::new(),
        len if len <= 8 => "*".repeat(len),
        len => {
            let head: String = chars[..4].iter().collect();
            let tail: String = chars[len - 4..].iter().collect();
            format!("{head}****{tail}")
        }
    }
}

/// Key configuration status for every source; raw keys are never returned.
pub async fn get_ip_risk_key_status() -> Result<Vec<IpRiskKeyStatus>> {
    let keys = load_ip_risk_keys().await?;
    Ok(RiskSourceId::all()
        .iter()
        .map(|source| match keys.get(source) {
            Some(key) => IpRiskKeyStatus {
                source: *source,
                configured: true,
                masked: Some(mask_api_key(key)),
            },
            None => IpRiskKeyStatus {
                source: *source,
                configured: false,
                masked: None,
            },
        })
        .collect())
}

// ---------------------------------------------------------------------------
// URL building & validation
// ---------------------------------------------------------------------------

/// Validates the URL host against the allowlist before every request.
pub fn validate_risk_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).map_err(|err| anyhow!("invalid risk URL: {err}"))?;
    let host = parsed.host_str().ok_or_else(|| anyhow!("risk URL has no host"))?;
    if !ALLOWED_HOSTS.contains(&host) {
        bail!("risk URL host {host} is not in the allowlist");
    }
    Ok(())
}

/// Builds the request URL for one source, choosing official BYOK when a key
/// exists and the aggregator otherwise.
pub fn build_source_url(source: RiskSourceId, ip: &str, key: Option<&str>) -> Result<String> {
    // Keys that must travel in the URL are percent-encoded so reserved
    // characters (`&`, `/`, `?`, `=`) cannot break out of their segment.
    fn encoded_key(key: &str) -> String {
        percent_encoding::utf8_percent_encode(key, percent_encoding::NON_ALPHANUMERIC).to_string()
    }
    let url = match (source, key) {
        // IP2Location and ipapi authenticate via the `Authorization: Bearer`
        // header (set in `fetch_source_json`), so their URLs stay key-free.
        (RiskSourceId::Ip2location, Some(_)) => format!("https://api.ip2location.io/?ip={ip}"),
        (RiskSourceId::Ip2location, None) => format!("https://ipinfo.check.place/{ip}?db=ip2location"),
        (RiskSourceId::Scamalytics, Some(key)) => {
            format!("https://api11.scamalytics.com/v3/?key={}&ip={ip}", encoded_key(key))
        }
        (RiskSourceId::Scamalytics, None) => format!("https://ipinfo.check.place/{ip}?db=scamalytics"),
        (RiskSourceId::Ipapi, Some(_)) => format!("https://api.ipapi.is/?q={ip}"),
        (RiskSourceId::Ipapi, None) => format!("https://ipinfo.check.place/{ip}?db=ipapi"),
        // AbuseIPDB authenticates via the `Key` header (set in
        // `fetch_source_json`), so its URL stays key-free.
        (RiskSourceId::Abuseipdb, Some(_)) => {
            format!("https://api.abuseipdb.com/api/v2/check?ipAddress={ip}&maxAgeInDays=90")
        }
        (RiskSourceId::Abuseipdb, None) => format!("https://ipinfo.check.place/{ip}?db=abuseipdb"),
        (RiskSourceId::Dbip, Some(key)) => {
            format!("https://api.db-ip.com/v2/{}/{}", encoded_key(key), ip)
        }
        (RiskSourceId::Dbip, None) => bail!("db-ip has no aggregator source; a BYOK key is required"),
    };
    validate_risk_url(&url)?;
    Ok(url)
}

/// Resolves the enabled source lineup: the four aggregator sources plus DB-IP
/// only when a BYOK key exists for it.
pub fn resolve_enabled_sources(enabled: Option<&[RiskSourceId]>, dbip_configured: bool) -> Vec<RiskSourceId> {
    let candidates: Vec<RiskSourceId> = match enabled {
        Some(list) => list.to_vec(),
        None => {
            let mut defaults = RiskSourceId::default_aggregator_sources().to_vec();
            if dbip_configured {
                defaults.push(RiskSourceId::Dbip);
            }
            defaults
        }
    };
    // Deduplicate while preserving order.
    candidates.into_iter().fold(Vec::new(), |mut acc, source| {
        if !acc.contains(&source) {
            acc.push(source);
        }
        acc
    })
}

// ---------------------------------------------------------------------------
// Cache & circuit breaker
// ---------------------------------------------------------------------------

struct CacheEntry {
    report: IpRiskReport,
    stored_at: Instant,
}

/// Builds the composite cache key: the normalized IP plus the ordered source
/// lineup and whether each source uses official BYOK or the aggregator, so
/// different lineups/origins never share a cached report.
pub fn build_cache_key(normalized_ip: &str, sources: &[RiskSourceId], keys: &HashMap<RiskSourceId, String>) -> String {
    let lineup: Vec<String> = sources
        .iter()
        .map(|source| {
            let origin = if keys.contains_key(source) {
                "official"
            } else {
                "aggregator"
            };
            format!("{source:?}:{origin}")
        })
        .collect();
    format!("{normalized_ip}|{}", lineup.join(","))
}

/// Bounded LRU report cache keyed by composite cache key, plus a secondary
/// `last_good` snapshot map holding the last report with at least one
/// returned source for each key.
#[derive(Default)]
pub struct ReportCache {
    entries: HashMap<String, CacheEntry>,
    order: Vec<String>,
    last_good: HashMap<String, IpRiskReport>,
    last_good_order: Vec<String>,
}

impl ReportCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: Vec::new(),
            last_good: HashMap::new(),
            last_good_order: Vec::new(),
        }
    }

    pub fn get(&mut self, key: &str) -> Option<IpRiskReport> {
        let entry = self.entries.get(key)?;
        if entry.stored_at.elapsed() >= REPORT_TTL {
            self.entries.remove(key);
            self.order.retain(|cached| cached != key);
            return None;
        }
        // Refresh recency.
        self.order.retain(|cached| cached != key);
        self.order.push(key.to_owned());
        Some(entry.report.clone())
    }

    pub fn insert(&mut self, key: &str, report: IpRiskReport) {
        self.order.retain(|cached| cached != key);
        self.order.push(key.to_owned());
        self.entries.insert(
            key.to_owned(),
            CacheEntry {
                report,
                stored_at: Instant::now(),
            },
        );
        while self.order.len() > REPORT_CACHE_CAPACITY {
            if let Some(oldest) = self.order.first().cloned() {
                self.order.remove(0);
                self.entries.remove(&oldest);
            }
        }
    }

    /// Records `report` as the last-good snapshot for `key`, bounded by the
    /// same LRU capacity as the fresh cache. A stored snapshot is only
    /// overwritten by a report that is at least as complete, so a partial
    /// result never replaces a fuller one.
    pub fn record_last_good(&mut self, key: &str, report: &IpRiskReport) {
        // Only reports with at least one returned source become the
        // stale-fallback snapshot for this key.
        if report.returned_count == 0 {
            return;
        }
        let overwrite = self
            .last_good
            .get(key)
            .is_none_or(|existing| report.returned_count >= existing.returned_count);
        if !overwrite {
            return;
        }
        self.last_good_order.retain(|cached| cached != key);
        self.last_good_order.push(key.to_owned());
        self.last_good.insert(key.to_owned(), report.clone());
        while self.last_good_order.len() > REPORT_CACHE_CAPACITY {
            if let Some(oldest) = self.last_good_order.first().cloned() {
                self.last_good_order.remove(0);
                self.last_good.remove(&oldest);
            }
        }
    }

    /// The last good (non-empty) report stored for this key, if any.
    pub fn last_good(&self, key: &str) -> Option<&IpRiskReport> {
        self.last_good.get(key)
    }
}

/// Resolves a fresh report against the cache. Good reports (at least one
/// source returned) are stored in both the fresh cache and the `last_good`
/// snapshot map; empty reports are never cached for the full TTL but fall
/// back to the last good snapshot for the same key when one exists, keeping
/// its original `fetched_at_ms`.
pub fn resolve_with_cache(cache: &mut ReportCache, key: &str, fresh: IpRiskReport) -> IpRiskReport {
    if fresh.returned_count > 0 {
        cache.insert(key, fresh.clone());
        // Only overwrite the snapshot when none exists yet or the fresh
        // report is at least as complete as the stored one.
        cache.record_last_good(key, &fresh);
        return fresh;
    }
    if let Some(previous) = cache.last_good(key) {
        let mut stale = previous.clone();
        stale.from_cache = true;
        stale.aggregator_unreachable = true;
        return stale;
    }
    fresh
}

/// Per-source HTTP 429 circuit breaker with a cooldown window.
#[derive(Default)]
pub struct CircuitBreaker {
    opened_at: HashMap<RiskSourceId, Instant>,
}

impl CircuitBreaker {
    pub fn new() -> Self {
        Self {
            opened_at: HashMap::new(),
        }
    }

    /// True while the source is inside its cooldown window.
    pub fn is_open(&self, source: RiskSourceId) -> bool {
        self.opened_at
            .get(&source)
            .is_some_and(|opened| opened.elapsed() < RATE_LIMIT_COOLDOWN)
    }

    pub fn record_rate_limited(&mut self, source: RiskSourceId) {
        self.opened_at.insert(source, Instant::now());
    }

    pub fn record_success(&mut self, source: RiskSourceId) {
        self.opened_at.remove(&source);
    }
}

// ---------------------------------------------------------------------------
// Fetching
// ---------------------------------------------------------------------------

fn build_risk_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        // Redirects are rejected so a hostile endpoint cannot redirect the
        // request (and any BYOK key in the query) to an off-allowlist host.
        .redirect(reqwest::redirect::Policy::none())
        .timeout(SOURCE_TIMEOUT)
        .user_agent(format!("clash-verge/v{}", env!("CARGO_PKG_VERSION")))
        .build()?)
}

async fn fetch_source_json(
    client: &reqwest::Client,
    source: RiskSourceId,
    url: &str,
    key: Option<&str>,
) -> Result<Value> {
    let mut request = client.get(url);
    match (source, key) {
        // IP2Location and ipapi authenticate via a Bearer token header so
        // the key never leaks into the URL query string.
        (RiskSourceId::Ip2location, Some(key)) | (RiskSourceId::Ipapi, Some(key)) => {
            request = request
                .header("Accept", "application/json")
                .header("Authorization", format!("Bearer {key}"));
        }
        // The official AbuseIPDB API authenticates via the `Key` header.
        (RiskSourceId::Abuseipdb, Some(key)) => {
            request = request.header("Accept", "application/json").header("Key", key);
        }
        _ => {
            request = request.header("Accept", "application/json");
        }
    }
    let response = request.send().await?;
    let status = response.status();
    if status == reqwest::StatusCode::FORBIDDEN && key.is_none() {
        // Cloudflare WAF on ipinfo.check.place blocks reqwest's TLS/UA fingerprint
        // while allowing curl (same mechanism used by IPQuality shell scripts).
        return fetch_via_curl(&url).await;
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(anyhow!("rate limited (HTTP 429)"));
    }
    if !status.is_success() {
        return Err(anyhow!("unexpected HTTP status {status}"));
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut response = response;
    while let Some(chunk) = response.chunk().await.context("failed to read risk response body")? {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|total| total > MAX_SOURCE_BODY_BYTES)
        {
            bail!("risk response body exceeded the {MAX_SOURCE_BODY_BYTES} byte limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

async fn fetch_via_curl(url: &str) -> Result<Value> {
    let mut cmd = tokio::process::Command::new("curl");
    cmd.args(["-sS", "-f", "--max-time", "8", "-H", "Accept: application/json", url]);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let output = cmd.output().await.context("failed to spawn curl fallback")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("curl fallback failed ({}): {}", output.status, stderr.trim());
    }
    if output.stdout.len() > MAX_SOURCE_BODY_BYTES {
        bail!("risk response body exceeded the {MAX_SOURCE_BODY_BYTES} byte limit");
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn failed_source(
    source: RiskSourceId,
    origin: RiskOrigin,
    status: RiskSourceFetchStatus,
    detail: std::string::String,
) -> IpRiskSourceResult {
    IpRiskSourceResult {
        source,
        origin,
        status,
        level: RiskLevel::Unknown,
        native_score: None,
        native_display: None,
        flags: RiskFlags::default(),
        usage_type: None,
        detail: Some(detail),
    }
}

fn classify_fetch_error(error: &anyhow::Error) -> (RiskSourceFetchStatus, std::string::String) {
    let text = error.to_string();
    if text.contains("rate limited") {
        (RiskSourceFetchStatus::RateLimited, text)
    } else if text.contains("timed out") || text.contains("deadline") {
        (RiskSourceFetchStatus::Timeout, text)
    } else {
        (RiskSourceFetchStatus::Error, text)
    }
}

async fn query_one_source(
    client: &reqwest::Client,
    breaker: &Mutex<CircuitBreaker>,
    source: RiskSourceId,
    ip: &str,
    key: Option<&str>,
) -> IpRiskSourceResult {
    let origin = if key.is_some() {
        RiskOrigin::OfficialDirect
    } else {
        RiskOrigin::Aggregator
    };
    if breaker.lock().await.is_open(source) {
        return failed_source(
            source,
            origin,
            RiskSourceFetchStatus::RateLimited,
            "circuit open after a recent HTTP 429; retry in 15 minutes".to_owned(),
        );
    }
    let url = match build_source_url(source, ip, key) {
        Ok(url) => url,
        Err(err) => {
            return failed_source(source, origin, RiskSourceFetchStatus::Error, err.to_string());
        }
    };
    match fetch_source_json(client, source, &url, key).await {
        Ok(payload) => match parse_source_payload(source, &payload, key.is_some()) {
            Ok(result) => {
                breaker.lock().await.record_success(source);
                result
            }
            Err(err) => failed_source(source, origin, RiskSourceFetchStatus::Error, err.to_string()),
        },
        Err(err) => {
            let (status, detail) = classify_fetch_error(&err);
            if status == RiskSourceFetchStatus::RateLimited {
                breaker.lock().await.record_rate_limited(source);
            }
            failed_source(source, origin, status, detail)
        }
    }
}

/// Builds the final report from per-source results.
fn assemble_report(
    ip: &str,
    sources: Vec<IpRiskSourceResult>,
    enabled_count: usize,
    from_cache: bool,
    aggregator_unreachable: bool,
) -> IpRiskReport {
    let returned_count = sources
        .iter()
        .filter(|source| source.status == RiskSourceFetchStatus::Ok)
        .count();
    IpRiskReport {
        ip: ip.to_owned(),
        headline_level: headline_level(&sources),
        high_disagreement: high_disagreement(&sources),
        returned_count,
        enabled_count,
        from_cache,
        aggregator_unreachable,
        fetched_at_ms: now_ms(),
        sources,
    }
}

/// Queries IP risk for one IP across the enabled sources.
pub async fn query_ip_risk(
    ip: String,
    enabled_sources: Option<Vec<RiskSourceId>>,
    force_refresh: Option<bool>,
) -> Result<IpRiskReport> {
    let ip = ip.trim().to_owned();
    let addr: IpAddr = ip
        .parse()
        .map_err(|_| anyhow!("'{ip}' is not a valid IPv4 or IPv6 address"))?;
    let normalized = addr.to_string();

    static CACHE: std::sync::LazyLock<Mutex<ReportCache>> = std::sync::LazyLock::new(|| Mutex::new(ReportCache::new()));
    static BREAKER: std::sync::LazyLock<Mutex<CircuitBreaker>> =
        std::sync::LazyLock::new(|| Mutex::new(CircuitBreaker::new()));

    let force_refresh = force_refresh.unwrap_or(false);
    let keys = load_ip_risk_keys().await.unwrap_or_default();
    let dbip_configured = keys.contains_key(&RiskSourceId::Dbip);
    let sources = resolve_enabled_sources(enabled_sources.as_deref(), dbip_configured);
    let cache_key = build_cache_key(&normalized, &sources, &keys);

    if !force_refresh {
        let cached = CACHE.lock().await.get(&cache_key);
        if let Some(report) = cached {
            return Ok(report);
        }
    }

    let client = build_risk_client()?;
    let futures = sources.iter().map(|source| {
        query_one_source(
            &client,
            &BREAKER,
            *source,
            &normalized,
            keys.get(source).map(String::as_str),
        )
    });
    let results: Vec<IpRiskSourceResult> = futures::future::join_all(futures).await;

    // The aggregator is only considered unreachable when at least one
    // non-DB-IP source actually ran in Aggregator mode (no BYOK key), that
    // source failed with Error/Timeout/RateLimited, and no aggregator-mode
    // source returned Ok. A fully BYOK lineup never trips this flag.
    let aggregator_sources: Vec<RiskSourceId> = sources
        .iter()
        .copied()
        .filter(|source| *source != RiskSourceId::Dbip && !keys.contains_key(source))
        .collect();
    let aggregator_unreachable = !aggregator_sources.is_empty()
        && !results
            .iter()
            .any(|result| result.status == RiskSourceFetchStatus::Ok && aggregator_sources.contains(&result.source))
        && results.iter().any(|result| {
            aggregator_sources.contains(&result.source)
                && matches!(
                    result.status,
                    RiskSourceFetchStatus::Error | RiskSourceFetchStatus::Timeout | RiskSourceFetchStatus::RateLimited
                )
        });

    let report = assemble_report(&normalized, results, sources.len(), false, aggregator_unreachable);
    let mut cache_guard = CACHE.lock().await;
    let report = resolve_with_cache(&mut cache_guard, &cache_key, report);
    drop(cache_guard);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_result(source: RiskSourceId, status: RiskSourceFetchStatus, level: RiskLevel) -> IpRiskSourceResult {
        IpRiskSourceResult {
            source,
            origin: RiskOrigin::Aggregator,
            status,
            level,
            native_score: None,
            native_display: None,
            flags: RiskFlags::default(),
            usage_type: None,
            detail: None,
        }
    }

    /// Parses a payload and fails the test through an assertion when parsing
    /// errors, keeping the test free of `unwrap`/`expect`/`panic`.
    fn parse_ok(source: RiskSourceId, payload: &Value, official: bool) -> IpRiskSourceResult {
        let result = parse_source_payload(source, payload, official);
        assert!(result.is_ok(), "payload parsing failed for {source:?}");
        result.unwrap_or_else(|_| source_result(source, RiskSourceFetchStatus::Error, RiskLevel::Unknown))
    }

    // -- Threshold boundary tests -------------------------------------------

    #[test]
    fn ip2location_threshold_boundaries() {
        assert_eq!(ip2location_level(0.0), RiskLevel::Low);
        assert_eq!(ip2location_level(32.9), RiskLevel::Low);
        assert_eq!(ip2location_level(33.0), RiskLevel::Medium);
        assert_eq!(ip2location_level(65.0), RiskLevel::Medium);
        assert_eq!(ip2location_level(65.1), RiskLevel::High);
        assert_eq!(ip2location_level(66.0), RiskLevel::High);
        assert_eq!(ip2location_level(100.0), RiskLevel::High);
    }

    #[test]
    fn scamalytics_threshold_boundaries() {
        assert_eq!(scamalytics_level(19.0), RiskLevel::Low);
        assert_eq!(scamalytics_level(20.0), RiskLevel::Medium);
        assert_eq!(scamalytics_level(59.0), RiskLevel::Medium);
        assert_eq!(scamalytics_level(60.0), RiskLevel::High);
        assert_eq!(scamalytics_level(89.0), RiskLevel::High);
        assert_eq!(scamalytics_level(90.0), RiskLevel::Critical);
    }

    #[test]
    fn abuseipdb_threshold_boundaries() {
        assert_eq!(abuseipdb_level(24.0), RiskLevel::Low);
        assert_eq!(abuseipdb_level(25.0), RiskLevel::Medium);
        assert_eq!(abuseipdb_level(49.0), RiskLevel::Medium);
        assert_eq!(abuseipdb_level(50.0), RiskLevel::High);
        assert_eq!(abuseipdb_level(74.0), RiskLevel::High);
        assert_eq!(abuseipdb_level(75.0), RiskLevel::Critical);
    }

    #[test]
    fn ipapi_ratio_and_tag_boundaries() {
        assert_eq!(ipapi_ratio_level(0.0001), RiskLevel::Low);
        assert_eq!(ipapi_ratio_level(0.01), RiskLevel::Medium);
        assert_eq!(ipapi_ratio_level(0.05), RiskLevel::Medium);
        assert_eq!(ipapi_ratio_level(0.062), RiskLevel::High);
        // A bare ratio of 0.5 means 50% abuse, above the 5% Medium ceiling.
        assert_eq!(ipapi_ratio_level(0.5), RiskLevel::High);
        // Values above 1 are already percentages.
        assert_eq!(ipapi_ratio_level(5.0), RiskLevel::Medium);
        assert_eq!(ipapi_ratio_level(6.0), RiskLevel::High);
        assert_eq!(ipapi_tag_level("Very Low"), Some(RiskLevel::Low));
        assert_eq!(ipapi_tag_level("low"), Some(RiskLevel::Low));
        assert_eq!(ipapi_tag_level("Elevated"), Some(RiskLevel::Medium));
        assert_eq!(ipapi_tag_level("High"), Some(RiskLevel::High));
        assert_eq!(ipapi_tag_level("Very High"), Some(RiskLevel::Critical));
        assert_eq!(ipapi_tag_level("nonsense"), None);
    }

    #[test]
    fn dbip_levels_stay_label_based() {
        assert_eq!(dbip_level("low"), Some(RiskLevel::Low));
        assert_eq!(dbip_level("medium"), Some(RiskLevel::Medium));
        assert_eq!(dbip_level("high"), Some(RiskLevel::High));
        assert_eq!(dbip_level("severe"), None);
    }

    // -- Fixture parsing tests (aggregator + official payloads) -------------

    #[test]
    fn parses_aggregator_ip2location_payload() {
        // Aggregator shape: flat record with a composite usage type.
        let payload = serde_json::json!({
            "ip": "198.51.100.23",
            "country_code": "US",
            "isp": "Example Hosting LLC",
            "as": "AS12345 Example Hosting LLC",
            "usage_type": "Data Center/Web Hosting/Transit",
            "fraud_score": 45.5
        });
        let result = parse_ok(RiskSourceId::Ip2location, &payload, false);
        assert_eq!(result.origin, RiskOrigin::Aggregator);
        assert_eq!(result.level, RiskLevel::Medium);
        assert_eq!(result.native_score, Some(45.5));
        assert_eq!(result.usage_type, Some(IpUsageType::Datacenter));
    }

    #[test]
    fn parses_official_ip2location_payload_with_nested_proxy_flags() {
        // Official IP2Location.io shape: top-level score plus a nested
        // `proxy` object carrying factor flags and its own usage type.
        let payload = serde_json::json!({
            "ip": "203.0.113.10",
            "country_code": "SG",
            "isp": "Example Cloud Pte Ltd",
            "as": "AS14061 DigitalOcean, LLC",
            "domain": "example.com",
            "usage_type": "COM",
            "fraud_score": 70.0,
            "proxy": {
                "is_proxy": true,
                "is_vpn": false,
                "is_tor": false,
                "is_data_center": true,
                "usage_type": "DCH"
            }
        });
        let result = parse_ok(RiskSourceId::Ip2location, &payload, true);
        assert_eq!(result.origin, RiskOrigin::OfficialDirect);
        assert_eq!(result.level, RiskLevel::High);
        assert_eq!(result.flags.proxy, Some(true));
        assert_eq!(result.flags.vpn, Some(false));
        assert_eq!(result.flags.datacenter, Some(true));
        // Top-level usage type wins over the nested one.
        assert_eq!(result.usage_type, Some(IpUsageType::Business));
    }

    #[test]
    fn parses_aggregator_scamalytics_payload() {
        let payload = serde_json::json!({ "score": "12", "risk": "low" });
        let result = parse_ok(RiskSourceId::Scamalytics, &payload, false);
        assert_eq!(result.origin, RiskOrigin::Aggregator);
        assert_eq!(result.level, RiskLevel::Low);
        assert_eq!(result.native_score, Some(12.0));
    }

    #[test]
    fn parses_official_scamalytics_nested_payload() {
        // Official Scamalytics v3 shape: nested `scamalytics` object with
        // the score, usage type, and a nested `proxy` factor object.
        let payload = serde_json::json!({
            "ip": "203.0.113.9",
            "scamalytics": {
                "scamalytics_score": "93",
                "risk": "very high",
                "usage_type": "DCH",
                "proxy": { "is_vpn": "1", "is_tor": "0" }
            },
            "scamalytics_proxy": "1"
        });
        let result = parse_ok(RiskSourceId::Scamalytics, &payload, true);
        assert_eq!(result.origin, RiskOrigin::OfficialDirect);
        assert_eq!(result.level, RiskLevel::Critical);
        assert_eq!(result.flags.vpn, Some(true));
        assert_eq!(result.flags.tor, Some(false));
        assert_eq!(result.flags.proxy, Some(true));
        assert_eq!(result.usage_type, Some(IpUsageType::Datacenter));
    }

    #[test]
    fn parses_ipapi_aggregator_payload_with_tagged_score() {
        let payload = serde_json::json!({
            "ip": "203.0.113.55",
            "abuser_score": "0.0001 (Very Low)"
        });
        let result = parse_ok(RiskSourceId::Ipapi, &payload, false);
        assert_eq!(result.origin, RiskOrigin::Aggregator);
        assert_eq!(result.level, RiskLevel::Low);
        assert_eq!(result.native_display.as_deref(), Some("0.01%"));
        assert_eq!(result.native_score, None);
    }

    #[test]
    fn parses_ipapi_official_payload_with_nested_company() {
        // Official ipapi.is shape: score and flags nested under `company`.
        let payload = serde_json::json!({
            "ip": "198.51.100.77",
            "location": { "country": "US", "city": "Example City" },
            "company": {
                "name": "Example Corp",
                "domain": "example.com",
                "type": "business",
                "abuser_score": "0.062 (High)",
                "is_crawler": false
            },
            "asn": "AS12345",
            "is_proxy": true,
            "is_vpn": false,
            "is_tor": false,
            "is_datacenter": false,
            "is_abuser": true,
            "is_robot": false
        });
        let result = parse_ok(RiskSourceId::Ipapi, &payload, true);
        assert_eq!(result.origin, RiskOrigin::OfficialDirect);
        assert_eq!(result.level, RiskLevel::High);
        assert_eq!(result.flags.proxy, Some(true));
        assert_eq!(result.flags.abuser, Some(true));
        assert_eq!(result.flags.robot, Some(false));
        assert_eq!(result.usage_type, Some(IpUsageType::Business));
    }

    #[test]
    fn parses_ipapi_numeric_ratio_payload() {
        let payload = serde_json::json!({ "abuser_score": 0.03 });
        let result = parse_ok(RiskSourceId::Ipapi, &payload, false);
        assert_eq!(result.origin, RiskOrigin::Aggregator);
        assert_eq!(result.level, RiskLevel::Medium);
    }

    #[test]
    fn parses_abuseipdb_aggregator_payload() {
        let payload = serde_json::json!({
            "ipAddress": "203.0.113.31",
            "abuseConfidenceScore": 75,
            "totalReports": 12,
            "usageType": "Data Center/Web Hosting/Transit"
        });
        let result = parse_ok(RiskSourceId::Abuseipdb, &payload, false);
        assert_eq!(result.origin, RiskOrigin::Aggregator);
        assert_eq!(result.level, RiskLevel::Critical);
        assert_eq!(result.native_display.as_deref(), Some("75% (12 reports)"));
        assert_eq!(result.usage_type, Some(IpUsageType::Datacenter));
    }

    #[test]
    fn parses_official_abuseipdb_nested_payload() {
        // Official AbuseIPDB v2 shape: the record nests under `data`.
        let payload = serde_json::json!({
            "data": {
                "ipAddress": "198.51.100.7",
                "isPublic": true,
                "ipScore": 30,
                "abuseConfidenceScore": 30,
                "countryCode": "US",
                "usageType": "Data Center/Web Hosting/Transit",
                "isp": "Example Hosting",
                "domain": "example.com",
                "totalReports": 5,
                "numUsers": 3,
                "isTor": false,
                "isProxy": true,
                "isVpn": false,
                "isDatacenter": true,
                "isAbuser": false,
                "isRobot": false
            }
        });
        let result = parse_ok(RiskSourceId::Abuseipdb, &payload, true);
        assert_eq!(result.origin, RiskOrigin::OfficialDirect);
        assert_eq!(result.level, RiskLevel::Medium);
        assert_eq!(result.native_display.as_deref(), Some("30% (5 reports)"));
        assert_eq!(result.flags.tor, Some(false));
        assert_eq!(result.flags.proxy, Some(true));
        assert_eq!(result.flags.datacenter, Some(true));
        assert_eq!(result.usage_type, Some(IpUsageType::Datacenter));
    }

    #[test]
    fn parses_official_dbip_payload_without_fake_scores() {
        // Official DB-IP v2 shape: coarse threat labels only.
        let payload = serde_json::json!({
            "ipAddress": "192.0.2.44",
            "threatLevel": "high",
            "isProxy": true,
            "isCrawler": false,
            "usageType": "DataCenter"
        });
        let result = parse_ok(RiskSourceId::Dbip, &payload, true);
        // DB-IP is BYOK-only, so it is always an official direct fetch.
        assert_eq!(result.origin, RiskOrigin::OfficialDirect);
        assert_eq!(result.level, RiskLevel::High);
        assert_eq!(result.native_score, None);
        assert_eq!(result.native_display.as_deref(), Some("high"));
        assert_eq!(result.flags.proxy, Some(true));
        assert_eq!(result.flags.robot, Some(false));
        assert_eq!(result.usage_type, Some(IpUsageType::Datacenter));
    }

    #[test]
    fn rejects_payloads_missing_required_fields() {
        let payload = serde_json::json!({ "country_code": "US" });
        assert!(parse_source_payload(RiskSourceId::Ip2location, &payload, false).is_err());
        let payload = serde_json::json!({ "threatLevel": "severe" });
        assert!(parse_source_payload(RiskSourceId::Dbip, &payload, true).is_err());
    }

    #[test]
    fn usage_type_parsing_covers_provider_aliases() {
        assert_eq!(parse_usage_type("DCH"), IpUsageType::Datacenter);
        assert_eq!(parse_usage_type("Data Center"), IpUsageType::Datacenter);
        assert_eq!(parse_usage_type("web hosting"), IpUsageType::Datacenter);
        assert_eq!(parse_usage_type("Transit"), IpUsageType::Datacenter);
        assert_eq!(parse_usage_type("CDN"), IpUsageType::Datacenter);
        assert_eq!(parse_usage_type("ISP/MOB"), IpUsageType::Mobile);
        assert_eq!(parse_usage_type("fixed line ISP"), IpUsageType::Residential);
        assert_eq!(parse_usage_type("COM"), IpUsageType::Business);
        assert_eq!(parse_usage_type("edu"), IpUsageType::Education);
        assert_eq!(parse_usage_type("university"), IpUsageType::Education);
        assert_eq!(parse_usage_type("gov"), IpUsageType::Government);
        assert_eq!(
            parse_usage_type("Data Center/Web Hosting/Transit"),
            IpUsageType::Datacenter
        );
        assert_eq!(parse_usage_type("nonsense"), IpUsageType::Unknown);
    }

    // -- Verdict logic -------------------------------------------------------

    #[test]
    fn headline_takes_the_max_level_of_returned_sources() {
        let sources = vec![
            source_result(RiskSourceId::Ip2location, RiskSourceFetchStatus::Ok, RiskLevel::Low),
            source_result(RiskSourceId::Scamalytics, RiskSourceFetchStatus::Ok, RiskLevel::High),
            source_result(RiskSourceId::Ipapi, RiskSourceFetchStatus::Error, RiskLevel::Unknown),
        ];
        assert_eq!(headline_level(&sources), RiskLevel::High);
    }

    #[test]
    fn headline_is_unknown_when_nothing_returned() {
        let sources = vec![
            source_result(
                RiskSourceId::Ip2location,
                RiskSourceFetchStatus::Timeout,
                RiskLevel::Unknown,
            ),
            source_result(
                RiskSourceId::Scamalytics,
                RiskSourceFetchStatus::RateLimited,
                RiskLevel::Unknown,
            ),
        ];
        assert_eq!(headline_level(&sources), RiskLevel::Unknown);
        assert!(!high_disagreement(&sources));
    }

    #[test]
    fn disagreement_triggers_on_a_two_rank_span() {
        let wide = vec![
            source_result(RiskSourceId::Ip2location, RiskSourceFetchStatus::Ok, RiskLevel::Low),
            source_result(RiskSourceId::Scamalytics, RiskSourceFetchStatus::Ok, RiskLevel::High),
        ];
        assert!(high_disagreement(&wide));
        let narrow = vec![
            source_result(RiskSourceId::Ip2location, RiskSourceFetchStatus::Ok, RiskLevel::Low),
            source_result(RiskSourceId::Scamalytics, RiskSourceFetchStatus::Ok, RiskLevel::Medium),
        ];
        assert!(!high_disagreement(&narrow));
    }

    // -- Source lineup -------------------------------------------------------

    #[test]
    fn dbip_is_omitted_from_the_default_lineup_without_a_key() {
        let defaults = resolve_enabled_sources(None, false);
        assert_eq!(
            defaults,
            vec![
                RiskSourceId::Ip2location,
                RiskSourceId::Scamalytics,
                RiskSourceId::Ipapi,
                RiskSourceId::Abuseipdb
            ]
        );
        let with_dbip = resolve_enabled_sources(None, true);
        assert_eq!(with_dbip.len(), 5);
        assert!(with_dbip.contains(&RiskSourceId::Dbip));
    }

    #[test]
    fn explicit_source_lists_are_respected_and_deduplicated() {
        let explicit = resolve_enabled_sources(Some(&[RiskSourceId::Scamalytics, RiskSourceId::Scamalytics]), false);
        assert_eq!(explicit, vec![RiskSourceId::Scamalytics]);
    }

    #[test]
    fn dbip_url_requires_a_byok_key() {
        assert!(build_source_url(RiskSourceId::Dbip, "1.2.3.4", None).is_err());
        let url = build_source_url(RiskSourceId::Dbip, "1.2.3.4", Some("demokey"));
        assert!(url.is_ok(), "dbip url build failed");
        assert_eq!(
            url.unwrap_or_else(|_| String::new()),
            "https://api.db-ip.com/v2/demokey/1.2.3.4"
        );
    }

    #[test]
    fn header_auth_urls_stay_key_free() {
        // IP2Location and ipapi authenticate via the Authorization header,
        // so their URLs must not carry the key.
        let url = build_source_url(RiskSourceId::Ip2location, "1.2.3.4", Some("secret-key"));
        assert!(url.is_ok(), "ip2location url build failed");
        assert_eq!(
            url.unwrap_or_else(|_| String::new()),
            "https://api.ip2location.io/?ip=1.2.3.4"
        );
        let url = build_source_url(RiskSourceId::Ipapi, "1.2.3.4", Some("secret-key"));
        assert!(url.is_ok(), "ipapi url build failed");
        assert_eq!(url.unwrap_or_else(|_| String::new()), "https://api.ipapi.is/?q=1.2.3.4");
        // AbuseIPDB authenticates via the Key header, so its URL stays key-free.
        let url = build_source_url(RiskSourceId::Abuseipdb, "1.2.3.4", Some("secret-key"));
        assert!(url.is_ok(), "abuseipdb url build failed");
        assert_eq!(
            url.unwrap_or_else(|_| String::new()),
            "https://api.abuseipdb.com/api/v2/check?ipAddress=1.2.3.4&maxAgeInDays=90"
        );
    }

    #[test]
    fn url_embedded_keys_are_percent_encoded() {
        // Scamalytics and DB-IP embed the key in the URL; reserved
        // characters must be escaped so they cannot break the URL.
        let url = build_source_url(RiskSourceId::Scamalytics, "1.2.3.4", Some("a&b/c?d=e"));
        assert!(url.is_ok(), "scamalytics url build failed");
        let url = url.unwrap_or_else(|_| String::new());
        assert!(url.contains("key=a%26b%2Fc%3Fd%3De"), "unexpected url: {url}");
        assert!(!url.contains("a&b"), "unexpected url: {url}");
        let url = build_source_url(RiskSourceId::Dbip, "1.2.3.4", Some("a&b/c?d=e"));
        assert!(url.is_ok(), "dbip url build failed");
        let url = url.unwrap_or_else(|_| String::new());
        assert!(url.contains("/a%26b%2Fc%3Fd%3De/"), "unexpected url: {url}");
        assert!(!url.contains("a&b"), "unexpected url: {url}");
    }

    #[test]
    fn url_validation_rejects_off_allowlist_hosts() {
        assert!(validate_risk_url("https://evil.example.com/1.2.3.4").is_err());
        assert!(validate_risk_url("https://api.ipapi.is/?q=1.2.3.4").is_ok());
    }

    // -- Cache & circuit breaker ---------------------------------------------

    #[test]
    fn report_cache_evicts_the_least_recently_used_entry() {
        let mut cache = ReportCache::new();
        // Insert one entry beyond the capacity to force a single eviction.
        for index in 0..=REPORT_CACHE_CAPACITY {
            let ip = format!("198.51.100.{index}");
            cache.insert(&ip, assemble_report(&ip, vec![], 4, false, false));
        }
        // The oldest entry must have been evicted; the newest must remain.
        assert!(cache.get("198.51.100.0").is_none());
        assert!(cache.get(&format!("198.51.100.{REPORT_CACHE_CAPACITY}")).is_some());
    }

    #[test]
    fn circuit_breaker_opens_after_rate_limiting() {
        let mut breaker = CircuitBreaker::new();
        assert!(!breaker.is_open(RiskSourceId::Ipapi));
        breaker.record_rate_limited(RiskSourceId::Ipapi);
        assert!(breaker.is_open(RiskSourceId::Ipapi));
        // Other sources are unaffected.
        assert!(!breaker.is_open(RiskSourceId::Scamalytics));
        breaker.record_success(RiskSourceId::Ipapi);
        assert!(!breaker.is_open(RiskSourceId::Ipapi));
    }

    #[test]
    fn aggregator_fallback_report_keeps_cached_snapshot_flags() {
        let cached = assemble_report("203.0.113.7", vec![], 4, false, false);
        let fallback = assemble_report("203.0.113.7", vec![], 4, true, true);
        assert!(fallback.from_cache);
        assert!(fallback.aggregator_unreachable);
        assert_eq!(fallback.headline_level, cached.headline_level);
    }

    #[test]
    fn cache_key_distinguishes_lineup_and_origin() {
        let keys = HashMap::new();
        let aggregator = build_cache_key("1.2.3.4", &RiskSourceId::default_aggregator_sources(), &keys);
        // Same inputs must produce the same key.
        assert_eq!(
            aggregator,
            build_cache_key("1.2.3.4", &RiskSourceId::default_aggregator_sources(), &keys)
        );
        // A different origin (BYOK on one source) must produce a distinct key.
        let mut official_keys = HashMap::new();
        official_keys.insert(RiskSourceId::Ip2location, "key".to_owned());
        let official = build_cache_key("1.2.3.4", &RiskSourceId::default_aggregator_sources(), &official_keys);
        assert_ne!(aggregator, official);
        // A different lineup (DB-IP joins with a BYOK key) must too.
        let with_dbip = build_cache_key("1.2.3.4", &resolve_enabled_sources(None, true), &official_keys);
        assert_ne!(official, with_dbip);
    }

    #[test]
    fn empty_reports_are_not_cached_but_fall_back_to_last_good() {
        let keys = HashMap::new();
        let key = build_cache_key("203.0.113.7", &RiskSourceId::default_aggregator_sources(), &keys);
        let mut cache = ReportCache::new();

        // A good report is stored in both the fresh cache and last_good.
        let good = assemble_report(
            "203.0.113.7",
            vec![
                source_result(RiskSourceId::Ip2location, RiskSourceFetchStatus::Ok, RiskLevel::Low),
                source_result(RiskSourceId::Ipapi, RiskSourceFetchStatus::Ok, RiskLevel::Medium),
            ],
            4,
            false,
            false,
        );
        let resolved = resolve_with_cache(&mut cache, &key, good);
        assert!(!resolved.from_cache);
        assert_eq!(resolved.returned_count, 2);

        // An empty report is NOT stored in the fresh cache...
        let empty = assemble_report(
            "203.0.113.7",
            vec![source_result(
                RiskSourceId::Ip2location,
                RiskSourceFetchStatus::Timeout,
                RiskLevel::Unknown,
            )],
            4,
            false,
            false,
        );
        let fallback = resolve_with_cache(&mut cache, &key, empty);
        // ...but the last good snapshot is returned with its original
        // fetched_at_ms and stale-fallback markers.
        assert!(fallback.from_cache);
        assert!(fallback.aggregator_unreachable);
        assert_eq!(fallback.fetched_at_ms, resolved.fetched_at_ms);
        assert_eq!(fallback.returned_count, resolved.returned_count);
        // The fresh cache still holds the good report, not the empty one.
        let cached = cache.get(&key);
        assert!(cached.is_some());
        assert_eq!(cached.map(|report| report.returned_count), Some(2));
    }

    #[test]
    fn empty_report_without_history_is_returned_uncached() {
        let keys = HashMap::new();
        let key = build_cache_key("203.0.113.8", &RiskSourceId::default_aggregator_sources(), &keys);
        let mut cache = ReportCache::new();
        let empty = assemble_report(
            "203.0.113.8",
            vec![source_result(
                RiskSourceId::Scamalytics,
                RiskSourceFetchStatus::Error,
                RiskLevel::Unknown,
            )],
            4,
            false,
            false,
        );
        let resolved = resolve_with_cache(&mut cache, &key, empty);
        assert!(!resolved.from_cache);
        assert_eq!(resolved.returned_count, 0);
        // Empty reports must not occupy the fresh cache for the full TTL.
        assert!(cache.get(&key).is_none());
    }

    #[test]
    fn last_good_snapshots_are_bounded_by_lru_capacity() {
        let mut cache = ReportCache::new();
        // Insert one entry beyond the capacity to force a single eviction.
        for index in 0..=REPORT_CACHE_CAPACITY {
            let ip = format!("198.51.100.{index}");
            let key = build_cache_key(&ip, &RiskSourceId::default_aggregator_sources(), &HashMap::new());
            let report = assemble_report(
                &ip,
                vec![source_result(
                    RiskSourceId::Ip2location,
                    RiskSourceFetchStatus::Ok,
                    RiskLevel::Low,
                )],
                4,
                false,
                false,
            );
            resolve_with_cache(&mut cache, &key, report);
        }
        let oldest = build_cache_key(
            "198.51.100.0",
            &RiskSourceId::default_aggregator_sources(),
            &HashMap::new(),
        );
        let newest = build_cache_key(
            &format!("198.51.100.{REPORT_CACHE_CAPACITY}"),
            &RiskSourceId::default_aggregator_sources(),
            &HashMap::new(),
        );
        // The oldest snapshot must have been evicted; the newest must remain.
        assert!(cache.last_good(&oldest).is_none());
        assert!(cache.last_good(&newest).is_some());
    }

    #[test]
    fn partial_report_does_not_overwrite_a_fuller_last_good_snapshot() {
        let key = build_cache_key(
            "203.0.113.9",
            &RiskSourceId::default_aggregator_sources(),
            &HashMap::new(),
        );
        let mut cache = ReportCache::new();
        // A complete 4/4 snapshot is stored first...
        let full = assemble_report(
            "203.0.113.9",
            vec![
                source_result(RiskSourceId::Ip2location, RiskSourceFetchStatus::Ok, RiskLevel::Low),
                source_result(RiskSourceId::Scamalytics, RiskSourceFetchStatus::Ok, RiskLevel::Low),
                source_result(RiskSourceId::Ipapi, RiskSourceFetchStatus::Ok, RiskLevel::Low),
                source_result(RiskSourceId::Abuseipdb, RiskSourceFetchStatus::Ok, RiskLevel::Low),
            ],
            4,
            false,
            false,
        );
        resolve_with_cache(&mut cache, &key, full);
        // ...and a later 1/4 partial result must NOT replace it.
        let partial = assemble_report(
            "203.0.113.9",
            vec![source_result(
                RiskSourceId::Ip2location,
                RiskSourceFetchStatus::Ok,
                RiskLevel::Low,
            )],
            4,
            false,
            false,
        );
        resolve_with_cache(&mut cache, &key, partial);
        assert_eq!(
            cache.last_good(&key).map(|report| report.returned_count),
            Some(4),
            "a partial report must not overwrite a fuller last_good snapshot"
        );
    }

    #[test]
    fn parses_ip2location_as_info_usage_type_fallback() {
        // The official payload may carry the usage type only under
        // `as_info.as_usage_type`; it must still be picked up.
        let payload = serde_json::json!({
            "fraud_score": 40.0,
            "as_info": { "as_usage_type": "DCH" }
        });
        let result = parse_ok(RiskSourceId::Ip2location, &payload, false);
        assert_eq!(result.usage_type, Some(IpUsageType::Datacenter));
        // A top-level usage type still wins over the nested one.
        let payload = serde_json::json!({
            "fraud_score": 40.0,
            "usage_type": "COM",
            "as_info": { "as_usage_type": "DCH" }
        });
        let result = parse_ok(RiskSourceId::Ip2location, &payload, false);
        assert_eq!(result.usage_type, Some(IpUsageType::Business));
    }

    #[test]
    fn mask_api_key_hides_the_middle() {
        assert_eq!(mask_api_key("abcdef1234567890"), "abcd****7890");
        assert_eq!(mask_api_key("short"), "*****");
        assert_eq!(mask_api_key(""), "");
    }
}
