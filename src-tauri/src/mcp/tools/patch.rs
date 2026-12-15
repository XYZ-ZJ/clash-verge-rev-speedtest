//! True-whitelist validation, backup, and rollback for MCP config patch tools.
//!
//! Both `clash_patch_clash_config` and `clash_patch_verge_settings` accept only
//! an object (`patch`) whose keys are strictly limited to a fixed whitelist.
//! Before applying a patch, the target config file is backed up (with retention)
//! and restored automatically if the patch application fails.

use crate::{feat, utils::dirs};
use anyhow::Result;
use serde_json::{Value, json};
use serde_yaml_ng::Mapping;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Maximum number of `.bak.*` files retained per config file.
const BACKUP_MAX_KEEP: usize = 5;

/// Rejects keys that could encode path traversal, array indexing, or nested
/// path syntax, as well as empty keys and keys with stray whitespace.
fn validate_patch_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("patch keys must not be empty".to_owned());
    }
    if key.trim() != key {
        return Err(format!("patch key '{key}' has leading or trailing whitespace"));
    }
    if key.contains("..")
        || key.contains('/')
        || key.contains('\\')
        || key.contains('[')
        || key.contains(']')
        || key.contains(':')
    {
        return Err(format!(
            "patch key '{key}' contains forbidden path, indexing, or nested-path characters"
        ));
    }
    if key.chars().any(|c| c.is_control()) {
        return Err(format!("patch key '{key}' contains control characters"));
    }
    Ok(())
}

fn expect_str<'a>(val: &'a Value, key: &str) -> Result<&'a str, String> {
    val.as_str().ok_or_else(|| format!("'{key}' must be a string"))
}

fn expect_bool(val: &Value, key: &str) -> Result<(), String> {
    if val.as_bool().is_none() {
        return Err(format!("'{key}' must be a boolean"));
    }
    Ok(())
}

fn expect_enum(val: &Value, key: &str, allowed: &[&str]) -> Result<(), String> {
    let s = expect_str(val, key)?;
    if allowed.contains(&s) {
        Ok(())
    } else {
        Err(format!("'{key}' must be one of: {}", allowed.join(", ")))
    }
}

/// Strict integer check: rejects floats, booleans, and strings (no truncation).
fn expect_int_range(val: &Value, key: &str, min: u64, max: u64) -> Result<(), String> {
    let n = val
        .as_u64()
        .ok_or_else(|| format!("'{key}' must be an integer in {min}..={max}"))?;
    if (min..=max).contains(&n) {
        Ok(())
    } else {
        Err(format!("'{key}' must be an integer in {min}..={max}, got {n}"))
    }
}

fn validate_interface_name(val: &Value) -> Result<(), String> {
    let key = "interface-name";
    let s = expect_str(val, key)?;
    if s.is_empty() {
        return Err(format!("'{key}' must not be empty"));
    }
    if s.chars().count() > 128 {
        return Err(format!("'{key}' must be at most 128 characters"));
    }
    if s.contains('/') || s.contains('\\') || s.contains("..") {
        return Err(format!("'{key}' must not contain '/', '\\', or '..'"));
    }
    if s.chars().any(|c| c.is_control()) {
        return Err(format!("'{key}' must not contain control characters"));
    }
    Ok(())
}

fn validate_language(val: &Value) -> Result<(), String> {
    let key = "language";
    let s = expect_str(val, key)?;
    if s.is_empty() {
        return Err(format!("'{key}' must not be empty"));
    }
    if s.len() > 16 {
        return Err(format!("'{key}' must be at most 16 characters"));
    }
    if !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("'{key}' must be ASCII alphanumeric or '-'/'_' only"));
    }
    Ok(())
}

fn validate_start_page(val: &Value) -> Result<(), String> {
    let key = "start_page";
    let s = expect_str(val, key)?;
    if !s.starts_with('/') {
        return Err(format!("'{key}' must start with '/'"));
    }
    if s.len() > 128 {
        return Err(format!("'{key}' must be at most 128 characters"));
    }
    if s.contains("..") || s.contains('\\') {
        return Err(format!("'{key}' must not contain '..' or '\\'"));
    }
    if s.chars().any(|c| c.is_control()) {
        return Err(format!("'{key}' must not contain control characters"));
    }
    Ok(())
}

fn validate_home_cards(val: &Value) -> Result<(), String> {
    let key = "home_cards";
    if !val.is_object() {
        return Err(format!("'{key}' must be a JSON object"));
    }
    let len = serde_json::to_string(val)
        .map_err(|e| format!("'{key}' could not be serialized: {e}"))?
        .len();
    if len > 16_384 {
        return Err(format!("'{key}' serialized JSON must be at most 16384 bytes"));
    }
    Ok(())
}

