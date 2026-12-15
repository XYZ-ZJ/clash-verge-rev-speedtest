use reqwest::{Client, StatusCode};

use crate::utils::{MAX_UNLOCK_BODY_BYTES, classify_restricted_status, get_trace_location, read_text_limited};

use super::{UnlockItem, types::UnlockState};

pub(crate) const MUSE_AI_NAME: &str = "Muse AI";

const MUSE_URL: &str = "https://muse.ai";
const CLOUDFLARE_TRACE_URL: &str = "https://www.cloudflare.com/cdn-cgi/trace";

// The aymh ("Are You a Human") gateway answers plain HTTP requests with a
// generic Meta error page that always contains the Facebook logo asset.
const AYMH_ERROR_MARKERS: &[&str] = &["Sorry, something went wrong", "static.facebook.com/images/logos"];

fn item(state: UnlockState, region: Option<String>, reason: &str) -> UnlockItem {
    UnlockItem::with_result(MUSE_AI_NAME, state, region, Some(reason.to_owned()))
}

/// Pure classification of the Muse AI probe response.
pub(crate) fn parse_muse_response(status: StatusCode, landed_on_aymh: bool, body: &str) -> UnlockItem {
    // Every region is redirected to the aymh anti-bot gateway before the app
    // loads, and a non-browser HTTP client cannot finish the JavaScript
    // challenge. Reaching the gateway only proves the exit can connect to
    // Muse's auth infrastructure, so availability is reported as `Restricted`.
    let behind_anti_bot = landed_on_aymh || AYMH_ERROR_MARKERS.iter().any(|marker| body.contains(marker));

    if behind_anti_bot {
        item(
            UnlockState::Restricted,
            None,
            "Anti-bot gateway blocks plain HTTP clients; availability cannot be verified",
        )
    } else if status.is_success() {
        item(UnlockState::Unlocked, None, "Landing page reachable")
    } else {
        let state = match classify_restricted_status(status) {
            Some("No") => UnlockState::Blocked,
            _ => UnlockState::Failed,
        };
        item(state, None, "Unexpected Muse AI response")
    }
}

pub(super) async fn check_muse_ai(client: &Client) -> UnlockItem {
    // muse.ai itself is served by Vercel, so resolve the exit region through
    // the generic Cloudflare trace endpoint instead of a service-specific one.
    let region = get_trace_location(client, CLOUDFLARE_TRACE_URL)
        .await
        .map(|code| code.trim().to_ascii_uppercase())
        .map(|code| UnlockItem::region_label(&code));

    let Ok(response) = client.get(MUSE_URL).send().await else {
        return item(UnlockState::Failed, region, "Network connection failed");
    };

    let status = response.status();
    let landed_on_aymh = response.url().host_str() == Some("auth.muse.ai");
    let Some(body) = read_text_limited(response, MAX_UNLOCK_BODY_BYTES).await else {
        return item(UnlockState::Failed, region, "Cannot read response body");
    };

    let mut parsed = parse_muse_response(status, landed_on_aymh, &body);
    if parsed.region.is_none() {
        parsed.region = region;
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muse_unlocked_on_success() {
        let item = parse_muse_response(StatusCode::OK, false, "<html>muse</html>");
        assert_eq!(item.state, UnlockState::Unlocked);
    }

    #[test]
    fn muse_restricted_behind_anti_bot() {
        let item = parse_muse_response(StatusCode::OK, true, "static.facebook.com/images/logos/fb.png");
        assert_eq!(item.state, UnlockState::Restricted);
    }

    #[test]
    fn muse_failed_on_server_error() {
        let item = parse_muse_response(StatusCode::SERVICE_UNAVAILABLE, false, "");
        assert_eq!(item.state, UnlockState::Failed);
    }
}
