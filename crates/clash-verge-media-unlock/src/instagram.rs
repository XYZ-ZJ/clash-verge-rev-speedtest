use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};

pub(crate) const INSTAGRAM_NAME: &str = "Instagram Audio";

const POST_URL: &str = "https://www.instagram.com/p/Ca5GH1jLvJN/embed/captioned/";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(INSTAGRAM_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the Instagram embed-page probe response. The
/// `should_mute_audio` flag is the audio-availability signal; login walls and
/// rate limits degrade to `Unknown` without hammering GraphQL.
pub(crate) fn parse_instagram_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let body_compact = body.replace(' ', "");

    match status {
        StatusCode::TOO_MANY_REQUESTS => item(
            UnlockState::Unknown,
            None,
            Some("Instagram rate limited; audio availability unconfirmed"),
        ),
        StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => item(
            UnlockState::Unknown,
            None,
            Some("Login wall detected; audio availability unconfirmed"),
        ),
        s if s.is_success() => {
            if body_compact.contains("\"should_mute_audio\":false") {
                item(
                    UnlockState::Unlocked,
                    None,
                    Some("Embed page reports audio enabled (should_mute_audio=false)"),
                )
            } else if body_compact.contains("\"should_mute_audio\":true") {
                item(
                    UnlockState::Blocked,
                    None,
                    Some("Embed page reports audio muted for this region (should_mute_audio=true)"),
                )
            } else {
                item(
                    UnlockState::Unknown,
                    None,
                    Some("Embed page lacks audio marker; availability unconfirmed"),
                )
            }
        }
        _ => item(UnlockState::Failed, None, Some("Unexpected Instagram response")),
    }
}

pub(super) async fn check_instagram_audio(client: &Client) -> UnlockItem {
    let Ok(response) = client.get(POST_URL).send().await else {
        return item(UnlockState::Failed, None, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    parse_instagram_response(status, POST_URL, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instagram_unlocked_when_audio_enabled() {
        let body = r#"{"content":{"should_mute_audio":false}}"#;
        let item = parse_instagram_response(StatusCode::OK, POST_URL, body);
        assert_eq!(item.state, UnlockState::Unlocked);
    }

    #[test]
    fn instagram_blocked_when_audio_muted() {
        let body = r#"{"content":{"should_mute_audio":true}}"#;
        let item = parse_instagram_response(StatusCode::OK, POST_URL, body);
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn instagram_login_wall_is_unknown() {
        let item = parse_instagram_response(StatusCode::UNAUTHORIZED, POST_URL, "");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn instagram_rate_limit_is_unknown() {
        let item = parse_instagram_response(StatusCode::TOO_MANY_REQUESTS, POST_URL, "");
        assert_eq!(item.state, UnlockState::Unknown);
    }
}