/// Validates a Mihomo config patch against the true whitelist.
pub fn validate_clash_patch(patch: &Value) -> Result<(), String> {
    let obj = patch.as_object().ok_or_else(|| "patch must be an object".to_owned())?;
    if obj.is_empty() {
        return Err("patch must contain at least 1 key".to_owned());
    }
    for (key, val) in obj {
        validate_patch_key(key)?;
        match key.as_str() {
            "mode" => expect_enum(val, key, &["rule", "global", "direct"])?,
            "log-level" => expect_enum(val, key, &["silent", "error", "warning", "info", "debug"])?,
            "ipv6" | "unified-delay" | "tcp-concurrent" => expect_bool(val, key)?,
            "interface-name" => validate_interface_name(val)?,
            other => {
                return Err(format!(
                    "unknown key '{other}' for clash_patch_clash_config; allowed keys: mode, log-level, ipv6, unified-delay, tcp-concurrent, interface-name"
                ));
            }
        }
    }
    Ok(())
}

/// Validates a verge settings patch against the true whitelist.
pub fn validate_verge_patch(patch: &Value) -> Result<(), String> {
    let obj = patch.as_object().ok_or_else(|| "patch must be an object".to_owned())?;
    if obj.is_empty() {
        return Err("patch must contain at least 1 key".to_owned());
    }
    for (key, val) in obj {
        validate_patch_key(key)?;
        match key.as_str() {
            "app_log_level" => expect_enum(val, key, &["silent", "error", "warn", "info", "debug", "trace"])?,
            "app_log_max_size" => expect_int_range(val, key, 1, 1_048_576)?,
            "app_log_max_count" => expect_int_range(val, key, 1, 100)?,
            "language" => validate_language(val)?,
            "theme_mode" => expect_enum(val, key, &["light", "dark", "system"])?,
            "tray_event" => expect_enum(
                val,
                key,
                &["main_window", "tray_menu", "system_proxy", "tun_mode", "disable"],
            )?,
            "start_page" => validate_start_page(val)?,
            "traffic_graph"
            | "enable_memory_usage"
            | "enable_group_icon"
            | "pause_render_traffic_stats_on_blur"
            | "common_tray_icon"
            | "sysproxy_tray_icon"
            | "tun_tray_icon"
            | "collapse_navbar"
            | "tray_inline_outbound_modes"
            | "enable_silent_start"
            | "auto_close_connection"
            | "auto_check_update"
            | "enable_builtin_enhanced"
            | "enable_auto_light_weight_mode"
            | "enable_hover_jump_navigator" => expect_bool(val, key)?,
            "notice_position" => expect_enum(val, key, &["top-left", "top-right", "bottom-left", "bottom-right"])?,
            "proxy_group_tools_position" => expect_enum(val, key, &["top", "bottom"])?,
            "tray_proxy_groups_display_mode" => expect_enum(val, key, &["default", "inline", "disable"])?,
            "proxy_layout_column" => expect_int_range(val, key, 1, 5)?,
            "auto_log_clean" => expect_int_range(val, key, 0, 4)?,
            "auto_light_weight_minutes" => expect_int_range(val, key, 1, 1_440)?,
            "hover_jump_navigator_delay" => expect_int_range(val, key, 0, 10_000)?,
            "home_cards" => validate_home_cards(val)?,
            other => {
                return Err(format!(
                    "unknown key '{other}' for clash_patch_verge_settings; only regular UI/log preference keys are allowed"
                ));
            }
        }
    }
    Ok(())
}

fn unix_timestamp_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Prunes `<file_name>.bak.*` files in `dir`, keeping at most `max_keep` newest.
fn prune_backups(dir: &Path, file_name: &str, max_keep: usize) -> Result<()> {
    let prefix = format!("{file_name}.bak.");
    let mut backups: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(&prefix))
        })
        .collect();
    if backups.len() > max_keep {
        // Timestamps are fixed-width numeric, so lexicographic order is chronological.
        backups.sort();
        for old in backups.iter().take(backups.len() - max_keep) {
            let _ = fs::remove_file(old);
        }
    }
    Ok(())
}

