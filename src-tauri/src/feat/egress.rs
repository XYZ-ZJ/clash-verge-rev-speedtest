//! Dual-path egress probing: backend direct vs MixedPort (proxy) egress.
//!
//! Direct probes use a `no_proxy` client; proxy probes route through the
//! configured MixedPort so results reflect the real分流 outcome. When the
//! MixedPort is unavailable, proxy probes return `None` instead of silently
//! falling back to the direct path.

use std::{net::IpAddr, time::Duration};

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{Config, MixedPort};

/// Upper bound for a single probe response body.
const MAX_PROBE_BODY_BYTES: usize = 256 * 1024;
/// Per-probe request timeout.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
/// Cache lifetime for card IP info.
const CARD_CACHE_TTL: Duration = Duration::from_secs(120);

/// Domain allowlist for every outbound probe request.
const ALLOWED_HOSTS: [&str; 10] = [
    "4.ipw.cn",
    "6.ipw.cn",
    "api.bilibili.com",
    "ipinfo.check.place",
    "api64.ipify.org",
    "api.ip.sb",
    "ipwho.is",
    "api.ipapi.is",
    "speed.cloudflare.com",
    "1.1.1.1",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum IpVersion {
    V4,
    V6,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct EgressEndpointInfo {
    pub ip: String,
    pub version: IpVersion,
    pub country_code: Option<String>,
    pub city: Option<String>,
    pub timezone: Option<String>,
    /// Full country name when the endpoint reports one.
    pub country: Option<String>,
    /// ISP / organization name when the endpoint reports one.
    pub isp: Option<String>,
    /// Cleanly formatted ASN, e.g. `"AS4134"`; `None` when unavailable.
    pub asn: Option<String>,
    /// The probe endpoint that produced this result.
    pub source_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct BackendEgressProbe {
    pub direct_v4: Option<EgressEndpointInfo>,
    pub direct_v6: Option<EgressEndpointInfo>,
    pub proxy_v4: Option<EgressEndpointInfo>,
    pub proxy_v6: Option<EgressEndpointInfo>,
    pub clash_mode: Option<String>,
    pub mixed_port: u16,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct CardIpInfo {
    pub probe: BackendEgressProbe,
    pub from_cache: bool,
}

// ---------------------------------------------------------------------------
// Pure helpers (fixture-testable)
// ---------------------------------------------------------------------------

/// Validates and normalizes an IP text; rejects non-IP strings cleanly.
pub fn parse_ip_text(text: &str) -> Option<IpAddr> {
    text.trim().parse::<IpAddr>().ok()
}

pub const fn ip_version(addr: IpAddr) -> IpVersion {
    match addr {
        IpAddr::V4(_) => IpVersion::V4,
        IpAddr::V6(_) => IpVersion::V6,
    }
}

/// True when the text is a valid IPv4 address.
pub fn is_ipv4(text: &str) -> bool {
    parse_ip_text(text).is_some_and(|addr| addr.is_ipv4())
}

/// True when the text is a valid IPv6 address.
pub fn is_ipv6(text: &str) -> bool {
    parse_ip_text(text).is_some_and(|addr| addr.is_ipv6())
}

/// Validates the URL host against the probe allowlist.
pub fn validate_probe_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).map_err(|err| anyhow!("invalid probe URL: {err}"))?;
    let host = parsed.host_str().ok_or_else(|| anyhow!("probe URL has no host"))?;
    if !ALLOWED_HOSTS.contains(&host) {
        anyhow::bail!("probe URL host {host} is not in the allowlist");
    }
    Ok(())
}

fn build_probe_client(proxy: Option<String>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        // Redirects are rejected to keep probes on allowlisted hosts.
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PROBE_TIMEOUT)
        .user_agent(format!("clash-verge/v{}", env!("CARGO_PKG_VERSION")));
    match proxy {
        Some(proxy) => builder = builder.proxy(reqwest::Proxy::all(proxy)?),
        None => builder = builder.no_proxy(),
    }
    Ok(builder.build()?)
}

/// Direct-path client (no proxy).
pub fn build_direct_client() -> Result<reqwest::Client> {
    build_probe_client(None)
}

/// Proxy-path client through the given MixedPort.
pub fn build_proxy_client(port: u16) -> Result<reqwest::Client> {
    build_probe_client(Some(format!("http://127.0.0.1:{port}")))
}

/// Fetches a probe endpoint and returns the raw body text (streaming-capped).
async fn fetch_probe_body(client: &reqwest::Client, url: &str) -> Result<String> {
    validate_probe_url(url)?;
    let response = client.get(url).send().await?;
    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("unexpected HTTP status {status}"));
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut response = response;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| anyhow!("failed to read probe body: {err}"))?
    {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|total| total > MAX_PROBE_BODY_BYTES)
        {
            anyhow::bail!("probe response body exceeded the {MAX_PROBE_BODY_BYTES} byte limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn json_str(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    }
}

/// Formats an ASN value (JSON number or string such as `"AS1234"`) into a
/// clean `AS1234` form; returns `None` when no digits are present.
fn format_asn(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Number(number) => Some(format!("AS{number}")),
        Value::String(text) => {
            let digits: String = text.chars().filter(char::is_ascii_digit).collect();
            if digits.is_empty() {
                None
            } else {
                Some(format!("AS{digits}"))
            }
        }
        _ => None,
    }
}

