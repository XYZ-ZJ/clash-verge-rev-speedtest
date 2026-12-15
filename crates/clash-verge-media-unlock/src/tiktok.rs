use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};
use crate::utils::extract_quoted_field;

pub(crate) const TIKTOK_NAME: &str = "TikTok";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(TIKTOK_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of a TikTok probe response. Extracts the region from
/// `loc=` trace lines or page region fields; 451/403/notfound markers are
/// regional blocks, with CN labelled explicitly.
pub(crate) fn parse_tiktok_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let region = extract_region(body);

    match status {
        StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS | StatusCode::FORBIDDEN => {
            let reason = if region.as_deref().is_some_and(|r| r.contains("CN")) {
                "TikTok is blocked in mainland China"
            } else {
                "TikTok blocked this region or WAF challenge detected"
            };
            item(UnlockState::Blocked, region, Some(reason))
        }
        s if s.is_success() => {
            let body_lower = body.to_ascii_lowercase();
            if ["notfound", "not available", "access denied"]
                .iter()
                .any(|text| body_lower.contains(text))
            {
                item(
                    UnlockState::Blocked,
                    region,
                    Some("TikTok reports the service is not available in this region"),
                )
            } else if region.as_deref().is_some_and(|r| r.contains("CN")) {
                item(
                    UnlockState::Blocked,
                    region,
                    Some("TikTok is blocked in mainland China"),
                )
            } else {
                item(
                    UnlockState::Unlocked,
                    region,
                    Some("TikTok reachable; domain reachability does not guarantee full feature access"),
                )
            }
        }
        _ => item(UnlockState::Failed, region, Some("Unexpected TikTok response")),
    }
}

pub(super) async fn check_tiktok(client: &Client) -> UnlockItem {
    let (status, body) = match fetch(client, "https://www.tiktok.com/cdn-cgi/trace").await {
        Some(result) => result,
        None => return item(UnlockState::Failed, None, Some("Network connection failed")),
    };

    let parsed = parse_tiktok_response(status, "https://www.tiktok.com/cdn-cgi/trace", &body);
    if parsed.state != UnlockState::Failed || parsed.region.is_some() {
        return parsed;
    }

    // Fallback probe only when the trace endpoint gave no usable signal.
    match fetch(client, "https://www.tiktok.com/").await {
        Some((status, body)) => parse_tiktok_response(status, "https://www.tiktok.com/", &body),
        None => parsed,
    }
}

async fn fetch(client: &Client, url: &str) -> Option<(StatusCode, String)> {
    let response = client.get(url).send().await.ok()?;
    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES).await?;
    Some((status, body))
}

fn extract_region(body: &str) -> Option<String> {
    if let Some(code) = body
        .lines()
        .find_map(|line| line.trim().strip_prefix("loc="))
        .and_then(|val| val.trim().split('-').next())
        .map(str::to_ascii_uppercase)
        .filter(|code| !code.is_empty())
    {
        return Some(UnlockItem::region_label(&code));
    }

    let region = extract_quoted_field(body, "region").or_else(|| {
        let (_, rest) = body.split_once(r#"\"region\""#)?;
        let value = rest.split_once(':')?.1.trim_start();
        let value = value.strip_prefix(r#"\""#)?;
        Some(value.split_once(r#"\""#)?.0)
    })?;

    let code = region.split('-').next()?.to_ascii_uppercase();

    (!code.is_empty()).then(|| UnlockItem::region_label(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiktok_unlocked_with_region() {
        let body = "h=\nloc=US\nsni=1\n";
        let item = parse_tiktok_response(StatusCode::OK, "https://www.tiktok.com/cdn-cgi/trace", body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.region.is_some_and(|r| r.contains("US")));
    }

    #[test]
    fn tiktok_blocked_on_451() {
        let item = parse_tiktok_response(StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS, "https://www.tiktok.com/", "");
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn tiktok_cn_labelled_as_blocked() {
        let body = "h=\nloc=CN\nsni=1\n";
        let item = parse_tiktok_response(StatusCode::OK, "https://www.tiktok.com/cdn-cgi/trace", body);
        assert_eq!(item.state, UnlockState::Blocked);
        assert!(item.region.is_some_and(|r| r.contains("CN")));
    }

    #[test]
    fn tiktok_failed_on_network_error_status() {
        let item = parse_tiktok_response(StatusCode::GATEWAY_TIMEOUT, "https://www.tiktok.com/", "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