/// Copies `target_path` to `<file_name>.bak.<timestamp>` in the same directory,
/// then prunes older backups so at most `max_keep` remain. Returns the backup
/// path, or `None` if the target does not exist or is not a regular file.
pub fn backup_file_with_retention(target_path: &Path, max_keep: usize) -> Result<Option<PathBuf>> {
    if !target_path.exists() || !target_path.is_file() {
        return Ok(None);
    }
    let file_name = target_path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("invalid target path: {:?}", target_path))?;
    let dir = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);

    let file_name_str = file_name.to_string_lossy();
    let base = format!("{file_name_str}.bak.{}", unix_timestamp_millis());
    let mut backup_path = dir.join(&base);
    // Guard against collisions when backups are created within the same millisecond.
    let mut suffix = 0u32;
    while backup_path.exists() {
        suffix += 1;
        backup_path = dir.join(format!("{base}.{suffix}"));
    }
    fs::copy(target_path, &backup_path)?;
    // Backups may contain secrets (e.g. proxy credentials); restrict them to
    // the owner on unix so the copy does not leak via default umask.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&backup_path, std::fs::Permissions::from_mode(0o600))?;
    }
    prune_backups(&dir, &file_name_str, max_keep)?;
    Ok(Some(backup_path))
}

/// Restores `target_path` from a previously created backup file.
pub fn restore_from_backup(backup_path: &Path, target_path: &Path) -> Result<()> {
    fs::copy(backup_path, target_path)?;
    Ok(())
}

fn backup_config_file(path: Option<PathBuf>) -> Result<Option<PathBuf>> {
    match path {
        Some(p) => backup_file_with_retention(&p, BACKUP_MAX_KEEP),
        None => Ok(None),
    }
}

fn restore_config_file(backup: &Path, path: Option<PathBuf>) {
    if let Some(target) = path {
        let _ = restore_from_backup(backup, &target);
    }
}

/// Applies a whitelisted Mihomo config patch with backup and rollback.
pub async fn patch_clash_config(args: Value) -> Result<Value, String> {
    let patch_val = args.get("patch").ok_or_else(|| "missing patch".to_owned())?;
    validate_clash_patch(patch_val)?;

    let mapping: Mapping = serde_json::from_value(patch_val.clone()).map_err(|e| e.to_string())?;
    // Fail hard if the safety backup cannot be created, so a failed patch is
    // always rollback-able.
    let backup = backup_config_file(dirs::clash_path().ok()).map_err(|e| format!("backup failed: {e:#}"))?;
    if let Err(e) = feat::patch_clash(&mapping).await {
        if let Some(path) = backup {
            restore_config_file(&path, dirs::clash_path().ok());
        }
        return Err(format!("{e:#}"));
    }
    Ok(json!({ "patched": true }))
}

