use crate::constants::{network, tun as tun_const};
use crate::utils::dirs::{path_to_str, sidecar_ipc_path};
use crate::utils::{dirs, help};
use anyhow::{Result, bail};
use clash_verge_logging::{Type, logging};
use serde::{Deserialize, Serialize};
use serde_yaml_ng::{Mapping, Value};
use std::{
    borrow::Cow,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    str::FromStr as _,
    sync::atomic::{AtomicBool, Ordering},
};

/// Set when `clash.yaml` fails to parse, so `save_config()` refuses to
/// silently overwrite the unreadable on-disk file with the in-memory template.
static CLASH_LOAD_FAILED: AtomicBool = AtomicBool::new(false);

/// Pure guard decision: block overwriting while the corrupt-load flag is set
/// and the file still exists on disk.
const fn corrupt_overwrite_guarded(load_failed: bool, path_exists: bool) -> bool {
    load_failed && path_exists
}

#[derive(Default, Debug, Clone)]
pub struct IClashTemp(pub Mapping);

impl IClashTemp {
    pub async fn new() -> Self {
        let clash_path_result = dirs::clash_path();
        let map_result = if let Ok(path) = &clash_path_result {
            help::read_mapping(path).await
        } else {
            Err(anyhow::anyhow!("Failed to get clash path"))
        };

        match map_result {
            Ok(mut map) => {
                // A clean parse clears the corrupt-load guard so the next
                // `save_config()` may write.
                CLASH_LOAD_FAILED.store(false, Ordering::Release);
                let template_map = Self::template().0;
                for (key, value) in template_map.into_iter() {
                    if !map.contains_key(&key) {
                        map.insert(key, value);
                    }
                }

                // 确保 secret 字段存在且不为空
                if let Some(val) = map.get_mut("secret")
                    && let Value::String(s) = val
                    && s.is_empty()
                {
                    *s = Self::generate_default_secret();
                }

                Self(Self::guard(map))
            }
            Err(err) => {
                if let Ok(path) = &clash_path_result
                    && path.exists()
                {
                    // Preserve the corrupt bytes and queue a notice for the
                    // frontend recovery prompt; the template is in-memory only
                    // and the overwrite guard blocks `save_config()` until the
                    // user explicitly recovers.
                    CLASH_LOAD_FAILED.store(true, Ordering::Release);
                    let backup = crate::config::backup_corrupt_config_file(path).ok().flatten();
                    crate::config::record_corrupt_config_notice(
                        path.display().to_string(),
                        backup.map(|p| p.display().to_string()).unwrap_or_default(),
                        err.to_string(),
                    );
                }
                logging!(
                    error,
                    Type::Config,
                    "failed to load clash config, using template: {err:#}"
                );
                Self::template()
            }
        }
    }

    fn generate_default_secret() -> String {
        let mut bytes = [0_u8; 16];
        if getrandom::fill(&mut bytes).is_ok() {
            return bytes.iter().map(|b| format!("{b:02x}")).collect();
        }
        nanoid::nanoid!(24)
    }

    pub fn template() -> Self {
        let mut map = Mapping::new();
        let mut tun_config = Mapping::new();
        let mut cors_map = Mapping::new();

        tun_config.insert("enable".into(), false.into());
        tun_config.insert("stack".into(), tun_const::DEFAULT_STACK.into());
        tun_config.insert("auto-route".into(), true.into());
        tun_config.insert("strict-route".into(), true.into());
        tun_config.insert("auto-detect-interface".into(), true.into());
        tun_config.insert("dns-hijack".into(), tun_const::DNS_HIJACK.into());

        #[cfg(not(target_os = "windows"))]
        map.insert("redir-port".into(), network::ports::DEFAULT_REDIR.into());
        #[cfg(target_os = "linux")]
        map.insert("tproxy-port".into(), network::ports::DEFAULT_TPROXY.into());

        map.insert("mixed-port".into(), network::ports::DEFAULT_MIXED.into());
        map.insert("socks-port".into(), network::ports::DEFAULT_SOCKS.into());
        map.insert("port".into(), network::ports::DEFAULT_HTTP.into());
        map.insert("log-level".into(), "info".into());
        map.insert("allow-lan".into(), false.into());
        map.insert("ipv6".into(), true.into());
        map.insert("mode".into(), "rule".into());
        map.insert(
            "external-controller".into(),
            network::DEFAULT_EXTERNAL_CONTROLLER.into(),
        );
        #[cfg(unix)]
        map.insert(
            "external-controller-unix".into(),
            Self::guard_external_controller_ipc().into(),
        );
        #[cfg(windows)]
        map.insert(
            "external-controller-pipe".into(),
            Self::guard_external_controller_ipc().into(),
        );
        map.insert("tun".into(), tun_config.into());
        cors_map.insert("allow-private-network".into(), true.into());
        cors_map.insert(
            "allow-origins".into(),
            vec![
                "tauri://localhost",
                "http://tauri.localhost",
                // Only enable this in dev mode
                #[cfg(feature = "verge-dev")]
                "http://localhost:3000",
                "https://yacd.metacubex.one",
                "https://metacubex.github.io",
                "https://board.zash.run.place",
            ]
            .into(),
        );
        map.insert("secret".into(), Self::generate_default_secret().into());
        map.insert("external-controller-cors".into(), cors_map.into());
        map.insert("unified-delay".into(), true.into());
        Self(map)
    }

