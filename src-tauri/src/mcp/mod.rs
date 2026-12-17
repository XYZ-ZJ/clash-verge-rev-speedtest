pub mod auth;
pub mod permissions;
pub mod prompt;
pub mod protocol;
pub mod redact;
pub mod resources;
pub mod secret;
pub mod server;
pub mod snapshot;
pub mod tools;

use crate::config::{Config, IVerge};
use crate::utils::dirs;
use anyhow::{Context as _, Result, bail};
use arc_swap::ArcSwap;
use clash_verge_logging::{Type, logging};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::Write as _;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub const DEFAULT_MCP_PORT: u16 = 28890;
const INSTANCE_FILE_NAME: &str = "mcp-instance.json";
const AUDIT_RING_CAPACITY: usize = 50;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct McpAuditEntry {
    pub id: u64,
    pub timestamp: String,
    pub tool: String,
    pub ok: bool,
    pub elapsed_ms: u64,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct McpRuntimeStatus {
    pub running: bool,
    pub port: u16,
    pub url: String,
    pub auth_mode: String,
    pub allow_high_risk: bool,
    pub bridge_discovery: bool,
    pub masked_token: Option<String>,
    pub recent_audits: Vec<McpAuditEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePolicy {
    pub enabled: bool,
    pub port: u16,
    pub auth_mode: String,
    pub token: Option<String>,
    pub allow_high_risk: bool,
    pub bridge_discovery: bool,
}

impl Default for RuntimePolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_MCP_PORT,
            auth_mode: "token".to_owned(),
            token: None,
            allow_high_risk: false,
            bridge_discovery: false,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct McpInstanceRecord {
    port: u16,
    url: String,
    auth_mode: String,
    pid: u32,
    protocol_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
}

struct ActiveServer {
    port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

pub struct PendingMcpReconcile {
    policy: RuntimePolicy,
    listener: Option<TcpListener>,
    needs_rebind: bool,
}

static RUNTIME_POLICY: LazyLock<ArcSwap<RuntimePolicy>> =
    LazyLock::new(|| ArcSwap::from_pointee(RuntimePolicy::default()));
static ACTIVE_SERVER: LazyLock<Mutex<Option<ActiveServer>>> = LazyLock::new(|| Mutex::new(None));
static AUDIT_RING: LazyLock<Mutex<VecDeque<McpAuditEntry>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(AUDIT_RING_CAPACITY)));
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
static AUDIT_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn current_policy() -> std::sync::Arc<RuntimePolicy> {
    RUNTIME_POLICY.load_full()
}

pub fn active_port() -> Option<u16> {
    ACTIVE_SERVER.lock().as_ref().map(|s| s.port)
}

pub fn record_audit(tool: &str, ok: bool, elapsed_ms: u64, summary: String) {
    let entry = McpAuditEntry {
        id: AUDIT_SEQ.fetch_add(1, Ordering::Relaxed),
        timestamp: chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
        tool: tool.to_owned(),
        ok,
        elapsed_ms,
        summary,
    };
    let mut ring = AUDIT_RING.lock();
    if ring.len() >= AUDIT_RING_CAPACITY {
        ring.pop_front();
    }
    ring.push_back(entry);
}

pub fn recent_audits() -> Vec<McpAuditEntry> {
    AUDIT_RING.lock().iter().rev().take(20).cloned().collect()
}

pub const fn validate_mcp_port(port: u16) -> bool {
    port >= 1024
}

/// Normalize a raw `mcp_auth_mode` setting.
///
/// Unknown values fail closed to `"token"` (never silently downgrade to
/// the read-only `"none"` mode).
pub fn normalize_auth_mode(raw: Option<&str>) -> String {
    match raw {
        None => "token".to_owned(),
        Some("none") => "none".to_owned(),
        Some("token") => "token".to_owned(),
        Some(other) => {
            logging!(
                warn,
                Type::System,
                "unknown MCP auth mode '{other}'; falling back to 'token'"
            );
            "token".to_owned()
        }
    }
}

/// Build a masked representation of a token for safe UI display.
fn mask_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() <= 14 {
        "****".to_owned()
    } else {
        let head: String = chars[..10].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}****{tail}")
    }
}

