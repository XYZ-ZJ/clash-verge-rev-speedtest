use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};

pub(crate) const META_AI_NAME: &str = "Meta AI";

const META_AI_URL: &str = "https://www.meta.ai/";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    let mut item = UnlockItem::with_result(META_AI_NAME, state, region, reason.map(str::to_owned));
    // Batch 2 service: region judgement relies on page fields that may shift.
    item.experimental = true;
    item
}

/// Pure classification of the Meta AI landing-page probe response. Anti-bot
/// login walls degrade gracefully to `Unknown` instead of a false block.
pub(crate) fn parse_meta_ai_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let body_lower = body.to_ascii_lowercase();

    match status {
        StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => item(
            UnlockState::Blocked,
            None,
            Some("Meta AI is not available in this region"),
        ),
        StatusCode::FORBIDDEN => {
            if body_lower.contains("cloudflare") || body_lower.contains("captcha") {
                item(
                    UnlockState::Unknown,
                    None,
                    Some("Anti-bot challenge detected; availability unconfirmed"),
                )
            } else {
                item(
                    UnlockState::Unknown,
                    None,
                    Some("Meta AI returned 403 (WAF/TLS blocked); availability unconfirmed"),
                )
            }
        }
        s if s.is_success() => {
            if ["not available", "unsupported region", "coming soon"]
                .iter()
                .any(|marker| body_lower.contains(marker))
            {
                item(
                    UnlockState::Blocked,
                    None,
                    Some("Meta AI page reports the service is unavailable in this region"),
                )
            } else if ["login", "sign up", "log in"]
                .iter()
                .any(|marker| body_lower.contains(marker))
            {
                item(
                    UnlockState::Unknown,
                    None,
                    Some("Login wall detected; availability unconfirmed"),
                )
            } else {
                item(
                    UnlockState::Unlocked,
                    None,
                    Some("Meta AI reachable; account availability may still vary"),
                )
            }
        }
        _ => item(UnlockState::Failed, None, Some("Unexpected Meta AI response")),
    }
}

pub(super) async fn check_meta_ai(client: &Client) -> UnlockItem {
    let Ok(response) = client.get(META_AI_URL).send().await else {
        return item(UnlockState::Failed, None, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    parse_meta_ai_response(status, META_AI_URL, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_ai_unlocked_on_success() {
        let item = parse_meta_ai_response(StatusCode::OK, META_AI_URL, "<html>Meta AI assistant</html>");
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.experimental);
    }

    #[test]
    fn meta_ai_blocked_on_unsupported_marker() {
        let item = parse_meta_ai_response(
            StatusCode::OK,
            META_AI_URL,
            "This service is not available in your region",
        );
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn meta_ai_anti_bot_wall_is_unknown() {
        let item = parse_meta_ai_response(StatusCode::FORBIDDEN, META_AI_URL, "<html>cloudflare challenge</html>");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn meta_ai_failed_on_server_error() {
        let item = parse_meta_ai_response(StatusCode::BAD_GATEWAY, META_AI_URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