/// Extracts the egress IP from a plain-text endpoint (e.g. `4.ipw.cn`).
pub fn parse_plain_ip_endpoint(body: &str, url: &str) -> Option<EgressEndpointInfo> {
    let addr = parse_ip_text(body)?;
    Some(EgressEndpointInfo {
        ip: addr.to_string(),
        version: ip_version(addr),
        country_code: None,
        city: None,
        timezone: None,
        country: None,
        isp: None,
        asn: None,
        source_url: url.into(),
    })
}

/// Extracts the egress IP from a JSON endpoint such as
/// `api64.ipify.org?format=json` (`{"ip": "..."}`).
pub fn parse_json_ip_endpoint(payload: &Value, url: &str) -> Option<EgressEndpointInfo> {
    let raw = json_str(payload.get("ip"))?;
    let addr = parse_ip_text(&raw)?;
    Some(EgressEndpointInfo {
        ip: addr.to_string(),
        version: ip_version(addr),
        country_code: json_str(payload.get("country_code")),
        city: json_str(payload.get("city")),
        timezone: json_str(payload.get("timezone")),
        country: None,
        isp: None,
        asn: None,
        source_url: url.into(),
    })
}

/// Extracts geo info from a JSON geo endpoint (e.g. `ipwho.is`,
/// `api.ip.sb/geoip`, `api.ipapi.is`).
pub fn parse_geo_endpoint(payload: &Value, url: &str) -> Option<EgressEndpointInfo> {
    // ipapi.is nests the record under `data`.
    let record = payload.get("data").unwrap_or(payload);
    let raw = json_str(record.get("ip")).or_else(|| json_str(record.get("query")))?;
    let addr = parse_ip_text(&raw)?;
    Some(EgressEndpointInfo {
        ip: addr.to_string(),
        version: ip_version(addr),
        country_code: json_str(record.get("country_code"))
            .or_else(|| json_str(record.get("location").and_then(|value| value.get("country_code")))),
        city: json_str(record.get("city"))
            .or_else(|| json_str(record.get("location").and_then(|value| value.get("city")))),
        timezone: json_str(record.get("timezone")).or_else(|| json_str(record.get("timezone_id"))),
        country: json_str(record.get("country"))
            .or_else(|| json_str(record.get("country_name")))
            .or_else(|| json_str(record.get("location").and_then(|value| value.get("country")))),
        isp: json_str(record.get("organization"))
            .or_else(|| json_str(record.get("org")))
            .or_else(|| json_str(record.get("isp")))
            .or_else(|| json_str(record.get("asOrganization")))
            .or_else(|| json_str(record.get("connection").and_then(|value| value.get("isp"))))
            .or_else(|| json_str(record.get("company").and_then(|value| value.get("name")))),
        asn: format_asn(record.get("asn"))
            .or_else(|| format_asn(record.get("connection").and_then(|value| value.get("asn"))))
            .or_else(|| format_asn(record.get("asn").and_then(|value| value.get("asn")))),
        source_url: url.into(),
    })
}

