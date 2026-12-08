use crate::config::{Config, IProfiles, IVerge, PrfSelected};
use crate::constants::files::DNS_CONFIG;
use crate::core::notify::{Refresh, announce};
use crate::core::{CoreManager, handle, tray::Tray};
use crate::feat;
use crate::utils::{dirs, help};
use anyhow::{Context as _, Result, bail};
use clash_verge_draft::DraftTransaction;
use parking_lot::Mutex;
use serde::Serialize;
use serde_yaml_ng::Mapping;
use smartstring::alias::String as SmartString;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;
use tauri_plugin_mihomo::models::ProxyType;

#[derive(Clone)]
pub struct TestSnapshot {
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub enable_system_proxy: Option<bool>,
    pub enable_tun_mode: Option<bool>,
    pub verge_mixed_port: Option<u16>,
    pub profile_dns_settings: std::collections::BTreeMap<SmartString, crate::config::dns::ProfileDnsSettings>,
    pub current_profile: Option<SmartString>,
    pub existing_profile_uids: HashSet<String>,
    pub profiles_snapshot: IProfiles,
    pub selected_nodes: Vec<PrfSelected>,
    pub clash_mapping: Mapping,
    pub dns_yaml: Option<String>,
    pub profile_files: HashMap<String, Option<String>>,
    pub proxy_chain_names: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotSummary {
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub current_profile: Option<String>,
    pub tracked_files: usize,
}

static SNAPSHOTS: LazyLock<Mutex<Vec<TestSnapshot>>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub fn has_active_snapshot() -> bool {
    !SNAPSHOTS.lock().is_empty()
}

pub fn is_protected_from_delete(uid: &str) -> bool {
    SNAPSHOTS.lock().iter().any(|s| s.existing_profile_uids.contains(uid))
}

pub fn record_cow_profile_file(rel_path: &str, original_content: Option<String>) {
    let mut guard = SNAPSHOTS.lock();
    for snap in guard.iter_mut() {
        snap.profile_files
            .entry(rel_path.to_owned())
            .or_insert_with(|| original_content.clone());
    }
}

fn extract_proxy_chain(runtime_cfg: Option<&Mapping>) -> Option<Vec<String>> {
    let proxies = runtime_cfg?.get("proxies")?.as_sequence()?;
    let mut next_map: HashMap<&str, &str> = HashMap::new();
    let mut has_incoming: HashSet<&str> = HashSet::new();

    for p in proxies {
        if let Some(m) = p.as_mapping()
            && let Some(name) = m.get("name").and_then(|v| v.as_str())
            && let Some(dialer) = m.get("dialer-proxy").and_then(|v| v.as_str())
        {
            next_map.insert(name, dialer);
            has_incoming.insert(dialer);
        }
    }
    if next_map.is_empty() {
        return None;
    }

    let exit_node = next_map
        .keys()
        .find(|name| !has_incoming.contains(*name))
        .copied()
        .or_else(|| next_map.keys().next().copied())?;

    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    let mut cursor = Some(exit_node);
    while let Some(curr) = cursor {
        if !visited.insert(curr) {
            break;
        }
        chain.push(curr.to_owned());
        cursor = next_map.get(curr).copied();
    }
    chain.reverse();
    Some(chain)
}

async fn read_opt_file(path: &PathBuf) -> Option<String> {
    tokio::fs::read_to_string(path).await.ok()
}

async fn capture_selected_nodes(profiles: &IProfiles) -> Vec<PrfSelected> {
    let mut selected = profiles
        .current
        .as_deref()
        .and_then(|uid| profiles.get_item(uid).ok())
        .and_then(|item| item.selected.clone())
        .unwrap_or_default();

    let mut seen: HashSet<String> = selected
        .iter()
        .filter_map(|s| s.name.as_ref().map(ToString::to_string))
        .collect();

    if let Ok(proxies) = handle::Handle::mihomo().get_proxies().await {
        for (name, proxy) in proxies.proxies {
            if proxy.proxy_type == ProxyType::Selector
                && let Some(now) = proxy.now
                && seen.insert(name.clone())
            {
                selected.push(PrfSelected {
                    name: Some(name.into()),
                    now: Some(now.into()),
                });
            }
        }
    }
    selected
}

pub async fn save_snapshot(label: Option<String>) -> Result<SnapshotSummary> {
    let verge = Config::verge().await.latest_arc();
    let clash = Config::clash().await.latest_arc();
    let profiles = Config::profiles().await.latest_arc();
    let runtime = Config::runtime().await.latest_arc();

    let id = format!("snap_{}", nanoid::nanoid!(8));
    let created_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let label = label.unwrap_or_else(|| "mcp-test".to_owned());

    let mut existing_uids = HashSet::new();
    let mut profile_files = HashMap::new();
    let profiles_dir = dirs::app_profiles_dir()?;

    if let Some(items) = profiles.items.as_ref() {
        for item in items {
            if let Some(uid) = item.uid.as_ref() {
                existing_uids.insert(uid.to_string());
            }
            if let Some(file) = item.file.as_ref()
                && IProfiles::validate_profile_file(file.as_str()).is_ok()
            {
                let content = read_opt_file(&profiles_dir.join(file.as_str())).await;
                profile_files.insert(file.to_string(), content);
            }
        }
    }

    let selected_nodes = capture_selected_nodes(&profiles).await;
    let dns_path = dirs::app_home_dir()?.join(DNS_CONFIG);
    let dns_yaml = read_opt_file(&dns_path).await;

    let snap = TestSnapshot {
        id: id.clone(),
        label: label.clone(),
        created_at: created_at.clone(),
        enable_system_proxy: verge.enable_system_proxy,
        enable_tun_mode: verge.enable_tun_mode,
        verge_mixed_port: verge.verge_mixed_port,
        profile_dns_settings: verge.profile_dns_settings.clone(),
        current_profile: profiles.current.clone(),
        existing_profile_uids: existing_uids,
        profiles_snapshot: (**profiles).clone(),
        selected_nodes,
        clash_mapping: clash.0.clone(),
        dns_yaml,
        profile_files,
        proxy_chain_names: extract_proxy_chain(runtime.config.as_ref()),
    };

    let summary = SnapshotSummary {
        id,
        label,
        created_at,
        current_profile: snap.current_profile.as_ref().map(ToString::to_string),
        tracked_files: snap.profile_files.len(),
    };

    let mut guard = SNAPSHOTS.lock();
    if guard.len() >= 10 {
        guard.remove(0);
    }
    guard.push(snap);
    drop(guard);
    Ok(summary)
}

pub fn list_snapshots() -> Vec<SnapshotSummary> {
    SNAPSHOTS
        .lock()
        .iter()
        .map(|s| SnapshotSummary {
            id: s.id.clone(),
            label: s.label.clone(),
            created_at: s.created_at.clone(),
            current_profile: s.current_profile.as_ref().map(ToString::to_string),
            tracked_files: s.profile_files.len(),
        })
        .collect()
}

pub fn delete_snapshot(snapshot_id: &str) -> Result<()> {
    let mut guard = SNAPSHOTS.lock();
    let before = guard.len();
    guard.retain(|s| s.id != snapshot_id);
    let removed = guard.len() != before;
    drop(guard);
    if !removed {
        bail!("snapshot not found: {snapshot_id}");
    }
    Ok(())
}

fn profiles_metadata_differs(a: &IProfiles, b: &IProfiles) -> bool {
    serde_json::to_value(a).ok() != serde_json::to_value(b).ok()
}

async fn restore_snapshot_files(snap: &TestSnapshot) -> Result<(bool, bool)> {
    let profiles_dir = dirs::app_profiles_dir()?;
    let mut files_restored = false;
    for (rel_path, orig_content) in &snap.profile_files {
        if IProfiles::validate_profile_file(rel_path).is_err() {
            continue;
        }
        let target = profiles_dir.join(rel_path);
        match orig_content {
            Some(content) => {
                help::save_yaml_str(&target, content).await?;
                files_restored = true;
            }
            None if target.exists() => {
                let _ = tokio::fs::remove_file(&target).await;
                files_restored = true;
            }
            None => {}
        }
    }

    let dns_path = dirs::app_home_dir()?.join(DNS_CONFIG);
    match &snap.dns_yaml {
        Some(content) => {
            help::save_yaml_str(&dns_path, content).await?;
            files_restored = true;
        }
        None if dns_path.exists() => {
            let _ = tokio::fs::remove_file(&dns_path).await;
            files_restored = true;
        }
        None => {}
    }

    let _profile_write = crate::config::profiles::PROFILE_WRITE_LOCK.lock().await;
    let profiles_draft = Config::profiles().await;
    let current_profiles = profiles_draft.latest_arc();
    let profiles_changed = profiles_metadata_differs(&current_profiles, &snap.profiles_snapshot);
    if profiles_changed {
        let restored_profiles = snap.profiles_snapshot.clone();
        profiles_draft
            .with_data_modify(|_| async move {
                restored_profiles.save_file().await?;
                Ok((restored_profiles, ()))
            })
            .await?;
    }

    Ok((files_restored, profiles_changed))
}

fn is_internal_clash_key(key: &str) -> bool {
    matches!(key, "secret" | "external-controller-pipe" | "external-controller-unix")
}

fn clash_mapping_differs(current: &Mapping, target: &Mapping) -> bool {
    for (k, v) in target {
        if k.as_str().is_some_and(is_internal_clash_key) {
            continue;
        }
        if current.get(k) != Some(v) {
            return true;
        }
    }
    for k in current.keys() {
        if k.as_str().is_some_and(is_internal_clash_key) {
            continue;
        }
        if !target.contains_key(k) {
            return true;
        }
    }
    false
}

async fn restore_clash_if_changed(snap: &TestSnapshot) -> Result<bool> {
    let current_clash = Config::clash().await.latest_arc();
    if !clash_mapping_differs(&current_clash.0, &snap.clash_mapping) {
        return Ok(false);
    }

    let mut restored_map = snap.clash_mapping.clone();
    for key in ["secret", "external-controller-pipe", "external-controller-unix"] {
        if let Some(val) = current_clash.0.get(key) {
            restored_map.insert(key.into(), val.clone());
        }
    }
    let controller_changed = current_clash.0.get("external-controller") != restored_map.get("external-controller");

    {
        let _config_write = Config::lock_config_write().await;
        let clash_draft = Config::clash().await;
        let tx = DraftTransaction::begin(vec![&clash_draft])?;
        clash_draft.edit_draft(|d| {
            d.0 = restored_map;
        });
        clash_draft.latest_arc().save_config().await?;
        tx.commit();
    }

    if controller_changed {
        CoreManager::global().restart_core().await?;
    } else {
        CoreManager::global().update_config_checked().await?;
    }
    announce(Refresh::Clash);
    Ok(true)
}

async fn restore_verge_if_changed(snap: &TestSnapshot, already_reloaded: bool) -> Result<()> {
    let current_verge = Config::verge().await.latest_arc();
    let dns_changed = serde_json::to_value(&current_verge.profile_dns_settings).ok()
        != serde_json::to_value(&snap.profile_dns_settings).ok();
    if dns_changed {
        let _config_write = Config::lock_config_write().await;
        let verge_draft = Config::verge().await;
        let tx = DraftTransaction::begin(vec![&verge_draft])?;
        verge_draft.edit_draft(|d| {
            d.profile_dns_settings = snap.profile_dns_settings.clone();
        });
        verge_draft.latest_arc().save_file().await?;
        tx.commit();
        if !already_reloaded {
            CoreManager::global().update_config_checked().await?;
            announce(Refresh::Clash);
        }
        announce(Refresh::Verge);
    }

    let latest_verge = Config::verge().await.latest_arc();
    let mut verge_patch = IVerge::default();
    if latest_verge.enable_system_proxy != snap.enable_system_proxy {
        verge_patch.enable_system_proxy = snap.enable_system_proxy;
    }
    if latest_verge.enable_tun_mode != snap.enable_tun_mode {
        verge_patch.enable_tun_mode = snap.enable_tun_mode;
    }
    if latest_verge.verge_mixed_port != snap.verge_mixed_port {
        verge_patch.verge_mixed_port = snap.verge_mixed_port;
    }
    if verge_patch.enable_system_proxy.is_some()
        || verge_patch.enable_tun_mode.is_some()
        || verge_patch.verge_mixed_port.is_some()
    {
        feat::patch_verge(&verge_patch, false).await?;
    }
    Ok(())
}

async fn restore_nodes_and_chain(snap: &TestSnapshot) -> Result<()> {
    crate::config::profiles::supersede_selected_activation();
    for sel in &snap.selected_nodes {
        if let (Some(group), Some(node)) = (sel.name.as_deref(), sel.now.as_deref()) {
            let _ = handle::Handle::mihomo().select_node_for_group(group, node).await;
            let _ = crate::config::profiles::record_selected_node(group, node).await;
        }
    }
    if !snap.selected_nodes.is_empty() {
        announce(Refresh::Proxies);
        let _ = Tray::global().update_menu().await;
    }

    let chain_val = snap.proxy_chain_names.as_ref().map(|names| {
        serde_yaml_ng::Value::Sequence(names.iter().map(|n| serde_yaml_ng::Value::String(n.clone())).collect())
    });
    let outcome = CoreManager::global()
        .update_runtime_config(|d| d.update_proxy_chain_config(chain_val))
        .await?;
    if !outcome.is_valid() {
        bail!("proxy chain restore failed: {outcome}");
    }
    Ok(())
}

pub async fn restore_snapshot(snapshot_id: Option<&str>) -> Result<SnapshotSummary> {
    let snap = {
        let guard = SNAPSHOTS.lock();
        if let Some(id) = snapshot_id {
            guard
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .with_context(|| format!("snapshot not found: {id}"))?
        } else {
            guard.last().cloned().context("no test snapshot available to restore")?
        }
    };

    let current_before = Config::profiles().await.latest_arc().current.clone();
    let (files_restored, profiles_changed) = Box::pin(restore_snapshot_files(&snap)).await?;

    let reloaded = if snap.current_profile != current_before || files_restored || profiles_changed {
        let outcome = Box::pin(CoreManager::global().update_config_forced()).await?;
        if !outcome.is_valid() {
            bail!("core reload after snapshot restore failed: {outcome}");
        }
        handle::Handle::refresh_clash();
        announce(Refresh::Profiles);
        true
    } else {
        false
    };

    let clash_reloaded = Box::pin(restore_clash_if_changed(&snap)).await?;
    Box::pin(restore_verge_if_changed(&snap, reloaded || clash_reloaded)).await?;
    Box::pin(restore_nodes_and_chain(&snap)).await?;

    Ok(SnapshotSummary {
        id: snap.id,
        label: snap.label,
        created_at: snap.created_at,
        current_profile: snap.current_profile.as_ref().map(ToString::to_string),
        tracked_files: snap.profile_files.len(),
    })
}
