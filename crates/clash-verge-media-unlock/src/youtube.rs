use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};
use crate::utils::extract_quoted_field;

pub(crate) const YOUTUBE_PREMIUM_NAME: &str = "YouTube Premium";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(YOUTUBE_PREMIUM_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the YouTube Premium page probe response.
pub(crate) fn parse_youtube_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let region = extract_region(body).map(|code| UnlockItem::region_label(&code));
    let body_lower = body.to_ascii_lowercase();

    match status {
        s if s.is_success() => {
            if [
                "youtube premium is not available in your country",
                "premium is not available in your country",
                "premium is not available in your region",
            ]
            .iter()
            .any(|text| body_lower.contains(text))
            {
                item(
                    UnlockState::Blocked,
                    region,
                    Some("YouTube Premium is not available in this region"),
                )
            } else if ["youtube premium", "ad-free", r#""browseid":"spunlimited""#]
                .iter()
                .any(|text| body.contains(text))
            {
                item(
                    UnlockState::Unlocked,
                    region,
                    Some("Premium page reachable; subscription availability may still vary"),
                )
            } else if region.is_some() {
                item(
                    UnlockState::Unlocked,
                    region,
                    Some("Premium page reachable with region marker"),
                )
            } else {
                item(
                    UnlockState::Unknown,
                    region,
                    Some("Page lacks Premium markers; availability unconfirmed"),
                )
            }
        }
        StatusCode::FORBIDDEN => item(
            UnlockState::Unknown,
            region,
            Some("WAF challenge detected; not a regional block signal"),
        ),
        _ => item(UnlockState::Failed, region, Some("Unexpected YouTube Premium response")),
    }
}

pub(super) async fn check_youtube_premium(client: &Client) -> UnlockItem {
    let Ok(response) = client.get("https://www.youtube.com/premium?hl=en").send().await else {
        return item(UnlockState::Failed, None, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    parse_youtube_response(status, "https://www.youtube.com/premium?hl=en", &body)
}

fn extract_region(body: &str) -> Option<String> {
    ["GL", "countryCode", "country_code"]
        .iter()
        .find_map(|key| extract_quoted_field(body, key))
        .or_else(|| extract_country_code(body))
        .map(str::to_ascii_uppercase)
}

fn extract_country_code(body: &str) -> Option<&str> {
    let rest = body
        .split_once(r#"id="country-code""#)
        .or_else(|| body.split_once("id='country-code'"))?
        .1;

    let value = rest.split_once('>')?.1.split_once('<')?.0.trim();

    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://www.youtube.com/premium?hl=en";

    #[test]
    fn youtube_unlocked_with_premium_marker() {
        let body = r#"{"GL":"US"} YouTube Premium ad-free"#;
        let item = parse_youtube_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.region.is_some_and(|r| r.contains("US")));
    }

    #[test]
    fn youtube_blocked_on_not_available_marker() {
        let body = "YouTube Premium is not available in your country";
        let item = parse_youtube_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn youtube_failed_on_server_error() {
        let item = parse_youtube_response(StatusCode::INTERNAL_SERVER_ERROR, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
