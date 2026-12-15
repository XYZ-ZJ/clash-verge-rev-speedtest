use crate::{
    cmd::{CmdResult, StringifyErr as _},
    utils::dirs::{self, PathBufExec as _},
};
use clash_verge_logging::{Type, logging};
use smartstring::alias::String;
use std::path::{Component, Path, PathBuf};
use tokio::fs;
use tokio::io::AsyncWriteExt as _;

#[derive(Debug, serde::Serialize, serde::Deserialize, specta::Type)]
pub struct IconInfo {
    #[specta(type = std::string::String)]
    name: String,
    #[specta(type = std::string::String)]
    previous_t: String,
    #[specta(type = std::string::String)]
    current_t: String,
}

fn normalize_icon_segment(name: &str) -> CmdResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err("invalid icon cache file name".into());
    }

    let mut components = Path::new(trimmed).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(trimmed.into()),
        _ => Err("invalid icon cache file name".into()),
    }
}

fn ensure_icon_cache_target(icon_cache_dir: &Path, file_name: &str) -> CmdResult<PathBuf> {
    let icon_path = icon_cache_dir.join(file_name);
    let is_direct_child =
        icon_path.parent().is_some_and(|parent| parent == icon_cache_dir) && icon_path.starts_with(icon_cache_dir);

    if !is_direct_child {
        return Err("invalid icon cache file name".into());
    }

    Ok(icon_path)
}

fn normalized_text_prefix(content: &[u8]) -> std::string::String {
    let content = content.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(content);
    let start = content
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(content.len());
    let end = content.len().min(start.saturating_add(2048));
    let prefix = &content[start..end];
    std::string::String::from_utf8_lossy(prefix).to_ascii_lowercase()
}

fn looks_like_html(content: &[u8]) -> bool {
    let prefix = normalized_text_prefix(content);
    prefix.starts_with("<!doctype html") || prefix.starts_with("<html") || prefix.starts_with("<head")
}

fn looks_like_svg(content: &[u8]) -> bool {
    let prefix = normalized_text_prefix(content);
    prefix.starts_with("<svg")
        || ((prefix.starts_with("<?xml") || prefix.starts_with("<!doctype svg")) && prefix.contains("<svg"))
}

const MAX_ICON_BYTES: usize = 2 * 1024 * 1024;
const ALLOWED_ICON_EXTS: &[&str] = &["png", "ico", "jpg", "jpeg", "webp", "bmp", "icns", "svg"];

fn validate_external_icon_url(raw_url: &str) -> CmdResult<tauri::Url> {
    let parsed = tauri::Url::parse(raw_url).map_err(|_| "invalid icon url")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("unsupported icon url scheme".into());
    }
    let Some(host) = parsed.host_str() else {
        return Err("icon url missing host".into());
    };
    let lower_host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if lower_host == "localhost"
        || lower_host.ends_with(".localhost")
        || lower_host.ends_with(".local")
        || lower_host.ends_with(".internal")
    {
        return Err("refusing local or internal icon host".into());
    }
    if let Ok(ip) = lower_host.parse::<std::net::IpAddr>()
        && crate::utils::network::is_disallowed_public_ip(ip)
    {
        return Err("refusing private or loopback icon IP".into());
    }
    Ok(parsed)
}

fn is_safe_svg(content: &[u8]) -> bool {
    let text = std::string::String::from_utf8_lossy(content).to_ascii_lowercase();
    !(text.contains("<script")
        || text.contains("</script")
        || text.contains("javascript:")
        || text.contains("vbscript:")
        || text.contains("<foreignobject")
        || text.contains("<!entity")
        || text.contains("<iframe")
        || text.contains("<object")
        || text.contains("<embed")
        || text.contains("<set ")
        || text.contains("<set/")
        || text.contains("<set>")
        || text.contains("<animate")
        || has_external_href(&text)
        || has_external_css_url(&text)
        || has_svg_event_handler(&text))
}

