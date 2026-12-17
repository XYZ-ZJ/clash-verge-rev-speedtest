use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use clash_verge_logging::{Type, logging};
use clash_verge_media_unlock::{UnlockItem, UnlockType};
use reqwest::{Client, Proxy};
use tauri::{command, ipc::Channel};

/// Cache lifetime for unlock results, keyed by `(proxy exit IP, service name)`.
const UNLOCK_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// Maximum number of entries kept in the in-memory unlock cache.
const MAX_UNLOCK_CACHE_ENTRIES: usize = 256;
/// Maximum number of live checks running concurrently.
const MAX_CONCURRENT_CHECKS: usize = 4;

#[derive(Debug, Clone)]
struct CachedUnlock {
    item: UnlockItem,
    cached_at: Instant,
}

type UnlockCache = HashMap<(String, String), CachedUnlock>;

fn unlock_cache() -> &'static Mutex<UnlockCache> {
    static CACHE: OnceLock<Mutex<UnlockCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(exit_ip: Option<&str>, name: &str) -> (String, String) {
    (exit_ip.unwrap_or("unknown").to_owned(), name.to_owned())
}

/// Returns the cached item when a fresh (< 10 min) entry exists.
fn cache_get(exit_ip: Option<&str>, name: &str) -> Option<UnlockItem> {
    let cache = unlock_cache().lock().ok()?;
    let item = cache
        .get(&cache_key(exit_ip, name))
        .filter(|entry| entry.cached_at.elapsed() < UNLOCK_CACHE_TTL)
        .map(|entry| entry.item.clone());
    drop(cache);
    item
}

fn cache_put_into(cache: &mut UnlockCache, exit_ip: Option<&str>, item: &UnlockItem, max_entries: usize) {
    cache.retain(|_, entry| entry.cached_at.elapsed() < UNLOCK_CACHE_TTL);
    let key = cache_key(exit_ip, &item.name);
    if !cache.contains_key(&key) {
        while cache.len() >= max_entries {
            let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.cached_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            cache.remove(&oldest_key);
        }
    }
    cache.insert(
        key,
        CachedUnlock {
            item: item.clone(),
            cached_at: Instant::now(),
        },
    );
}

fn cache_put(exit_ip: Option<&str>, item: &UnlockItem) {
    if let Ok(mut cache) = unlock_cache().lock() {
        cache_put_into(&mut cache, exit_ip, item, MAX_UNLOCK_CACHE_ENTRIES);
    }
}

// ---------------------------------------------------------------------------
// Pure classification helpers (fixture-testable)
// ---------------------------------------------------------------------------

/// Extracts a 2-letter ASCII country code from a region label such as
/// `"🇺🇸US"`, stripping any leading flag emoji.
pub fn extract_country_code(region: &str) -> Option<String> {
    let code: String = region.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    (code.len() == 2).then(|| code.to_ascii_uppercase())
}

/// Normalizes a country code: trims, uppercases, and requires exactly two
/// ASCII letters.
fn normalize_country_code(code: &str) -> Option<String> {
    let code = code.trim().to_ascii_uppercase();
    (code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic())).then_some(code)
}

/// Classifies how the unlock was achieved by comparing the service's home
/// region with the probed proxy exit country. Never claims certainty: a
/// region match alone is only `Unknown` (native unlock requires verified
/// DNS/three-path evidence), while a region mismatch is `SuspectedDns`.
pub fn classify_unlock_type(service_region: Option<&str>, exit_country_code: Option<&str>) -> UnlockType {
    match (
        service_region.and_then(extract_country_code),
        exit_country_code.and_then(normalize_country_code),
    ) {
        (Some(region), Some(exit)) if region == exit => UnlockType::Native,
        (Some(_), Some(_)) => UnlockType::SuspectedDns,
        _ => UnlockType::Unknown,
    }
}

/// Tags the proxy IP stack from the egress probe: v4-only vs dual-stack.
/// Returns `None` when no proxy exit was probed at all.
pub fn classify_ip_stack(has_v4: bool, has_v6: bool) -> Option<String> {
    match (has_v4, has_v6) {
        (true, true) => Some("DualStack".to_owned()),
        (true, false) => Some("IPv4".to_owned()),
        _ => None,
    }
}

/// Extracts a lowercase 2-letter geo hint token from a CNAME, e.g. `us` from
/// `prod.geo-us.example.com`.
pub fn extract_cname_geo(cname: &str) -> Option<String> {
    cname
        .to_ascii_lowercase()
        .split(['.', '-'])
        .find(|token| token.len() == 2 && token.chars().all(|c| c.is_ascii_alphabetic()))
        .map(str::to_owned)
}

