use crate::config::Config;
use crate::core::{CoreManager, handle, runstate::RUN_STATE};
use crate::process::AsyncHandler;
use crate::{cmd, feat};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri_plugin_mihomo::models::{Log, LogLevel};

pub fn definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "clash_get_status",
            "description": "Get comprehensive Clash Verge runtime status, effective ports, running mode, core version, TUN/system proxy state, and MCP status.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "clash_get_verge_config",
            "description": "Read sanitized Clash Verge settings (IVerge).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "clash_get_clash_info",
            "description": "Read Mihomo client info (ports and controller address, with secret masked).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "clash_get_proxy_view",
            "description": "List proxy groups, nodes, and current selections.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "Optional group name filter" }
                }
            }
        }),
        json!({
            "name": "clash_test_delay",
            "description": "Test latency for a single proxy node or an entire proxy group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "proxy_name": { "type": "string" },
                    "group_name": { "type": "string" },
                    "url": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 100, "maximum": 10000 }
                }
            }
        }),
        json!({
            "name": "clash_get_rules",
            "description": "List active Mihomo routing rules with optional keyword filter and pagination.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "keyword": { "type": "string" },
                    "limit": { "type": "integer", "default": 50, "maximum": 200 },
                    "offset": { "type": "integer", "default": 0 }
                }
            }
        }),
        json!({
            "name": "clash_get_connections",
            "description": "List active Mihomo connections with rule, chain, host, and network filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host_filter": { "type": "string" },
                    "rule_filter": { "type": "string" },
                    "chain_filter": { "type": "string" },
                    "network": { "type": "string", "enum": ["tcp", "udp"] },
                    "sort_by": { "type": "string", "enum": ["start", "upload", "download"] },
                    "limit": { "type": "integer", "default": 50, "maximum": 200 }
                }
            }
        }),
        json!({
            "name": "clash_get_logs",
            "description": "Read recent Clash core logs (up to 100 lines) or runtime enhance chain logs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["core", "runtime"], "default": "core" },
                    "level_filter": { "type": "string" },
                    "keyword": { "type": "string" },
                    "tail": { "type": "integer", "default": 100, "maximum": 200 }
                }
            }
        }),
        json!({
            "name": "clash_capture_logs",
            "description": "Subscribe to live Mihomo logs for a bounded duration (useful in debug mode beyond 100-line LogRing).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "duration_ms": { "type": "integer", "default": 3000, "minimum": 200, "maximum": 30000 },
                    "level": { "type": "string", "enum": ["debug", "info", "warning", "error"], "default": "info" },
                    "keyword": { "type": "string" },
                    "max_lines": { "type": "integer", "default": 200, "maximum": 500 }
                }
            }
        }),
        json!({
            "name": "clash_diagnose_network",
            "description": "Run network diagnostics: dns_leak, media_unlock, or interfaces.",
            "inputSchema": {
                "type": "object",
                "required": ["type"],
                "properties": {
                    "type": { "type": "string", "enum": ["dns_leak", "media_unlock", "interfaces"] },
                    "item": { "type": "string", "description": "Required when type=media_unlock (e.g. ChatGPT, Netflix)" }
                }
            }
        }),
    ]
}

pub async fn get_status() -> Result<Value, String> {
    let run_state = RUN_STATE.settled().await.to_view();
    let verge = Config::verge().await.data_arc();
    let clash = Config::clash().await.data_arc();
    let profiles = Config::profiles().await.data_arc();
    let mixed_port = crate::config::MixedPort::effective().await;
    let core_version = handle::Handle::mihomo().get_version().await.ok().map(|v| v.version);

    Ok(json!({
        "runningMode": run_state.mode,
        "coreVersion": core_version,
        "clashMode": clash.get_mode(),
        "logLevel": clash.0.get("log-level").and_then(|v| v.as_str()),
        "allowLan": clash.0.get("allow-lan").and_then(|v| v.as_bool()),
        "ipv6": clash.0.get("ipv6").and_then(|v| v.as_bool()),
        "mixedPort": mixed_port,
        "socksPort": verge.verge_socks_port,
        "socksEnabled": verge.verge_socks_enabled.unwrap_or(false),
        "httpPort": verge.verge_port,
        "httpEnabled": verge.verge_http_enabled.unwrap_or(false),
        "sysproxyActive": verge.enable_system_proxy.unwrap_or(false),
        "tunActive": verge.enable_tun_mode.unwrap_or(false) && run_state.tun_capable,
        "currentProfile": profiles.current,
        "mcpStatus": crate::mcp::runtime_status(),
    }))
}

pub async fn get_verge_config() -> Result<Value, String> {
    let verge = feat::fetch_verge_config().await.map_err(|e| e.to_string())?;
    let mut val = serde_json::to_value(&*verge).map_err(|e| e.to_string())?;
    if let Some(obj) = val.as_object_mut() {
        obj.remove("webdav_url");
        obj.remove("webdav_username");
        obj.remove("webdav_password");
    }
    Ok(val)
}