/// Rejects `href` / `xlink:href` attributes pointing at external or script
/// URLs, which would let a downloaded SVG phone home or execute code.
/// Whitespace around the `=` sign is tolerated so `href = "https://..."` is
/// still caught.
fn has_external_href(lower_svg: &str) -> bool {
    const EXTERNAL_PREFIXES: [&str; 5] = ["http://", "https://", "//", "javascript:", "data:text/html"];
    let bytes = lower_svg.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = lower_svg[search_from..].find("href") {
        let attr_start = search_from + rel;
        // The match must be a whole attribute name, so reject identifiers
        // like `myhref` while still allowing the `xlink:` prefix.
        let whole_attr = attr_start == 0
            || !bytes[attr_start - 1].is_ascii_alphanumeric()
                && bytes[attr_start - 1] != b'-'
                && bytes[attr_start - 1] != b'_'
                && bytes[attr_start - 1] != b'.';
        let mut i = attr_start + "href".len();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if whole_attr && i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let rest = &lower_svg[i..];
            let value = match rest.as_bytes().first() {
                Some(quote @ (b'"' | b'\'')) => {
                    rest[1..].find(char::from(*quote)).map_or(rest, |end| &rest[1..1 + end])
                }
                _ => rest
                    .split(|c: char| c.is_ascii_whitespace() || c == '>')
                    .next()
                    .unwrap_or_default(),
            };
            if EXTERNAL_PREFIXES.iter().any(|prefix| value.starts_with(prefix)) {
                return true;
            }
            search_from = i + value.len();
        } else {
            search_from = attr_start + "href".len();
        }
    }
    false
}

/// Rejects external CSS `url(...)` references (inside `<style>` blocks or
/// `style=` attributes) that would let a downloaded SVG phone home, while
/// allowing safe local fragment references like `url(#gradient1)`.
fn has_external_css_url(lower_svg: &str) -> bool {
    const EXTERNAL_PREFIXES: [&str; 3] = ["http://", "https://", "//"];
    let bytes = lower_svg.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = lower_svg[search_from..].find("url(") {
        let mut i = search_from + rel + "url(".len();
        // Tolerate whitespace and optional quotes between `url(` and the URL.
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'"' || bytes[i] == b'\'') {
            i += 1;
        }
        if EXTERNAL_PREFIXES
            .iter()
            .any(|prefix| lower_svg[i..].starts_with(prefix))
        {
            return true;
        }
        search_from = search_from + rel + "url(".len();
    }
    false
}

fn has_svg_event_handler(lower_svg: &str) -> bool {
    let bytes = lower_svg.as_bytes();
    let mut i = 0;
    let mut in_tag = false;
    let mut quote: Option<u8> = None;

    while i < bytes.len() {
        if !in_tag {
            if bytes[i..].starts_with(b"<!--") {
                if let Some(end) = lower_svg[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                }
                return false;
            }
            if bytes[i] == b'<' {
                in_tag = true;
            }
            i += 1;
            continue;
        }

        if let Some(q) = quote {
            if bytes[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        match bytes[i] {
            b'\'' | b'"' => {
                quote = Some(bytes[i]);
                i += 1;
            }
            b'>' => {
                in_tag = false;
                i += 1;
            }
            _ => {
                let is_attr_boundary = i > 0 && (bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b'/');
                if is_attr_boundary
                    && i + 3 < bytes.len()
                    && bytes[i] == b'o'
                    && bytes[i + 1] == b'n'
                    && bytes[i + 2].is_ascii_alphabetic()
                {
                    let mut j = i + 3;
                    while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                        j += 1;
                    }
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'=' {
                        return true;
                    }
                }
                i += 1;
            }
        }
    }
    false
}

fn is_supported_icon_content(content: &[u8]) -> bool {
    if content.is_empty() || content.len() > MAX_ICON_BYTES || looks_like_html(content) {
        return false;
    }

    tauri::image::Image::from_bytes(content).is_ok() || (looks_like_svg(content) && is_safe_svg(content))
}

fn build_pinned_icon_client(pinned: Option<(&str, &[std::net::SocketAddr])>) -> CmdResult<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .use_rustls_tls()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    if let Some((host, addrs)) = pinned {
        builder = builder.resolve_to_addrs(host, addrs);
    }
    builder.build().stringify_err()
}

async fn ensure_resolved_icon_host_safe(
    parsed_url: &tauri::Url,
) -> CmdResult<Option<(std::string::String, Vec<std::net::SocketAddr>)>> {
    let Some(host) = parsed_url.host_str() else {
        return Err("icon url missing host".into());
    };
    let lower_host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if lower_host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(None);
    }
    let port = parsed_url.port_or_known_default().unwrap_or(443);
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((lower_host.as_str(), port))
        .await
        .stringify_err()?
        .collect();
    if addrs.is_empty()
        || addrs
            .iter()
            .any(|addr| crate::utils::network::is_disallowed_public_ip(addr.ip()))
    {
        return Err("refusing private or loopback resolved icon IP".into());
    }
    Ok(Some((lower_host, addrs)))
}

