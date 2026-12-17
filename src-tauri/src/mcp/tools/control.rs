use crate::config::{Config, IVerge, MixedPort};
use crate::core::{CoreManager, handle, runstate::RUN_STATE};
use crate::feat;
use crate::mcp::snapshot;
use crate::process::AsyncHandler;
use parking_lot::Mutex;
use serde_json::{Value, json};
use serde_yaml_ng::Mapping;
use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;
use tauri_plugin_mihomo::models::{Log, LogLevel};

pub fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "clash_test_snapshot",
            "description": "Save, list, restore, or delete in-memory test snapshots (includes runtime flags + profile/companion/DNS files). Note: in-memory only; lost on app restart.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["save", "restore", "list", "delete"] },
                    "snapshot_id": { "type": "string" },
                    "label": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "clash_probe_request",
            "description": "Send an HTTP/HTTPS probe strictly through Clash Verge's local mixed proxy, with dual-channel rule/connection tracing.",
            "inputSchema": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string" },
                    "method": { "type": "string", "default": "GET" },
                    "headers": { "type": "object" },
                    "timeout_ms": { "type": "integer", "default": 10000, "maximum": 30000 },
                    "follow_redirects": { "type": "boolean", "default": false },
                    "allow_private_target": { "type": "boolean", "default": false },
                    "insecure_tls": { "type": "boolean", "default": false },
                    "include_connection_trace": { "type": "boolean", "default": true }
                }
            }
        }),
        json!({
            "name": "clash_set_mode",
            "description": "Switch Clash outbound mode (rule, global, direct).",
            "inputSchema": {
                "type": "object",
                "required": ["mode"],
                "properties": {
                    "mode": { "type": "string", "enum": ["rule", "global", "direct"] }
                }
            }
        }),
        json!({
            "name": "clash_select_node",
            "description": "Select a proxy node for a proxy group and persist the selection.",
            "inputSchema": {
                "type": "object",
                "required": ["group", "node"],
                "properties": {
                    "group": { "type": "string" },
                    "node": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "clash_set_system_proxy",
            "description": "Configure OS system proxy, PAC mode, bypass list, and proxy guard.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "enable": { "type": "boolean" },
                    "pac": { "type": "boolean" },
                    "pac_content": { "type": "string" },
                    "bypass": { "type": "string" },
                    "use_default_bypass": { "type": "boolean" },
                    "guard": { "type": "boolean" },
                    "guard_duration": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "clash_set_tun_mode",
            "description": "Toggle TUN mode and optionally update Clash tun sub-options.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "enable": { "type": "boolean" },
                    "tun_options": { "type": "object" }
                }
            }
        }),
        json!({
            "name": "clash_close_connections",
            "description": "Close a specific connection by ID or close all active connections.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "clash_flush_cache",
            "description": "Flush Mihomo DNS or FakeIP cache.",
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": { "type": "string", "enum": ["dns", "fakeip"] }
                }
            }
        }),
        json!({
            "name": "clash_update_providers",
            "description": "Update a proxy-provider or rule-provider by name.",
            "inputSchema": {
                "type": "object",
                "required": ["kind", "name"],
                "properties": {
                    "kind": { "type": "string", "enum": ["proxy", "rule"] },
                    "name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "clash_update_proxy_chain",
            "description": "Update runtime-only dialer-proxy chain (resets on profile reload).",
            "inputSchema": {
                "type": "object",
                "required": ["proxies"],
                "properties": {
                    "proxies": {
                        "type": ["array", "null"],
                        "items": { "type": "string" }
                    }
                }
            }
        }),
    ]
}

