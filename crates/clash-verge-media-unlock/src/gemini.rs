use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};

pub(crate) const GEMINI_NAME: &str = "Gemini";
const BLOCKED_CODES: [&str; 9] = ["CHN", "RUS", "BLR", "CUB", "IRN", "PRK", "SYR", "HKG", "MAC"];
const REGION_MARKER: &str = ",2,1,200,\"";

const HONEST_NOTE: &str = "Domain reachability does not guarantee account availability";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(GEMINI_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the Gemini landing-page probe response. Extracts
/// the 3-letter region code from the page marker; known restricted codes are
/// regional blocks, WAF-style failures degrade to Unknown.
pub(crate) fn parse_gemini_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let Some(code) = body
        .split_once(REGION_MARKER)
        .and_then(|(_, rest)| rest.get(..3))
        .filter(|code| code.bytes().all(|c| c.is_ascii_uppercase()))
    else {
        return match status {
            s if s.is_success() => item(
                UnlockState::Unknown,
                None,
                Some("Page lacks region marker; availability unconfirmed"),
            ),
            StatusCode::FORBIDDEN => item(
                UnlockState::Unknown,
                None,
                Some("WAF challenge detected; not a regional block signal"),
            ),
            _ => item(UnlockState::Failed, None, Some("Gemini probe failed")),
        };
    };

    let region = Some(UnlockItem::region_label(code));

    match status {
        s if s.is_success() => {
            if BLOCKED_CODES.contains(&code) {
                item(
                    UnlockState::Blocked,
                    region,
                    Some("Exit region is on Gemini's known restricted list"),
                )
            } else {
                item(UnlockState::Unlocked, region, Some(HONEST_NOTE))
            }
        }
        StatusCode::FORBIDDEN => item(
            UnlockState::Unknown,
            region,
            Some("WAF challenge detected; not a regional block signal"),
        ),
        _ => item(UnlockState::Failed, region, Some("Unexpected Gemini response")),
    }
}

pub(super) async fn check_gemini(client: &Client) -> UnlockItem {
    let Ok(response) = client.get("https://gemini.google.com").send().await else {
        return item(UnlockState::Failed, None, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    parse_gemini_response(status, "https://gemini.google.com", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://gemini.google.com";

    #[test]
    fn gemini_unlocked_with_supported_region() {
        let body = format!("prefix{REGION_MARKER}JPN],...");
        let item = parse_gemini_response(StatusCode::OK, URL, &body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.region.is_some_and(|r| r.contains("JPN")));
    }

    #[test]
    fn gemini_blocked_on_restricted_region() {
        let body = format!("prefix{REGION_MARKER}CHN],...");
        let item = parse_gemini_response(StatusCode::OK, URL, &body);
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn gemini_waf_403_is_unknown() {
        let item = parse_gemini_response(StatusCode::FORBIDDEN, URL, "");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn gemini_failed_on_server_error() {
        let item = parse_gemini_response(StatusCode::BAD_GATEWAY, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
