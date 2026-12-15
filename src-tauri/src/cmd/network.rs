use super::CmdResult;
use crate::cmd::StringifyErr as _;
use crate::core::{proxy_control, sysopt::Sysopt};
use clash_verge_logging::{Type, logging};

use gethostname::gethostname;
use sysproxy::{Autoproxy, Sysproxy};
use tauri_plugin_clash_verge_sysinfo;

#[tauri::command]
#[specta::specta]
pub async fn get_sys_proxy() -> CmdResult<SystemProxy> {
    Sysopt::global().wait_idle().await;
    // With no network service there is no proxy configured anywhere, which reads as disabled.
    let sys_proxy = crate::process::AsyncHandler::spawn_blocking(|| match Sysproxy::get_system_proxy() {
        Err(error) if proxy_control::is_missing_network_service(&error) => Ok(Sysproxy::default()),
        other => other,
    })
    .await
    .stringify_err()?
    .stringify_err()?;
    let Sysproxy {
        host,
        bypass,
        port,
        enable,
    } = sys_proxy;

    Ok(SystemProxy {
        enable,
        server: format!("{host}:{port}"),
        bypass,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn get_auto_proxy() -> CmdResult<AutoProxy> {
    Sysopt::global().wait_idle().await;
    let auto_proxy = crate::process::AsyncHandler::spawn_blocking(|| match Autoproxy::get_auto_proxy() {
        Err(error) if proxy_control::is_missing_network_service(&error) => Ok(Autoproxy::default()),
        other => other,
    })
    .await
    .stringify_err()?
    .stringify_err()?;
    let Autoproxy { enable, url } = auto_proxy;

    Ok(AutoProxy { enable, url })
}

#[tauri::command]
#[specta::specta]
pub fn get_embedded_server_port() -> CmdResult<u16> {
    crate::utils::server::embedded_server_port().stringify_err()
}

#[tauri::command]
#[specta::specta]
pub fn get_system_hostname() -> String {
    match gethostname().into_string() {
        Ok(name) => name,
        Err(os_string) => {
            let fallback = format!("{os_string:?}");
            fallback.trim_matches('"').to_string()
        }
    }
}

#[tauri::command]
#[specta::specta]
pub fn get_network_interfaces() -> Vec<String> {
    tauri_plugin_clash_verge_sysinfo::list_network_interfaces()
}

#[tauri::command]
#[specta::specta]
pub fn get_network_interfaces_info() -> CmdResult<Vec<crate::ipc::NetworkInterfaceView>> {
    use network_interface::{NetworkInterface, NetworkInterfaceConfig as _};

    let names = get_network_interfaces();
    let interfaces = NetworkInterface::show().stringify_err()?;

    let mut result = Vec::new();

    for interface in interfaces {
        if names.contains(&interface.name) {
            result.push(interface.into());
        }
    }

    Ok(result)
}

#[derive(serde::Serialize, specta::Type)]
pub struct SystemProxy {
    pub enable: bool,
    pub server: String,
    pub bypass: String,
}

#[derive(serde::Serialize, specta::Type)]
pub struct AutoProxy {
    pub enable: bool,
    pub url: String,
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct SpeedTestProgress {
    pub stage: String,
    pub latency: Option<u32>,
    pub loss_rate: Option<f64>,
    pub download_speed: Option<f64>,
    pub upload_speed: Option<f64>,
    pub location: Option<String>,
    pub timestamp: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct SpeedTestResult {
    pub latency: u32,
    pub loss_rate: f64,
    pub download_speed: f64,
    pub upload_speed: f64,
    pub location: String,
    pub timestamp: String,
}

static SPEEDTEST_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const SPEEDTEST_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const FAST_COM_DISCOVERY_URL: &str =
    "https://api.fast.com/netflix/speedtest/v2?https=true&token=YXNkZmFzZGxmbnNkYWZoYXNkZmhrYWxm&urlCount=5";
const OOKLA_SERVERS_URL: &str = "https://www.speedtest.net/api/js/servers?engine=js&limit=8&https_functional=true";
const OOKLA_REFERER: &str = "https://www.speedtest.net/";
const OOKLA_ORIGIN: &str = "https://www.speedtest.net";
const HETZNER_TEST_URL: &str = "https://ash-speed.hetzner.com/100MB.bin";
const CLOUDFLARE_UPLOAD_URL: &str = "https://speed.cloudflare.com/__up";

#[derive(Clone)]
enum SpeedTestProvider {
    FastCom {
        targets: Vec<String>,
        location: Option<String>,
    },
    Ookla {
        hosts: Vec<String>,
        location: Option<String>,
    },
    Hetzner {
        location: Option<String>,
    },
}

impl SpeedTestProvider {
    fn location(&self) -> Option<&str> {
        match self {
            Self::FastCom { location, .. } | Self::Ookla { location, .. } | Self::Hetzner { location } => {
                location.as_deref()
            }
        }
    }

    const fn name(&self) -> &'static str {
        match self {
            Self::FastCom { .. } => "fast.com",
            Self::Ookla { .. } => "speedtest.net",
            Self::Hetzner { .. } => "hetzner",
        }
    }
}

#[derive(serde::Deserialize)]
struct FastLocation {
    city: Option<String>,
    country: Option<String>,
}

#[derive(serde::Deserialize)]
struct FastClientInfo {
    location: Option<FastLocation>,
}

#[derive(serde::Deserialize)]
struct FastTarget {
    url: String,
    location: Option<FastLocation>,
}

#[derive(serde::Deserialize)]
struct FastApiResponse {
    client: Option<FastClientInfo>,
    targets: Vec<FastTarget>,
}

#[derive(serde::Deserialize)]
struct OoklaServer {
    host: String,
    name: Option<String>,
    cc: Option<String>,
    country: Option<String>,
}

fn format_location(city: Option<&str>, country: Option<&str>) -> Option<String> {
    let city = city.map(str::trim).filter(|s| !s.is_empty());
    let country = country.map(str::trim).filter(|s| !s.is_empty());
    match (city, country) {
        (Some(c), Some(co)) => {
            if c.to_ascii_lowercase().ends_with(&co.to_ascii_lowercase()) {
                Some(c.to_string())
            } else {
                Some(format!("{c}, {co}"))
            }
        }
        (Some(c), None) => Some(c.to_string()),
        (None, Some(co)) => Some(co.to_string()),
        (None, None) => None,
    }
}

fn fast_probe_url(target_url: &str) -> String {
    if let Some(idx) = target_url.find("/speedtest?") {
        let mut out = String::with_capacity(target_url.len() + 10);
        out.push_str(&target_url[..idx]);
        out.push_str("/speedtest/range/0-0?");
        out.push_str(&target_url[idx + "/speedtest?".len()..]);
        out
    } else {
        target_url.to_string()
    }
}

fn calculate_median(samples: &[u32]) -> Option<u32> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        Some((sorted[mid - 1] + sorted[mid]) / 2)
    } else {
        Some(sorted[mid])
    }
}

fn calculate_rate_now(samples: &[(f64, u64)], window_secs: f64) -> f64 {
    if samples.len() < 2 {
        return 0.0;
    }
    let Some(&(t_latest, b_latest)) = samples.last() else {
        return 0.0;
    };
    let mut i = samples.len() - 1;
    while i > 0 && (t_latest - samples[i - 1].0) <= window_secs {
        i -= 1;
    }
    let &(t_old, b_old) = &samples[if i == samples.len() - 1 { i - 1 } else { i }];
    let dt = t_latest - t_old;
    let db = b_latest.saturating_sub(b_old);
    if dt > 0.02 {
        let mb = db as f64 / (1024.0 * 1024.0);
        (mb / dt * 10.0).round() / 10.0
    } else {
        0.0
    }
}

fn calculate_steady_speed(samples: &[(f64, u64)], warmup_ratio: f64) -> f64 {
    if samples.len() < 2 {
        return 0.0;
    }
    let Some(&(t_end, b_end)) = samples.last() else {
        return 0.0;
    };
    let cutoff_t = t_end * warmup_ratio;
    let start_sample = samples.iter().find(|&&(t, _)| t >= cutoff_t).unwrap_or(&samples[0]);

    let dt = t_end - start_sample.0;
    let db = b_end.saturating_sub(start_sample.1);
    if dt > 0.05 && db > 0 {
        let mb = db as f64 / (1024.0 * 1024.0);
        (mb / dt * 10.0).round() / 10.0
    } else if t_end > 0.05 && b_end > 0 {
        let mb = b_end as f64 / (1024.0 * 1024.0);
        (mb / t_end * 10.0).round() / 10.0
    } else {
        0.0
    }
}

fn calculate_steady_speed_discrete(steps: &[(f64, u64)]) -> f64 {
    let Some(&(t_last, b_last)) = steps.last() else {
        return 0.0;
    };
    if t_last <= 0.05 || b_last == 0 {
        return 0.0;
    }

    let cutoff_t = t_last * 0.3;
    let start = steps
        .iter()
        .find(|&&(t, _)| t >= cutoff_t && t < t_last)
        .or_else(|| steps.iter().rev().find(|&&(t, _)| t < t_last));

    if let Some(&(t_start, b_start)) = start {
        let dt = t_last - t_start;
        let db = b_last.saturating_sub(b_start);
        if dt > 0.05 && db > 0 {
            let mb = db as f64 / (1024.0 * 1024.0);
            return (mb / dt * 10.0).round() / 10.0;
        }
    }

    let mb = b_last as f64 / (1024.0 * 1024.0);
    (mb / t_last * 10.0).round() / 10.0
}

fn is_settled(samples: &[(f64, u64)], min_secs: f64) -> bool {
    let Some(&(t_end, _)) = samples.last() else {
        return false;
    };
    if t_end < min_secs {
        return false;
    }
    let mut rates = Vec::new();
    let mut k = samples.len() as isize - 1;
    while k >= 0 && (t_end - samples[k as usize].0) <= 2.5 {
        let rate = calculate_rate_now(&samples[..=k as usize], 1.0);
        if rate > 0.0 {
            rates.push(rate);
        }
        k -= 3;
    }
    if rates.len() >= 5 {
        let min_r = rates.iter().copied().fold(f64::INFINITY, f64::min);
        let max_r = rates.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let avg_r = rates.iter().sum::<f64>() / rates.len() as f64;
        if avg_r > 0.0 && (max_r - min_r) / avg_r <= 0.06 {
            return true;
        }
    }
    false
}

fn next_chunk_size(current_mb_s: f64, streams: usize, lo: usize, hi: usize) -> usize {
    let bytes_per_sec = (current_mb_s * 1024.0 * 1024.0) as usize;
    let want = if bytes_per_sec > 0 {
        (bytes_per_sec / streams.max(1)).clamp(lo, hi)
    } else {
        lo
    };
    want.div_ceil(32768) * 32768
}

fn generate_random_payload_block(size: usize) -> Vec<u8> {
    let mut buf = vec![0u8; size];
    let mut state: u32 = 0x8a5b3c1d;
    for chunk in buf.as_chunks_mut::<4>().0 {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        chunk.copy_from_slice(&state.to_le_bytes());
    }
    buf
}

fn build_speedtest_client(port: u16, max_idle_per_host: usize) -> CmdResult<reqwest::Client> {
    use std::time::Duration;

    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).map_err(|e| {
        super::CommandFailure::coded("speedtest.proxySetupFailed", format!("failed to create proxy: {e}"))
    })?;

    reqwest::Client::builder()
        .use_rustls_tls()
        // Force HTTP/1.1 so concurrent streams open independent TCP tunnels instead of
        // multiplexing over a single HTTP/2 connection throttled by static flow-control windows.
        .http1_only()
        .no_gzip()
        .user_agent(SPEEDTEST_USER_AGENT)
        .tcp_nodelay(true)
        .tcp_keepalive(Duration::from_secs(30))
        .pool_max_idle_per_host(max_idle_per_host)
        .proxy(proxy)
        .build()
        .map_err(|e| {
            super::CommandFailure::coded(
                "speedtest.clientSetupFailed",
                format!("failed to build http client: {e}"),
            )
        })
}
async fn discover_fast_com(client: &reqwest::Client) -> Option<SpeedTestProvider> {
    use std::time::Duration;

    let resp = tokio::time::timeout(Duration::from_secs(4), client.get(FAST_COM_DISCOVERY_URL).send())
        .await
        .ok()?
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: FastApiResponse = resp.json().await.ok()?;
    let targets: Vec<String> = parsed
        .targets
        .iter()
        .filter(|t| t.url.starts_with("https://"))
        .map(|t| t.url.clone())
        .collect();
    if targets.is_empty() {
        return None;
    }

    let client_loc = parsed
        .client
        .as_ref()
        .and_then(|c| c.location.as_ref())
        .and_then(|l| format_location(l.city.as_deref(), l.country.as_deref()));
    let target_loc = parsed
        .targets
        .first()
        .and_then(|t| t.location.as_ref())
        .and_then(|l| format_location(l.city.as_deref(), l.country.as_deref()));

    Some(SpeedTestProvider::FastCom {
        targets,
        location: client_loc.or(target_loc),
    })
}

async fn probe_ookla_server(client: &reqwest::Client, server: OoklaServer) -> Option<(u128, OoklaServer)> {
    use std::time::{Duration, Instant};

    let url = format!("https://{}/hello", server.host);
    let t0 = Instant::now();
    let resp = tokio::time::timeout(
        Duration::from_millis(1800),
        client
            .get(&url)
            .header("Referer", OOKLA_REFERER)
            .header("Origin", OOKLA_ORIGIN)
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let _ = resp.bytes().await;
    Some((t0.elapsed().as_millis(), server))
}

async fn discover_ookla(client: &reqwest::Client) -> Option<SpeedTestProvider> {
    use std::time::Duration;

    let resp = tokio::time::timeout(
        Duration::from_secs(4),
        client
            .get(OOKLA_SERVERS_URL)
            .header("Referer", OOKLA_REFERER)
            .header("Origin", OOKLA_ORIGIN)
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let servers: Vec<OoklaServer> = resp.json().await.ok()?;
    if servers.is_empty() {
        return None;
    }

    let mut join_set = tokio::task::JoinSet::new();
    for server in servers.into_iter().take(4) {
        let c = client.clone();
        join_set.spawn(async move { probe_ookla_server(&c, server).await });
    }

    let mut healthy = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(Some(item)) = res {
            healthy.push(item);
        }
    }
    if healthy.is_empty() {
        return None;
    }
    healthy.sort_by_key(|(rtt, _)| *rtt);

    let location = healthy
        .first()
        .and_then(|(_, s)| format_location(s.name.as_deref(), s.cc.as_deref().or(s.country.as_deref())));
    let hosts: Vec<String> = healthy.into_iter().take(3).map(|(_, s)| s.host).collect();

    Some(SpeedTestProvider::Ookla { hosts, location })
}

fn hetzner_provider() -> SpeedTestProvider {
    SpeedTestProvider::Hetzner {
        location: Some("Ashburn, US".to_string()),
    }
}

fn build_probe_request(client: &reqwest::Client, provider: &SpeedTestProvider, seq: usize) -> reqwest::RequestBuilder {
    match provider {
        SpeedTestProvider::FastCom { targets, .. } => {
            let url = fast_probe_url(&targets[0]);
            client.get(url).header("Range", "bytes=0-0")
        }
        SpeedTestProvider::Ookla { hosts, .. } => {
            let url = format!("https://{}/speedtest/latency.txt?nocache={seq}", hosts[0]);
            client
                .get(url)
                .header("Referer", OOKLA_REFERER)
                .header("Origin", OOKLA_ORIGIN)
        }
        SpeedTestProvider::Hetzner { .. } => client.get(HETZNER_TEST_URL).header("Range", "bytes=0-0"),
    }
}

async fn run_latency_probes(client: &reqwest::Client, provider: &SpeedTestProvider) -> CmdResult<(u32, f64)> {
    use std::time::{Duration, Instant};

    // Warm up the proxy CONNECT + TLS session before timing RTT probes.
    if let Ok(Ok(resp)) = tokio::time::timeout(
        Duration::from_millis(3000),
        build_probe_request(client, provider, 0).send(),
    )
    .await
        && resp.status().is_success()
    {
        let _ = resp.bytes().await;
    }

    const PROBE_COUNT: usize = 10;
    let mut delays = Vec::with_capacity(PROBE_COUNT);
    let mut failed_probes = 0usize;

    for seq in 1..=PROBE_COUNT {
        let t0 = Instant::now();
        let resp = tokio::time::timeout(
            Duration::from_millis(2000),
            build_probe_request(client, provider, seq).send(),
        )
        .await;

        match resp {
            Ok(Ok(response)) if response.status().is_success() => {
                let effective_rtt = (t0.elapsed().as_millis() as u32).max(1);
                delays.push(effective_rtt);
                let _ = response.bytes().await;
            }
            _ => {
                failed_probes += 1;
            }
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    if delays.is_empty() {
        return Err(super::CommandFailure::coded(
            "speedtest.probeFailed",
            "all network probes timed out or failed",
        ));
    }

    let median_latency = calculate_median(&delays).unwrap_or(0);
    let loss_rate = (failed_probes as f64 / PROBE_COUNT as f64) * 100.0;
    let rounded_loss_rate = (loss_rate * 10.0).round() / 10.0;

    Ok((median_latency, rounded_loss_rate))
}

async fn select_working_provider(client: &reqwest::Client) -> CmdResult<(SpeedTestProvider, u32, f64)> {
    if let Some(fast) = discover_fast_com(client).await
        && let Ok((lat, loss)) = run_latency_probes(client, &fast).await
    {
        return Ok((fast, lat, loss));
    }

    if let Some(ookla) = discover_ookla(client).await
        && let Ok((lat, loss)) = run_latency_probes(client, &ookla).await
    {
        return Ok((ookla, lat, loss));
    }

    let hetzner = hetzner_provider();
    let (lat, loss) = run_latency_probes(client, &hetzner).await?;
    Ok((hetzner, lat, loss))
}
fn build_download_request(
    client: &reqwest::Client,
    provider: &SpeedTestProvider,
    stream_id: usize,
    seq: u32,
) -> reqwest::RequestBuilder {
    match provider {
        SpeedTestProvider::FastCom { targets, .. } => {
            let url = &targets[stream_id % targets.len()];
            client.get(url)
        }
        SpeedTestProvider::Ookla { hosts, .. } => {
            let host = &hosts[stream_id % hosts.len()];
            let url = format!("https://{host}/download?nocache={stream_id}_{seq}&size=25000000");
            client
                .get(url)
                .header("Referer", OOKLA_REFERER)
                .header("Origin", OOKLA_ORIGIN)
        }
        SpeedTestProvider::Hetzner { .. } => client.get(HETZNER_TEST_URL).header("Range", "bytes=0-26214399"),
    }
}

async fn download_stream_worker(
    client: reqwest::Client,
    provider: SpeedTestProvider,
    stream_id: usize,
    total_dl_bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
    stop_download: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rate_limited: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let mut seq: u32 = 0;

    while !stop_download.load(Ordering::Relaxed) {
        let req = build_download_request(&client, &provider, stream_id, seq);
        seq = seq.wrapping_add(1);

        let resp_res = tokio::time::timeout(Duration::from_secs(8), req.send()).await;
        if let Ok(Ok(mut resp)) = resp_res {
            let status = resp.status();
            if status.is_success() {
                while let Ok(Ok(Some(chunk))) = tokio::time::timeout(Duration::from_secs(3), resp.chunk()).await {
                    total_dl_bytes.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                    if stop_download.load(Ordering::Relaxed) {
                        break;
                    }
                }
            } else {
                if status.as_u16() == 429 || status.as_u16() == 403 {
                    rate_limited.store(true, Ordering::Relaxed);
                }
                if !stop_download.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
        } else if !stop_download.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
}

fn spawn_download_workers(
    client: &reqwest::Client,
    provider: &SpeedTestProvider,
    streams: usize,
    total_dl_bytes: &std::sync::Arc<std::sync::atomic::AtomicU64>,
    stop_download: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    rate_limited: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Vec<tokio::task::JoinHandle<()>> {
    use std::sync::Arc;

    let mut handles = Vec::with_capacity(streams);
    for stream_id in 0..streams {
        handles.push(tokio::spawn(download_stream_worker(
            client.clone(),
            provider.clone(),
            stream_id,
            Arc::clone(total_dl_bytes),
            Arc::clone(stop_download),
            Arc::clone(rate_limited),
        )));
    }
    handles
}

async fn run_download_test(
    client: &reqwest::Client,
    provider: &SpeedTestProvider,
    on_progress: &tauri::ipc::Channel<SpeedTestProgress>,
    median_latency: u32,
    rounded_loss_rate: f64,
    location: Option<&str>,
) -> Result<f64, ()> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    const DOWNLOAD_STREAMS: usize = 8;
    const DOWNLOAD_MIN_SETTLE_BYTES: u64 = 60 * 1024 * 1024;
    const DOWNLOAD_MAX_BYTES: u64 = 180 * 1024 * 1024;
    const DOWNLOAD_MIN_DURATION: Duration = Duration::from_secs(5);
    const DOWNLOAD_FALLBACK_SETTLE_DURATION: Duration = Duration::from_secs(7);
    const DOWNLOAD_MIN_CAP_DURATION: Duration = Duration::from_secs(3);
    const DOWNLOAD_MAX_DURATION: Duration = Duration::from_secs(10);
    const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(4);

    let total_dl_bytes = Arc::new(AtomicU64::new(0));
    let stop_download = Arc::new(AtomicBool::new(false));
    let rate_limited = Arc::new(AtomicBool::new(false));
    let dl_handles = spawn_download_workers(
        client,
        provider,
        DOWNLOAD_STREAMS,
        &total_dl_bytes,
        &stop_download,
        &rate_limited,
    );

    // Wait for initial packets to flow so proxy CONNECT + TLS handshakes
    // do not artificially depress initial steady-state throughput.
    let wait_start = Instant::now();
    while total_dl_bytes.load(Ordering::Relaxed) == 0 && wait_start.elapsed() < FIRST_BYTE_TIMEOUT {
        if rate_limited.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    if total_dl_bytes.load(Ordering::Relaxed) == 0 {
        stop_download.store(true, Ordering::Relaxed);
        for h in dl_handles {
            h.abort();
            let _ = h.await;
        }
        return Err(());
    }

    let dl_start = Instant::now();
    let base_bytes = total_dl_bytes.load(Ordering::Relaxed);
    let mut dl_samples: Vec<(f64, u64)> = Vec::with_capacity(120);
    dl_samples.push((0.0, 0));
    let mut last_dl_progress = Instant::now();

    while dl_start.elapsed() < DOWNLOAD_MAX_DURATION {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let elapsed_secs = dl_start.elapsed().as_secs_f64();
        let bytes = total_dl_bytes.load(Ordering::Relaxed).saturating_sub(base_bytes);
        dl_samples.push((elapsed_secs, bytes));

        let current_rate = calculate_rate_now(&dl_samples, 1.5);

        if last_dl_progress.elapsed() >= Duration::from_millis(200) {
            if on_progress
                .send(SpeedTestProgress {
                    stage: "download".to_string(),
                    latency: Some(median_latency),
                    loss_rate: Some(rounded_loss_rate),
                    download_speed: Some(current_rate),
                    upload_speed: None,
                    location: location.map(str::to_string),
                    timestamp: None,
                    error: None,
                })
                .is_err()
            {
                break;
            }
            last_dl_progress = Instant::now();
        }

        let elapsed = dl_start.elapsed();
        if bytes >= DOWNLOAD_MAX_BYTES && elapsed >= DOWNLOAD_MIN_CAP_DURATION {
            break;
        }

        let can_early_settle = bytes >= DOWNLOAD_MIN_SETTLE_BYTES || elapsed >= DOWNLOAD_FALLBACK_SETTLE_DURATION;
        if can_early_settle && is_settled(&dl_samples, DOWNLOAD_MIN_DURATION.as_secs_f64()) {
            break;
        }
    }

    stop_download.store(true, Ordering::Relaxed);
    for h in dl_handles {
        h.abort();
        let _ = h.await;
    }

    Ok(calculate_steady_speed(&dl_samples, 0.35))
}
fn build_upload_request(
    client: &reqwest::Client,
    provider: &SpeedTestProvider,
    stream_id: usize,
    seq: u32,
    payload: bytes::Bytes,
) -> reqwest::RequestBuilder {
    match provider {
        SpeedTestProvider::FastCom { targets, .. } => {
            let url = &targets[stream_id % targets.len()];
            client.post(url).body(payload)
        }
        SpeedTestProvider::Ookla { hosts, .. } => {
            let host = &hosts[stream_id % hosts.len()];
            let url = format!("https://{host}/speedtest/upload.php?nocache={stream_id}_{seq}");
            client
                .post(url)
                .header("Referer", OOKLA_REFERER)
                .header("Origin", OOKLA_ORIGIN)
                .body(payload)
        }
        SpeedTestProvider::Hetzner { .. } => client.post(CLOUDFLARE_UPLOAD_URL).body(payload),
    }
}

async fn upload_stream_worker(
    client: reqwest::Client,
    provider: SpeedTestProvider,
    stream_id: usize,
    total_ul_bytes: std::sync::Arc<std::sync::atomic::AtomicU64>,
    stop_upload: std::sync::Arc<std::sync::atomic::AtomicBool>,
    current_ul_chunk: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    random_payload: bytes::Bytes,
) {
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let mut seq: u32 = 0;

    while !stop_upload.load(Ordering::Relaxed) {
        let chunk_size = current_ul_chunk.load(Ordering::Relaxed).min(random_payload.len());
        let payload = random_payload.slice(..chunk_size);
        let req = build_upload_request(&client, &provider, stream_id, seq, payload);
        seq = seq.wrapping_add(1);

        let resp_res = tokio::time::timeout(Duration::from_secs(12), req.send()).await;

        if let Ok(Ok(resp)) = resp_res
            && resp.status().is_success()
        {
            let _ = resp.bytes().await;
            total_ul_bytes.fetch_add(chunk_size as u64, Ordering::Relaxed);
        } else if !stop_upload.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
}

fn spawn_upload_workers(
    client: &reqwest::Client,
    provider: &SpeedTestProvider,
    streams: usize,
    total_ul_bytes: &std::sync::Arc<std::sync::atomic::AtomicU64>,
    stop_upload: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    current_ul_chunk: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
    random_payload: &bytes::Bytes,
) -> Vec<tokio::task::JoinHandle<()>> {
    use std::sync::Arc;

    let mut handles = Vec::with_capacity(streams);
    for stream_id in 0..streams {
        handles.push(tokio::spawn(upload_stream_worker(
            client.clone(),
            provider.clone(),
            stream_id,
            Arc::clone(total_ul_bytes),
            Arc::clone(stop_upload),
            Arc::clone(current_ul_chunk),
            random_payload.clone(),
        )));
    }
    handles
}

async fn run_upload_test(
    client: &reqwest::Client,
    provider: &SpeedTestProvider,
    on_progress: &tauri::ipc::Channel<SpeedTestProgress>,
    median_latency: u32,
    rounded_loss_rate: f64,
    final_dl_speed: f64,
    location: Option<&str>,
) -> f64 {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    const UPLOAD_STREAMS: usize = 6;
    const UPLOAD_MIN_CHUNK: usize = 32 * 1024;
    const UPLOAD_MAX_CHUNK: usize = 8 * 1024 * 1024;
    const UPLOAD_MAX_BYTES: u64 = 100 * 1024 * 1024;
    const UPLOAD_MIN_CAP_DURATION: Duration = Duration::from_secs(3);
    const UPLOAD_MAX_DURATION: Duration = Duration::from_secs(10);
    const UPLOAD_MIN_DURATION: Duration = Duration::from_secs(5);

    let ul_start = Instant::now();
    let total_ul_bytes = Arc::new(AtomicU64::new(0));
    let stop_upload = Arc::new(AtomicBool::new(false));
    let current_ul_chunk = Arc::new(AtomicUsize::new(UPLOAD_MIN_CHUNK));
    let random_payload = bytes::Bytes::from(generate_random_payload_block(UPLOAD_MAX_CHUNK));
    let ul_handles = spawn_upload_workers(
        client,
        provider,
        UPLOAD_STREAMS,
        &total_ul_bytes,
        &stop_upload,
        &current_ul_chunk,
        &random_payload,
    );

    let mut ul_samples: Vec<(f64, u64)> = Vec::with_capacity(100);
    let mut ul_steps: Vec<(f64, u64)> = Vec::with_capacity(100);
    ul_samples.push((0.0, 0));
    let mut prev_bytes = 0u64;
    let mut last_ul_progress = Instant::now();

    while ul_start.elapsed() < UPLOAD_MAX_DURATION {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let elapsed_secs = ul_start.elapsed().as_secs_f64();
        let bytes = total_ul_bytes.load(Ordering::Relaxed);
        ul_samples.push((elapsed_secs, bytes));

        if bytes > prev_bytes {
            ul_steps.push((elapsed_secs, bytes));
            prev_bytes = bytes;
        }

        let current_rate = calculate_rate_now(&ul_samples, 1.5);
        let next_chunk = next_chunk_size(current_rate, UPLOAD_STREAMS, UPLOAD_MIN_CHUNK, UPLOAD_MAX_CHUNK);
        current_ul_chunk.store(next_chunk, Ordering::Relaxed);

        if last_ul_progress.elapsed() >= Duration::from_millis(200) {
            if on_progress
                .send(SpeedTestProgress {
                    stage: "upload".to_string(),
                    latency: Some(median_latency),
                    loss_rate: Some(rounded_loss_rate),
                    download_speed: Some(final_dl_speed),
                    upload_speed: Some(current_rate),
                    location: location.map(str::to_string),
                    timestamp: None,
                    error: None,
                })
                .is_err()
            {
                break;
            }
            last_ul_progress = Instant::now();
        }

        let elapsed = ul_start.elapsed();
        if bytes >= UPLOAD_MAX_BYTES && elapsed >= UPLOAD_MIN_CAP_DURATION {
            break;
        }

        if is_settled(&ul_samples, UPLOAD_MIN_DURATION.as_secs_f64()) {
            break;
        }
    }

    stop_upload.store(true, Ordering::Relaxed);
    for h in ul_handles {
        h.abort();
        let _ = h.await;
    }

    calculate_steady_speed_discrete(&ul_steps)
}

async fn run_download_with_fallback(
    client: &reqwest::Client,
    initial_provider: SpeedTestProvider,
    on_progress: &tauri::ipc::Channel<SpeedTestProgress>,
    median_latency: u32,
    rounded_loss_rate: f64,
) -> (SpeedTestProvider, f64) {
    let loc = initial_provider.location().map(str::to_string);
    if let Ok(speed) = run_download_test(
        client,
        &initial_provider,
        on_progress,
        median_latency,
        rounded_loss_rate,
        loc.as_deref(),
    )
    .await
    {
        return (initial_provider, speed);
    }

    logging!(
        warn,
        Type::Cmd,
        "speedtest download failed on {}, trying fallback provider",
        initial_provider.name()
    );

    if !matches!(initial_provider, SpeedTestProvider::Ookla { .. })
        && let Some(ookla) = discover_ookla(client).await
    {
        let ookla_loc = ookla.location().map(str::to_string).or_else(|| loc.clone());
        if let Ok(speed) = run_download_test(
            client,
            &ookla,
            on_progress,
            median_latency,
            rounded_loss_rate,
            ookla_loc.as_deref(),
        )
        .await
        {
            return (ookla, speed);
        }
    }

    if !matches!(initial_provider, SpeedTestProvider::Hetzner { .. }) {
        let hetzner = hetzner_provider();
        let hetzner_loc = loc.or_else(|| hetzner.location().map(str::to_string));
        if let Ok(speed) = run_download_test(
            client,
            &hetzner,
            on_progress,
            median_latency,
            rounded_loss_rate,
            hetzner_loc.as_deref(),
        )
        .await
        {
            return (hetzner, speed);
        }
    }

    (initial_provider, 0.0)
}

#[tauri::command]
#[specta::specta]
pub async fn test_network_speed(on_progress: tauri::ipc::Channel<SpeedTestProgress>) -> CmdResult<SpeedTestResult> {
    use std::sync::atomic::Ordering;

    if SPEEDTEST_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(super::CommandFailure::coded(
            "speedtest.busy",
            "a speed test is already running",
        ));
    }

    let _guard = scopeguard::guard((), |_| {
        SPEEDTEST_RUNNING.store(false, Ordering::SeqCst);
    });

    let port = crate::config::MixedPort::effective().await;
    if port == 0 {
        return Err(super::CommandFailure::coded(
            "speedtest.noPort",
            "core is not running or the proxy port is unavailable",
        ));
    }

    let dl_client = build_speedtest_client(port, 8)?;

    let _ = on_progress.send(SpeedTestProgress {
        stage: "start".to_string(),
        latency: None,
        loss_rate: None,
        download_speed: None,
        upload_speed: None,
        location: None,
        timestamp: None,
        error: None,
    });

    let (provider, median_latency, rounded_loss_rate) = match select_working_provider(&dl_client).await {
        Ok(res) => res,
        Err(err) => {
            let _ = on_progress.send(SpeedTestProgress {
                stage: "error".to_string(),
                latency: None,
                loss_rate: Some(100.0),
                download_speed: None,
                upload_speed: None,
                location: None,
                timestamp: None,
                error: Some(err.detail.clone()),
            });
            return Err(err);
        }
    };

    let initial_location = provider.location().map(str::to_string);
    let _ = on_progress.send(SpeedTestProgress {
        stage: "ping".to_string(),
        latency: Some(median_latency),
        loss_rate: Some(rounded_loss_rate),
        download_speed: None,
        upload_speed: None,
        location: initial_location.clone(),
        timestamp: None,
        error: None,
    });

    let (active_provider, final_dl_speed) =
        run_download_with_fallback(&dl_client, provider, &on_progress, median_latency, rounded_loss_rate).await;

    let location = active_provider.location().map(str::to_string).or(initial_location);

    let _ = on_progress.send(SpeedTestProgress {
        stage: "upload_start".to_string(),
        latency: Some(median_latency),
        loss_rate: Some(rounded_loss_rate),
        download_speed: Some(final_dl_speed),
        upload_speed: Some(0.0),
        location: location.clone(),
        timestamp: None,
        error: None,
    });

    // Use a fresh client so connections aborted mid-body during download cannot interfere with uploads.
    let ul_client = build_speedtest_client(port, 6)?;
    let upload_provider = if matches!(active_provider, SpeedTestProvider::Hetzner { .. }) {
        discover_ookla(&ul_client).await.unwrap_or(active_provider)
    } else {
        active_provider
    };

    let final_ul_speed = run_upload_test(
        &ul_client,
        &upload_provider,
        &on_progress,
        median_latency,
        rounded_loss_rate,
        final_dl_speed,
        location.as_deref(),
    )
    .await;

    let timestamp = chrono::Local::now().format("%Y/%m/%d %H:%M").to_string();
    let final_location = location.unwrap_or_else(|| "Unknown".to_string());

    let result = SpeedTestResult {
        latency: median_latency,
        loss_rate: rounded_loss_rate,
        download_speed: final_dl_speed,
        upload_speed: final_ul_speed,
        location: final_location,
        timestamp,
    };

    let _ = on_progress.send(SpeedTestProgress {
        stage: "finished".to_string(),
        latency: Some(result.latency),
        loss_rate: Some(result.loss_rate),
        download_speed: Some(result.download_speed),
        upload_speed: Some(result.upload_speed),
        location: Some(result.location.clone()),
        timestamp: Some(result.timestamp.clone()),
        error: None,
    });

    Ok(result)
}

#[tauri::command]
#[specta::specta]
pub async fn test_dns_leak() -> CmdResult<std::string::String> {
    use std::time::Duration;

    let port = crate::config::MixedPort::effective().await;
    if port == 0 {
        return Err(super::CommandFailure::coded(
            "dnsleak.portUnavailable",
            "proxy port is unavailable; aborted DNS leak probe to prevent physical leak",
        ));
    }

    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).map_err(|e| {
        super::CommandFailure::coded("dnsleak.proxyConfigFailed", format!("invalid proxy configuration: {e}"))
    })?;

    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .timeout(Duration::from_secs(8))
        .proxy(proxy)
        .build()
        .map_err(|e| {
            super::CommandFailure::coded("dnsleak.clientSetupFailed", format!("failed to build client: {e}"))
        })?;

    // RFC 952/1123 合规：DNS 标签只允许小写字母和数字，严禁包含下划线或以连字符开头
    #[rustfmt::skip]
    const DNS_ID_ALPHABET: [char; 36] = [
        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9',
        'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j',
        'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's', 't',
        'u', 'v', 'w', 'x', 'y', 'z',
    ];
    let test_id = nanoid::nanoid!(16, &DNS_ID_ALPHABET);

    // 1. 触发请求：由于客户端配置了 HTTP 代理，reqwest 向 127.0.0.1:{port} 发送 CONNECT {test_id}.bash.ws:443
    // 客户端本地绝对不会调用操作系统的 getaddrinfo，从而完全杜绝物理网卡和路由器 DNS 的介入！
    let trigger_res = client.get(format!("https://{test_id}.bash.ws")).send().await;
    if let Err(ref e) = trigger_res {
        logging!(debug, Type::Cmd, "DNS leak trigger request probe result: {e}");
    }

    // 2. 获取检测结果
    let res = client
        .get(format!("https://bash.ws/dnsleak/test/{test_id}?json"))
        .send()
        .await
        .map_err(|e| {
            super::CommandFailure::coded("dnsleak.fetchFailed", format!("failed to fetch test result: {e}"))
        })?;

    let text = res
        .text()
        .await
        .map_err(|e| super::CommandFailure::coded("dnsleak.decodeFailed", format!("failed to read response: {e}")))?;

    Ok(text)
}