pub async fn test_snapshot(args: Value) -> Result<Value, String> {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing action".to_owned())?;
    match action {
        "save" => {
            let label = args.get("label").and_then(|v| v.as_str()).map(str::to_owned);
            let res = snapshot::save_snapshot(label).await.map_err(|e| e.to_string())?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "list" => serde_json::to_value(snapshot::list_snapshots()).map_err(|e| e.to_string()),
        "restore" => {
            let sid = args.get("snapshot_id").and_then(|v| v.as_str());
            let res = snapshot::restore_snapshot(sid).await.map_err(|e| e.to_string())?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "delete" => {
            let sid = args
                .get("snapshot_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing snapshot_id".to_owned())?;
            snapshot::delete_snapshot(sid).map_err(|e| e.to_string())?;
            Ok(json!({ "deleted": sid }))
        }
        other => Err(format!("unknown snapshot action: {other}")),
    }
}

async fn internal_control_ports() -> (u16, Option<u16>, Option<u16>) {
    let mcp_port = crate::mcp::active_port().unwrap_or(crate::mcp::DEFAULT_MCP_PORT);
    let embedded_port = crate::utils::server::embedded_server_port().ok();
    let ctrl_port = Config::clash()
        .await
        .data_arc()
        .get_client_info()
        .server
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok());
    (mcp_port, embedded_port, ctrl_port)
}

async fn validate_probe_target(url: &reqwest::Url, allow_private: bool) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("Unsupported probe URL scheme: {}", url.scheme()));
    }
    let host = url.host_str().ok_or_else(|| "Probe URL missing host".to_owned())?;
    let port = url.port_or_known_default().unwrap_or(80);

    // Literal hosts are checked by name; non-literal hosts need a DNS re-check
    // so a public-looking hostname cannot resolve into a private address.
    let host_is_private =
        crate::utils::network::is_disallowed_public_host(host) || resolve_host_is_private(host, port).await?;

    if host_is_private {
        let (mcp_port, embedded_port, ctrl_port) = internal_control_ports().await;
        if port == mcp_port || embedded_port == Some(port) || ctrl_port == Some(port) {
            return Err(format!(
                "Refusing self-loopback probe to internal Clash Verge control port {port}"
            ));
        }
        if !allow_private {
            return Err("Probing private/loopback addresses requires allow_private_target=true".to_owned());
        }
    }
    Ok(())
}

/// Resolves a non-literal host and reports whether any address is private,
/// loopback, link-local, or CGNAT.
async fn resolve_host_is_private(host: &str, port: u16) -> Result<bool, String> {
    let lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if lower.parse::<IpAddr>().is_ok() {
        // Literal hosts are already covered by `is_disallowed_public_host`.
        return Ok(false);
    }
    let addrs: Vec<IpAddr> = tokio::net::lookup_host((lower.as_str(), port))
        .await
        .map_err(|e| format!("failed to resolve probe host {lower}: {e}"))?
        .map(|addr| addr.ip())
        .collect();
    if addrs.is_empty() {
        return Err(format!("probe host {lower} did not resolve to any address"));
    }
    Ok(addrs
        .iter()
        .any(|ip| crate::utils::network::is_disallowed_public_ip(*ip)))
}

fn build_probe_client(
    mixed_port: u16,
    timeout_ms: u64,
    follow_redirects: bool,
    allow_private: bool,
    insecure_tls: bool,
    ports: (u16, Option<u16>, Option<u16>),
) -> Result<reqwest::Client, String> {
    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{mixed_port}"))
        .map_err(|e| format!("failed to build proxy: {e}"))?;

    let redirect_policy = if follow_redirects {
        let (mcp_port, embedded_port, ctrl_port) = ports;
        reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("too many redirects");
            }
            let next = attempt.url();
            if !matches!(next.scheme(), "http" | "https") {
                return attempt.error("blocked non-http redirect");
            }
            if let Some(h) = next.host_str()
                && crate::utils::network::is_disallowed_public_host(h)
            {
                let p = next.port_or_known_default().unwrap_or(80);
                if p == mcp_port || embedded_port == Some(p) || ctrl_port == Some(p) || !allow_private {
                    return attempt.error("blocked redirect to private/internal port");
                }
            }
            attempt.follow()
        })
    } else {
        reqwest::redirect::Policy::none()
    };

    reqwest::Client::builder()
        .proxy(proxy)
        .timeout(std::time::Duration::from_millis(timeout_ms))
        .danger_accept_invalid_certs(insecure_tls)
        .redirect(redirect_policy)
        .build()
        .map_err(|e| format!("failed to build probe client: {e}"))
}