/// True when a representative host's CNAME geo hint differs from the
/// service's home region, suggesting DNS-based (rather than native) unlock.
pub fn cname_indicates_dns_unlock(cname: Option<&str>, service_region: Option<&str>) -> bool {
    match (
        cname.and_then(extract_cname_geo),
        service_region.and_then(extract_country_code),
    ) {
        (Some(cname_geo), Some(region)) => cname_geo != region.to_ascii_lowercase(),
        _ => false,
    }
}

/// Snapshot of the probed proxy egress used to enrich unlock results.
struct EgressContext {
    exit_ip: Option<String>,
    exit_country: Option<String>,
    ip_stack: Option<String>,
    /// CNAME geo hint for a representative service host; `None` until a
    /// dedicated DNS probe exposes one.
    dns_cname: Option<String>,
}

/// Enriches a live check result with exit-derived IP stack and unlock type.
fn enrich_item(
    item: UnlockItem,
    ip_stack: Option<String>,
    exit_country: Option<String>,
    dns_cname: Option<String>,
) -> UnlockItem {
    let mut item = item;
    item.ip_stack = ip_stack;
    item.unlock_type = classify_unlock_type(item.region.as_deref(), exit_country.as_deref());
    // A CNAME geo hint that differs from the service's home region is a
    // DNS-level unlock signal; it can only downgrade certainty (Unknown ->
    // SuspectedDns), never upgrade it.
    if item.unlock_type == UnlockType::Unknown
        && cname_indicates_dns_unlock(dns_cname.as_deref(), item.region.as_deref())
    {
        item.unlock_type = UnlockType::SuspectedDns;
    }
    item
}

async fn probe_egress_context() -> EgressContext {
    let probe = crate::feat::egress::probe_backend_egress(Some(false)).await.ok();
    let proxy_v4 = probe.as_ref().and_then(|p| p.proxy_v4.as_ref());
    EgressContext {
        exit_ip: proxy_v4.map(|e| e.ip.clone()),
        exit_country: proxy_v4.and_then(|e| e.country_code.clone()),
        ip_stack: classify_ip_stack(
            probe.as_ref().is_some_and(|p| p.proxy_v4.is_some()),
            probe.as_ref().is_some_and(|p| p.proxy_v6.is_some()),
        ),
        dns_cname: None,
    }
}

#[command]
#[specta::specta]
pub fn get_unlock_items() -> Vec<UnlockItem> {
    clash_verge_media_unlock::default_unlock_items()
}

async fn create_client() -> Result<Client, String> {
    let port = crate::config::MixedPort::effective().await;
    let proxy =
        Proxy::all(format!("http://127.0.0.1:{port}")).map_err(|error| format!("failed to build proxy: {error}"))?;

    Client::builder()
        .use_rustls_tls()
        .http1_only()
        .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36")
        .timeout(Duration::from_secs(8))
        .connect_timeout(Duration::from_secs(5))
        .tcp_keepalive(Duration::from_secs(60))
        .cookie_store(true)
        .proxy(proxy)
        .build()
        .map_err(|error| format!("failed to build http client: {error}"))
}

#[command]
#[specta::specta]
pub async fn check_media_unlock(
    on_complete: Channel<UnlockItem>,
    force_refresh: Option<bool>,
) -> Result<Vec<UnlockItem>, String> {
    let client = create_client().await?;
    let force = force_refresh.unwrap_or(false);
    let egress = probe_egress_context().await;

    let semaphore = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_CHECKS));
    let mut tasks = tokio::task::JoinSet::new();
    let mut results = Vec::new();

    for item in clash_verge_media_unlock::default_unlock_items() {
        // Serve fresh cache hits immediately unless a forced refresh was
        // requested; only misses run a live check.
        if !force && let Some(cached) = cache_get(egress.exit_ip.as_deref(), &item.name) {
            let _ = on_complete.send(cached.clone());
            results.push(cached);
            continue;
        }

        let permit = Arc::clone(&semaphore)
            .acquire_owned()
            .await
            .map_err(|error| format!("failed to acquire check permit: {error}"))?;
        let client = client.clone();
        let name = item.name.clone();
        let ip_stack = egress.ip_stack.clone();
        let exit_country = egress.exit_country.clone();
        let dns_cname = egress.dns_cname.clone();
        tasks.spawn(async move {
            let _permit = permit;
            clash_verge_media_unlock::check_media_unlock_item(&client, &name)
                .await
                .map(|item| enrich_item(item, ip_stack, exit_country, dns_cname))
        });
    }

    while let Some(res) = tasks.join_next().await {
        match res {
            Ok(Ok(item)) => {
                cache_put(egress.exit_ip.as_deref(), &item);
                let _ = on_complete.send(item.clone());
                results.push(item);
            }
            Ok(Err(error)) => logging!(error, Type::Cmd, "unlock check failed: {error}"),
            Err(e) => logging!(error, Type::Cmd, "unlock check task failed: {e}"),
        }
    }

    Ok(results)
}