/// Parses `https://1.1.1.1/cdn-cgi/trace` key-value lines (`ip=`, `loc=`).
pub fn parse_cdn_cgi_trace(body: &str, url: &str) -> Option<EgressEndpointInfo> {
    let mut ip: Option<String> = None;
    let mut loc: Option<String> = None;
    for line in body.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "ip" if ip.is_none() => ip = Some(value.trim().to_owned()),
            "loc" if loc.is_none() => loc = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    let addr = parse_ip_text(&ip?)?;
    Some(EgressEndpointInfo {
        ip: addr.to_string(),
        version: ip_version(addr),
        country_code: loc.map(|value| value.to_uppercase()).filter(|value| !value.is_empty()),
        city: None,
        timezone: None,
        country: None,
        isp: None,
        asn: None,
        source_url: url.into(),
    })
}

/// Parses `https://speed.cloudflare.com/meta` (`clientIp`, `asn`,
/// `asOrganization`).
pub fn parse_cloudflare_meta(payload: &Value, url: &str) -> Option<EgressEndpointInfo> {
    let raw = json_str(payload.get("clientIp"))?;
    let addr = parse_ip_text(&raw)?;
    Some(EgressEndpointInfo {
        ip: addr.to_string(),
        version: ip_version(addr),
        country_code: None,
        city: None,
        timezone: None,
        country: None,
        isp: json_str(payload.get("asOrganization")),
        asn: format_asn(payload.get("asn")),
        source_url: url.into(),
    })
}