async fn find_connection_trace(
    target_host: &str,
    target_port: &str,
    probe_started_at: chrono::DateTime<chrono::Utc>,
) -> Value {
    let Ok(conns) = handle::Handle::mihomo().get_connections().await else {
        return Value::Null;
    };
    let Some(list) = conns.connections else {
        return Value::Null;
    };
    for c in list.into_iter().rev() {
        let host_match = c.metadata.host.eq_ignore_ascii_case(target_host)
            || c.metadata.destination_ip.eq_ignore_ascii_case(target_host);
        let port_match = c.metadata.destination_port == target_port;
        let time_ok = chrono::DateTime::parse_from_rfc3339(&c.start)
            .map(|dt| dt.with_timezone(&chrono::Utc) >= probe_started_at)
            .unwrap_or(true);
        if host_match && port_match && time_ok {
            return json!({
                "rule": c.rule,
                "rulePayload": c.rule_payload,
                "chains": c.chains,
                "dnsMode": c.metadata.dns_mode,
                "sniffHost": c.metadata.sniff_host,
                "remoteDestination": c.metadata.remote_destination,
            });
        }
    }
    Value::Null
}

async fn read_trace_note(include_trace: bool, log_matches: &[String]) -> Option<String> {
    if !include_trace || !log_matches.is_empty() {
        return None;
    }
    let global_log_level = Config::clash()
        .await
        .data_arc()
        .0
        .get("log-level")
        .and_then(|v| v.as_str())
        .unwrap_or("info")
        .to_ascii_lowercase();
    if matches!(global_log_level.as_str(), "warning" | "error" | "silent") {
        Some(format!(
            "No rule match log captured because global log-level is '{global_log_level}'. Switch log-level to 'info' or 'debug' for live rule tracing."
        ))
    } else {
        None
    }
}

