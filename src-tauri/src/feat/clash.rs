use crate::core::notify::NoticeStatus;
use crate::core::notify::{Refresh, announce};
use crate::{
    config::{Config, MixedPort},
    core::{CoreManager, handle, tray},
    feat::run_exit_cleanup_flow,
    process::AsyncHandler,
    utils,
};
use bytes::BytesMut;
use clash_verge_logging::{Type, logging};
use serde_yaml_ng::{Mapping, Value};
use smartstring::alias::String;
use std::sync::{Arc, LazyLock};

#[allow(clippy::expect_used)]
static TLS_CONFIG: LazyLock<Arc<rustls::ClientConfig>> =
    LazyLock::new(|| Arc::new(utils::network::build_webpki_rooted_tls_config().expect("Failed to set TLS versions")));

pub async fn restart_clash_core() {
    match CoreManager::global().restart_core().await {
        Ok(_) => {
            announce(Refresh::Clash);
        }
        Err(err) => {
            handle::Handle::notice(NoticeStatus::SetConfigError, format!("{err:#}"));
            logging!(error, Type::Core, "restart core failed: {err:#}");
        }
    }
}

pub async fn restart_app() {
    logging!(debug, Type::System, "启动重启应用流程");
    let cleanup_result = run_exit_cleanup_flow(NoticeStatus::AppRestartCoreStopFailed).await;

    if !cleanup_result.core_stopped {
        return;
    }

    utils::server::shutdown_embedded_server();
    crate::mcp::shutdown_server();
    let app_handle = handle::Handle::app_handle();
    app_handle.restart();
}

fn after_change_clash_mode() {
    AsyncHandler::spawn(move || async {
        if let Err(err) = handle::Handle::mihomo().close_all_connections().await {
            logging!(
                error,
                Type::Core,
                "Failed to close all connections after changing clash mode: {err}"
            );
        }
    });
}

/// Propagates mihomo PATCH failures so the frontend can roll back its optimistic mode.
pub async fn change_clash_mode(mode: String) -> Result<(), String> {
    let mut mapping = Mapping::new();
    mapping.insert(Value::from("mode"), Value::from(mode.as_str()));
    let json_value = serde_json::json!({
        "mode": mode
    });
    if let Err(err) = handle::Handle::mihomo().patch_base_config(&json_value).await {
        logging!(error, Type::Core, "change clash mode failed: {err}");
        return Err(err.to_string().into());
    }

    let clash = Config::clash().await;
    let save_result = {
        let _config_write = Config::lock_config_write().await;
        clash.edit_draft(|d| d.patch_config(&mapping));
        clash.apply();
        clash.data_arc().save_config().await
    };
    if save_result.is_ok() {
        announce(Refresh::Clash);
        tray::Tray::global().update_menu_and_icon().await;
    }

    let is_auto_close_connection = Config::verge().await.data_arc().auto_close_connection.unwrap_or(false);
    if is_auto_close_connection {
        after_change_clash_mode();
    }

    Ok(())
}

fn is_disallowed_direct_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified(),
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_disallowed_direct_ip(std::net::IpAddr::V4(v4)))
        }
    }
}

async fn resolve_safe_direct_addr(host: &str, port: u16) -> anyhow::Result<std::net::SocketAddr> {
    let lower_host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if lower_host == "localhost"
        || lower_host.ends_with(".localhost")
        || lower_host.ends_with(".local")
        || lower_host.ends_with(".internal")
    {
        anyhow::bail!("Refusing direct delay probe to local/internal host without proxy");
    }
    if let Ok(ip) = lower_host.parse::<std::net::IpAddr>() {
        if is_disallowed_direct_ip(ip) {
            anyhow::bail!("Refusing direct delay probe to private/loopback IP without proxy");
        }
        return Ok(std::net::SocketAddr::new(ip, port));
    }
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((lower_host.as_str(), port)).await?.collect();
    if addrs.is_empty() {
        anyhow::bail!("Failed to resolve host for direct delay probe");
    }
    if addrs.iter().any(|addr| is_disallowed_direct_ip(addr.ip())) {
        anyhow::bail!("Refusing direct delay probe to resolved private/loopback IP without proxy");
    }
    Ok(addrs[0])
}

