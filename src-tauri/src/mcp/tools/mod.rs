pub mod control;
pub mod patch;
pub mod profile;
pub mod settings;
pub mod status;

use serde_json::{Value, json};
use std::time::Instant;

pub fn tool_ok(data: Value) -> Value {
    let text = serde_json::to_string_pretty(&data).unwrap_or_else(|_| data.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

pub fn tool_err(message: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": message.into() }],
        "isError": true
    })
}

/// All registered tool definitions, regardless of the current policy.
pub fn all_tool_definitions() -> Vec<Value> {
    let mut all = Vec::new();
    all.extend(status::definitions());
    all.extend(control::definitions());
    all.extend(profile::definitions());
    all.extend(settings::definitions());
    all
}

/// Tool definitions permitted under the current runtime policy.
pub fn list_tools() -> Vec<Value> {
    let policy = super::current_policy();
    all_tool_definitions()
        .into_iter()
        .filter(|def| {
            def.get("name")
                .and_then(|v| v.as_str())
                .is_some_and(|name| super::permissions::is_tool_permitted(name, &policy))
        })
        .collect()
}

async fn dispatch_status_or_control(name: &str, args: Value) -> Option<Result<Value, String>> {
    Some(match name {
        "clash_get_status" => status::get_status().await,
        "clash_get_verge_config" => status::get_verge_config().await,
        "clash_get_clash_info" => status::get_clash_info().await,
        "clash_get_proxy_view" => status::get_proxy_view(args).await,
        "clash_test_delay" => status::test_delay(args).await,
        "clash_get_rules" => status::get_rules(args).await,
        "clash_get_connections" => status::get_connections(args).await,
        "clash_get_logs" => status::get_logs(args).await,
        "clash_capture_logs" => status::capture_logs(args).await,
        "clash_diagnose_network" => status::diagnose_network(args).await,
        "clash_test_snapshot" => control::test_snapshot(args).await,
        "clash_probe_request" => control::probe_request(args).await,
        "clash_set_mode" => control::set_mode(args).await,
        "clash_select_node" => control::select_node(args).await,
        "clash_set_system_proxy" => control::set_system_proxy(args).await,
        "clash_set_tun_mode" => control::set_tun_mode(args).await,
        "clash_close_connections" => control::close_connections(args).await,
        "clash_flush_cache" => control::flush_cache(args).await,
        "clash_update_providers" => control::update_providers(args).await,
        "clash_update_proxy_chain" => control::update_proxy_chain(args).await,
        _ => return None,
    })
}

async fn dispatch_profile_or_settings(name: &str, args: Value) -> Option<Result<Value, String>> {
    Some(match name {
        "clash_list_profiles" => profile::list_profiles().await,
        "clash_switch_profile" => profile::switch_profile(args).await,
        "clash_update_profile" => profile::update_profile(args).await,
        "clash_manage_profile" => profile::manage_profile(args).await,
        "clash_read_profile_file" => profile::read_profile_file(args).await,
        "clash_save_profile_file" => profile::save_profile_file(args).await,
        "clash_save_script_file" => profile::save_script_file(args).await,
        "clash_import_profile_url" => profile::import_profile_url(args).await,
        "clash_set_dns_override" => profile::set_dns_override(args).await,
        "clash_save_and_apply_dns" => profile::save_and_apply_dns(args).await,
        "clash_set_proxy_ports" => settings::set_proxy_ports(args).await,
        "clash_patch_clash_config" => settings::patch_clash_config(args).await,
        "clash_patch_verge_settings" => settings::patch_verge_settings(args).await,
        "clash_core_control" => settings::core_control(args).await,
        "clash_lightweight_mode" => settings::lightweight_mode(args).await,
        "clash_backup_manage" => settings::backup_manage(args).await,
        _ => return None,
    })
}

pub async fn call_tool(name: &str, args: Value) -> Value {
    // Enforce permission tiers centrally before dispatching to any tool.
    if let Err(err) = super::permissions::check_tool_permission(name, &super::current_policy()) {
        super::record_audit(name, false, 0, err.clone());
        return tool_err(err);
    }

    let started = Instant::now();
    let result = if let Some(res) = dispatch_status_or_control(name, args.clone()).await {
        res
    } else if let Some(res) = dispatch_profile_or_settings(name, args).await {
        res
    } else {
        Err(format!("Unknown MCP tool: {name}"))
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(val) => {
            super::record_audit(name, true, elapsed_ms, "ok".to_owned());
            tool_ok(val)
        }
        Err(err) => {
            super::record_audit(name, false, elapsed_ms, err.clone());
            tool_err(err)
        }
    }
}