pub async fn probe_request(args: Value) -> Result<Value, String> {
    let raw_url = args
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing url".to_owned())?;
    let parsed = reqwest::Url::parse(raw_url).map_err(|e| format!("invalid url: {e}"))?;
    let allow_private = args
        .get("allow_private_target")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    validate_probe_target(&parsed, allow_private).await?;

    let method_str = args.get("method").and_then(|v| v.as_str()).unwrap_or("GET");
    let method = reqwest::Method::from_bytes(method_str.as_bytes()).map_err(|e| format!("invalid method: {e}"))?;
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(10_000)
        .clamp(200, 30_000);
    let follow_redirects = args.get("follow_redirects").and_then(|v| v.as_bool()).unwrap_or(false);
    let insecure_tls = args.get("insecure_tls").and_then(|v| v.as_bool()).unwrap_or(false);
    let include_trace = args
        .get("include_connection_trace")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let mixed_port = MixedPort::effective().await;
    if mixed_port == 0 {
        return Err("Local mixed proxy port is disabled (0); cannot route probe through Clash Verge".to_owned());
    }

    let ports = internal_control_ports().await;
    let client = build_probe_client(
        mixed_port,
        timeout_ms,
        follow_redirects,
        allow_private,
        insecure_tls,
        ports,
    )?;

    let target_host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let target_port = parsed.port_or_known_default().unwrap_or(80).to_string();
    let probe_started_at = chrono::Utc::now() - chrono::Duration::seconds(1);

    // Subscribe to ws_logs(INFO) before launching the probe so short-lived connections are never missed
    let matched_logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut ws_guard = None;
    if include_trace {
        let logs_cb = Arc::clone(&matched_logs);
        let host_cb = target_host.clone();
        if let Ok(ws_id) = handle::Handle::mihomo()
            .ws_logs(LogLevel::INFO, move |bytes| {
                if let Ok(entry) = serde_json::from_slice::<Log>(&bytes) {
                    let lower = entry.payload.to_ascii_lowercase();
                    if lower.contains(&host_cb) && lower.contains("match ") {
                        logs_cb.lock().push(entry.payload);
                    }
                }
            })
            .await
        {
            ws_guard = Some(scopeguard::guard(ws_id, |id| {
                AsyncHandler::spawn(move || async move {
                    let _ = handle::Handle::mihomo().disconnect(id, Some(200)).await;
                });
            }));
        }
    }

    let mut req_builder = client.request(method, parsed);
    if let Some(headers) = args.get("headers").and_then(|v| v.as_object()) {
        for (k, v) in headers {
            if let Some(val_str) = v.as_str() {
                req_builder = req_builder.header(k.as_str(), val_str);
            }
        }
    }

    let started = std::time::Instant::now();
    let resp_result = req_builder.send().await;

    let conn_trace = if include_trace {
        find_connection_trace(&target_host, &target_port, probe_started_at).await
    } else {
        Value::Null
    };

    drop(client);
    if include_trace {
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    }
    if let Some(guard) = ws_guard {
        let id = scopeguard::ScopeGuard::into_inner(guard);
        let _ = handle::Handle::mihomo().disconnect(id, Some(200)).await;
    }

    let log_matches = matched_logs.lock().clone();
    let trace_note = read_trace_note(include_trace, &log_matches).await;

    match resp_result {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let resp_headers: serde_json::Map<String, Value> = resp
                .headers()
                .iter()
                .filter(|(k, _)| {
                    !matches!(
                        k.as_str(),
                        "set-cookie" | "cookie" | "authorization" | "proxy-authorization"
                    )
                })
                .map(|(k, v)| {
                    (
                        k.as_str().to_owned(),
                        Value::String(v.to_str().unwrap_or("").to_owned()),
                    )
                })
                .collect();
            const MAX_PREVIEW_BYTES: usize = 32 * 1024;
            let mut resp = resp;
            let mut buf = Vec::with_capacity(4096);
            let mut truncated = false;
            while let Ok(Some(chunk)) = resp.chunk().await {
                let remaining = MAX_PREVIEW_BYTES.saturating_sub(buf.len());
                if chunk.len() > remaining {
                    buf.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
                buf.extend_from_slice(&chunk);
            }
            let elapsed_ms = started.elapsed().as_millis() as u64;
            let body_preview = String::from_utf8_lossy(&buf).into_owned();
            Ok(json!({
                "status": status,
                "elapsedMs": elapsed_ms,
                "proxyPort": mixed_port,
                "headers": resp_headers,
                "bodyPreview": body_preview,
                "truncated": truncated,
                "connectionTrace": conn_trace,
                "logMatches": log_matches,
                "traceNote": trace_note,
            }))
        }
        Err(err) => {
            let elapsed_ms = started.elapsed().as_millis() as u64;
            Err(format!(
                "Probe failed after {elapsed_ms}ms: {err} (logMatches={log_matches:?}, traceNote={trace_note:?})"
            ))
        }
    }
}

pub async fn set_mode(args: Value) -> Result<Value, String> {
    let mode = args
        .get("mode")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing mode".to_owned())?;
    if !matches!(mode, "rule" | "global" | "direct") {
        return Err(format!("invalid mode '{mode}'; expected one of: rule, global, direct"));
    }
    feat::change_clash_mode(mode.into()).await.map_err(|e| e.to_string())?;
    Ok(json!({ "mode": mode }))
}

