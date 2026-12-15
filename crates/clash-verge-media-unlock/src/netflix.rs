use std::time::Duration;

use reqwest::{Client, StatusCode};

use clash_verge_logging::{Type, logging};

use super::{UnlockItem, types::UnlockState};

pub(crate) const NETFLIX_NAME: &str = "Netflix";

// lib.rs wraps every checker in a shared budget (`CHECK_BUDGET`); a
// per-request timeout above that ceiling is dead configuration.
const TIMEOUT: Duration = Duration::from_secs(7);

const TITLE_IDS: [&str; 2] = ["81280792", "70143836"];

fn item(state: UnlockState, reason: Option<&str>) -> UnlockItem {
    UnlockItem::with_result(NETFLIX_NAME, state, None, reason.map(str::to_owned))
}

/// Pure classification of a single Netflix title-page response.
pub(crate) fn parse_netflix_response(status: StatusCode, _url: &str, _body: &str) -> UnlockItem {
    match status {
        StatusCode::FORBIDDEN | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => {
            item(UnlockState::Blocked, Some("IP banned or region blocked by Netflix"))
        }
        StatusCode::NOT_FOUND => item(
            UnlockState::Restricted,
            Some("Originals Only: title catalog restricted for this region"),
        ),
        s if s.is_success() => item(
            UnlockState::Unlocked,
            Some("Title page reachable; domain reachability does not guarantee full catalog access"),
        ),
        _ => item(UnlockState::Failed, Some("Unexpected Netflix title response")),
    }
}

pub(super) async fn check_netflix(client: &Client) -> UnlockItem {
    // Always verify concrete title endpoints; CDN reachability alone never
    // counts as an unlock signal.
    let mut results = Vec::with_capacity(TITLE_IDS.len());
    for id in TITLE_IDS {
        let url = format!("https://www.netflix.com/title/{id}");
        match client.get(&url).timeout(TIMEOUT).send().await {
            Ok(response) => {
                let status = response.status();
                let body = super::utils::read_text_limited(response, super::utils::MAX_UNLOCK_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                results.push(parse_netflix_response(status, &url, &body));
            }
            Err(e) => {
                logging!(error, Type::Network, "Netflix title probe failed: {e}");
                results.push(item(UnlockState::Failed, Some("Network connection failed")));
            }
        }
    }

    let states: Vec<UnlockState> = results.iter().map(|r| r.state).collect();

    if states.contains(&UnlockState::Blocked) {
        return item(UnlockState::Blocked, Some("IP banned or region blocked by Netflix"));
    }

    if states.iter().all(|s| *s == UnlockState::Restricted) {
        return item(
            UnlockState::Restricted,
            Some("Originals Only: only Netflix Originals available in this region"),
        );
    }

    if states.contains(&UnlockState::Unlocked) {
        return check_region(client).await;
    }

    item(UnlockState::Failed, Some("Netflix title probes failed"))
}

fn parse_country_segment(candidate: &str) -> Option<&str> {
    let code = candidate.split('-').next()?;
    if code.len() == 2
        && code.chars().all(|c| c.is_ascii_alphabetic())
        && rust_iso3166::from_alpha2(&code.to_ascii_uppercase()).is_some()
    {
        Some(code)
    } else {
        None
    }
}

async fn check_region(client: &Client) -> UnlockItem {
    let response = match client
        .get("https://www.netflix.com/title/80018499")
        .timeout(TIMEOUT)
        .send()
        .await
    {
        Ok(res) => res,
        Err(e) => {
            logging!(error, Type::Network, "Netflix region probe failed: {e}");
            return item(
                UnlockState::Unlocked,
                Some("Titles reachable but region could not be resolved"),
            );
        }
    };

    let region = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .and_then(|location| {
            location
                .split('/')
                .nth(3)
                .and_then(parse_country_segment)
                .or_else(|| location.split('/').nth(1).and_then(parse_country_segment))
        })
        .or_else(|| response.url().path().split('/').nth(1).and_then(parse_country_segment));

    match region {
        Some(code) => UnlockItem::with_result(
            NETFLIX_NAME,
            UnlockState::Unlocked,
            Some(UnlockItem::region_label(code)),
            Some("Title page reachable; region resolved from response headers".to_owned()),
        ),
        None => item(
            UnlockState::Unlocked,
            Some("Titles reachable but region could not be resolved"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netflix_unlocked_on_success_title_page() {
        let item = parse_netflix_response(
            StatusCode::OK,
            "https://www.netflix.com/title/81280792",
            "<html></html>",
        );
        assert_eq!(item.state, UnlockState::Unlocked);
        assert_eq!(item.status, "Yes");
    }

    #[test]
    fn netflix_blocked_on_forbidden() {
        let item = parse_netflix_response(StatusCode::FORBIDDEN, "https://www.netflix.com/title/81280792", "");
        assert_eq!(item.state, UnlockState::Blocked);
        assert_eq!(item.status, "No");
    }

    #[test]
    fn netflix_restricted_on_originals_only() {
        // 404 on both titles means Originals Only, not a network failure.
        let item = parse_netflix_response(StatusCode::NOT_FOUND, "https://www.netflix.com/title/70143836", "");
        assert_eq!(item.state, UnlockState::Restricted);
        assert_eq!(item.status, "Restricted");
    }

    #[test]
    fn netflix_failed_on_server_error() {
        let item = parse_netflix_response(StatusCode::BAD_GATEWAY, "https://www.netflix.com/title/81280792", "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