    fn guard(mut config: Mapping) -> Mapping {
        #[cfg(not(target_os = "windows"))]
        let redir_port = Self::guard_redir_port(&config);
        #[cfg(target_os = "linux")]
        let tproxy_port = Self::guard_tproxy_port(&config);
        let mixed_port = Self::guard_mixed_port(&config);
        let socks_port = Self::guard_socks_port(&config);
        let port = Self::guard_port(&config);
        let ctrl = Self::guard_server_ctrl(&config);
        #[cfg(unix)]
        let external_controller_unix = Self::guard_external_controller_ipc();
        #[cfg(windows)]
        let external_controller_pipe = Self::guard_external_controller_ipc();

        #[cfg(not(target_os = "windows"))]
        config.insert("redir-port".into(), redir_port.into());
        #[cfg(target_os = "linux")]
        config.insert("tproxy-port".into(), tproxy_port.into());
        config.insert("mixed-port".into(), mixed_port.into());
        config.insert("socks-port".into(), socks_port.into());
        config.insert("port".into(), port.into());
        config.insert("external-controller".into(), ctrl.into());

        #[cfg(unix)]
        config.insert("external-controller-unix".into(), external_controller_unix.into());
        #[cfg(windows)]
        config.insert("external-controller-pipe".into(), external_controller_pipe.into());
        config
    }

    pub fn patch_config(&mut self, patch: &Mapping) {
        for (key, value) in patch.iter() {
            if key.as_str() == Some("tun")
                && let Some(Value::Mapping(existing_tun)) = self.0.get_mut(key)
                && let Some(patch_tun) = value.as_mapping()
            {
                for (tun_key, tun_val) in patch_tun.iter() {
                    existing_tun.insert(tun_key.to_owned(), tun_val.to_owned());
                }
                continue;
            }
            self.0.insert(key.to_owned(), value.to_owned());
        }
    }

    pub async fn save_config(&self) -> Result<()> {
        self.save_config_to(&dirs::clash_path()?).await
    }

    /// Write the template to an explicit path, honoring the corrupt-load guard.
    /// While the load-failed flag is set, never overwrite the unreadable file;
    /// recovery must go through `clear_clash_load_failed()` (or the
    /// default-restore recovery command) after the user explicitly confirms.
    pub async fn save_config_to(&self, path: &Path) -> Result<()> {
        let path_exists = path.exists();
        if corrupt_overwrite_guarded(CLASH_LOAD_FAILED.load(Ordering::Acquire), path_exists) {
            bail!(
                "refusing to overwrite unreadable clash config; confirm recovery first via clear_clash_load_failed()"
            );
        }
        help::save_yaml(path, &self.0, Some("# Generated by Clash Verge")).await?;
        CLASH_LOAD_FAILED.store(false, Ordering::Release);
        Ok(())
    }

    /// Explicitly clear the corrupt-load guard so the next `save_config()` may
    /// write. Called by the user-triggered recovery command after the user
    /// confirms replacing or resetting the corrupt clash config.
    pub fn clear_clash_load_failed() {
        CLASH_LOAD_FAILED.store(false, Ordering::Release);
    }

    /// Test-only: simulate a failed clash config load by setting the guard flag.
    #[cfg(test)]
    pub(crate) fn set_clash_load_failed_for_test() {
        CLASH_LOAD_FAILED.store(true, Ordering::Release);
    }