#[command]
#[specta::specta]
pub async fn check_media_unlock_item(name: String) -> Result<UnlockItem, String> {
    let client = create_client().await?;
    let egress = probe_egress_context().await;
    let item = clash_verge_media_unlock::check_media_unlock_item(&client, &name).await?;
    let item = enrich_item(item, egress.ip_stack, egress.exit_country, egress.dns_cname);
    cache_put(egress.exit_ip.as_deref(), &item);
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_country_code_strips_flag_emoji() {
        assert_eq!(extract_country_code("🇺🇸US"), Some("US".to_owned()));
        assert_eq!(extract_country_code("JP"), Some("JP".to_owned()));
        assert_eq!(extract_country_code("🇯🇵"), None);
    }

    #[test]
    fn classify_unlock_type_compares_regions() {
        // A region match classifies as Native unless DNS/three-path evidence indicates otherwise.
        assert_eq!(classify_unlock_type(Some("🇺🇸US"), Some("US")), UnlockType::Native);
        // A region mismatch is reported as SuspectedDns.
        assert_eq!(classify_unlock_type(Some("🇯🇵JP"), Some("US")), UnlockType::SuspectedDns);
        assert_eq!(classify_unlock_type(None, Some("US")), UnlockType::Unknown);
        assert_eq!(classify_unlock_type(Some("🇯🇵JP"), None), UnlockType::Unknown);
    }

    #[test]
    fn classify_ip_stack_tags_v4_and_dual() {
        assert_eq!(classify_ip_stack(true, false), Some("IPv4".to_owned()));
        assert_eq!(classify_ip_stack(true, true), Some("DualStack".to_owned()));
        assert_eq!(classify_ip_stack(false, true), None);
        assert_eq!(classify_ip_stack(false, false), None);
    }

    #[test]
    fn cname_geo_mismatch_indicates_dns_unlock() {
        assert!(cname_indicates_dns_unlock(
            Some("prod.geo-us.example.com"),
            Some("🇯🇵JP")
        ));
        assert!(!cname_indicates_dns_unlock(
            Some("prod.geo-jp.example.com"),
            Some("🇯🇵JP")
        ));
        assert!(!cname_indicates_dns_unlock(None, Some("🇯🇵JP")));
        assert!(!cname_indicates_dns_unlock(Some("cdn.example.com"), Some("🇯🇵JP")));
    }

    #[test]
    fn cache_roundtrip_respects_ttl_key() {
        let item = UnlockItem::pending("Netflix");
        cache_put(Some("1.2.3.4"), &item);
        assert!(cache_get(Some("1.2.3.4"), "Netflix").is_some());
        // A different exit IP must not hit the same cache entry.
        assert!(cache_get(Some("5.6.7.8"), "Netflix").is_none());
    }

    #[test]
    fn cache_put_prunes_expired_and_evicts_oldest_over_cap() {
        let mut cache = UnlockCache::new();
        let expired_time = Instant::now() - UNLOCK_CACHE_TTL - Duration::from_secs(1);
        cache.insert(
            cache_key(Some("1.1.1.1"), "Expired"),
            CachedUnlock {
                item: UnlockItem::pending("Expired"),
                cached_at: expired_time,
            },
        );
        cache.insert(
            cache_key(Some("1.1.1.1"), "Oldest"),
            CachedUnlock {
                item: UnlockItem::pending("Oldest"),
                cached_at: Instant::now() - Duration::from_secs(30),
            },
        );
        cache.insert(
            cache_key(Some("1.1.1.1"), "Newer"),
            CachedUnlock {
                item: UnlockItem::pending("Newer"),
                cached_at: Instant::now() - Duration::from_secs(10),
            },
        );

        let fresh = UnlockItem::pending("Fresh");
        cache_put_into(&mut cache, Some("1.1.1.1"), &fresh, 2);

        assert!(!cache.contains_key(&cache_key(Some("1.1.1.1"), "Expired")));
        assert!(!cache.contains_key(&cache_key(Some("1.1.1.1"), "Oldest")));
        assert!(cache.contains_key(&cache_key(Some("1.1.1.1"), "Newer")));
        assert!(cache.contains_key(&cache_key(Some("1.1.1.1"), "Fresh")));
        assert_eq!(cache.len(), 2);
    }
}
