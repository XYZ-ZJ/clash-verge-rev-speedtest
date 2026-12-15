use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};

pub(crate) const PRIME_VIDEO_NAME: &str = "Prime Video";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    let mut item = UnlockItem::with_result(PRIME_VIDEO_NAME, state, region, reason.map(str::to_owned));
    // Batch 2 service: judgement signals are account/catalog sensitive.
    item.experimental = true;
    item
}

/// Pure classification of the Prime Video landing-page probe response.
pub(crate) fn parse_prime_video_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    match status {
        StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => item(
            UnlockState::Blocked,
            None,
            Some("Prime Video blocked this region or WAF challenge detected"),
        ),
        s if s.is_success() => {
            if is_service_restricted(body) {
                item(
                    UnlockState::Blocked,
                    None,
                    Some("Prime Video reports the service is restricted in this region"),
                )
            } else if let Some(region) = extract_territory(body) {
                item(
                    UnlockState::Unlocked,
                    Some(UnlockItem::region_label(region)),
                    Some("Territory resolved; catalog availability may still vary by account"),
                )
            } else {
                item(
                    UnlockState::Unlocked,
                    None,
                    Some("Prime Video homepage reachable without geo-block marker"),
                )
            }
        }
        _ => item(UnlockState::Failed, None, Some("Unexpected Prime Video response")),
    }
}

pub(super) async fn check_prime_video(client: &Client) -> UnlockItem {
    let Ok(response) = client.get("https://www.primevideo.com").send().await else {
        return item(UnlockState::Failed, None, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    parse_prime_video_response(status, "https://www.primevideo.com", &body)
}

/// True when the payload marks `isServiceRestricted` as `true`.
fn is_service_restricted(body: &str) -> bool {
    let Some((_, rest)) = body.split_once("isServiceRestricted") else {
        return false;
    };
    // Skip the key's closing quote before inspecting the boolean value.
    let rest = rest.trim_start().trim_start_matches('"').trim_start();
    rest.strip_prefix(':')
        .is_some_and(|value| value.trim_start().starts_with("true"))
}

fn extract_territory(body: &str) -> Option<&str> {
    body.split_once(r#""currentTerritory":""#)
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(region, _)| region)
        .filter(|region| !region.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://www.primevideo.com";

    #[test]
    fn prime_video_unlocked_with_territory() {
        let body = r#"{"currentTerritory":"US8","isServiceRestricted":false}"#;
        let item = parse_prime_video_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.experimental);
        assert!(item.region.is_some_and(|r| r.contains("US8")));
    }

    #[test]
    fn prime_video_blocked_on_restricted_marker() {
        let body = r#"{"isServiceRestricted":true}"#;
        let item = parse_prime_video_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn prime_video_failed_on_server_error() {
        let item = parse_prime_video_response(StatusCode::BAD_GATEWAY, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
