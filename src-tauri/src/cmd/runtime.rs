use super::CmdResult;
use crate::{cmd::StringifyErr as _, config::Config, core::CoreManager, utils::yaml_emitter};
use anyhow::{Context as _, anyhow};
use smartstring::alias::String;
use std::collections::{HashMap, HashSet};

#[tauri::command]
#[specta::specta]
pub async fn get_runtime_config() -> CmdResult<Option<crate::ipc::YamlMapping>> {
    Ok(Config::runtime()
        .await
        .latest_arc()
        .config
        .clone()
        .map(crate::ipc::YamlMapping))
}

#[tauri::command]
#[specta::specta]
pub async fn get_runtime_yaml() -> CmdResult<std::string::String> {
    let runtime = Config::runtime().await;
    let runtime = runtime.latest_arc();

    let config = runtime.config.as_ref();
    config
        .ok_or_else(|| anyhow!("failed to parse config to yaml file"))
        .and_then(|config| yaml_emitter::to_mihomo_config_string(config).context("failed to convert config to yaml"))
        .stringify_err()
}

#[tauri::command]
#[specta::specta]
pub async fn get_runtime_logs() -> CmdResult<RuntimeLogs> {
    Ok(RuntimeLogs(Config::runtime().await.latest_arc().chain_logs.clone()))
}

#[derive(serde::Serialize, specta::Type)]
#[serde(transparent)]
pub struct RuntimeLogs(
    #[specta(type = HashMap<std::string::String, Vec<(std::string::String, std::string::String)>>)]
    HashMap<String, Vec<(String, String)>>,
);

#[tauri::command]
#[specta::specta]
pub fn take_discarded_keys_notice() -> Option<std::string::String> {
    crate::enhance::take_discarded_keys_notice().map(Into::into)
}

/// Drain pending corrupt-config notices so the frontend can prompt for recovery.
#[tauri::command]
#[specta::specta]
pub fn take_corrupt_config_notices() -> Vec<crate::config::CorruptConfigNotice> {
    crate::config::take_corrupt_config_notices()
}

/// Persist fresh defaults for corrupt or missing config files after the user
/// confirms recovery, then reload every config draft from disk.
#[tauri::command]
#[specta::specta]
pub async fn restore_default_corrupt_configs() -> CmdResult {
    use crate::utils::dirs;

    let clash_path = dirs::clash_path().stringify_err()?;
    let profiles_path = dirs::profiles_path().stringify_err()?;
    let verge_path = dirs::verge_path().stringify_err()?;

    restore_corrupt_configs_at(&clash_path, &profiles_path, &verge_path).await?;

    // Reload all drafts from disk so the runtime reflects the restored defaults.
    crate::feat::reload_configs_from_disk().await;
    Ok(())
}