fn is_http_connect_ok(buf: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(buf) else {
        return false;
    };
    let Some(status_line) = text.lines().next() else {
        return false;
    };
    let mut parts = status_line.split_whitespace();
    let Some(version) = parts.next() else {
        return false;
    };
    let Some(code) = parts.next() else {
        return false;
    };
    version.starts_with("HTTP/1.") && code == "200"
}

async fn probe_https_delay(
    host: &str,
    port: u16,
    proxy_port: Option<u16>,
    direct_addr: Option<std::net::SocketAddr>,
) -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;

    let mut buf = BytesMut::with_capacity(1024);
    let stream = match proxy_port {
        Some(pp) => {
            let mut s = TcpStream::connect(format!("127.0.0.1:{pp}")).await?;
            s.write_all(format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n").as_bytes())
                .await?;
            s.read_buf(&mut buf).await?;
            if !is_http_connect_ok(&buf) {
                return Err(anyhow::anyhow!("Proxy CONNECT failed"));
            }
            s
        }
        None => {
            let addr = direct_addr.ok_or_else(|| anyhow::anyhow!("Missing resolved direct address"))?;
            TcpStream::connect(addr).await?
        }
    };
    let connector = tokio_rustls::TlsConnector::from(Arc::clone(&TLS_CONFIG));
    let server_name = rustls::pki_types::ServerName::try_from(host)
        .map_err(|_| anyhow::anyhow!("Invalid DNS name: {host}"))?
        .to_owned();
    connector.connect(server_name, stream).await?;
    Ok(())
}

async fn probe_http_delay(
    url: &str,
    host: &str,
    proxy_port: Option<u16>,
    direct_addr: Option<std::net::SocketAddr>,
) -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;

    let mut buf = BytesMut::with_capacity(1024);
    let (mut stream, req) = match proxy_port {
        Some(pp) => (
            TcpStream::connect(format!("127.0.0.1:{pp}")).await?,
            format!("HEAD {url} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
        ),
        None => {
            let addr = direct_addr.ok_or_else(|| anyhow::anyhow!("Missing resolved direct address"))?;
            (
                TcpStream::connect(addr).await?,
                format!("HEAD / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"),
            )
        }
    };
    stream.write_all(req.as_bytes()).await?;
    let _ = stream.read(&mut buf).await?;
    Ok(())
}

/// Test delay to a URL through proxy.
/// HTTPS: measures TLS handshake time. HTTP: measures HEAD round-trip time.
#[tracing::instrument(skip_all, level = "trace", fields(url = %url))]
pub async fn test_delay(url: String) -> anyhow::Result<u32> {
    use std::time::Duration;
    use tokio::time::Instant;

    let parsed = tauri::Url::parse(&url)?;
    if !matches!(parsed.scheme(), "http" | "https") {
        anyhow::bail!("Unsupported URL scheme for delay test");
    }
    let is_https = parsed.scheme() == "https";
    let host = parsed
        .host_str()
        .ok_or_else(|| anyhow::anyhow!("Invalid URL: no host"))?
        .to_string();
    let port = parsed.port().unwrap_or(if is_https { 443 } else { 80 });

    let verge = Config::verge().await.latest_arc();
    let proxy_enabled = verge.enable_system_proxy.unwrap_or(false) || verge.enable_tun_mode.unwrap_or(false);
    let proxy_port = if proxy_enabled {
        Some(MixedPort::desired().await)
    } else {
        None
    };

    let direct_addr = if proxy_port.is_none() {
        Some(resolve_safe_direct_addr(&host, port).await?)
    } else {
        None
    };

    tokio::time::timeout(Duration::from_secs(10), async {
        let start = Instant::now();
        if is_https {
            probe_https_delay(&host, port, proxy_port, direct_addr).await?;
        } else {
            probe_http_delay(&url, &host, proxy_port, direct_addr).await?;
        }
        Ok((start.elapsed().as_millis() as u32).max(1))
    })
    .await
    .unwrap_or(Ok(10000u32))
}
