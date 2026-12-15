use reqwest::{Client, StatusCode};

use super::{UnlockItem, types::UnlockState};

pub(crate) const CLAUDE_NAME: &str = "Claude";

const BLOCKED_CODES: &[&str] = &["AF", "BY", "CN", "CU", "HK", "IR", "KP", "MO", "RU", "SY"];

const HONEST_NOTE: &str = "Domain reachability does not guarantee account availability";

fn item(state: UnlockState, region: Option<String>, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(CLAUDE_NAME, state, region, reason.map(str::to_owned))
}

/// Pure classification of the Claude trace probe response. Extracts the exit
/// region from `loc=` lines; known restricted codes are regional blocks,
/// while WAF-style failures degrade to Unknown rather than Blocked.
pub(crate) fn parse_claude_response(status: StatusCode, _url: &str, body: &str) -> UnlockItem {
    let Some(code) = body
        .lines()
        .find_map(|line| line.trim().strip_prefix("loc="))
        .map(|code| code.trim().to_ascii_uppercase())
        .filter(|code| !code.is_empty())
    else {
        return match status {
            s if s.is_success() => item(
                UnlockState::Unknown,
                None,
                Some("Trace payload lacks region field; availability unconfirmed"),
            ),
            StatusCode::FORBIDDEN => item(
                UnlockState::Unknown,
                None,
                Some("WAF challenge detected; not a regional block signal"),
            ),
            _ => item(UnlockState::Failed, None, Some("Claude trace probe failed")),
        };
    };

    let region = Some(UnlockItem::region_label(&code));

    match status {
        s if s.is_success() => {
            if BLOCKED_CODES.contains(&code.as_str()) {
                item(
                    UnlockState::Blocked,
                    region,
                    Some("Exit region is on Claude's known restricted list"),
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
        _ => item(UnlockState::Failed, region, Some("Unexpected Claude trace response")),
    }
}

pub(super) async fn check_claude(client: &Client) -> UnlockItem {
    let Ok(response) = client.get("https://claude.ai/cdn-cgi/trace").send().await else {
        return item(UnlockState::Failed, None, Some("Network connection failed"));
    };

    let status = response.status();
    let body = crate::utils::read_text_limited(response, crate::utils::MAX_UNLOCK_BODY_BYTES)
        .await
        .unwrap_or_default();

    parse_claude_response(status, "https://claude.ai/cdn-cgi/trace", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://claude.ai/cdn-cgi/trace";

    #[test]
    fn claude_unlocked_with_supported_region() {
        let body = "h=claude.ai\nloc=SG\nsni=1\n";
        let item = parse_claude_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.region.is_some_and(|r| r.contains("SG")));
    }

    #[test]
    fn claude_blocked_on_restricted_region() {
        let body = "h=claude.ai\nloc=CN\nsni=1\n";
        let item = parse_claude_response(StatusCode::OK, URL, body);
        assert_eq!(item.state, UnlockState::Blocked);
    }

    #[test]
    fn claude_waf_403_is_unknown() {
        let item = parse_claude_response(StatusCode::FORBIDDEN, URL, "");
        assert_eq!(item.state, UnlockState::Unknown);
    }

    #[test]
    fn claude_failed_on_network_error_status() {
        let item = parse_claude_response(StatusCode::GATEWAY_TIMEOUT, URL, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
