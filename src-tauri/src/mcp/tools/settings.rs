use super::require_high_risk;
use crate::config::{Config, IVerge, profiles::profiles_save_file_safe};
use crate::core::listener::{ProxyPortSettings, SaveProxyPortsOutcome, ToggleableProxyPort};
use crate::core::{CoreManager, handle, lightweight};
use crate::{cmd, feat};
use serde_json::{Value, json};
use serde_yaml_ng::Mapping;

pub fn definitions(allow_high_risk: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "clash_set_proxy_ports",
            "description": "Configure mixed, socks, http, redir, and tproxy ports with conflict probing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mixed_port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                    "socks": { "type": "object" },
                    "http": { "type": "object" },
                    "redir": { "type": "object" },
                    "tproxy": { "type": "object" }
                }
            }
        }),
        json!({
            "name": "clash_patch_clash_config",
            "description": "Patch Mihomo config keys (allow-lan, ipv6, log-level, unified-delay, tunnels, tun except tun.enable, mode, interface-name, external-controller). Forbids proxy port keys, tun.enable, secret, and internal IPC paths.",
            "inputSchema": {
                "type": "object",
                "required": ["patch"],
                "properties": { "patch": { "type": "object" } }
            }
        }),
        json!({
            "name": "clash_patch_verge_settings",
            "description": "Update regular IVerge settings (auto_close_connection, enable_auto_launch, enable_silent_start, enable_auto_light_weight_mode, enable_dns_settings, etc.).",
            "inputSchema": {
                "type": "object",
                "required": ["patch"],
                "properties": { "patch": { "type": "object" } }
            }
        }),
        json!({
            "name": "clash_core_control",
            "description": "Restart core, change core (verge-mihomo / verge-mihomo-alpha with rollback), upgrade core, or update geo databases.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["restart", "change", "upgrade", "update_geo"] },
                    "core": { "type": "string", "enum": ["verge-mihomo", "verge-mihomo-alpha"] },
                    "force": { "type": "boolean", "default": false }
                }
            }
        }),
        json!({
            "name": "clash_lightweight_mode",
            "description": "Enter or exit lightweight mode (destroys or restores main WebView window).",
            "inputSchema": {
                "type": "object",
                "required": ["enter"],
                "properties": { "enter": { "type": "boolean" } }
            }
        }),
    ];

    if allow_high_risk {
        tools.push(json!({
            "name": "clash_backup_manage",
            "description": "[High-Risk] Create, list, restore, or delete backups strictly within local_backup_dir().",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["create_local", "list_local", "restore_local", "delete_local"] },
                    "filename": { "type": "string" }
                }
            }
        }));
    }

    tools
}

fn parse_valid_port(val: &Value, field: &str) -> Result<u16, String> {
    let raw = val
        .as_u64()
        .ok_or_else(|| format!("Invalid port for '{field}': expected integer in 1..=65535"))?;
    let port = u16::try_from(raw).map_err(|_| format!("Invalid port for '{field}': {raw} out of range 1..=65535"))?;
    if port == 0 {
        return Err(format!("Invalid port for '{field}': port 0 is not allowed"));
    }
    Ok(port)
}

