use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};

pub(crate) const COPILOT_NAME: &str = "Copilot";

const HONEST_NOTE: &str = "Domain reachability does not guarantee account availability";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(COPILOT_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the Copilot landing-page probe response.
pub(crate) fn parse_copilot_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    match status {
        StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => item(
            UnlockState::Blocked,
            None,
            Some("Copilot is not available in this region"),
        ),
        StatusCode::FORBIDDEN => {
            if body.to_ascii_lowercase().contains("cloudflare") {
                item(
                    UnlockState::Unknown,
                    None,
                    Some("Cloudflare WAF challenge detected; not a regional block signal"),
                )
            } else {
                item(
                    UnlockState::Blocked,
                    None,
                    Some("Copilot returned 403 for this exit region"),
                )
            }
        }
        s if s.is_success() => item(UnlockState::Unlocked, None, Some(HONEST_NOTE)),
        _ => item(UnlockState::Failed, None, Some("Unexpected Copilot response")),
    }
}

pub(super) async fn check_copilot(client: &Client) -> UnlockItem {
    // Region is resolved through the Bing trace endpoint; the landing page
    // itself is behind a JS shell, so only its status is meaningful.
    let region = crate::utils::get_trace_location(client, "https://www.bing.com/cdn-cgi/trace")
        .await
        .map(|loc| UnlockItem::region_label(&loc));

    let Ok(response) = client.get("https://copilot.microsoft.com/").send().await else {
        return item(UnlockState::Failed, region, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    let mut parsed = parse_copilot_response(status, "https://copilot.microsoft.com/", &body);
    if parsed.region.is_none() {
        parsed.region = region;
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://copilot.microsoft.com/";

    #[test]
    fn copilot_unlocked_on_success() {
        let item = parse_copilot_response(StatusCode::OK, URL, "<html>copilot</html>");
        assert_eq!(item.state, UnlockState::Unlocked);
    }

    #[test]
    fn copilot_blocked_on_451() {
        let item = parse_copilot_response(StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS, URL, "");
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn copilot_waf_403_is_unknown() {
        let item = parse_copilot_response(StatusCode::FORBIDDEN, URL, "<html>cloudflare</html>");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn copilot_failed_on_server_error() {
        let item = parse_copilot_response(StatusCode::SERVICE_UNAVAILABLE, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