async fn fetch_icon_with_safe_redirects(initial_url: tauri::Url) -> CmdResult<reqwest::Response> {
    const MAX_REDIRECTS: usize = 3;
    let mut current_url = initial_url;

    for hop in 0..=MAX_REDIRECTS {
        let pinned = ensure_resolved_icon_host_safe(&current_url).await?;
        let client = build_pinned_icon_client(pinned.as_ref().map(|(host, addrs)| (host.as_str(), addrs.as_slice())))?;
        let response = client.get(current_url.clone()).send().await.stringify_err()?;
        if response.status().is_redirection() {
            if hop >= MAX_REDIRECTS {
                return Err("too many icon redirects".into());
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "icon redirect missing location".to_owned())?;
            let next_url = current_url.join(location).map_err(|_| "invalid icon redirect url")?;
            current_url = validate_external_icon_url(next_url.as_str())?;
            continue;
        }
        return response.error_for_status().stringify_err();
    }

    Err("too many icon redirects".into())
}

pub async fn download_icon_cache(url: String, name: String) -> CmdResult<String> {
    let parsed_url = validate_external_icon_url(url.as_str())?;
    let icon_cache_dir = dirs::app_home_dir().stringify_err()?.join("icons").join("cache");
    let icon_name = normalize_icon_segment(name.as_str())?;
    let icon_path = ensure_icon_cache_target(&icon_cache_dir, icon_name.as_str())?;

    if icon_path.exists() {
        return Ok(icon_path.to_string_lossy().into());
    }

    if !icon_cache_dir.exists() {
        fs::create_dir_all(&icon_cache_dir).await.stringify_err()?;
    }

    // Random suffix keeps concurrent downloads from colliding on a predictable name.
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|err| format!("failed to generate random icon temp name: {err}"))?;
    let temp_name = format!(
        "{icon_name}-{}.downloading",
        random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<std::string::String>()
    );
    let temp_path = ensure_icon_cache_target(&icon_cache_dir, temp_name.as_str())?;

    let mut response = fetch_icon_with_safe_redirects(parsed_url).await?;
    if response.content_length().is_some_and(|len| len > MAX_ICON_BYTES as u64) {
        return Err("Icon download exceeds maximum allowed size".into());
    }

    let mut content = Vec::with_capacity(
        response
            .content_length()
            .map(|len| usize::try_from(len).unwrap_or(MAX_ICON_BYTES).min(MAX_ICON_BYTES))
            .unwrap_or(8192),
    );
    while let Some(chunk) = response.chunk().await.stringify_err()? {
        if content.len().saturating_add(chunk.len()) > MAX_ICON_BYTES {
            return Err("Icon download exceeds maximum allowed size".into());
        }
        content.extend_from_slice(&chunk);
    }

    if !is_supported_icon_content(&content) {
        let _ = temp_path.remove_if_exists().await;
        return Err("Downloaded content is not a valid or safe image".into());
    }

    {
        let mut file = match fs::File::create(&temp_path).await {
            Ok(file) => file,
            Err(_) => {
                if icon_path.exists() {
                    return Ok(icon_path.to_string_lossy().into());
                }
                return Err("Failed to create temporary file".into());
            }
        };
        file.write_all(content.as_ref()).await.stringify_err()?;
        file.flush().await.stringify_err()?;
    }

    match fs::rename(&temp_path, &icon_path).await {
        Ok(()) => {}
        Err(_err) if icon_path.exists() => {
            // Another writer won the race; keep the existing cache entry.
            let _ = temp_path.remove_if_exists().await;
        }
        Err(err) => {
            let _ = temp_path.remove_if_exists().await;
            return Err(format!("failed to finalize icon cache file: {err}").into());
        }
    }

    Ok(icon_path.to_string_lossy().into())
}

