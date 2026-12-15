use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};
use crate::utils::get_trace_location;

pub(crate) const CHATGPT_WEB_NAME: &str = "ChatGPT Web";

const HONEST_NOTE: &str = "Domain reachability does not guarantee account availability";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(CHATGPT_WEB_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the ChatGPT compliance probe response. Distinguishes
/// Cloudflare WAF challenges (403 without geo markers) from regional blocks.
pub(crate) fn parse_chatgpt_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let body_lower = body.to_ascii_lowercase();

    match status {
        StatusCode::FORBIDDEN => {
            if body_lower.contains("cloudflare") || body_lower.contains("cf-") {
                item(
                    UnlockState::Unknown,
                    None,
                    Some("Cloudflare WAF challenge detected; not a regional block signal"),
                )
            } else {
                item(
                    UnlockState::Blocked,
                    None,
                    Some("ChatGPT returned 403 for this exit region"),
                )
            }
        }
        StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => item(
            UnlockState::Blocked,
            None,
            Some("ChatGPT is not available in this region"),
        ),
        s if s.is_success() => {
            if body_lower.contains("unsupported_country") {
                item(
                    UnlockState::Blocked,
                    None,
                    Some("ChatGPT compliance API reports an unsupported country/region"),
                )
            } else {
                item(UnlockState::Unlocked, None, Some(HONEST_NOTE))
            }
        }
        _ => item(
            UnlockState::Failed,
            None,
            Some("Unexpected ChatGPT compliance response"),
        ),
    }
}

pub(super) async fn check_chatgpt(client: &Client) -> UnlockItem {
    let region = get_trace_location(client, "https://chat.openai.com/cdn-cgi/trace")
        .await
        .map(|loc| UnlockItem::region_label(&loc));

    let Ok(response) = client
        .get("https://api.openai.com/compliance/cookie_requirements")
        .send()
        .await
    else {
        return item(UnlockState::Failed, region, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    let mut parsed = parse_chatgpt_response(status, "https://api.openai.com/compliance/cookie_requirements", &body);
    if parsed.region.is_none() {
        parsed.region = region;
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://api.openai.com/compliance/cookie_requirements";

    #[test]
    fn chatgpt_unlocked_on_success() {
        let item = parse_chatgpt_response(StatusCode::OK, URL, r#"{"ok":true}"#);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.reason.is_some());
    }

    #[test]
    fn chatgpt_blocked_on_unsupported_country() {
        let item = parse_chatgpt_response(StatusCode::OK, URL, r#"{"status":"unsupported_country"}"#);
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn chatgpt_waf_403_is_unknown_not_blocked() {
        let item = parse_chatgpt_response(StatusCode::FORBIDDEN, URL, "<html>cloudflare</html>");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn chatgpt_failed_on_server_error() {
        let item = parse_chatgpt_response(StatusCode::SERVICE_UNAVAILABLE, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