/// Applies a whitelisted verge settings patch with backup and rollback.
pub async fn patch_verge_settings(args: Value) -> Result<Value, String> {
    let patch_val = args.get("patch").ok_or_else(|| "missing patch".to_owned())?;
    validate_verge_patch(patch_val)?;

    let verge_patch: crate::config::IVerge =
        serde_json::from_value(patch_val.clone()).map_err(|e| format!("invalid IVerge patch: {e}"))?;
    // Fail hard if the safety backup cannot be created, so a failed patch is
    // always rollback-able.
    let backup = backup_config_file(dirs::verge_path().ok()).map_err(|e| format!("backup failed: {e:#}"))?;
    if let Err(e) = feat::patch_verge(&verge_patch, false).await {
        if let Some(path) = backup {
            restore_config_file(&path, dirs::verge_path().ok());
        }
        return Err(format!("{e:#}"));
    }
    Ok(json!({ "patched": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_err(result: Result<(), String>, context: &str) {
        assert!(result.is_err(), "expected rejection for {context}, got Ok");
    }

    #[test]
    fn clash_patch_rejects_audit_bypass_keys() {
        for key in [
            "allow-lan",
            "external-controller",
            "external-controller-tls",
            "bind-address",
            "dns",
            "rules",
            "proxies",
            "tunnels",
            "listeners",
            "secret",
            "mixed-port",
            "tun",
            "Mode",
        ] {
            let patch = json!({ key: "value" });
            assert_err(validate_clash_patch(&patch), &format!("clash key '{key}'"));
        }
    }

    #[test]
    fn verge_patch_rejects_audit_bypass_keys() {
        for key in [
            "enable_tun_mode",
            "enable_system_proxy",
            "enable_auto_launch",
            "hotkeys",
            "startup_script",
            "webdav_url",
            "mcp_auth_mode",
            "theme_setting",
        ] {
            let patch = json!({ key: "value" });
            assert_err(validate_verge_patch(&patch), &format!("verge key '{key}'"));
        }
    }

    #[test]
    fn patch_rejects_path_traversal_and_indexing() {
        for key in ["../secret", "/etc/passwd", "proxies[0].password", "tun.enable"] {
            assert_err(
                validate_clash_patch(&json!({ key: "value" })),
                &format!("clash key '{key}'"),
            );
            assert_err(
                validate_verge_patch(&json!({ key: "value" })),
                &format!("verge key '{key}'"),
            );
        }
    }

    #[test]
    fn patch_rejects_empty_object_and_bad_keys() {
        assert_err(validate_clash_patch(&json!({})), "empty clash patch");
        assert_err(validate_verge_patch(&json!({})), "empty verge patch");
        assert_err(
            validate_clash_patch(&json!({ " mode": "rule" })),
            "key with leading whitespace",
        );
        assert_err(validate_clash_patch(&json!({ "": "rule" })), "empty key");
    }

    #[test]
    fn clash_patch_rejects_type_and_range_errors() {
        assert_err(validate_clash_patch(&json!({ "ipv6": "true" })), "ipv6 as string");
        assert_err(
            validate_clash_patch(&json!({ "mode": "invalid" })),
            "mode enum violation",
        );
        assert_err(
            validate_clash_patch(&json!({ "log-level": "verbose" })),
            "log-level enum violation",
        );
        assert_err(
            validate_clash_patch(&json!({ "interface-name": "" })),
            "empty interface-name",
        );
        assert_err(
            validate_clash_patch(&json!({ "interface-name": "../eth0" })),
            "interface-name with traversal",
        );
    }

    #[test]
    fn verge_patch_rejects_type_and_range_errors() {
        assert_err(
            validate_verge_patch(&json!({ "proxy_layout_column": 99 })),
            "proxy_layout_column out of range",
        );
        assert_err(
            validate_verge_patch(&json!({ "auto_log_clean": -1 })),
            "auto_log_clean negative",
        );
        assert_err(
            validate_verge_patch(&json!({ "app_log_max_size": 0 })),
            "app_log_max_size zero",
        );
        assert_err(
            validate_verge_patch(&json!({ "start_page": "http://evil.com" })),
            "start_page without leading slash",
        );
        assert_err(
            validate_verge_patch(&json!({ "app_log_max_count": 1.5 })),
            "app_log_max_count as float",
        );
    }

    #[test]
    fn valid_clash_patch_accepted() {
        let patch = json!({
            "mode": "rule",
            "log-level": "info",
            "ipv6": true,
            "unified-delay": false,
            "tcp-concurrent": true,
            "interface-name": "eth0"
        });
        assert!(validate_clash_patch(&patch).is_ok());
    }

    #[test]
    fn valid_verge_patch_accepted() {
        let patch = json!({
            "app_log_level": "info",
            "app_log_max_size": 1024,
            "app_log_max_count": 5,
            "language": "en-US",
            "theme_mode": "dark",
            "tray_event": "main_window",
            "start_page": "/",
            "traffic_graph": true,
            "enable_memory_usage": true,
            "enable_group_icon": false,
            "pause_render_traffic_stats_on_blur": false,
            "common_tray_icon": true,
            "sysproxy_tray_icon": true,
            "tun_tray_icon": false,
            "collapse_navbar": false,
            "notice_position": "top-right",
            "proxy_group_tools_position": "top",
            "tray_proxy_groups_display_mode": "default",
            "tray_inline_outbound_modes": true,
            "enable_silent_start": false,
            "auto_close_connection": true,
            "auto_check_update": true,
            "enable_builtin_enhanced": false,
            "proxy_layout_column": 3,
            "auto_log_clean": 2,
            "enable_auto_light_weight_mode": true,
            "auto_light_weight_minutes": 30,
            "enable_hover_jump_navigator": true,
            "hover_jump_navigator_delay": 500,
            "home_cards": { "proxy": true }
        });
        assert!(validate_verge_patch(&patch).is_ok());
    }

    #[test]
    fn backup_retention_and_restore() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "clash-verge-mcp-patch-test-{}-{}",
            std::process::id(),
            unix_timestamp_millis()
        ));
        fs::create_dir_all(&dir)?;
        let target = dir.join("config.yaml");
        fs::write(&target, b"original content")?;

        // Create more backups than the retention limit allows.
        let mut last_backup = None;
        for _ in 0..7 {
            last_backup = backup_file_with_retention(&target, 5)?;
        }
        let backup = last_backup.ok_or_else(|| anyhow::anyhow!("backup was not created"))?;

        // Backups must be owner-only on unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&backup)?.permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "backup should be 0600, got {:o}", mode & 0o777);
        }

        let remaining = fs::read_dir(&dir)?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("config.yaml.bak."))
            })
            .count();
        assert!(remaining <= 5, "expected at most 5 backups, found {remaining}");

        // Modify the target, then restore from the backup.
        fs::write(&target, b"modified content")?;
        restore_from_backup(&backup, &target)?;
        let restored = fs::read(&target)?;
        assert_eq!(restored, b"original content");

        fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