/// Shared recovery path: clear every corrupt-load guard after the user
/// confirms, then write fresh defaults for missing or unreadable files only.
/// Healthy configs are left untouched. Parameterized by path so unit and
/// integration tests exercise the exact same recovery code.
pub(crate) async fn restore_corrupt_configs_at(
    clash_path: &std::path::Path,
    profiles_path: &std::path::Path,
    verge_path: &std::path::Path,
) -> CmdResult {
    use crate::config::{IClashTemp, IProfiles, IVerge};
    use crate::utils::help;

    // Clear all corrupt-load guards so the defaults may overwrite the
    // unreadable files after the user confirms recovery.
    IClashTemp::clear_clash_load_failed();
    IProfiles::reset_corrupt_profiles_flag();
    IVerge::clear_verge_load_failed();

    if !clash_path.exists() || help::read_yaml::<serde_yaml_ng::Mapping>(clash_path).await.is_err() {
        IClashTemp::template()
            .save_config_to(clash_path)
            .await
            .stringify_err()?;
    }

    if !profiles_path.exists() || help::read_yaml::<IProfiles>(profiles_path).await.is_err() {
        IProfiles::template()
            .save_file_to(profiles_path)
            .await
            .stringify_err()?;
    }

    if !verge_path.exists() || help::read_yaml::<IVerge>(verge_path).await.is_err() {
        IVerge::template().save_to_path(verge_path).await.stringify_err()?;
    }

    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_runtime_proxy_chain_config(
    proxy_chain_exit_node: std::string::String,
) -> CmdResult<std::string::String> {
    let runtime = Config::runtime().await;
    let runtime = runtime.latest_arc();

    let config = runtime
        .config
        .as_ref()
        .ok_or_else(|| anyhow!("failed to parse config to yaml file"))
        .stringify_err()?;

    if let Some(serde_yaml_ng::Value::Sequence(proxies)) = config.get("proxies") {
        let mut proxy_name = Some(proxy_chain_exit_node.as_str());
        let mut proxies_chain = Vec::new();
        let mut visited = HashSet::from([proxy_chain_exit_node.as_str()]);

        while let Some(current_name) = proxy_name
            && let Some(proxy) = proxies.iter().find(|proxy| {
                proxy.as_mapping().is_some_and(|proxy_map| {
                    proxy_map.get("name").and_then(|x| x.as_str()) == Some(current_name)
                        && proxy_map.get("dialer-proxy").is_some()
                })
            })
        {
            proxies_chain.push(proxy);
            let next_name = proxy.get("dialer-proxy").and_then(|x| x.as_str());
            if let Some(next_name) = next_name
                && !visited.insert(next_name)
            {
                return Err("circular dialer-proxy reference detected".into());
            }
            proxy_name = next_name;
        }

        if let Some(current_name) = proxy_name
            && let Some(entry_proxy) = proxies
                .iter()
                .find(|proxy| proxy.get("name").and_then(|x| x.as_str()) == Some(current_name))
            && !proxies_chain.is_empty()
        {
            proxies_chain.push(entry_proxy);
        }

        proxies_chain.reverse();

        let mut config: HashMap<String, Vec<&serde_yaml_ng::Value>> = HashMap::new();

        config.insert("proxies".into(), proxies_chain);

        yaml_emitter::to_mihomo_config_string(&config)
            .context("YAML generation failed")
            .stringify_err()
    } else {
        Err("failed to get proxies or proxy-groups".into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn update_proxy_chain_config_in_runtime(
    proxy_chain_config: Option<crate::ipc::YamlValue>,
) -> CmdResult<crate::core::validate::ValidationOutcome> {
    let proxy_chain_config = proxy_chain_config.map(|value| value.0);
    CoreManager::global()
        .update_runtime_config(|d| d.update_proxy_chain_config(proxy_chain_config))
        .await
        .stringify_err()
}

#[cfg(test)]
mod tests {
    use super::restore_corrupt_configs_at;
    use crate::config::{IClashTemp, IProfiles, IVerge};

    /// Serializes tests that touch the global load-failed AtomicBool flags so
    /// parallel tests never race on shared guard state.
    static RESTORE_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn restore_corrupt_configs_at_recovers_defaults() -> anyhow::Result<()> {
        let _guard = RESTORE_TEST_LOCK.lock().await;

        let dir = std::env::temp_dir().join(format!(
            "clash-verge-restore-test-{}-{}",
            std::process::id(),
            nanoid::nanoid!(8)
        ));
        std::fs::create_dir_all(&dir)?;

        let clash_path = dir.join("clash.yaml");
        let profiles_path = dir.join("profiles.yaml");
        let verge_path = dir.join("verge.yaml");

        let corrupt = "not: valid: yaml: [unclosed";
        std::fs::write(&clash_path, corrupt)?;
        std::fs::write(&verge_path, corrupt)?;

        // Simulate failed loads so the overwrite guards block direct saves.
        IClashTemp::set_clash_load_failed_for_test();
        IProfiles::set_profiles_load_failed_for_test();
        IVerge::set_verge_load_failed_for_test();

        // Direct saves must fail while the corrupt guards are active, and the
        // original corrupt bytes must remain intact on disk.
        assert!(IClashTemp::template().save_config_to(&clash_path).await.is_err());
        assert!(IVerge::template().save_to_path(&verge_path).await.is_err());
        assert_eq!(std::fs::read_to_string(&clash_path)?, corrupt);
        assert_eq!(std::fs::read_to_string(&verge_path)?, corrupt);

        // The shared recovery path must succeed on the temp paths.
        restore_corrupt_configs_at(&clash_path, &profiles_path, &verge_path)
            .await
            .map_err(|err| anyhow::anyhow!(err.detail))?;

        // Both files are now overwritten with valid default YAML.
        let clash_map: serde_yaml_ng::Mapping = crate::utils::help::read_yaml(&clash_path).await?;
        assert!(clash_map.contains_key("mixed-port"));
        let _profiles: IProfiles = crate::utils::help::read_yaml(&profiles_path).await?;
        let verge: IVerge = crate::utils::help::read_yaml(&verge_path).await?;
        assert!(verge.clash_core.is_some());

        // And all load-failed guards are cleared afterward.
        assert!(!IClashTemp::is_clash_load_failed());
        assert!(!IProfiles::is_profiles_load_failed());
        assert!(!IVerge::is_verge_load_failed());

        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
