use reqwest::{Client, StatusCode, Url};

use super::{UnlockItem, types::UnlockState};

pub(crate) const SPOTIFY_NAME: &str = "Spotify";

/// Spotify's API signals regional blocks with non-standard status codes.
const BLOCKED_CODES: [u16; 3] = [320, 120, 403];

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(SPOTIFY_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the Spotify country-selector response. Parses the
/// JSON country field and `is_country_launched` when present; HTTP 320/120/403
/// and "not available" markers are regional blocks.
pub(crate) fn parse_spotify_response(status: StatusCode, url: &str, body: &str) -> UnlockItem {
    let code = status.as_u16();
    if BLOCKED_CODES.contains(&code) {
        return item(
            UnlockState::Blocked,
            None,
            Some("Spotify blocked this region (non-standard status code)"),
        );
    }

    let region = extract_region(Url::parse(url).ok().as_ref()).or_else(|| extract_region_from_body(body));

    if status.is_success() {
        if body.to_ascii_lowercase().contains("not available") {
            return item(
                UnlockState::Blocked,
                region,
                Some("Spotify reports the service is not available in this country"),
            );
        }
        if find_launched_flag(body) == Some(false) {
            return item(
                UnlockState::Blocked,
                region,
                Some("Country detected but Spotify is not launched there"),
            );
        }
        return item(
            UnlockState::Unlocked,
            region,
            Some("Country selector reachable; account availability may still vary"),
        );
    }

    item(
        UnlockState::Failed,
        region,
        Some("Unexpected Spotify country-selector response"),
    )
}

pub(super) async fn check_spotify(client: &Client) -> UnlockItem {
    let url = "https://www.spotify.com/api/content/v1/country-selector?platform=web&format=json";
    match client.get(url).send().await {
        Ok(response) => {
            let status = response.status();
            let final_url = response.url().clone();
            let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
                .await
                .unwrap_or_default();
            parse_spotify_response(status, final_url.as_str(), &body)
        }
        Err(_) => item(UnlockState::Failed, None, Some("Network connection failed")),
    }
}

fn find_launched_flag(body: &str) -> Option<bool> {
    let (_, rest) = body.split_once("\"is_country_launched\"")?;
    let value = rest.split_once(':')?.1.trim_start();
    if value.starts_with("true") {
        Some(true)
    } else if value.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn extract_region(url: Option<&Url>) -> Option<String> {
    let segment = url?.path_segments()?.next()?;

    if segment.is_empty() || segment == "api" {
        return None;
    }

    let code = segment.split('-').next()?.to_ascii_uppercase();

    Some(UnlockItem::region_label(&code))
}

fn extract_region_from_body(body: &str) -> Option<String> {
    let code = body
        .split_once("\"countryCode\":\"")?
        .1
        .split_once('"')?
        .0
        .to_ascii_uppercase();

    (!code.is_empty()).then(|| UnlockItem::region_label(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://www.spotify.com/api/content/v1/country-selector?platform=web&format=json";

    #[test]
    fn spotify_unlocked_with_country_json() {
        let body = r#"{"countryCode":"US","is_country_launched":true,"name":"United States"}"#;
        let item = parse_spotify_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.region.is_some_and(|r| r.contains("US")));
    }

    #[test]
    fn spotify_blocked_on_status_320() {
        let status = StatusCode::from_u16(320).unwrap_or(StatusCode::IM_A_TEAPOT);
        let item = parse_spotify_response(status, URL, "");
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn spotify_blocked_on_not_available_marker() {
        let body = r#"{"message":"not available in your country"}"#;
        let item = parse_spotify_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn spotify_failed_on_server_error() {
        let item = parse_spotify_response(StatusCode::INTERNAL_SERVER_ERROR, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
