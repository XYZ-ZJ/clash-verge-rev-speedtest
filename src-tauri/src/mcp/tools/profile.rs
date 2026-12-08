use super::require_high_risk;
use crate::config::{Config, PrfOption};
use crate::constants::files::DNS_CONFIG;
use crate::core::{CoreManager, handle, validate::CoreConfigValidator};
use crate::mcp::snapshot;
use crate::utils::{dirs, help, yaml_emitter};
use crate::{cmd, feat};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

pub fn definitions(allow_high_risk: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "clash_list_profiles",
            "description": "List all profiles (subscriptions, local, merge, script, rules, proxies, groups) and the active profile.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "clash_switch_profile",
            "description": "Switch the active profile by UID with Core validation and automatic rollback.",
            "inputSchema": {
                "type": "object",
                "required": ["uid"],
                "properties": { "uid": { "type": "string" } }
            }
        }),
        json!({
            "name": "clash_update_profile",
            "description": "Fetch updates for a remote subscription profile by UID.",
            "inputSchema": {
                "type": "object",
                "required": ["uid"],
                "properties": { "uid": { "type": "string" } }
            }
        }),
        json!({
            "name": "clash_manage_profile",
            "description": "Create local/companion profile, patch metadata, reorder, or delete profile (creating remote/script or patching itype/file is restricted).",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["create", "patch", "reorder", "delete"] },
                    "uid": { "type": "string" },
                    "type": { "type": "string" },
                    "name": { "type": "string" },
                    "desc": { "type": "string" },
                    "url": { "type": "string" },
                    "file_data": { "type": "string" },
                    "active_id": { "type": "string" },
                    "over_id": { "type": "string" },
                    "option": { "type": "object" }
                }
            }
        }),
        json!({
            "name": "clash_read_profile_file",
            "description": "Read a profile or companion file content along with its SHA-256 digest.",
            "inputSchema": {
                "type": "object",
                "required": ["uid"],
                "properties": { "uid": { "type": "string" } }
            }
        }),
        json!({
            "name": "clash_save_profile_file",
            "description": "Save and validate YAML profile/merge/rules/proxies/groups file (supports expected_sha256 optimistic lock; rejects JS scripts).",
            "inputSchema": {
                "type": "object",
                "required": ["uid", "content"],
                "properties": {
                    "uid": { "type": "string" },
                    "content": { "type": "string" },
                    "expected_sha256": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "clash_set_dns_override",
            "description": "Enable or disable DNS override for a profile (returns confirmation_required when profile defines its own dns).",
            "inputSchema": {
                "type": "object",
                "required": ["profile_uid", "enabled"],
                "properties": {
                    "profile_uid": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "confirmation": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "clash_save_and_apply_dns",
            "description": "Save dns_config.yaml, validate it, and apply (automatically rolls back dns_config.yaml on failure).",
            "inputSchema": {
                "type": "object",
                "required": ["dns_config", "apply"],
                "properties": {
                    "dns_config": { "type": "object" },
                    "apply": { "type": "boolean" }
                }
            }
        }),
    ];

    if allow_high_risk {
        tools.push(json!({
            "name": "clash_save_script_file",
            "description": "[High-Risk] Save and validate a JS script profile (executed by boa_engine).",
            "inputSchema": {
                "type": "object",
                "required": ["uid", "script_content"],
                "properties": {
                    "uid": { "type": "string" },
                    "script_content": { "type": "string" },
                    "expected_sha256": { "type": "string" }
                }
            }
        }));
        tools.push(json!({
            "name": "clash_import_profile_url",
            "description": "[High-Risk] Import a remote subscription profile from URL (with SSRF validation).",
            "inputSchema": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string" },
                    "allow_private_url": { "type": "boolean", "default": false },
                    "option": { "type": "object" }
                }
            }
        }));
    }

    tools
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn list_profiles() -> Result<Value, String> {
    let profiles = Config::profiles().await.data_arc();
    let mut val = serde_json::to_value(&*profiles).map_err(|e| e.to_string())?;
    if let Some(items) = val.get_mut("items").and_then(|v| v.as_array_mut()) {
        for item in items {
            if let Some(url) = item.get("url").and_then(|v| v.as_str()).map(help::mask_url)
                && let Some(obj) = item.as_object_mut()
            {
                obj.insert("url".to_owned(), Value::String(url));
            }
        }
    }
    Ok(val)
}

pub async fn switch_profile(args: Value) -> Result<Value, String> {
    let uid = args
        .get("uid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing uid".to_owned())?;
    let outcome = cmd::patch_profiles_config(cmd::ProfileSelection {
        current: Some(uid.into()),
    })
    .await
    .map_err(|e| e.detail)?;
    if !outcome.is_valid() {
        return Err(format!("switch_profile failed: {outcome}"));
    }
    Ok(json!({ "current": uid, "status": "valid" }))
}

pub async fn update_profile(args: Value) -> Result<Value, String> {
    let uid = args
        .get("uid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing uid".to_owned())?;
    feat::update_profile(&uid.into(), None, true)
        .await
        .map_err(|e| e.to_string())?;
    Ok(json!({ "updated": uid }))
}

async fn current_profile_uids() -> std::collections::HashSet<String> {
    Config::profiles()
        .await
        .latest_arc()
        .items
        .as_ref()
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.uid.as_ref().map(|u| u.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

async fn find_new_profile_uid(before: &std::collections::HashSet<String>) -> Option<String> {
    Config::profiles().await.latest_arc().items.as_ref().and_then(|items| {
        items
            .iter()
            .filter_map(|i| i.uid.as_ref().map(|u| u.to_string()))
            .rfind(|u| !before.contains(u))
    })
}

fn parse_optional_prf_option(args: &Value) -> Result<Option<PrfOption>, String> {
    match args.get("option") {
        Some(v) if !v.is_null() => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| format!("invalid option: {e}")),
        _ => Ok(None),
    }
}

async fn manage_profile_create(args: &Value) -> Result<Value, String> {
    let itype = args.get("type").and_then(|v| v.as_str()).unwrap_or("local");
    if matches!(itype, "remote" | "script") {
        return Err(format!(
            "Creating '{itype}' profiles via clash_manage_profile is forbidden; use clash_import_profile_url for remote profiles."
        ));
    }
    let before = current_profile_uids().await;
    let item = cmd::ProfileCreate {
        itype: Some(itype.into()),
        name: args.get("name").and_then(|v| v.as_str()).map(Into::into),
        desc: args.get("desc").and_then(|v| v.as_str()).map(Into::into),
        url: None,
        option: None,
    };
    let file_data = args.get("file_data").and_then(|v| v.as_str()).map(str::to_owned);
    cmd::create_profile(item, file_data).await.map_err(|e| e.detail)?;
    let uid = find_new_profile_uid(&before).await;
    Ok(json!({ "created": true, "type": itype, "uid": uid }))
}

async fn manage_profile_patch(args: &Value) -> Result<Value, String> {
    let uid = args
        .get("uid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing uid".to_owned())?;
    if args.get("type").is_some() || args.get("file").is_some() {
        return Err("Modifying profile 'type' or 'file' via MCP is forbidden".to_owned());
    }
    let url = args.get("url").and_then(|v| v.as_str());
    if let Some(u) = url {
        require_high_risk("patch_profile_url")?;
        let (_, is_private) = crate::utils::resolve::scheme::validate_subscription_url(u).map_err(|e| e.to_string())?;
        if is_private {
            return Err("Refusing private/loopback URL in profile patch".to_owned());
        }
    }
    let option = parse_optional_prf_option(args)?;
    if option.as_ref().and_then(|o| o.script.as_ref()).is_some() {
        require_high_risk("patch_profile_script_association")?;
    }
    let patch = cmd::ProfilePatch {
        name: args.get("name").and_then(|v| v.as_str()).map(Into::into),
        desc: args.get("desc").and_then(|v| v.as_str()).map(Into::into),
        url: url.map(Into::into),
        option,
        ..cmd::ProfilePatch::default()
    };
    cmd::patch_profile(uid.to_owned(), patch).await.map_err(|e| e.detail)?;
    Ok(json!({ "patched": uid }))
}

pub async fn manage_profile(args: Value) -> Result<Value, String> {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing action".to_owned())?;
    match action {
        "create" => manage_profile_create(&args).await,
        "patch" => manage_profile_patch(&args).await,
        "reorder" => {
            let active_id = args
                .get("active_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing active_id".to_owned())?;
            let over_id = args
                .get("over_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing over_id".to_owned())?;
            cmd::reorder_profile(active_id.to_owned(), over_id.to_owned())
                .await
                .map_err(|e| e.detail)?;
            Ok(json!({ "reordered": true }))
        }
        "delete" => {
            let uid = args
                .get("uid")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "missing uid".to_owned())?;
            if snapshot::is_protected_from_delete(uid) {
                return Err(format!(
                    "Profile '{uid}' is protected by an active test snapshot; restore or delete the snapshot first."
                ));
            }
            cmd::delete_profile(uid.to_owned()).await.map_err(|e| e.detail)?;
            Ok(json!({ "deleted": uid }))
        }
        other => Err(format!("unknown action: {other}")),
    }
}

pub async fn read_profile_file(args: Value) -> Result<Value, String> {
    let uid = args
        .get("uid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing uid".to_owned())?;
    let content = cmd::read_profile_file(uid.to_owned()).await.map_err(|e| e.detail)?;
    let sha256 = sha256_hex(&content);
    Ok(json!({ "uid": uid, "sha256": sha256, "content": content }))
}

async fn save_profile_common(
    uid: &str,
    content: &str,
    expected_sha256: Option<&str>,
    allow_script: bool,
) -> Result<Value, String> {
    let (rel_path, is_script) = {
        let profiles = Config::profiles().await;
        let guard = profiles.latest_arc();
        let item = guard.get_item(uid).map_err(|e| e.to_string())?;
        let file = item
            .file
            .as_ref()
            .ok_or_else(|| "profile item has no file".to_owned())?
            .to_string();
        let is_script =
            uid == "Script" || item.itype.as_deref() == Some("script") || file.to_ascii_lowercase().ends_with(".js");
        (file, is_script)
    };

    if is_script && !allow_script {
        return Err("Writing JS script files via clash_save_profile_file is forbidden; use clash_save_script_file (requires mcp_allow_high_risk).".to_owned());
    }

    let current_content = cmd::read_profile_file(uid.to_owned()).await.ok();
    if let Some(expected) = expected_sha256 {
        let actual = current_content.as_deref().map(sha256_hex).unwrap_or_default();
        if actual != expected {
            return Err(format!(
                "Optimistic lock mismatch for '{uid}': expected sha256 '{expected}', actual '{actual}'. Re-read the file first."
            ));
        }
    }

    if snapshot::has_active_snapshot() {
        snapshot::record_cow_profile_file(&rel_path, current_content);
    }

    let outcome = cmd::save_profile_file(uid.to_owned(), Some(content.to_owned()))
        .await
        .map_err(|e| e.detail)?;
    if !outcome.is_valid() {
        return Err(format!("save_profile_file validation failed: {outcome}"));
    }

    let new_sha256 = sha256_hex(content);
    Ok(json!({ "uid": uid, "sha256": new_sha256, "status": "valid" }))
}

pub async fn save_profile_file(args: Value) -> Result<Value, String> {
    let uid = args
        .get("uid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing uid".to_owned())?;
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing content".to_owned())?;
    let expected = args.get("expected_sha256").and_then(|v| v.as_str());
    save_profile_common(uid, content, expected, false).await
}

pub async fn save_script_file(args: Value) -> Result<Value, String> {
    require_high_risk("clash_save_script_file")?;
    let uid = args
        .get("uid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing uid".to_owned())?;
    let content = args
        .get("script_content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing script_content".to_owned())?;
    let expected = args.get("expected_sha256").and_then(|v| v.as_str());
    save_profile_common(uid, content, expected, true).await
}

pub async fn import_profile_url(args: Value) -> Result<Value, String> {
    require_high_risk("clash_import_profile_url")?;
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing url".to_owned())?;
    let allow_private = args.get("allow_private_url").and_then(|v| v.as_bool()).unwrap_or(false);
    let option = parse_optional_prf_option(&args)?;
    let (_, is_private) = crate::utils::resolve::scheme::validate_subscription_url(url).map_err(|e| e.to_string())?;
    if is_private && !allow_private {
        return Err("Refusing private/loopback subscription URL without allow_private_url=true".to_owned());
    }
    let before = current_profile_uids().await;
    cmd::import_profile(url.to_owned(), option)
        .await
        .map_err(|e| e.detail)?;
    let uid = find_new_profile_uid(&before).await;
    Ok(json!({ "imported": true, "uid": uid }))
}

pub async fn set_dns_override(args: Value) -> Result<Value, String> {
    let profile_uid = args
        .get("profile_uid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing profile_uid".to_owned())?;
    let enabled = args
        .get("enabled")
        .and_then(|v| v.as_bool())
        .ok_or_else(|| "missing enabled".to_owned())?;
    let confirmation = args.get("confirmation").and_then(|v| v.as_str()).map(Into::into);
    let outcome = feat::set_dns_override(profile_uid.into(), enabled, confirmation)
        .await
        .map_err(|e| format!("{e:#}"))?;
    serde_json::to_value(outcome).map_err(|e| e.to_string())
}

pub async fn save_and_apply_dns(args: Value) -> Result<Value, String> {
    let dns_val = args.get("dns_config").ok_or_else(|| "missing dns_config".to_owned())?;
    let apply = args.get("apply").and_then(|v| v.as_bool()).unwrap_or(true);

    let mapping: serde_yaml_ng::Mapping =
        serde_json::from_value(dns_val.clone()).map_err(|e| format!("invalid dns_config mapping: {e}"))?;
    let yaml_str = yaml_emitter::to_mihomo_config_string(&mapping).map_err(|e| e.to_string())?;

    let dns_path = dirs::app_home_dir().map_err(|e| e.to_string())?.join(DNS_CONFIG);
    let write_guard = Config::lock_config_write().await;
    let orig_existed = dns_path.exists();
    let orig_content = if orig_existed {
        tokio::fs::read_to_string(&dns_path).await.ok()
    } else {
        None
    };

    help::save_yaml_str(&dns_path, &yaml_str)
        .await
        .map_err(|e| e.to_string())?;

    let dns_path_str = dns_path.to_string_lossy().to_string();
    let validate_res = CoreConfigValidator::validate_config_file_outcome(&dns_path_str, Some(true)).await;
    let valid = matches!(validate_res, Ok(ref outcome) if outcome.is_valid());

    if !valid {
        if let Some(orig) = orig_content {
            let _ = help::save_yaml_str(&dns_path, &orig).await;
        } else if !orig_existed {
            let _ = tokio::fs::remove_file(&dns_path).await;
        }
        drop(write_guard);
        return match validate_res {
            Ok(outcome) => Err(format!("DNS config validation failed: {outcome}")),
            Err(e) => Err(format!("DNS config validation error: {e:#}")),
        };
    }
    drop(write_guard);

    if apply {
        if let Err(err) = CoreManager::global().update_config_checked().await {
            let _rollback_guard = Config::lock_config_write().await;
            if let Some(orig) = orig_content {
                let _ = help::save_yaml_str(&dns_path, &orig).await;
            } else if !orig_existed {
                let _ = tokio::fs::remove_file(&dns_path).await;
            }
            return Err(format!("Failed to apply DNS config: {err:#}"));
        }
        handle::Handle::refresh_clash();
    }

    Ok(json!({ "saved": true, "applied": apply }))
}