pub async fn copy_icon_file(path: String, icon_info: IconInfo) -> CmdResult<String> {
    let file_path = Path::new(path.as_str());
    let icon_name = normalize_icon_segment(icon_info.name.as_str())?;
    let current_t = normalize_icon_segment(icon_info.current_t.as_str())?;
    let previous_t = if icon_info.previous_t.trim().is_empty() {
        None
    } else {
        Some(normalize_icon_segment(icon_info.previous_t.as_str())?)
    };

    let icon_dir = dirs::app_home_dir().stringify_err()?.join("icons");
    if !icon_dir.exists() {
        fs::create_dir_all(&icon_dir).await.stringify_err()?;
    }

    if let Some(Component::Prefix(prefix)) = file_path.components().next()
        && matches!(
            prefix.kind(),
            std::path::Prefix::UNC(_, _) | std::path::Prefix::VerbatimUNC(_, _) | std::path::Prefix::DeviceNS(_)
        )
    {
        return Err("refusing UNC or device icon path".into());
    }

    let ext: String = match file_path.extension() {
        Some(e) => e.to_string_lossy().to_ascii_lowercase().into(),
        None => "ico".into(),
    };
    if !ALLOWED_ICON_EXTS.contains(&ext.as_str()) {
        return Err("unsupported icon file extension".into());
    }

    let dest_file_name = format!("{icon_name}-{current_t}.{ext}");
    let dest_path = ensure_icon_cache_target(&icon_dir, dest_file_name.as_str())?;

    if file_path.exists() {
        let meta = fs::metadata(file_path).await.stringify_err()?;
        if !meta.is_file() || meta.len() > MAX_ICON_BYTES as u64 {
            return Err("Icon file is invalid or exceeds maximum allowed size".into());
        }
        if ext == "svg" {
            let bytes = fs::read(file_path).await.stringify_err()?;
            if !is_supported_icon_content(&bytes) {
                return Err("refusing unsafe svg icon file".into());
            }
        }
        if let Some(previous_t) = previous_t {
            for prev_ext in ALLOWED_ICON_EXTS {
                let previous_file =
                    ensure_icon_cache_target(&icon_dir, format!("{icon_name}-{previous_t}.{prev_ext}").as_str())?;
                previous_file.remove_if_exists().await.unwrap_or_default();
            }
        }

        logging!(debug, Type::Cmd, "copying icon file: {path} -> {}", dest_path.display());

        match fs::copy(file_path, &dest_path).await {
            Ok(_) => Ok(dest_path.to_string_lossy().into()),
            Err(err) => Err(err.to_string().into()),
        }
    } else {
        Err("file not found".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_svg_accepts_plain_markup() {
        let svg =
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="10"/></svg>"#;
        assert!(is_safe_svg(svg));
    }

    #[test]
    fn is_safe_svg_rejects_active_content() {
        assert!(!is_safe_svg(br"<svg><script>alert(1)</script></svg>"));
        assert!(!is_safe_svg(br"<svg><foreignObject><div>x</div></foreignObject></svg>"));
        assert!(!is_safe_svg(br#"<!DOCTYPE svg [<!ENTITY x "y">]><svg>&x;</svg>"#));
        assert!(!is_safe_svg(br#"<svg><image onclick="alert(1)" href="/a.png"/></svg>"#));
    }

    #[test]
    fn is_safe_svg_rejects_external_href_references() {
        assert!(!is_safe_svg(
            br#"<svg><image href="https://evil.example.com/a.png"/></svg>"#
        ));
        assert!(!is_safe_svg(
            br#"<svg><image href="http://evil.example.com/a.png"/></svg>"#
        ));
        assert!(!is_safe_svg(br#"<svg><image href="//evil.example.com/a.png"/></svg>"#));
        assert!(!is_safe_svg(br#"<svg><image xlink:href="javascript:alert(1)"/></svg>"#));
        assert!(!is_safe_svg(
            br#"<svg><image href="data:text/html,<script>alert(1)</script>"/></svg>"#
        ));
    }

    #[test]
    fn is_safe_svg_allows_relative_and_fragment_hrefs() {
        let svg = br##"<svg><image href="/images/a.png"/><use xlink:href="#icon"/></svg>"##;
        assert!(is_safe_svg(svg));
    }

    #[test]
    fn is_safe_svg_rejects_whitespace_around_href_equals() {
        assert!(!is_safe_svg(
            br#"<svg><use href = "https://evil.example/x.svg"/></svg>"#
        ));
        assert!(!is_safe_svg(br#"<svg><use href= "http://evil.example/x.svg"/></svg>"#));
        assert!(!is_safe_svg(
            br#"<svg><use xlink:href  =  "//evil.example/x.svg"/></svg>"#
        ));
    }

    #[test]
    fn is_safe_svg_rejects_external_css_urls() {
        assert!(!is_safe_svg(
            br#"<svg><rect style="fill: url(https://evil.example/a)"/></svg>"#
        ));
        assert!(!is_safe_svg(
            br#"<svg><style>rect { background: url("//evil.example/b.png"); }</style></svg>"#
        ));
        assert!(!is_safe_svg(
            br"<svg><style>rect { fill: url( 'https://evil.example/c' ); }</style></svg>"
        ));
    }

    #[test]
    fn is_safe_svg_allows_local_css_urls() {
        let svg = br##"<svg><defs><linearGradient id="grad"/></defs><rect fill="url(#grad)" href="#local"/></svg>"##;
        assert!(is_safe_svg(svg));
    }
}