pub async fn select_node(args: Value) -> Result<Value, String> {
    let group = args
        .get("group")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing group".to_owned())?;
    let node = args
        .get("node")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing node".to_owned())?;
    handle::Handle::mihomo()
        .select_node_for_group(group, node)
        .await
        .map_err(|e| e.to_string())?;
    let _ = crate::config::profiles::record_selected_node(group, node).await;
    if Config::verge()
        .await
        .latest_arc()
        .auto_close_connection
        .unwrap_or(false)
    {
        let _ = handle::Handle::mihomo().close_all_connections().await;
    }
    crate::core::notify::announce(crate::core::notify::Refresh::Proxies);
    let _ = crate::core::tray::Tray::global().update_menu().await;
    Ok(json!({ "group": group, "node": node }))
}

fn clamp_guard_duration(args: &Value) -> Option<u64> {
    args.get("guard_duration")
        .and_then(|v| v.as_u64())
        .map(|d| d.clamp(1, 86_400))
}

fn build_tun_patch(obj: &serde_json::Map<String, Value>) -> Result<Mapping, String> {
    let mut tun_map = Mapping::new();
    for (k, v) in obj {
        if k == "enable" {
            continue;
        }
        if !crate::constants::tun::GUI_KEYS.contains(&k.as_str()) {
            return Err(format!("unsupported tun option key: '{k}'"));
        }
        let yaml_val = serde_yaml_ng::to_value(v).map_err(|e| format!("invalid value for tun option '{k}': {e}"))?;
        tun_map.insert(serde_yaml_ng::Value::String(k.clone()), yaml_val);
    }
    Ok(tun_map)
}

pub async fn set_system_proxy(args: Value) -> Result<Value, String> {
    let patch = IVerge {
        enable_system_proxy: args.get("enable").and_then(|v| v.as_bool()),
        proxy_auto_config: args.get("pac").and_then(|v| v.as_bool()),
        pac_file_content: args.get("pac_content").and_then(|v| v.as_str()).map(Into::into),
        system_proxy_bypass: args.get("bypass").and_then(|v| v.as_str()).map(Into::into),
        use_default_bypass: args.get("use_default_bypass").and_then(|v| v.as_bool()),
        enable_proxy_guard: args.get("guard").and_then(|v| v.as_bool()),
        proxy_guard_duration: clamp_guard_duration(&args),
        ..IVerge::default()
    };
    feat::patch_verge(&patch, false).await.map_err(|e| format!("{e:#}"))?;
    let latest = Config::verge().await.latest_arc();
    Ok(json!({
        "enableSystemProxy": latest.enable_system_proxy,
        "proxyAutoConfig": latest.proxy_auto_config,
    }))
}

pub async fn set_tun_mode(args: Value) -> Result<Value, String> {
    if let Some(tun_opts) = args.get("tun_options")
        && let Some(obj) = tun_opts.as_object()
    {
        let tun_map = build_tun_patch(obj)?;
        if !tun_map.is_empty() {
            let mut clash_patch = Mapping::new();
            clash_patch.insert(
                serde_yaml_ng::Value::from("tun"),
                serde_yaml_ng::Value::Mapping(tun_map),
            );
            feat::patch_clash(&clash_patch).await.map_err(|e| format!("{e:#}"))?;
        }
    }

    if let Some(enable) = args.get("enable").and_then(|v| v.as_bool()) {
        let patch = IVerge {
            enable_tun_mode: Some(enable),
            ..IVerge::default()
        };
        feat::patch_verge(&patch, false).await.map_err(|e| format!("{e:#}"))?;
    }

    let run_state = RUN_STATE.settled().await.to_view();
    let actual_tun = Config::verge().await.latest_arc().enable_tun_mode.unwrap_or(false);
    Ok(json!({
        "enableTunMode": actual_tun,
        "tunCapable": run_state.tun_capable,
        "runningMode": run_state.mode,
    }))
}

pub async fn close_connections(args: Value) -> Result<Value, String> {
    let mihomo = handle::Handle::mihomo();
    if let Some(cid) = args.get("connection_id").and_then(|v| v.as_str()) {
        mihomo.close_connection(cid).await.map_err(|e| e.to_string())?;
        Ok(json!({ "closed": cid }))
    } else {
        mihomo.close_all_connections().await.map_err(|e| e.to_string())?;
        Ok(json!({ "closed": "all" }))
    }
}