pub async fn get_clash_info() -> Result<Value, String> {
    let mut info = Config::clash().await.data_arc().get_client_info();
    info.secret = info.secret.map(|_| "***".to_owned());
    serde_json::to_value(info).map_err(|e| e.to_string())
}

pub async fn get_proxy_view(args: Value) -> Result<Value, String> {
    let view = cmd::get_proxy_view().await.map_err(|e| e.detail)?;
    let mut val = serde_json::to_value(view).map_err(|e| e.to_string())?;
    if let Some(group_filter) = args.get("group").and_then(|v| v.as_str())
        && let Some(groups) = val.get_mut("groups").and_then(|v| v.as_array_mut())
    {
        groups.retain(|g| g.get("name").and_then(|n| n.as_str()) == Some(group_filter));
    }
    Ok(val)
}

pub async fn test_delay(args: Value) -> Result<Value, String> {
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://www.gstatic.com/generate_204");
    // Clamp the delay budget and convert without truncation.
    let timeout = u32::try_from(
        args.get("timeout_ms")
            .and_then(|v| v.as_u64())
            .unwrap_or(5000)
            .clamp(100, 10_000),
    )
    .map_err(|_| "timeout_ms out of supported range (100..=10000)".to_owned())?;
    let mihomo = handle::Handle::mihomo();

    if let Some(proxy_name) = args.get("proxy_name").and_then(|v| v.as_str()) {
        let res = mihomo
            .delay_proxy_by_name(proxy_name, url, timeout)
            .await
            .map_err(|e| e.to_string())?;
        return serde_json::to_value(res).map_err(|e| e.to_string());
    }
    if let Some(group_name) = args.get("group_name").and_then(|v| v.as_str()) {
        let res = mihomo
            .delay_group(group_name, url, timeout)
            .await
            .map_err(|e| e.to_string())?;
        return serde_json::to_value(res).map_err(|e| e.to_string());
    }
    Err("Either proxy_name or group_name must be provided".to_owned())
}

pub async fn get_rules(args: Value) -> Result<Value, String> {
    let keyword = args
        .get("keyword")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 200) as usize;
    // Cap the offset so absurd pagination values cannot exhaust memory.
    let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0).min(100_000) as usize;

    let rules = handle::Handle::mihomo().get_rules().await.map_err(|e| e.to_string())?;
    let filtered: Vec<_> = rules
        .rules
        .into_iter()
        .filter(|r| {
            keyword.as_ref().is_none_or(|kw| {
                r.payload.to_ascii_lowercase().contains(kw) || r.proxy.to_ascii_lowercase().contains(kw)
            })
        })
        .collect();
    let total = filtered.len();
    let items: Vec<_> = filtered.into_iter().skip(offset).take(limit).collect();
    Ok(json!({ "total": total, "offset": offset, "limit": limit, "rules": items }))
}

fn connection_matches(
    c: &tauri_plugin_mihomo::models::Connection,
    host_filter: Option<&str>,
    rule_filter: Option<&str>,
    chain_filter: Option<&str>,
    network_filter: Option<&str>,
) -> bool {
    if let Some(hf) = host_filter
        && !c.metadata.host.to_ascii_lowercase().contains(hf)
        && !c.metadata.destination_ip.to_ascii_lowercase().contains(hf)
    {
        return false;
    }
    if let Some(rf) = rule_filter
        && !c.rule.to_ascii_lowercase().contains(rf)
        && !c.rule_payload.to_ascii_lowercase().contains(rf)
    {
        return false;
    }
    if let Some(cf) = chain_filter
        && !c.chains.iter().any(|ch| ch.to_ascii_lowercase().contains(cf))
    {
        return false;
    }
    if let Some(nf) = network_filter {
        let net_str = format!("{:?}", c.metadata.network).to_ascii_lowercase();
        if !net_str.contains(nf) {
            return false;
        }
    }
    true
}

