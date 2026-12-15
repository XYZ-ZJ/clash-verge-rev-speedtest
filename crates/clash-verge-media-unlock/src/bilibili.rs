use reqwest::Client;
use serde::Deserialize;

use crate::utils::{MAX_UNLOCK_BODY_BYTES, read_text_limited};

use super::{UnlockItem, types::UnlockState};

pub(crate) const BILIBILI_CHINA_MAINLAND_NAME: &str = "哔哩哔哩大陆";
const BILIBILI_CHINA_MAINLAND_URL: &str = "https://api.bilibili.com/pgc/player/web/playurl?avid=82846771&qn=0&type=&otype=json&ep_id=307247&fourk=1&fnver=0&fnval=16&module=bangumi";

pub(crate) const BILIBILI_HK_MC_TW_NAME: &str = "哔哩哔哩港澳台";
const BILIBILI_HK_MC_TW_URL: &str = "https://api.bilibili.com/pgc/player/web/playurl?avid=18281381&cid=29892777&qn=0&type=&otype=json&ep_id=183799&fourk=1&fnver=0&fnval=16&module=bangumi";

#[derive(Deserialize)]
struct BilibiliResponse {
    code: i64,
}

fn item(name: &str, state: UnlockState, reason: &str) -> UnlockItem {
    UnlockItem::with_result(name, state, None, Some(reason.to_owned()))
}

/// Pure classification of the bilibili playurl probe response code.
pub(crate) fn parse_bilibili_response(name: &str, code: i64) -> UnlockItem {
    match code {
        0 => item(name, UnlockState::Unlocked, "Playurl API returned code 0"),
        -10403 => item(
            name,
            UnlockState::Blocked,
            "Region-restricted content (API code -10403)",
        ),
        _ => item(name, UnlockState::Failed, "Unexpected bilibili API response code"),
    }
}

async fn check_bilibili(client: &Client, name: &str, url: &str) -> UnlockItem {
    let Ok(response) = client.get(url).send().await else {
        return item(name, UnlockState::Failed, "Network connection failed");
    };

    let Some(body) = read_text_limited(response, MAX_UNLOCK_BODY_BYTES).await else {
        return item(name, UnlockState::Failed, "Cannot read response body");
    };

    match serde_json::from_str::<BilibiliResponse>(&body) {
        Ok(parsed) => parse_bilibili_response(name, parsed.code),
        Err(_) => item(name, UnlockState::Failed, "Invalid bilibili API payload"),
    }
}

pub(super) async fn check_bilibili_china_mainland(client: &Client) -> UnlockItem {
    check_bilibili(client, BILIBILI_CHINA_MAINLAND_NAME, BILIBILI_CHINA_MAINLAND_URL).await
}

pub(super) async fn check_bilibili_hk_mc_tw(client: &Client) -> UnlockItem {
    check_bilibili(client, BILIBILI_HK_MC_TW_NAME, BILIBILI_HK_MC_TW_URL).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilibili_unlocked_on_code_zero() {
        let item = parse_bilibili_response(BILIBILI_CHINA_MAINLAND_NAME, 0);
        assert_eq!(item.state, UnlockState::Unlocked);
        assert_eq!(item.status, "Yes");
    }

    #[test]
    fn bilibili_blocked_on_region_code() {
        let item = parse_bilibili_response(BILIBILI_HK_MC_TW_NAME, -10403);
        assert_eq!(item.state, UnlockState::Blocked);
        assert!(item.reason.is_some());
    }

    #[test]
    fn bilibili_failed_on_unexpected_code() {
        let item = parse_bilibili_response(BILIBILI_CHINA_MAINLAND_NAME, -412);
        assert_eq!(item.state, UnlockState::Failed);
    }
}