pub async fn flush_cache(args: Value) -> Result<Value, String> {
    let target = args
        .get("target")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing target".to_owned())?;
    let mihomo = handle::Handle::mihomo();
    match target {
        "dns" => mihomo.flush_dns().await.map_err(|e| e.to_string())?,
        "fakeip" => mihomo.flush_fakeip().await.map_err(|e| e.to_string())?,
        other => return Err(format!("unknown cache target: {other}")),
    }
    Ok(json!({ "flushed": target }))
}

pub async fn update_providers(args: Value) -> Result<Value, String> {
    let kind = args
        .get("kind")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing kind".to_owned())?;
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing name".to_owned())?;
    let mihomo = handle::Handle::mihomo();
    match kind {
        "proxy" => mihomo.update_proxy_provider(name).await.map_err(|e| e.to_string())?,
        "rule" => mihomo.update_rule_provider(name).await.map_err(|e| e.to_string())?,
        other => return Err(format!("unknown provider kind: {other}")),
    }
    Ok(json!({ "updated": name, "kind": kind }))
}

pub async fn update_proxy_chain(args: Value) -> Result<Value, String> {
    let proxies_arg = args.get("proxies").ok_or_else(|| "missing proxies".to_owned())?;
    let yaml_val = if proxies_arg.is_null() {
        None
    } else {
        let arr = proxies_arg
            .as_array()
            .ok_or_else(|| "proxies must be an array of strings or null".to_owned())?;
        let mut seen = HashSet::new();
        let mut names = Vec::with_capacity(arr.len());
        for item in arr {
            let s = item
                .as_str()
                .ok_or_else(|| "proxy chain entries must be strings".to_owned())?;
            if !seen.insert(s) {
                return Err(format!("duplicate proxy name in chain: {s}"));
            }
            names.push(serde_yaml_ng::Value::String(s.to_owned()));
        }
        Some(serde_yaml_ng::Value::Sequence(names))
    };

    let outcome = CoreManager::global()
        .update_runtime_config(|d| d.update_proxy_chain_config(yaml_val))
        .await
        .map_err(|e| e.to_string())?;
    if !outcome.is_valid() {
        return Err(format!("proxy chain update failed: {outcome}"));
    }
    Ok(json!({
        "applied": true,
        "note": "Runtime-only proxy chain updated; will reset on profile reload."
    }))
}

#[cfg(test)]
mod tests {
    use super::{build_tun_patch, clamp_guard_duration};
    use serde_json::json;

    #[test]
    fn tun_patch_rejects_unknown_keys_and_allows_gui_keys() {
        let valid = json!({ "enable": true, "stack": "gvisor", "mtu": 1500 });
        if let Some(obj) = valid.as_object() {
            let patch = build_tun_patch(obj);
            assert!(patch.is_ok());
            if let Ok(map) = patch {
                assert!(map.get("enable").is_none());
                assert!(map.get("stack").is_some());
                assert!(map.get("mtu").is_some());
            }
        }

        let unsafe_opts = json!({ "stack": "gvisor", "exec-command": "/bin/sh" });
        if let Some(obj) = unsafe_opts.as_object() {
            let err = build_tun_patch(obj);
            assert!(err.is_err());
        }
    }

    #[test]
    fn guard_duration_clamps_to_valid_range() {
        assert_eq!(clamp_guard_duration(&json!({ "guard_duration": 0 })), Some(1));
        assert_eq!(clamp_guard_duration(&json!({ "guard_duration": 30 })), Some(30));
        assert_eq!(
            clamp_guard_duration(&json!({ "guard_duration": 999_999 })),
            Some(86_400)
        );
        assert_eq!(clamp_guard_duration(&json!({ "guard_duration": -5 })), None);
    }
}
