use reqwest::{Client, StatusCode, header::USER_AGENT};
use serde::Deserialize;

use super::{UnlockItem, types::UnlockState};

pub(crate) const BAHAMUT_ANIME_NAME: &str = "Bahamut Anime";
const BAHAMUT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
                                  AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36";

#[derive(Deserialize)]
struct DeviceResponse {
    deviceid: String,
}

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(BAHAMUT_ANIME_NAME, state, region, reason.map(str::to_owned))
}

fn encode_query_component(input: &str) -> String {
    use std::fmt::Write as _;

    let mut encoded = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Pure classification of the Bahamut token endpoint response. Network or
/// read failures must map to `Failed`, never to a regional block.
pub(crate) fn parse_bahamut_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    match status {
        StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => {
            item(UnlockState::Blocked, None, Some("Region blocked by Bahamut Anime"))
        }
        s if s.is_success() => {
            if body.contains("animeSn") {
                item(
                    UnlockState::Unlocked,
                    None,
                    Some("Token endpoint returned anime payload"),
                )
            } else {
                item(
                    UnlockState::Unknown,
                    None,
                    Some("Token payload lacks anime marker; availability unconfirmed"),
                )
            }
        }
        _ => item(UnlockState::Failed, None, Some("Bahamut token request failed")),
    }
}

pub(super) async fn check_bahamut_anime(client: &Client) -> UnlockItem {
    let get = |url: &str| client.get(url).header(USER_AGENT, BAHAMUT_USER_AGENT);
    let device = get("https://ani.gamer.com.tw/ajax/getdeviceid.php").send().await.ok();

    let device = match device {
        Some(res) => res.json::<DeviceResponse>().await.ok(),
        None => None,
    };

    let Some(device) = device else {
        return item(
            UnlockState::Failed,
            None,
            Some("Cannot obtain Bahamut device id (network or parse failure)"),
        );
    };
    let device_id = device.deviceid.trim();
    if device_id.is_empty() {
        return item(UnlockState::Failed, None, Some("Empty Bahamut device id"));
    }

    let token_url = format!(
        "https://ani.gamer.com.tw/ajax/token.php?adID=89422&sn=37783&device={}",
        encode_query_component(device_id)
    );

    // A network/read failure on the token endpoint is a Failed state, not a
    // regional block.
    let parsed = match get(&token_url).send().await {
        Ok(res) => {
            let status = res.status();
            let body = crate::utils::read_text_limited(res, crate::utils::MAX_UNLOCK_BODY_BYTES)
                .await
                .unwrap_or_default();
            parse_bahamut_response(status, &token_url, &body)
        }
        Err(_) => item(
            UnlockState::Failed,
            None,
            Some("Network connection failed on token endpoint"),
        ),
    };

    if parsed.state != UnlockState::Unlocked {
        return parsed;
    }

    let region = match get("https://ani.gamer.com.tw/").send().await {
        Ok(res) => crate::utils::read_text_limited(res, crate::utils::MAX_UNLOCK_BODY_BYTES)
            .await
            .and_then(|body| {
                body.split_once("data-geo=\"")
                    .and_then(|(_, rest)| rest.split_once('"'))
                    .map(|(code, _)| UnlockItem::region_label(code))
            }),
        Err(_) => None,
    };

    UnlockItem::with_result(
        BAHAMUT_ANIME_NAME,
        UnlockState::Unlocked,
        region,
        Some("Token endpoint returned anime payload".to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bahamut_unlocked_with_anime_marker() {
        let body = r#"{"animeSn":"37783","data":[]}"#;
        let item = parse_bahamut_response(StatusCode::OK, "https://ani.gamer.com.tw/ajax/token.php", body);
        assert_eq!(item.state, UnlockState::Unlocked);
    }

    #[test]
    fn bahamut_blocked_on_forbidden() {
        let item = parse_bahamut_response(StatusCode::FORBIDDEN, "https://ani.gamer.com.tw/ajax/token.php", "");
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn bahamut_network_failure_is_failed_not_blocked() {
        // A 5xx transport-style failure must never be reported as a block.
        let item = parse_bahamut_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "https://ani.gamer.com.tw/ajax/token.php",
            "",
        );
        assert_eq!(item.state, UnlockState::Failed);
        assert_ne!(item.state, UnlockState::Blocked);
    }
}