    /// Test-only: inspect the corrupt-load guard state.
    #[cfg(test)]
    pub(crate) fn is_clash_load_failed() -> bool {
        CLASH_LOAD_FAILED.load(Ordering::Acquire)
    }

    pub fn get_mixed_port(&self) -> u16 {
        Self::guard_mixed_port(&self.0)
    }

    pub fn get_client_info(&self) -> ClashInfo {
        let config = &self.0;

        ClashInfo {
            mixed_port: Self::guard_mixed_port(config),
            socks_port: Self::guard_socks_port(config),
            port: Self::guard_port(config),
            server: Self::guard_client_ctrl(config),
            secret: config.get("secret").and_then(|value| match value {
                Value::String(val_str) => Some(val_str.clone()),
                Value::Bool(val_bool) => Some(val_bool.to_string()),
                Value::Number(val_num) => Some(val_num.to_string()),
                _ => None,
            }),
        }
    }

    /// 容错读取当前代理模式。
    ///
    /// 仅从已保存的 clash 配置 Mapping 中提取 `mode` 字段，不依赖 mihomo `/configs`
    /// 的严格 `BaseConfig` 反序列化，因此即使核心返回的字段与插件结构体不匹配也能取到。
    pub fn get_mode(&self) -> Option<String> {
        self.0.get("mode").and_then(|value| match value {
            Value::String(val_str) => Some(val_str.clone()),
            _ => None,
        })
    }
    fn guard_port_value(config: &Mapping, key: &str, default: u16) -> u16 {
        // A missing key silently uses the default; only present-but-invalid
        // values are worth a warning log.
        let Some(value) = config.get(key) else {
            return default;
        };
        let parsed = match value {
            Value::String(val_str) => val_str.trim().parse::<u16>().ok(),
            // `try_from` avoids the `as u16` truncation bug where values like
            // 65536 or 70000 would silently wrap into a bogus port.
            Value::Number(val_num) => val_num.as_u64().and_then(|u| u16::try_from(u).ok()),
            _ => None,
        };
        match parsed {
            Some(port) if port > 0 => port,
            _ => {
                logging!(
                    warn,
                    Type::Config,
                    "Invalid {key} value in clash config, falling back to default {default}"
                );
                default
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn guard_redir_port(config: &Mapping) -> u16 {
        Self::guard_port_value(config, "redir-port", network::ports::DEFAULT_REDIR)
    }

    #[cfg(target_os = "linux")]
    fn guard_tproxy_port(config: &Mapping) -> u16 {
        Self::guard_port_value(config, "tproxy-port", network::ports::DEFAULT_TPROXY)
    }

    fn guard_mixed_port(config: &Mapping) -> u16 {
        Self::guard_port_value(config, "mixed-port", network::ports::DEFAULT_MIXED)
    }

    fn guard_socks_port(config: &Mapping) -> u16 {
        Self::guard_port_value(config, "socks-port", network::ports::DEFAULT_SOCKS)
    }

    fn guard_port(config: &Mapping) -> u16 {
        Self::guard_port_value(config, "port", network::ports::DEFAULT_HTTP)
    }

    pub(super) fn guard_server_ctrl(config: &Mapping) -> String {
        config
            .get("external-controller")
            .and_then(|value| match value.as_str() {
                Some(val_str) => {
                    let val_str = val_str.trim();

                    let val = match val_str.starts_with(':') {
                        true => Cow::Owned(format!("127.0.0.1{val_str}")),
                        false => Cow::Borrowed(val_str),
                    };

                    SocketAddr::from_str(&val).ok().map(|s| s.to_string())
                }
                None => None,
            })
            .unwrap_or_else(|| "127.0.0.1:9097".into())
    }

    fn guard_client_ctrl(config: &Mapping) -> String {
        let value = Self::guard_server_ctrl(config);
        match SocketAddr::from_str(value.as_str()) {
            Ok(mut socket) => {
                if socket.ip().is_unspecified() {
                    socket.set_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)));
                }
                socket.to_string()
            }
            Err(_) => "127.0.0.1:9097".into(),
        }
    }

    pub(crate) fn guard_external_controller_ipc() -> String {
        // 总是使用当前的 IPC 路径，确保配置文件与运行时路径一致
        sidecar_ipc_path()
            .ok()
            .and_then(|path| path_to_str(&path).ok().map(|s| s.into()))
            .unwrap_or_else(|| {
                logging!(error, Type::Config, "Failed to get IPC path");
                crate::constants::network::DEFAULT_EXTERNAL_CONTROLLER.into()
            })
    }
}

