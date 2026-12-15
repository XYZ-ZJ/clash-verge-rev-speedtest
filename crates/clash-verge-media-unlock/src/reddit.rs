use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};
use crate::utils::extract_quoted_field;

pub(crate) const REDDIT_NAME: &str = "Reddit";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(REDDIT_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the Reddit homepage probe response. A confirmed
/// geo block (451, or 403 that survived the retry) is `Blocked`; rate limits
/// and WAF challenges degrade to `Unknown`/`Failed`.
pub(crate) fn parse_reddit_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let region = extract_region(body).map(|code| UnlockItem::region_label(&code));

    match status {
        StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => item(
            UnlockState::Blocked,
            region,
            Some("Reddit is not available in this region"),
        ),
        StatusCode::FORBIDDEN => item(
            UnlockState::Blocked,
            region,
            Some("Reddit returned 403 after retry; confirmed regional block"),
        ),
        StatusCode::TOO_MANY_REQUESTS => item(
            UnlockState::Unknown,
            region,
            Some("Reddit rate limited; availability unconfirmed"),
        ),
        s if s.is_success() => item(
            UnlockState::Unlocked,
            region,
            Some("Reddit reachable; login-gated features may still vary"),
        ),
        _ => item(UnlockState::Failed, region, Some("Unexpected Reddit response")),
    }
}

pub(super) async fn check_reddit(client: &Client) -> UnlockItem {
    let url = "https://www.reddit.com/";
    let Some((status, body)) = fetch(client, url).await else {
        return item(UnlockState::Failed, None, Some("Network connection failed"));
    };

    // Retry once on 403 to avoid transient WAF false positives.
    if status == StatusCode::FORBIDDEN
        && let Some((status, body)) = fetch(client, url).await
    {
        return parse_reddit_response(status, url, &body);
    }

    parse_reddit_response(status, url, &body)
}

async fn fetch(client: &Client, url: &str) -> Option<(StatusCode, String)> {
    let response = client.get(url).send().await.ok()?;
    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES).await?;
    Some((status, body))
}

fn extract_region(body: &str) -> Option<String> {
    let code = extract_quoted_field(body, "geo").or_else(|| extract_quoted_field(body, "country"))?;

    let code = code.split('-').next()?.to_ascii_uppercase();

    (!code.is_empty()).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://www.reddit.com/";

    #[test]
    fn reddit_unlocked_on_200() {
        let body = r#"{"geo":"US","title":"reddit"}"#;
        let item = parse_reddit_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.region.is_some_and(|r| r.contains("US")));
    }

    #[test]
    fn reddit_blocked_on_451() {
        let item = parse_reddit_response(StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS, URL, "");
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn reddit_rate_limit_is_unknown() {
        let item = parse_reddit_response(StatusCode::TOO_MANY_REQUESTS, URL, "");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn reddit_failed_on_server_error() {
        let item = parse_reddit_response(StatusCode::BAD_GATEWAY, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