fn instance_file_path() -> Result<PathBuf> {
    Ok(dirs::preinit_app_data_dir()?.join(INSTANCE_FILE_NAME))
}

fn write_instance_file(policy: &RuntimePolicy) -> Result<()> {
    let path = instance_file_path()?;
    let parent = path.parent().context("MCP instance path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let record = McpInstanceRecord {
        port: policy.port,
        url: format!("http://127.0.0.1:{}/mcp", policy.port),
        auth_mode: policy.auth_mode.clone(),
        pid: std::process::id(),
        protocol_version: protocol::PROTOCOL_VERSION.to_owned(),
        token: if policy.auth_mode == "token" && policy.bridge_discovery {
            policy.token.clone()
        } else {
            None
        },
    };
    let bytes = serde_json::to_vec_pretty(&record)?;
    let mut rand_bytes = [0u8; 6];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let tmp = path.with_extension(format!("json.tmp-{}-{suffix}", std::process::id()));
    #[cfg(windows)]
    let mut file = crate::core::owner_identity::create_private_current_user_file(&tmp)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true).mode(0o600);
        opts.open(&tmp)?
    };
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, &path).context("failed to replace mcp-instance.json")?;
    Ok(())
}

fn remove_instance_file() {
    if let Ok(path) = instance_file_path()
        && path.exists()
    {
        let _ = std::fs::remove_file(&path);
    }
}

async fn build_policy_from_verge(verge: &IVerge) -> Result<RuntimePolicy> {
    let enabled = verge.enable_mcp_server.unwrap_or(false);
    let port = verge.mcp_port.unwrap_or(DEFAULT_MCP_PORT);
    let auth_mode = normalize_auth_mode(verge.mcp_auth_mode.as_deref());
    let allow_high_risk = verge.mcp_allow_high_risk.unwrap_or(false);
    let bridge_discovery = verge.enable_mcp_bridge_discovery.unwrap_or(false);
    let token = if auth_mode == "token" {
        secret::load_key_if_exists().await?
    } else {
        None
    };

    Ok(RuntimePolicy {
        enabled,
        port,
        auth_mode,
        token,
        allow_high_risk,
        bridge_discovery,
    })
}

pub async fn prepare_reconcile(latest_verge: &IVerge, patched_port: Option<u16>) -> Result<PendingMcpReconcile> {
    if let Some(port) = patched_port
        && !validate_mcp_port(port)
    {
        bail!("mcp_port must be between 1024 and 65535 (got {port})");
    }

    let mut policy = build_policy_from_verge(latest_verge).await?;
    if policy.enabled && !validate_mcp_port(policy.port) {
        bail!("mcp_port must be between 1024 and 65535 (got {})", policy.port);
    }
    if policy.enabled && policy.auth_mode == "token" && policy.token.is_none() {
        // First time enabling MCP in default token mode: generate and persist
        // the 32-byte OS-RNG key automatically.
        policy.token = Some(secret::ensure_key_exists().await?);
    }

    let (active_enabled, active_port) = {
        let guard = ACTIVE_SERVER.lock();
        guard.as_ref().map_or((false, None), |s| (true, Some(s.port)))
    };

    let needs_rebind = policy.enabled && (!active_enabled || active_port != Some(policy.port));
    let listener = if needs_rebind {
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, policy.port);
        Some(
            TcpListener::bind(addr)
                .await
                .with_context(|| format!("failed to bind MCP server on 127.0.0.1:{}", policy.port))?,
        )
    } else {
        None
    };

    Ok(PendingMcpReconcile {
        policy,
        listener,
        needs_rebind,
    })
}

