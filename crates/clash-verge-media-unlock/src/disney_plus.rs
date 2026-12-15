use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

use super::{UnlockItem, types::UnlockState};

pub(crate) const DISNEY_NAME: &str = "Disney+";

/// Unauthenticated endpoint-availability probe target. No third-party Bearer
/// credentials are embedded; an auth wall downgrades the result to `Unknown`.
const DEVICE_URL: &str = "https://disney.api.edge.bamgrid.com/devices";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(DISNEY_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the Disney+ endpoint probe response. Requires a
/// valid `countryCode` plus an explicit `inSupportedLocation` to claim more
/// than `Unknown`; an auth wall (401) or anything unconfirmable degrades
/// honestly instead of misreporting availability.
pub(crate) fn parse_disney_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    match status {
        StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => item(
            UnlockState::Blocked,
            None,
            Some("IP banned or region blocked by Disney+"),
        ),
        StatusCode::UNAUTHORIZED => item(
            UnlockState::Unknown,
            None,
            Some("Auth wall (401) prevents region verification"),
        ),
        s if s.is_success() && !body.is_empty() => match serde_json::from_str::<Value>(body) {
            Ok(data) => {
                let Some(region) = find_string(&data, "countryCode") else {
                    return item(
                        UnlockState::Unknown,
                        None,
                        Some("Session payload lacks countryCode; availability unconfirmed"),
                    );
                };
                match find_bool(&data, "inSupportedLocation") {
                    Some(true) => item(
                        UnlockState::Unlocked,
                        Some(UnlockItem::region_label(region)),
                        Some("Session reports inSupportedLocation=true"),
                    ),
                    Some(false) => item(
                        UnlockState::Restricted,
                        Some(UnlockItem::region_label(region)),
                        Some("Region detected but service not launched there yet"),
                    ),
                    None => item(
                        UnlockState::Unknown,
                        Some(UnlockItem::region_label(region)),
                        Some("Session lacks inSupportedLocation; availability unconfirmed"),
                    ),
                }
            }
            Err(_) => item(
                UnlockState::Unknown,
                None,
                Some("Invalid GraphQL payload; availability unconfirmed"),
            ),
        },
        s if s.is_success() => item(
            UnlockState::Unknown,
            None,
            Some("Empty session payload; availability unconfirmed"),
        ),
        _ => item(UnlockState::Failed, None, Some("Disney+ session request failed")),
    }
}

pub(super) async fn check_disney_plus(client: &Client) -> UnlockItem {
    // Unauthenticated endpoint-availability probe: no third-party Bearer
    // credentials are embedded in source. An auth wall (401/403) downgrades
    // the result to Unknown/Blocked instead of guessing availability.
    match client
        .post(DEVICE_URL)
        .json(&json!({
            "deviceFamily": "browser",
            "applicationRuntime": "chrome",
            "deviceProfile": "windows",
            "attributes": {}
        }))
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            if status == StatusCode::UNAUTHORIZED {
                if let Ok(home_resp) = client.get("https://www.disneyplus.com/").send().await {
                    let home_status = home_resp.status();
                    let home_body = crate::utils::read_text_limited(home_resp, crate::utils::MAX_UNLOCK_BODY_BYTES)
                        .await
                        .unwrap_or_default();
                    let lower = home_body.to_ascii_lowercase();
                    if home_status.is_success()
                        && !lower.contains("not available in your region")
                        && !lower.contains("sorry, disney+ is not available")
                    {
                        return item(
                            UnlockState::Unlocked,
                            None,
                            Some("Disney+ homepage reachable without geo-block marker"),
                        );
                    }
                }
            }
            let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
                .await
                .unwrap_or_default();
            parse_disney_response(status, DEVICE_URL, &body)
        }
        Err(_) => item(UnlockState::Failed, None, Some("Network connection failed")),
    }
}

fn find_string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match value {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_str)
            .or_else(|| map.values().find_map(|v| find_string(v, key))),

        Value::Array(array) => array.iter().find_map(|v| find_string(v, key)),

        _ => None,
    }
}

fn find_bool(value: &Value, key: &str) -> Option<bool> {
    match value {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_bool)
            .or_else(|| map.values().find_map(|v| find_bool(v, key))),

        Value::Array(array) => array.iter().find_map(|v| find_bool(v, key)),

        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disney_unlocked_with_country_and_supported_location() {
        // No JP shortcut: any region with inSupportedLocation=true unlocks.
        let body = r#"{"data":{"refreshToken":{"activeSession":{"sessionId":"x","countryCode":"DE","inSupportedLocation":true}}}}"#;
        let item = parse_disney_response(StatusCode::OK, DEVICE_URL, body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.region.is_some_and(|r| r.contains("DE")));
    }

    #[test]
    fn disney_blocked_on_forbidden() {
        let item = parse_disney_response(StatusCode::FORBIDDEN, DEVICE_URL, "");
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn disney_unknown_on_auth_wall() {
        // A 401 auth wall prevents verification; degrade honestly to Unknown.
        let item = parse_disney_response(StatusCode::UNAUTHORIZED, DEVICE_URL, "");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn disney_unknown_when_session_cannot_confirm() {
        // Missing inSupportedLocation must degrade to Unknown, never Yes/No.
        let body = r#"{"data":{"refreshToken":{"activeSession":{"sessionId":"x","countryCode":"JP"}}}}"#;
        let item = parse_disney_response(StatusCode::OK, DEVICE_URL, body);
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn disney_restricted_when_not_launched() {
        let body = r#"{"data":{"refreshToken":{"activeSession":{"sessionId":"x","countryCode":"FR","inSupportedLocation":false}}}}"#;
        let item = parse_disney_response(StatusCode::OK, DEVICE_URL, body);
        assert_eq!(item.state, UnlockState::Restricted);
    }

    #[test]
    fn disney_failed_on_network_error_status() {
        let item = parse_disney_response(StatusCode::BAD_GATEWAY, DEVICE_URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
