use crate::config::Config;
use crate::{
    config::{
        DEFAULT_PAC, clamp_auto_backup_interval, clamp_auto_delay_interval, clamp_latency_timeout, clamp_log_max_count,
        clamp_log_max_size_kb, deserialize_encrypted, normalize_port, patch_opt_field, serialize_encrypted,
    },
    constants::network,
    utils::{dirs, help},
};
use anyhow::{Result, bail};
use clash_verge_logging::{Type, logging};
use log::LevelFilter;
use serde::{Deserialize, Serialize};
use smartstring::alias::String;
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Set when `verge.yaml` fails to parse, so `save_file()` refuses to silently
/// overwrite the unreadable on-disk file with in-memory defaults.
static VERGE_LOAD_FAILED: AtomicBool = AtomicBool::new(false);

/// Pure guard decision: block overwriting while the corrupt-load flag is set
/// and the file still exists on disk.
const fn corrupt_overwrite_guarded(load_failed: bool, path_exists: bool) -> bool {
    load_failed && path_exists
}

/// ### `verge.yaml` schema
#[derive(Default, Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(default)]
pub struct IVerge {
    /// silent | error | warn | info | debug | trace
    #[specta(type = Option<std::string::String>)]
    pub app_log_level: Option<String>,

    /// Maximum app log size in KiB.
    pub app_log_max_size: Option<u64>,

    pub app_log_max_count: Option<usize>,
    #[specta(type = Option<std::string::String>)]
    pub language: Option<String>,

    /// `light` or `dark` or `system`
    #[specta(type = Option<std::string::String>)]
    pub theme_mode: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub tray_event: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub env_type: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub start_page: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub startup_script: Option<String>,

    pub traffic_graph: Option<bool>,

    /// show memory info (only for Mihomo)
    pub enable_memory_usage: Option<bool>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_group_icon: Option<bool>,

    pub pause_render_traffic_stats_on_blur: Option<bool>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub common_tray_icon: Option<bool>,