pub fn commit_reconcile(mut pending: PendingMcpReconcile) {
    let prev_policy = RUNTIME_POLICY.load_full();
    let high_risk_changed = prev_policy.allow_high_risk != pending.policy.allow_high_risk;
    let auth_changed = prev_policy.auth_mode != pending.policy.auth_mode || prev_policy.token != pending.policy.token;

    RUNTIME_POLICY.store(std::sync::Arc::new(pending.policy.clone()));

    if !pending.policy.enabled {
        stop_active_listener();
        remove_instance_file();
        protocol::clear_all_sessions();
        return;
    }

    if pending.needs_rebind
        && let Some(listener) = pending.listener.take()
    {
        stop_active_listener();
        let (tx, rx) = oneshot::channel();
        let port = pending.policy.port;
        *ACTIVE_SERVER.lock() = Some(ActiveServer {
            port,
            shutdown_tx: Some(tx),
        });
        server::spawn_server(listener, rx);
        protocol::clear_all_sessions();
    } else if high_risk_changed || auth_changed {
        protocol::clear_all_sessions();
    }

    if let Err(err) = write_instance_file(&pending.policy) {
        logging!(warn, Type::System, "failed to write mcp-instance.json: {err:#}");
    }
}

pub async fn sync_policy_from_committed() {
    let verge = Config::verge().await.data_arc();
    if let Ok(policy) = build_policy_from_verge(&verge).await {
        RUNTIME_POLICY.store(std::sync::Arc::new(policy));
    }
}

pub async fn init_on_startup() -> Result<()> {
    SHUTTING_DOWN.store(false, Ordering::Release);
    let verge = Config::verge().await.data_arc();
    if verge.enable_mcp_server.unwrap_or(false) && normalize_auth_mode(verge.mcp_auth_mode.as_deref()) == "token" {
        let _ = secret::ensure_key_exists().await?;
    }
    let pending = prepare_reconcile(&verge, None).await?;
    commit_reconcile(pending);
    Ok(())
}

pub fn shutdown_server() {
    SHUTTING_DOWN.store(true, Ordering::Release);
    stop_active_listener();
    remove_instance_file();
    protocol::clear_all_sessions();
}

pub fn reload_token_in_memory(new_token: String) {
    let mut next = (*RUNTIME_POLICY.load_full()).clone();
    next.token = Some(new_token);
    let arc = std::sync::Arc::new(next);
    RUNTIME_POLICY.store(std::sync::Arc::clone(&arc));
    protocol::clear_all_sessions();
    if arc.enabled
        && let Err(err) = write_instance_file(&arc)
    {
        logging!(warn, Type::System, "failed to refresh mcp-instance.json: {err:#}");
    }
}

pub fn runtime_status() -> McpRuntimeStatus {
    let policy = RUNTIME_POLICY.load_full();
    let running = ACTIVE_SERVER.lock().is_some();
    let port = active_port().unwrap_or(policy.port);
    McpRuntimeStatus {
        running,
        port,
        url: format!("http://127.0.0.1:{port}/mcp"),
        auth_mode: policy.auth_mode.clone(),
        allow_high_risk: policy.allow_high_risk,
        bridge_discovery: policy.bridge_discovery,
        masked_token: if policy.auth_mode == "token" {
            policy.token.as_deref().map(mask_token)
        } else {
            None
        },
        recent_audits: recent_audits(),
    }
}

fn stop_active_listener() {
    if let Some(mut active) = ACTIVE_SERVER.lock().take()
        && let Some(tx) = active.shutdown_tx.take()
    {
        let _ = tx.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_uses_token_auth_mode() {
        let policy = RuntimePolicy::default();
        assert_eq!(policy.auth_mode, "token");
    }

    #[test]
    fn unknown_auth_mode_falls_back_to_token() {
        assert_eq!(normalize_auth_mode(Some("invalid")), "token");
    }
}