fn parse_toggleable(
    val: Option<&Value>,
    field: &str,
    default_enabled: bool,
    default_port: u16,
) -> Result<ToggleableProxyPort, String> {
    let enabled = val
        .and_then(|v| v.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(default_enabled);
    let port = match val.and_then(|v| v.get("port")) {
        Some(p) if !p.is_null() => parse_valid_port(p, field)?,
        _ => default_port,
    };
    Ok(ToggleableProxyPort { enabled, port })
}

pub async fn set_proxy_ports(args: Value) -> Result<Value, String> {
    let verge = Config::verge().await.latest_arc();
    let mixed_port = match args.get("mixed_port") {
        Some(p) if !p.is_null() => parse_valid_port(p, "mixed_port")?,
        _ => verge.verge_mixed_port.unwrap_or(7897),
    };

    #[cfg(not(target_os = "windows"))]
    let (def_redir_en, def_redir_p) = (
        verge.verge_redir_enabled.unwrap_or(false),
        verge.verge_redir_port.unwrap_or(7895),
    );
    #[cfg(target_os = "windows")]
    let (def_redir_en, def_redir_p) = (false, 7895);

    #[cfg(target_os = "linux")]
    let (def_tproxy_en, def_tproxy_p) = (
        verge.verge_tproxy_enabled.unwrap_or(false),
        verge.verge_tproxy_port.unwrap_or(7896),
    );
    #[cfg(not(target_os = "linux"))]
    let (def_tproxy_en, def_tproxy_p) = (false, 7896);

    let settings = ProxyPortSettings {
        mixed_port,
        socks: parse_toggleable(
            args.get("socks"),
            "socks.port",
            verge.verge_socks_enabled.unwrap_or(false),
            verge.verge_socks_port.unwrap_or(7898),
        )?,
        http: parse_toggleable(
            args.get("http"),
            "http.port",
            verge.verge_http_enabled.unwrap_or(false),
            verge.verge_port.unwrap_or(7899),
        )?,
        redir: parse_toggleable(args.get("redir"), "redir.port", def_redir_en, def_redir_p)?,
        tproxy: parse_toggleable(args.get("tproxy"), "tproxy.port", def_tproxy_en, def_tproxy_p)?,
    };

    let outcome = feat::save_proxy_ports(settings).await.map_err(|e| format!("{e:#}"))?;
    match outcome {
        SaveProxyPortsOutcome::Saved => Ok(json!({ "saved": true, "mixedPort": mixed_port })),
        SaveProxyPortsOutcome::Conflict { port, transport } => Err(format!(
            "Port conflict on {port} ({transport:?}); proxy ports were not changed."
        )),
    }
}

pub async fn patch_clash_config(args: Value) -> Result<Value, String> {
    let patch_val = args.get("patch").ok_or_else(|| "missing patch".to_owned())?;
    let obj = patch_val
        .as_object()
        .ok_or_else(|| "patch must be an object".to_owned())?;

    for key in obj.keys() {
        if matches!(
            key.as_str(),
            "mixed-port" | "socks-port" | "port" | "redir-port" | "tproxy-port"
        ) {
            return Err(format!(
                "Modifying '{key}' via clash_patch_clash_config is forbidden; use clash_set_proxy_ports instead."
            ));
        }
        if matches!(
            key.as_str(),
            "external-controller-pipe" | "external-controller-unix" | "secret"
        ) {
            return Err(format!("Modifying '{key}' via MCP is forbidden."));
        }
        if key == "tun"
            && let Some(tun_obj) = obj.get("tun").and_then(|v| v.as_object())
            && tun_obj.contains_key("enable")
        {
            return Err(
                "Modifying 'tun.enable' via clash_patch_clash_config is forbidden; use clash_set_tun_mode instead."
                    .to_owned(),
            );
        }
    }

    let mapping: Mapping = serde_json::from_value(patch_val.clone()).map_err(|e| e.to_string())?;
    feat::patch_clash(&mapping).await.map_err(|e| format!("{e:#}"))?;
    Ok(json!({ "patched": true }))
}

pub async fn patch_verge_settings(args: Value) -> Result<Value, String> {
    let patch_val = args.get("patch").ok_or_else(|| "missing patch".to_owned())?;
    let mut obj = patch_val
        .as_object()
        .ok_or_else(|| "patch must be an object".to_owned())?
        .clone();

    for forbidden in [
        "enable_mcp_server",
        "mcp_port",
        "mcp_auth_mode",
        "mcp_allow_high_risk",
        "enable_mcp_bridge_discovery",
        "webdav_url",
        "webdav_username",
        "webdav_password",
        "startup_script",
        "clash_core",
    ] {
        if obj.remove(forbidden).is_some() {
            return Err(format!("Modifying '{forbidden}' via MCP is forbidden."));
        }
    }
    if obj
        .get("theme_setting")
        .and_then(|t| t.as_object())
        .is_some_and(|t| t.contains_key("css_injection"))
    {
        return Err("Modifying 'theme_setting.css_injection' via MCP is forbidden.".to_owned());
    }

    let verge_patch: IVerge =
        serde_json::from_value(Value::Object(obj)).map_err(|e| format!("invalid IVerge patch: {e}"))?;
    feat::patch_verge(&verge_patch, false)
        .await
        .map_err(|e| format!("{e:#}"))?;
    Ok(json!({ "patched": true }))
}

pub async fn core_control(args: Value) -> Result<Value, String> {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing action".to_owned())?;
    match action {
        "restart" => {
            let _ = profiles_save_file_safe().await;
            CoreManager::global()
                .restart_core()
                .await
                .map_err(|e| format!("{e:#}"))?;
            handle::Handle::refresh_clash();
            Ok(json!({ "restarted": true }))
        }
        "change" => {
            let core = args
                .get("core")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing core".to_owned())?;
            let core_str: smartstring::alias::String = core.into();
            let prev_core = CoreManager::global()
                .change_core(&core_str)
                .await
                .map_err(|e| format!("{e:#}"))?;
            let _ = profiles_save_file_safe().await;
            match CoreManager::global().restart_core().await {
                Ok(_) => {
                    handle::Handle::refresh_clash();
                    Ok(json!({ "changedTo": core }))
                }
                Err(err) => {
                    CoreManager::global().rollback_core(prev_core).await;
                    let _ = CoreManager::global().restart_core().await;
                    Err(format!(
                        "Core changed to '{core}' but failed to restart (rolled back): {err:#}"
                    ))
                }
            }
        }
        "upgrade" => {
            let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
            let report = feat::upgrade_core(force).await.map_err(|e| format!("{e:#}"))?;
            if report.upgraded {
                handle::Handle::refresh_clash();
            }
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "update_geo" => {
            handle::Handle::mihomo().update_geo().await.map_err(|e| e.to_string())?;
            Ok(json!({ "geoUpdated": true }))
        }
        other => Err(format!("unknown core action: {other}")),
    }
}

pub async fn lightweight_mode(args: Value) -> Result<Value, String> {
    let enter = args
        .get("enter")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| "missing enter".to_owned())?;
    let changed = if enter {
        lightweight::entry_lightweight_mode().await
    } else {
        lightweight::exit_lightweight_mode().await
    };
    Ok(json!({ "inLightweightMode": lightweight::is_in_lightweight_mode(), "changed": changed }))
}

pub async fn backup_manage(args: Value) -> Result<Value, String> {
    require_high_risk("clash_backup_manage")?;
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing action".to_owned())?;
    match action {
        "create_local" => {
            cmd::create_local_backup().await.map_err(|e| e.detail)?;
            Ok(json!({ "created": true }))
        }
        "list_local" => {
            let files = cmd::list_local_backup().await.map_err(|e| e.detail)?;
            serde_json::to_value(files).map_err(|e| e.to_string())
        }
        "restore_local" => {
            let filename = args
                .get("filename")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing filename".to_owned())?;
            cmd::restore_local_backup(filename.to_owned())
                .await
                .map_err(|e| e.detail)?;
            Ok(json!({ "restored": filename }))
        }
        "delete_local" => {
            let filename = args
                .get("filename")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing filename".to_owned())?;
            cmd::delete_local_backup(filename.to_owned())
                .await
                .map_err(|e| e.detail)?;
            Ok(json!({ "deleted": filename }))
        }
        other => Err(format!("unknown backup action: {other}")),
    }
}