pub async fn get_connections(args: Value) -> Result<Value, String> {
    let host_filter = args
        .get("host_filter")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let rule_filter = args
        .get("rule_filter")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let chain_filter = args
        .get("chain_filter")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let network_filter = args.get("network").and_then(|v| v.as_str());
    let sort_by = args.get("sort_by").and_then(|v| v.as_str());
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50).clamp(1, 200) as usize;

    let conns = handle::Handle::mihomo()
        .get_connections()
        .await
        .map_err(|e| e.to_string())?;
    let mut list = conns.connections.unwrap_or_default();

    list.retain(|c| {
        connection_matches(
            c,
            host_filter.as_deref(),
            rule_filter.as_deref(),
            chain_filter.as_deref(),
            network_filter,
        )
    });

    match sort_by {
        Some("upload") => list.sort_by_key(|a| std::cmp::Reverse(a.upload)),
        Some("download") => list.sort_by_key(|a| std::cmp::Reverse(a.download)),
        Some("start") => list.sort_by(|a, b| b.start.cmp(&a.start)),
        _ => {}
    }

    let total = list.len();
    let items: Vec<Value> = list
        .into_iter()
        .take(limit)
        .map(|c| {
            json!({
                "id": c.id,
                "host": c.metadata.host,
                "destinationIP": c.metadata.destination_ip,
                "destinationPort": c.metadata.destination_port,
                "dnsMode": c.metadata.dns_mode,
                "sniffHost": c.metadata.sniff_host,
                "remoteDestination": c.metadata.remote_destination,
                "rule": c.rule,
                "rulePayload": c.rule_payload,
                "chains": c.chains,
                "upload": c.upload,
                "download": c.download,
                "start": c.start,
            })
        })
        .collect();

    Ok(json!({
        "total": total,
        "uploadTotal": conns.upload_total,
        "downloadTotal": conns.download_total,
        "connections": items,
    }))
}

pub async fn get_logs(args: Value) -> Result<Value, String> {
    let source = args.get("source").and_then(|v| v.as_str()).unwrap_or("core");
    if source == "runtime" {
        let logs = Config::runtime().await.latest_arc().chain_logs.clone();
        return serde_json::to_value(logs).map_err(|e| e.to_string());
    }

    let level_filter = args
        .get("level_filter")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let keyword = args
        .get("keyword")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let tail = args.get("tail").and_then(|v| v.as_u64()).unwrap_or(100).clamp(1, 200) as usize;

    let raw = CoreManager::global()
        .get_clash_logs()
        .await
        .map_err(|e| e.to_string())?;
    let filtered: Vec<String> = raw
        .into_iter()
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            let lvl_ok = level_filter.as_ref().is_none_or(|lvl| lower.contains(lvl));
            let kw_ok = keyword.as_ref().is_none_or(|kw| lower.contains(kw));
            lvl_ok && kw_ok
        })
        .collect();
    let skip = filtered.len().saturating_sub(tail);
    let lines: Vec<String> = filtered
        .into_iter()
        .skip(skip)
        .map(|l| {
            if l.len() > 512 {
                let end = l.floor_char_boundary(512);
                format!("{}...", &l[..end])
            } else {
                l
            }
        })
        .collect();

    Ok(json!({ "count": lines.len(), "lines": lines }))
}

pub async fn capture_logs(args: Value) -> Result<Value, String> {
    let duration_ms = args
        .get("duration_ms")
        .and_then(|v| v.as_u64())
        .unwrap_or(3000)
        .clamp(200, 30_000);
    let level = match args.get("level").and_then(|v| v.as_str()).unwrap_or("info") {
        "debug" => LogLevel::DEBUG,
        "warning" => LogLevel::WARNING,
        "error" => LogLevel::ERROR,
        _ => LogLevel::INFO,
    };
    let keyword = args
        .get("keyword")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase);
    let max_lines = args
        .get("max_lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(200)
        .clamp(1, 500) as usize;

    let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured_cb = Arc::clone(&captured);

    let ws_id = handle::Handle::mihomo()
        .ws_logs(level, move |bytes| {
            if let Ok(entry) = serde_json::from_slice::<Log>(&bytes) {
                if let Some(ref kw) = keyword
                    && !entry.payload.to_ascii_lowercase().contains(kw)
                {
                    return;
                }
                let mut guard = captured_cb.lock();
                if guard.len() < max_lines {
                    guard.push(json!({ "type": entry.log_type, "payload": entry.payload }));
                }
                drop(guard);
            }
        })
        .await
        .map_err(|e| e.to_string())?;

    let guard = scopeguard::guard(ws_id, |id| {
        AsyncHandler::spawn(move || async move {
            let _ = handle::Handle::mihomo().disconnect(id, Some(200)).await;
        });
    });

    tokio::time::sleep(std::time::Duration::from_millis(duration_ms)).await;
    let id = scopeguard::ScopeGuard::into_inner(guard);
    let _ = handle::Handle::mihomo().disconnect(id, Some(200)).await;

    let lines = captured.lock().clone();
    Ok(json!({ "count": lines.len(), "lines": lines }))
}

pub async fn diagnose_network(args: Value) -> Result<Value, String> {
    let diag_type = args
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing type".to_owned())?;
    match diag_type {
        "dns_leak" => {
            let res = cmd::test_dns_leak().await.map_err(|e| e.detail)?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "media_unlock" => {
            let item = args
                .get("item")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing item for media_unlock".to_owned())?;
            let res = cmd::check_media_unlock_item(item.to_owned()).await?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "interfaces" => {
            let res = cmd::get_network_interfaces_info().map_err(|e| e.detail)?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        other => Err(format!("unknown diagnostic type: {other}")),
    }
}