    #[cfg(target_os = "macos")]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<std::string::String>)]
    pub tray_icon: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<std::string::String>)]
    pub menu_icon: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Vec<std::string::String>>)]
    pub menu_order: Option<Vec<String>>,

    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<std::string::String>)]
    pub proxy_group_tools_position: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<std::string::String>)]
    pub notice_position: Option<String>,

    pub collapse_navbar: Option<bool>,

    pub sysproxy_tray_icon: Option<bool>,

    pub tun_tray_icon: Option<bool>,

    pub enable_tun_mode: Option<bool>,

    pub enable_auto_launch: Option<bool>,

    pub enable_silent_start: Option<bool>,

    pub enable_system_proxy: Option<bool>,

    pub enable_proxy_guard: Option<bool>,

    pub enable_bypass_check: Option<bool>,

    /// Initial DNS override preference for profiles without a saved setting.
    pub enable_dns_settings: Option<bool>,

    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[specta(type = std::collections::BTreeMap<std::string::String, super::dns::ProfileDnsSettings>)]
    pub profile_dns_settings: std::collections::BTreeMap<String, super::dns::ProfileDnsSettings>,

    pub use_default_bypass: Option<bool>,
    #[specta(type = Option<std::string::String>)]
    pub system_proxy_bypass: Option<String>,

    pub proxy_guard_duration: Option<u64>,

    pub proxy_auto_config: Option<bool>,
    #[specta(type = Option<std::string::String>)]
    pub pac_file_content: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub proxy_host: Option<String>,

    pub theme_setting: Option<IVergeTheme>,
    #[specta(type = Option<Vec<std::string::String>>)]
    pub web_ui_list: Option<Vec<String>>,

    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<std::string::String>)]
    pub clash_core: Option<String>,

    /// format: {func},{key}
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<Vec<std::string::String>>)]
    pub hotkeys: Option<Vec<String>>,

    pub enable_global_hotkey: Option<bool>,

    #[specta(type = Option<crate::ipc::JsonValue>)]
    pub home_cards: Option<serde_json::Value>,

    pub auto_close_connection: Option<bool>,

    pub auto_check_update: Option<bool>,
    #[specta(type = Option<std::string::String>)]
    pub default_latency_test: Option<String>,

    pub default_latency_timeout: Option<i16>,

    pub enable_auto_delay_detection: Option<bool>,

    /// Interval (in minutes) for automatic current-node latency detection
    pub auto_delay_detection_interval_minutes: Option<u64>,

    pub enable_builtin_enhanced: Option<bool>,

    pub proxy_layout_column: Option<u8>,

    pub test_list: Option<Vec<IVergeTestItem>>,

    /// 0: never; 1: 1 day; 2: 7 days; 3: 30 days; 4: 90 days
    pub auto_log_clean: Option<i32>,

    pub enable_auto_backup_schedule: Option<bool>,

    /// Automatic backup interval in hours
    pub auto_backup_interval_hours: Option<u64>,

    pub auto_backup_on_change: Option<bool>,

    /// Verge port overrides for Clash listener ports
    #[cfg(not(target_os = "windows"))]
    pub verge_redir_port: Option<u16>,

    #[cfg(not(target_os = "windows"))]
    pub verge_redir_enabled: Option<bool>,

    #[cfg(target_os = "linux")]
    pub verge_tproxy_port: Option<u16>,

    #[cfg(target_os = "linux")]
    pub verge_tproxy_enabled: Option<bool>,

    pub verge_mixed_port: Option<u16>,

    pub verge_socks_port: Option<u16>,

    pub verge_socks_enabled: Option<bool>,

    pub verge_port: Option<u16>,

    pub verge_http_enabled: Option<bool>,

    #[serde(
        serialize_with = "serialize_encrypted",
        deserialize_with = "deserialize_encrypted",
        skip_serializing_if = "Option::is_none",
        default
    )]
    #[specta(type = Option<std::string::String>)]
    pub webdav_url: Option<String>,

    #[serde(
        serialize_with = "serialize_encrypted",
        deserialize_with = "deserialize_encrypted",
        skip_serializing_if = "Option::is_none",
        default
    )]
    #[specta(type = Option<std::string::String>)]
    pub webdav_username: Option<String>,

    #[serde(
        serialize_with = "serialize_encrypted",
        deserialize_with = "deserialize_encrypted",
        skip_serializing_if = "Option::is_none",
        default
    )]
    #[specta(type = Option<std::string::String>)]
    pub webdav_password: Option<String>,

    #[cfg(target_os = "macos")]
    pub enable_tray_speed: Option<bool>,

    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<std::string::String>)]
    pub tray_proxy_groups_display_mode: Option<String>,
    pub tray_inline_outbound_modes: Option<bool>,

    pub enable_auto_light_weight_mode: Option<bool>,

    /// Delay (in minutes) before entering lightweight mode automatically
    pub auto_light_weight_minutes: Option<u64>,

    pub enable_hover_jump_navigator: Option<bool>,

    /// Auto-scroll delay (in milliseconds) on the proxies page
    pub hover_jump_navigator_delay: Option<u64>,

    pub enable_external_controller: Option<bool>,

    /// Whether to enable the built-in MCP server (default false)
    pub enable_mcp_server: Option<bool>,

    /// MCP local listening port (default 28890, valid range 1024..=65535)
    pub mcp_port: Option<u16>,

    /// MCP authentication mode: "none" | "token"
    #[specta(type = Option<std::string::String>)]
    pub mcp_auth_mode: Option<String>,

    /// Whether to allow high-risk MCP operations (JS script edit, remote import, private probe, local backup)
    pub mcp_allow_high_risk: Option<bool>,

    /// Whether to write token into mcp-instance.json for clash-verge-mcp Bridge auto-discovery
    pub enable_mcp_bridge_discovery: Option<bool>,
}

#[derive(Default, Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(default)]
pub struct IVergeTestItem {
    #[specta(type = Option<std::string::String>)]
    pub uid: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub name: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub icon: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub url: Option<String>,
}