#[derive(Default, Debug, Clone, Deserialize, Serialize, PartialEq, Eq, specta::Type)]
pub struct ClashInfo {
    /// clash core port
    pub mixed_port: u16,
    pub socks_port: u16,
    pub port: u16,
    /// same as `external-controller`
    pub server: String,
    /// clash secret
    pub secret: Option<String>,
}

#[test]
fn test_clash_info() {
    fn get_case<T: Into<Value>, D: Into<Value>>(mp: T, ec: D) -> ClashInfo {
        let mut map = Mapping::new();
        map.insert("mixed-port".into(), mp.into());
        map.insert("external-controller".into(), ec.into());

        IClashTemp(IClashTemp::guard(map)).get_client_info()
    }

    fn get_result<S: Into<String>>(port: u16, server: S) -> ClashInfo {
        ClashInfo {
            mixed_port: port,
            socks_port: 7898,
            port: 7899,
            server: server.into(),
            secret: None,
        }
    }

    assert_eq!(
        IClashTemp(IClashTemp::guard(Mapping::new())).get_client_info(),
        get_result(7897, "127.0.0.1:9097")
    );

    assert_eq!(get_case("", ""), get_result(7897, "127.0.0.1:9097"));

    // 65537 overflows u16, so it must fall back to the default instead of
    // truncating to port 1.
    assert_eq!(get_case(65537, ""), get_result(7897, "127.0.0.1:9097"));

    assert_eq!(get_case(8888, "127.0.0.1:8888"), get_result(8888, "127.0.0.1:8888"));

    assert_eq!(get_case(8888, "   :98888 "), get_result(8888, "127.0.0.1:9097"));

    assert_eq!(get_case(8888, "0.0.0.0:8080  "), get_result(8888, "127.0.0.1:8080"));

    assert_eq!(get_case(8888, "0.0.0.0:8080"), get_result(8888, "127.0.0.1:8080"));

    assert_eq!(get_case(8888, "[::]:8080"), get_result(8888, "127.0.0.1:8080"));

    assert_eq!(get_case(8888, "192.168.1.1:8080"), get_result(8888, "192.168.1.1:8080"));

    assert_eq!(get_case(8888, "192.168.1.1:80800"), get_result(8888, "127.0.0.1:9097"));
}

#[cfg(test)]
mod guard_port_value_tests {
    use super::*;

    fn config_with(key: &str, value: Value) -> Mapping {
        let mut map = Mapping::new();
        map.insert(key.into(), value);
        map
    }

    #[test]
    fn guard_port_value_handles_edge_values() {
        // Zero falls back to the default.
        assert_eq!(
            IClashTemp::guard_port_value(&config_with("mixed-port", Value::Number(0.into())), "mixed-port", 7897),
            7897
        );
        // Values above u16::MAX must not wrap (65536 -> 0, 70000 -> 4464).
        assert_eq!(
            IClashTemp::guard_port_value(
                &config_with("mixed-port", Value::Number(65536.into())),
                "mixed-port",
                7897
            ),
            7897
        );
        assert_eq!(
            IClashTemp::guard_port_value(
                &config_with("mixed-port", Value::Number(70000.into())),
                "mixed-port",
                7897
            ),
            7897
        );
        // Negative numbers fall back to the default.
        assert_eq!(
            IClashTemp::guard_port_value(
                &config_with("mixed-port", Value::Number((-1).into())),
                "mixed-port",
                7897
            ),
            7897
        );
        // Unparseable strings fall back to the default.
        assert_eq!(
            IClashTemp::guard_port_value(
                &config_with("mixed-port", Value::String("abc".into())),
                "mixed-port",
                7897
            ),
            7897
        );
        // Valid string ports are accepted.
        assert_eq!(
            IClashTemp::guard_port_value(
                &config_with("mixed-port", Value::String("7890".into())),
                "mixed-port",
                7897
            ),
            7890
        );
        // A missing key silently uses the default.
        assert_eq!(IClashTemp::guard_port_value(&Mapping::new(), "mixed-port", 7897), 7897);
    }
}

#[cfg(test)]
mod corrupt_guard_tests {
    use super::corrupt_overwrite_guarded;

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
}