/// Parses `https://api.bilibili.com/x/web-interface/zone` (`data.addr` and
/// sibling geo fields).
pub fn parse_bilibili_zone(payload: &Value, url: &str) -> Option<EgressEndpointInfo> {
    let record = payload.get("data")?;
    let raw = json_str(record.get("addr"))?;
    let addr = parse_ip_text(&raw)?;
    Some(EgressEndpointInfo {
        ip: addr.to_string(),
        version: ip_version(addr),
        country_code: None,
        city: json_str(record.get("city")),
        timezone: None,
        country: json_str(record.get("country")),
        isp: json_str(record.get("isp")),
        asn: None,
        source_url: url.into(),
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}

// ---------------------------------------------------------------------------
// Probe orchestration
// ---------------------------------------------------------------------------

/// Probes one endpoint family, keeping the first result that satisfies the
/// expected address version.
async fn probe_first_ok(
    client: &reqwest::Client,
    endpoints: &[(&str, ProbeKind)],
    want: IpVersion,
) -> Option<EgressEndpointInfo> {
    for (url, kind) in endpoints {
        let parsed = match fetch_probe_body(client, url).await {
            Ok(body) => match kind {
                ProbeKind::PlainIp => parse_plain_ip_endpoint(&body, url),
                ProbeKind::CdnCgiTrace => parse_cdn_cgi_trace(&body, url),
                ProbeKind::JsonIp | ProbeKind::Geo | ProbeKind::CloudflareMeta | ProbeKind::BilibiliZone => {
                    match serde_json::from_str::<Value>(&body) {
                        Ok(payload) => match kind {
                            ProbeKind::JsonIp => parse_json_ip_endpoint(&payload, url),
                            ProbeKind::CloudflareMeta => parse_cloudflare_meta(&payload, url),
                            ProbeKind::BilibiliZone => parse_bilibili_zone(&payload, url),
                            _ => parse_geo_endpoint(&payload, url),
                        },
                        Err(_) => None,
                    }
                }
            },
            Err(_) => None,
        };
        if let Some(info) = parsed {
            let matches = match want {
                IpVersion::V4 => is_ipv4(&info.ip),
                IpVersion::V6 => is_ipv6(&info.ip),
            };
            if matches {
                return Some(info);
            }
        }
    }
    None
}

enum ProbeKind {
    PlainIp,
    JsonIp,
    Geo,
    CdnCgiTrace,
    CloudflareMeta,
    BilibiliZone,
}

/// Endpoint families per probe path, tried in order until one matches the
/// expected address version.
const DIRECT_V4_ENDPOINTS: [(&str, ProbeKind); 3] = [
    ("https://4.ipw.cn", ProbeKind::PlainIp),
    ("https://api.bilibili.com/x/web-interface/zone", ProbeKind::BilibiliZone),
    ("https://ipinfo.check.place", ProbeKind::Geo),
];
const DIRECT_V6_ENDPOINTS: [(&str, ProbeKind); 2] = [
    ("https://6.ipw.cn", ProbeKind::PlainIp),
    ("https://api64.ipify.org?format=json", ProbeKind::JsonIp),
];
const PROXY_V4_ENDPOINTS: [(&str, ProbeKind); 5] = [
    ("https://api.ip.sb/geoip", ProbeKind::Geo),
    ("https://ipwho.is", ProbeKind::Geo),
    ("https://api.ipapi.is", ProbeKind::Geo),
    ("https://speed.cloudflare.com/meta", ProbeKind::CloudflareMeta),
    ("https://1.1.1.1/cdn-cgi/trace", ProbeKind::CdnCgiTrace),
];
const PROXY_V6_ENDPOINTS: [(&str, ProbeKind); 2] = [
    ("https://api64.ipify.org?format=json", ProbeKind::JsonIp),
    ("https://6.ipw.cn", ProbeKind::PlainIp),
];

/// Runs the full dual-path probe: direct v4/v6 and proxy v4/v6. All four
/// probe families run concurrently so the total latency is the slowest
/// single family instead of their sum.
async fn run_probe() -> Result<BackendEgressProbe> {
    let port = MixedPort::desired().await;
    let clash_mode = Config::clash().await.data_arc().get_mode();

    let direct = build_direct_client()?;
    // A port of 0 means the MixedPort is unavailable; proxy probes then
    // return None rather than silently falling back to the direct path.
    let proxy = if port == 0 {
        None
    } else {
        Some(build_proxy_client(port)?)
    };

    let (direct_v4, direct_v6, proxy_v4, proxy_v6) = match proxy {
        Some(proxy_client) => {
            tokio::join!(
                probe_first_ok(&direct, &DIRECT_V4_ENDPOINTS, IpVersion::V4),
                probe_first_ok(&direct, &DIRECT_V6_ENDPOINTS, IpVersion::V6),
                probe_first_ok(&proxy_client, &PROXY_V4_ENDPOINTS, IpVersion::V4),
                probe_first_ok(&proxy_client, &PROXY_V6_ENDPOINTS, IpVersion::V6),
            )
        }
        None => {
            let (direct_v4, direct_v6) = tokio::join!(
                probe_first_ok(&direct, &DIRECT_V4_ENDPOINTS, IpVersion::V4),
                probe_first_ok(&direct, &DIRECT_V6_ENDPOINTS, IpVersion::V6),
            );
            (direct_v4, direct_v6, None, None)
        }
    };

    Ok(BackendEgressProbe {
        direct_v4,
        direct_v6,
        proxy_v4,
        proxy_v6,
        clash_mode,
        mixed_port: port,
        timestamp_ms: now_ms(),
    })
}

/// Shared short-lived probe cache for the card and popup paths.
static PROBE_CACHE: std::sync::LazyLock<tokio::sync::Mutex<Option<(BackendEgressProbe, std::time::Instant)>>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(None));

async fn cached_probe() -> Option<BackendEgressProbe> {
    let guard = PROBE_CACHE.lock().await;
    guard
        .as_ref()
        .filter(|(_, stored_at)| stored_at.elapsed() < CARD_CACHE_TTL)
        .map(|(probe, _)| probe.clone())
}

async fn store_probe(probe: &BackendEgressProbe) {
    *PROBE_CACHE.lock().await = Some((probe.clone(), std::time::Instant::now()));
}

/// Runs the dual-path egress probe, reusing the short-lived cache unless
/// `force_refresh` is set.
pub async fn probe_backend_egress(force_refresh: Option<bool>) -> Result<BackendEgressProbe> {
    if !force_refresh.unwrap_or(false)
        && let Some(probe) = cached_probe().await
    {
        return Ok(probe);
    }
    let probe = run_probe().await?;
    store_probe(&probe).await;
    Ok(probe)
}

/// Card-facing egress info with the same short-lived cache; `force_refresh`
/// bypasses it.
pub async fn get_card_ip_info(force_refresh: Option<bool>) -> Result<CardIpInfo> {
    if !force_refresh.unwrap_or(false)
        && let Some(probe) = cached_probe().await
    {
        return Ok(CardIpInfo {
            probe,
            from_cache: true,
        });
    }
    let probe = run_probe().await?;
    store_probe(&probe).await;
    Ok(CardIpInfo {
        probe,
        from_cache: false,
    })
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr};

    use super::*;

    /// Minimal endpoint stub for `unwrap_or_else` assertions in tests.
    fn stub_endpoint() -> EgressEndpointInfo {
        EgressEndpointInfo {
            ip: String::new(),
            version: IpVersion::V4,
            country_code: None,
            city: None,
            timezone: None,
            country: None,
            isp: None,
            asn: None,
            source_url: String::new(),
        }
    }

    #[test]
    fn parses_and_classifies_ipv4_text() {
        assert!(is_ipv4("203.0.113.7"));
        assert!(!is_ipv6("203.0.113.7"));
        assert_eq!(
            parse_ip_text(" 203.0.113.7 "),
            Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)))
        );
    }

    #[test]
    fn parses_and_classifies_ipv6_text() {
        assert!(is_ipv6("2001:db8::1"));
        assert!(!is_ipv4("2001:db8::1"));
        assert_eq!(
            parse_ip_text("2001:db8::1"),
            Some(IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)))
        );
    }

    #[test]
    fn rejects_non_ip_strings() {
        assert!(!is_ipv4("not-an-ip"));
        assert!(!is_ipv6("256.0.0.1"));
        assert_eq!(parse_ip_text(""), None);
        assert_eq!(parse_ip_text("example.com"), None);
    }

    #[test]
    fn version_classification_matches_the_address_family() {
        assert_eq!(
            ip_version("198.51.100.2".parse().unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))),
            IpVersion::V4
        );
        assert_eq!(
            ip_version("2001:db8::2".parse().unwrap_or(IpAddr::V6(Ipv6Addr::LOCALHOST))),
            IpVersion::V6
        );
    }

    #[test]
    fn probe_url_validation_rejects_off_allowlist_hosts() {
        assert!(validate_probe_url("https://4.ipw.cn").is_ok());
        assert!(validate_probe_url("https://api64.ipify.org?format=json").is_ok());
        assert!(validate_probe_url("https://tracker.example.org/x").is_err());
    }

    #[test]
    fn plain_ip_endpoint_requires_a_valid_ip() {
        let ok = parse_plain_ip_endpoint("203.0.113.9\n", "https://4.ipw.cn");
        assert!(ok.is_some());
        assert_eq!(ok.unwrap_or_else(stub_endpoint).ip.as_str(), "203.0.113.9");
        assert!(parse_plain_ip_endpoint("<html>gateway error</html>", "https://4.ipw.cn").is_none());
    }

    #[test]
    fn json_ip_endpoint_extracts_and_validates() {
        let payload = serde_json::json!({ "ip": "203.0.113.10" });
        let info = parse_json_ip_endpoint(&payload, "https://api64.ipify.org?format=json");
        assert!(info.is_some());
        assert_eq!(info.unwrap_or_else(stub_endpoint).version, IpVersion::V4);
        let bad = serde_json::json!({ "ip": "nope" });
        assert!(parse_json_ip_endpoint(&bad, "https://api64.ipify.org?format=json").is_none());
    }

    #[test]
    fn geo_endpoint_extracts_country_city_and_timezone() {
        let payload = serde_json::json!({
            "ip": "203.0.113.11",
            "city": "Singapore",
            "country_code": "SG",
            "timezone": "+08"
        });
        let info = parse_geo_endpoint(&payload, "https://ipwho.is");
        assert!(info.is_some());
        let info = info.unwrap_or_else(stub_endpoint);
        assert_eq!(info.country_code.as_deref(), Some("SG"));
        assert_eq!(info.city.as_deref(), Some("Singapore"));
        assert_eq!(info.timezone.as_deref(), Some("+08"));
    }

    #[test]
    fn geo_endpoint_handles_nested_ipapi_shape() {
        let payload = serde_json::json!({
            "data": {
                "ip": "203.0.113.12",
                "location": { "country_code": "JP", "city": "Tokyo" },
                "timezone": "Asia/Tokyo"
            }
        });
        let info = parse_geo_endpoint(&payload, "https://api.ipapi.is");
        assert!(info.is_some());
        let info = info.unwrap_or_else(stub_endpoint);
        assert_eq!(info.country_code.as_deref(), Some("JP"));
        assert_eq!(info.city.as_deref(), Some("Tokyo"));
    }

    #[test]
    fn geo_endpoint_extracts_country_isp_and_asn() {
        // ipwho.is-style shape: organization + connection.asn.
        let payload = serde_json::json!({
            "ip": "203.0.113.20",
            "country": "Singapore",
            "connection": { "isp": "Example ISP", "asn": 4134 }
        });
        let info = parse_geo_endpoint(&payload, "https://ipwho.is").unwrap_or_else(stub_endpoint);
        assert_eq!(info.country.as_deref(), Some("Singapore"));
        assert_eq!(info.isp.as_deref(), Some("Example ISP"));
        assert_eq!(info.asn.as_deref(), Some("AS4134"));

        // api.ip.sb-style shape: organization + numeric asn.
        let payload = serde_json::json!({
            "ip": "203.0.113.21",
            "country_code": "US",
            "organization": "Example Cloud",
            "asn": 15169
        });
        let info = parse_geo_endpoint(&payload, "https://api.ip.sb/geoip").unwrap_or_else(stub_endpoint);
        assert_eq!(info.isp.as_deref(), Some("Example Cloud"));
        assert_eq!(info.asn.as_deref(), Some("AS15169"));

        // ipapi.is-style nested shape: company.name + asn.asn string.
        let payload = serde_json::json!({
            "data": {
                "ip": "203.0.113.22",
                "location": { "country": "Germany", "country_code": "DE" },
                "company": { "name": "Example GmbH" },
                "asn": { "asn": "AS3320", "org": "Example GmbH" }
            }
        });
        let info = parse_geo_endpoint(&payload, "https://api.ipapi.is").unwrap_or_else(stub_endpoint);
        assert_eq!(info.country.as_deref(), Some("Germany"));
        assert_eq!(info.isp.as_deref(), Some("Example GmbH"));
        assert_eq!(info.asn.as_deref(), Some("AS3320"));
    }

    #[test]
    fn cdn_cgi_trace_parses_ip_and_loc_lines() {
        let body = "ip=203.0.113.30\ncolo=SIN\nloc=SG\nwarp=off\n";
        let info = parse_cdn_cgi_trace(body, "https://1.1.1.1/cdn-cgi/trace").unwrap_or_else(stub_endpoint);
        assert_eq!(info.ip, "203.0.113.30");
        assert_eq!(info.version, IpVersion::V4);
        assert_eq!(info.country_code.as_deref(), Some("SG"));
        // Malformed bodies must not produce an endpoint.
        assert!(parse_cdn_cgi_trace("colo=SIN\nwarp=off\n", "https://1.1.1.1/cdn-cgi/trace").is_none());
    }

    #[test]
    fn cloudflare_meta_parses_client_ip_and_org() {
        let payload = serde_json::json!({
            "clientIp": "203.0.113.31",
            "asn": 13335,
            "asOrganization": "Cloudflare, Inc."
        });
        let info = parse_cloudflare_meta(&payload, "https://speed.cloudflare.com/meta").unwrap_or_else(stub_endpoint);
        assert_eq!(info.ip, "203.0.113.31");
        assert_eq!(info.isp.as_deref(), Some("Cloudflare, Inc."));
        assert_eq!(info.asn.as_deref(), Some("AS13335"));
        // Missing clientIp must not produce an endpoint.
        assert!(parse_cloudflare_meta(&serde_json::json!({ "asn": 1 }), "https://speed.cloudflare.com/meta").is_none());
    }

    #[test]
    fn bilibili_zone_parses_nested_addr() {
        let payload = serde_json::json!({
            "code": 0,
            "data": {
                "addr": "203.0.113.32",
                "city": "上海",
                "country": "中国",
                "isp": "China Telecom"
            }
        });
        let info = parse_bilibili_zone(&payload, "https://api.bilibili.com/x/web-interface/zone")
            .unwrap_or_else(stub_endpoint);
        assert_eq!(info.ip, "203.0.113.32");
        assert_eq!(info.city.as_deref(), Some("上海"));
        assert_eq!(info.country.as_deref(), Some("中国"));
        assert_eq!(info.isp.as_deref(), Some("China Telecom"));
        // Missing data.addr must not produce an endpoint.
        assert!(
            parse_bilibili_zone(
                &serde_json::json!({ "code": 0 }),
                "https://api.bilibili.com/x/web-interface/zone"
            )
            .is_none()
        );
    }
}