#[derive(Default, Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(default)]
pub struct IVergeTheme {
    #[specta(type = Option<std::string::String>)]
    pub primary_color: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub secondary_color: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub primary_text: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub secondary_text: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub info_color: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub error_color: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub warning_color: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub success_color: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub font_family: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub css_injection: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub background_image: Option<String>,
    #[specta(type = Option<std::string::String>)]
    pub background_blend_mode: Option<String>,
    pub background_opacity: Option<f64>,
}

impl IVerge {
    pub const VALID_CLASH_CORES: &'static [&'static str] = &["verge-mihomo", "verge-mihomo-alpha"];

    pub async fn validate_and_fix_config() -> Result<()> {
        let config_path = dirs::verge_path()?;
        let mut read_failed = false;
        let mut config = match help::read_yaml::<Self>(&config_path).await {
            Ok(config) => config,
            Err(err) => {
                read_failed = true;
                if config_path.exists() {
                    // Preserve the corrupt bytes and queue a notice; the
                    // template stays in memory until the user explicitly
                    // recovers, so the corrupt file is never overwritten here.
                    let backup = super::backup_corrupt_config_file(&config_path).ok().flatten();
                    super::record_corrupt_config_notice(
                        config_path.display().to_string(),
                        backup.map(|p| p.display().to_string()).unwrap_or_default(),
                        err.to_string(),
                    );
                }
                Self::template()
            }
        };

        let mut needs_fix = false;

        if let Some(ref core) = config.clash_core {
            let core_str = core.trim();
            if core_str.is_empty() || !Self::VALID_CLASH_CORES.contains(&core_str) {
                logging!(
                    warn,
                    Type::Config,
                    "Invalid clash_core '{}' found on startup; resetting to 'verge-mihomo'",
                    core
                );
                config.clash_core = Some("verge-mihomo".into());
                needs_fix = true;
            }
        } else {
            logging!(
                info,
                Type::Config,
                "No clash_core configured on startup; setting default 'verge-mihomo'"
            );
            config.clash_core = Some("verge-mihomo".into());
            needs_fix = true;
        }

        if read_failed {
            // Do not persist the in-memory template over the unreadable file;
            // the user decides whether to restore defaults explicitly.
            logging!(
                info,
                Type::Config,
                "verge.yaml is unreadable; keeping the in-memory template until the user restores defaults"
            );
        } else if needs_fix {
            logging!(debug, Type::Config, "Saving repaired verge configuration...");
            help::save_yaml(&config_path, &config, Some("# Clash Verge Config")).await?;
            logging!(
                info,
                Type::Config,
                "Configuration repaired; reloading in-memory verge config"
            );

            Self::reload_config_after_fix(config).await;
        } else {
            logging!(
                debug,
                Type::Config,
                "Verified clash_core configuration: {:?}",
                config.clash_core
            );
        }

        Ok(())
    }

    async fn reload_config_after_fix(updated_config: Self) {
        logging!(
            info,
            Type::Config,
            "Updated in-memory verge config with clash_core: {:?}",
            &updated_config.clash_core
        );

        let config_draft = Config::verge().await;
        config_draft.edit_draft(|d| {
            *d = updated_config;
        });
        config_draft.apply();
    }

    pub fn get_valid_clash_core(&self) -> String {
        self.clash_core
            .as_deref()
            .map(str::trim)
            .filter(|core| Self::VALID_CLASH_CORES.contains(core))
            .map(String::from)
            .unwrap_or_else(|| "verge-mihomo".into())
    }

    pub async fn new() -> Self {
        match dirs::verge_path() {
            Ok(path) => match help::read_yaml::<Self>(&path).await {
                Ok(mut config) => {
                    // A clean parse clears the corrupt-load guard so the next
                    // `save_file()` may write.
                    VERGE_LOAD_FAILED.store(false, Ordering::Release);
                    if let Some(start_page) = config.start_page.clone()
                        && start_page == "/home"
                    {
                        config.start_page = Some(String::from("/"));
                    }
                    config
                }
                Err(err) => {
                    if path.exists() {
                        // Preserve the corrupt bytes and queue a notice for the
                        // frontend recovery prompt; defaults stay in memory only
                        // and the overwrite guard blocks `save_file()` until the
                        // user explicitly recovers.
                        VERGE_LOAD_FAILED.store(true, Ordering::Release);
                        let backup = super::backup_corrupt_config_file(&path).ok().flatten();
                        super::record_corrupt_config_notice(
                            path.display().to_string(),
                            backup.map(|p| p.display().to_string()).unwrap_or_default(),
                            err.to_string(),
                        );
                    }
                    logging!(error, Type::Config, "failed to read verge config: {err:#}");
                    Self::template()
                }
            },
            Err(err) => {
                logging!(error, Type::Config, "failed to get verge config path: {err:#}");
                Self::template()
            }
        }
    }

    pub fn template() -> Self {
        Self {
            app_log_max_size: Some(128),
            app_log_max_count: Some(8),
            clash_core: Some("verge-mihomo".into()),
            language: Some(clash_verge_i18n::system_language().into()),
            theme_mode: Some("system".into()),
            #[cfg(not(target_os = "windows"))]
            env_type: Some("bash".into()),
            #[cfg(target_os = "windows")]
            env_type: Some("powershell".into()),
            start_page: Some("/".into()),
            traffic_graph: Some(true),
            enable_memory_usage: Some(true),
            enable_group_icon: Some(true),
            pause_render_traffic_stats_on_blur: Some(true),
            #[cfg(target_os = "macos")]
            tray_icon: Some("monochrome".into()),
            menu_icon: Some("monochrome".into()),
            notice_position: Some("top-right".into()),
            collapse_navbar: Some(false),
            common_tray_icon: Some(false),
            sysproxy_tray_icon: Some(false),
            tun_tray_icon: Some(false),
            enable_auto_launch: Some(false),
            enable_silent_start: Some(false),
            enable_hover_jump_navigator: Some(true),
            hover_jump_navigator_delay: Some(280),
            enable_system_proxy: Some(false),
            proxy_auto_config: Some(false),
            pac_file_content: Some(DEFAULT_PAC.into()),
            proxy_host: Some("127.0.0.1".into()),
            #[cfg(not(target_os = "windows"))]
            verge_redir_port: Some(7895),
            #[cfg(not(target_os = "windows"))]
            verge_redir_enabled: Some(false),
            #[cfg(target_os = "linux")]
            verge_tproxy_port: Some(7896),
            #[cfg(target_os = "linux")]
            verge_tproxy_enabled: Some(false),
            verge_mixed_port: Some(network::ports::DEFAULT_MIXED),
            verge_socks_port: Some(7898),
            verge_socks_enabled: Some(false),
            verge_port: Some(7899),
            verge_http_enabled: Some(false),
            enable_proxy_guard: Some(false),
            enable_bypass_check: Some(true),
            use_default_bypass: Some(true),
            proxy_guard_duration: Some(30),
            auto_close_connection: Some(true),
            auto_check_update: Some(true),
            enable_builtin_enhanced: Some(true),
            auto_log_clean: Some(2), // 1: 1 day, 2: 7 days, 3: 30 days, 4: 90 days
            enable_auto_backup_schedule: Some(false),
            auto_backup_interval_hours: Some(24),
            auto_backup_on_change: Some(true),
            webdav_url: None,
            webdav_username: None,
            webdav_password: None,
            #[cfg(target_os = "macos")]
            enable_tray_speed: Some(false),
            tray_proxy_groups_display_mode: Some("default".into()),
            tray_inline_outbound_modes: Some(false),
            enable_global_hotkey: Some(true),
            enable_auto_light_weight_mode: Some(false),
            auto_light_weight_minutes: Some(10),
            enable_dns_settings: Some(false),
            home_cards: None,
            enable_external_controller: Some(false),
            enable_mcp_server: Some(false),
            mcp_port: Some(28890),
            mcp_auth_mode: Some("token".into()),
            mcp_allow_high_risk: Some(false),
            enable_mcp_bridge_discovery: Some(false),
            ..Self::default()
        }
    }

    pub async fn save_file(&self) -> Result<()> {
        self.save_to_path(&dirs::verge_path()?).await
    }

    /// Write the config to an explicit path, honoring the corrupt-load guard.
    /// While the load-failed flag is set, never overwrite the unreadable file;
    /// recovery must go through `clear_verge_load_failed()` (or the
    /// default-restore recovery command) after the user explicitly confirms.
    pub async fn save_to_path(&self, path: &Path) -> Result<()> {
        let path_exists = path.exists();
        if corrupt_overwrite_guarded(VERGE_LOAD_FAILED.load(Ordering::Acquire), path_exists) {
            bail!("refusing to overwrite unreadable verge.yaml; confirm recovery first via clear_verge_load_failed()");
        }
        help::save_yaml(path, self, Some("# Clash Verge Config")).await?;
        VERGE_LOAD_FAILED.store(false, Ordering::Release);
        Ok(())
    }

    /// Explicitly clear the corrupt-load guard so the next `save_file()` may
    /// write. Called by the user-triggered recovery command after the user
    /// confirms replacing or resetting the corrupt `verge.yaml`.
    pub fn clear_verge_load_failed() {
        VERGE_LOAD_FAILED.store(false, Ordering::Release);
    }

    /// Test-only: simulate a failed verge config load by setting the guard flag.
    #[cfg(test)]
    pub(crate) fn set_verge_load_failed_for_test() {
        VERGE_LOAD_FAILED.store(true, Ordering::Release);
    }

    /// Test-only: inspect the corrupt-load guard state.
    #[cfg(test)]
    pub(crate) fn is_verge_load_failed() -> bool {
        VERGE_LOAD_FAILED.load(Ordering::Acquire)
    }

    #[allow(clippy::cognitive_complexity)]
    pub fn patch_config(&mut self, patch: &Self) {
        patch_opt_field!(self, patch, app_log_level);
        patch_opt_field!(self, patch, app_log_max_size);
        patch_opt_field!(self, patch, app_log_max_count);

        patch_opt_field!(self, patch, language);
        patch_opt_field!(self, patch, theme_mode);
        patch_opt_field!(self, patch, tray_event);
        patch_opt_field!(self, patch, env_type);
        patch_opt_field!(self, patch, start_page);
        patch_opt_field!(self, patch, startup_script);
        patch_opt_field!(self, patch, traffic_graph);
        patch_opt_field!(self, patch, enable_memory_usage);
        patch_opt_field!(self, patch, enable_group_icon);
        patch_opt_field!(self, patch, pause_render_traffic_stats_on_blur);
        #[cfg(target_os = "macos")]
        patch_opt_field!(self, patch, tray_icon);
        patch_opt_field!(self, patch, menu_icon);
        patch_opt_field!(self, patch, menu_order);
        patch_opt_field!(self, patch, proxy_group_tools_position);
        patch_opt_field!(self, patch, notice_position);
        patch_opt_field!(self, patch, collapse_navbar);
        patch_opt_field!(self, patch, common_tray_icon);
        patch_opt_field!(self, patch, sysproxy_tray_icon);
        patch_opt_field!(self, patch, tun_tray_icon);

        patch_opt_field!(self, patch, enable_tun_mode);
        patch_opt_field!(self, patch, enable_auto_launch);
        patch_opt_field!(self, patch, enable_silent_start);
        patch_opt_field!(self, patch, enable_hover_jump_navigator);
        patch_opt_field!(self, patch, hover_jump_navigator_delay);
        #[cfg(not(target_os = "windows"))]
        patch_opt_field!(self, patch, verge_redir_port);
        #[cfg(not(target_os = "windows"))]
        patch_opt_field!(self, patch, verge_redir_enabled);
        #[cfg(target_os = "linux")]
        patch_opt_field!(self, patch, verge_tproxy_port);
        #[cfg(target_os = "linux")]
        patch_opt_field!(self, patch, verge_tproxy_enabled);
        patch_opt_field!(self, patch, verge_mixed_port);
        patch_opt_field!(self, patch, verge_socks_port);
        patch_opt_field!(self, patch, verge_socks_enabled);
        patch_opt_field!(self, patch, verge_port);
        patch_opt_field!(self, patch, verge_http_enabled);
        patch_opt_field!(self, patch, enable_system_proxy);
        patch_opt_field!(self, patch, enable_proxy_guard);
        patch_opt_field!(self, patch, enable_bypass_check);
        patch_opt_field!(self, patch, use_default_bypass);
        patch_opt_field!(self, patch, system_proxy_bypass);
        patch_opt_field!(self, patch, proxy_guard_duration);
        patch_opt_field!(self, patch, proxy_auto_config);
        patch_opt_field!(self, patch, pac_file_content);
        patch_opt_field!(self, patch, proxy_host);
        patch_opt_field!(self, patch, theme_setting);
        patch_opt_field!(self, patch, web_ui_list);
        if let Some(core) = patch.clash_core.as_deref().map(str::trim)
            && Self::VALID_CLASH_CORES.contains(&core)
        {
            self.clash_core = Some(core.into());
        }
        patch_opt_field!(self, patch, hotkeys);
        patch_opt_field!(self, patch, enable_global_hotkey);

        patch_opt_field!(self, patch, auto_close_connection);
        patch_opt_field!(self, patch, auto_check_update);
        patch_opt_field!(self, patch, default_latency_test);
        patch_opt_field!(self, patch, default_latency_timeout);
        patch_opt_field!(self, patch, enable_auto_delay_detection);
        patch_opt_field!(self, patch, auto_delay_detection_interval_minutes);
        patch_opt_field!(self, patch, enable_builtin_enhanced);
        patch_opt_field!(self, patch, proxy_layout_column);
        patch_opt_field!(self, patch, test_list);
        patch_opt_field!(self, patch, auto_log_clean);
        patch_opt_field!(self, patch, enable_auto_backup_schedule);
        patch_opt_field!(self, patch, auto_backup_interval_hours);
        patch_opt_field!(self, patch, auto_backup_on_change);

        let origin_changed = patch.webdav_url.as_ref().is_some_and(|next| {
            let prev = self.webdav_url.as_deref().map(str::trim).unwrap_or_default();
            let next_trimmed = next.trim();
            match (tauri::Url::parse(prev), tauri::Url::parse(next_trimmed)) {
                (Ok(a), Ok(b)) => {
                    !a.scheme().eq_ignore_ascii_case(b.scheme())
                        || a.host_str().map(str::to_ascii_lowercase) != b.host_str().map(str::to_ascii_lowercase)
                        || a.port_or_known_default() != b.port_or_known_default()
                }
                _ => prev != next_trimmed,
            }
        });
        patch_opt_field!(self, patch, webdav_url);
        if origin_changed && patch.webdav_username.is_none() && patch.webdav_password.is_none() {
            self.webdav_username = None;
            self.webdav_password = None;
        }
        patch_opt_field!(self, patch, webdav_username);
        patch_opt_field!(self, patch, webdav_password);
        #[cfg(target_os = "macos")]
        patch_opt_field!(self, patch, enable_tray_speed);
        patch_opt_field!(self, patch, tray_proxy_groups_display_mode);
        patch_opt_field!(self, patch, tray_inline_outbound_modes);
        patch_opt_field!(self, patch, enable_auto_light_weight_mode);
        patch_opt_field!(self, patch, auto_light_weight_minutes);
        patch_opt_field!(self, patch, enable_dns_settings);
        patch_opt_field!(self, patch, home_cards);
        patch_opt_field!(self, patch, enable_external_controller);
        patch_opt_field!(self, patch, enable_mcp_server);
        patch_opt_field!(self, patch, mcp_port);
        if let Some(raw_mode) = patch.mcp_auth_mode.as_deref() {
            let mode = raw_mode.trim();
            if matches!(mode, "token" | "none") {
                self.mcp_auth_mode = Some(mode.into());
            } else {
                logging!(
                    warn,
                    Type::Config,
                    "Ignoring invalid mcp_auth_mode '{raw_mode}'; expected 'token' or 'none'"
                );
            }
        }
        patch_opt_field!(self, patch, mcp_allow_high_risk);
        patch_opt_field!(self, patch, enable_mcp_bridge_discovery);

        // Keep numeric settings within sane bounds after patching. `mcp_port`
        // is intentionally left untouched here: `mcp::prepare_reconcile`
        // validates it and rejects invalid ports instead.
        if let Some(size) = self.app_log_max_size {
            self.app_log_max_size = Some(clamp_log_max_size_kb(size));
        }
        if let Some(count) = self.app_log_max_count {
            self.app_log_max_count = Some(clamp_log_max_count(count));
        }
        if let Some(timeout) = self.default_latency_timeout {
            self.default_latency_timeout = Some(clamp_latency_timeout(timeout));
        }
        if let Some(interval) = self.auto_delay_detection_interval_minutes {
            self.auto_delay_detection_interval_minutes = Some(clamp_auto_delay_interval(interval));
        }
        if let Some(interval) = self.auto_backup_interval_hours {
            self.auto_backup_interval_hours = Some(clamp_auto_backup_interval(interval));
        }
        #[cfg(not(target_os = "windows"))]
        if let Some(port) = self.verge_redir_port {
            self.verge_redir_port = Some(normalize_port(port, network::ports::DEFAULT_REDIR, "redir"));
        }
        #[cfg(target_os = "linux")]
        if let Some(port) = self.verge_tproxy_port {
            self.verge_tproxy_port = Some(normalize_port(port, network::ports::DEFAULT_TPROXY, "tproxy"));
        }
        if let Some(port) = self.verge_mixed_port {
            self.verge_mixed_port = Some(normalize_port(port, network::ports::DEFAULT_MIXED, "mixed"));
        }
        if let Some(port) = self.verge_socks_port {
            self.verge_socks_port = Some(normalize_port(port, network::ports::DEFAULT_SOCKS, "socks"));
        }
        if let Some(port) = self.verge_port {
            self.verge_port = Some(normalize_port(port, network::ports::DEFAULT_HTTP, "http"));
        }
    }

    pub fn get_log_level(&self) -> LevelFilter {
        if let Some(level) = self.app_log_level.as_ref() {
            match level.to_lowercase().as_str() {
                "silent" => LevelFilter::Off,
                "error" => LevelFilter::Error,
                "warn" => LevelFilter::Warn,
                "info" => LevelFilter::Info,
                "debug" => LevelFilter::Debug,
                "trace" => LevelFilter::Trace,
                _ => LevelFilter::Info,
            }
        } else {
            LevelFilter::Info
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{IVerge, corrupt_overwrite_guarded};

    #[test]
    fn guard_blocks_when_load_failed_and_file_exists() {
        assert!(corrupt_overwrite_guarded(true, true));
    }

    #[test]
    fn guard_allows_when_load_succeeded() {
        assert!(!corrupt_overwrite_guarded(false, true));
        assert!(!corrupt_overwrite_guarded(false, false));
    }

    #[test]
    fn guard_allows_when_file_missing_even_if_load_failed() {
        // A missing file means the user removed the corrupt config, so an
        // overwrite is a fresh write rather than a silent replacement.
        assert!(!corrupt_overwrite_guarded(true, false));
    }

    #[test]
    fn patch_config_validates_mcp_auth_mode() {
        let mut cfg = IVerge {
            mcp_auth_mode: Some("token".into()),
            ..IVerge::default()
        };

        cfg.patch_config(&IVerge {
            mcp_auth_mode: Some("invalid".into()),
            ..IVerge::default()
        });
        assert_eq!(cfg.mcp_auth_mode.as_deref(), Some("token"));

        cfg.patch_config(&IVerge {
            mcp_auth_mode: Some(" none ".into()),
            ..IVerge::default()
        });
        assert_eq!(cfg.mcp_auth_mode.as_deref(), Some("none"));

        cfg.patch_config(&IVerge {
            mcp_auth_mode: Some("token".into()),
            ..IVerge::default()
        });
        assert_eq!(cfg.mcp_auth_mode.as_deref(), Some("token"));
    }
}
