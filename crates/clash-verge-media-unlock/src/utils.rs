use chrono::Local;
use reqwest::{Client, StatusCode};

/// Upper bound for a single checker response body; bodies larger than this
/// are truncated instead of buffered in full.
pub const MAX_UNLOCK_BODY_BYTES: usize = 256 * 1024;

fn push_chunk_limited(body: &mut Vec<u8>, chunk: &[u8], max_bytes: usize) {
    let remaining = max_bytes.saturating_sub(body.len());
    body.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
}

fn decode_utf8_limited(body: &[u8]) -> String {
    String::from_utf8_lossy(body).into_owned()
}

/// Streams a response body up to `max_bytes`, stopping cleanly once the
/// limit is reached instead of buffering the whole payload.
pub async fn read_text_limited(mut response: reqwest::Response, max_bytes: usize) -> Option<String> {
    let mut body = Vec::new();
    while body.len() < max_bytes {
        match response.chunk().await {
            Ok(Some(chunk)) => push_chunk_limited(&mut body, &chunk, max_bytes),
            Ok(None) => break,
            Err(_) => return None,
        }
    }
    Some(decode_utf8_limited(&body))
}

pub fn get_local_date_string() -> String {
    let now = Local::now();
    now.format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn country_code_to_emoji(country_code: &str) -> String {
    let uc = country_code.to_ascii_uppercase();

    match uc.len() {
        2 => {
            if rust_iso3166::from_alpha2(&uc).is_none() {
                return String::new();
            }
            alpha2_to_emoji(&uc)
        }
        3 => {
            // Regional indicators require the alpha-2 form.
            match rust_iso3166::from_alpha3(&uc) {
                Some(c) => {
                    let alpha2 = c.alpha2.to_ascii_uppercase();
                    alpha2_to_emoji(&alpha2)
                }
                None => String::new(),
            }
        }
        _ => String::new(),
    }
}

fn alpha2_to_emoji(alpha2: &str) -> String {
    let bytes = alpha2.as_bytes();
    let c1 = 0x1F1E6 + (bytes[0] as u32) - ('A' as u32);
    let c2 = 0x1F1E6 + (bytes[1] as u32) - ('A' as u32);
    char::from_u32(c1)
        .and_then(|x| char::from_u32(c2).map(|y| format!("{x}{y}")))
        .unwrap_or_default()
}

pub(crate) async fn get_text(client: &Client, url: &str) -> Option<String> {
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    read_text_limited(response, MAX_UNLOCK_BODY_BYTES).await
}

pub(crate) async fn get_trace_location(client: &Client, url: &str) -> Option<String> {
    get_text(client, url)
        .await?
        .lines()
        .find_map(|line| line.strip_prefix("loc="))
        .map(str::to_owned)
}

pub(crate) fn extract_quoted_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!(r#""{key}""#);
    let mut cursor = body;
    while let Some((_, rest)) = cursor.split_once(&needle) {
        if let Some((_, after_colon)) = rest.split_once(':') {
            let trimmed = after_colon.trim_start();
            if let Some(after_quote) = trimmed.strip_prefix('"')
                && let Some((val, _)) = after_quote.split_once('"')
            {
                return Some(val);
            }
        }
        cursor = rest;
    }
    None
}

pub(crate) fn classify_restricted_status(status: StatusCode) -> Option<&'static str> {
    if matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS
    ) {
        Some("No")
    } else if !status.is_success() {
        Some("Failed")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_UNLOCK_BODY_BYTES, decode_utf8_limited, push_chunk_limited};

    #[test]
    fn limited_text_handles_split_multibyte_utf8_at_max_bytes() {
        let mut payload = vec![b'a'; MAX_UNLOCK_BODY_BYTES - 1];
        payload.extend_from_slice("中".as_bytes());

        let mut body = Vec::new();
        push_chunk_limited(&mut body, &payload, MAX_UNLOCK_BODY_BYTES);
        assert_eq!(body.len(), MAX_UNLOCK_BODY_BYTES);

        let decoded = decode_utf8_limited(&body);
        assert!(decoded.starts_with(&"a".repeat(MAX_UNLOCK_BODY_BYTES - 1)));
        assert_eq!(decoded.chars().last(), Some(char::REPLACEMENT_CHARACTER));
    }
}
