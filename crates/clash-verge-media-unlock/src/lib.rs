use std::time::Duration;

use reqwest::Client;
use tokio::task::JoinSet;

use clash_verge_logging::{Type, logging};

mod bahamut;
mod bilibili;
mod chatgpt;
mod claude;
mod copilot;
mod disney_plus;
mod gemini;
mod instagram;
mod meta_ai;
mod muse;
mod netflix;
mod prime_video;
mod reddit;
mod spotify;
mod tiktok;
mod types;
mod utils;
mod youtube;

pub use types::{UnlockItem, UnlockState, UnlockType};

const MAX_CONCURRENT_CHECKS: usize = 4;
/// Shared per-item check budget; every checker must finish within this
/// ceiling or the item is reported as `Failed`.
const CHECK_BUDGET: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnlockCheck {
    BilibiliChinaMainland,
    BilibiliHkMcTw,
    ChatGptWeb,
    Claude,
    Copilot,
    Gemini,
    MetaAi,
    MuseAi,
    YouTubePremium,
    BahamutAnime,
    Netflix,
    DisneyPlus,
    PrimeVideo,
    Spotify,
    TikTok,
    Reddit,
    InstagramAudio,
}

impl UnlockCheck {
    const ALL: &[Self] = &[
        Self::BilibiliChinaMainland,
        Self::BilibiliHkMcTw,
        Self::ChatGptWeb,
        Self::Claude,
        Self::Copilot,
        Self::Gemini,
        Self::MetaAi,
        Self::MuseAi,
        Self::YouTubePremium,
        Self::BahamutAnime,
        Self::Netflix,
        Self::DisneyPlus,
        Self::PrimeVideo,
        Self::Spotify,
        Self::TikTok,
        Self::Reddit,
        Self::InstagramAudio,
    ];

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|check| check.name() == name)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::BilibiliChinaMainland => bilibili::BILIBILI_CHINA_MAINLAND_NAME,
            Self::BilibiliHkMcTw => bilibili::BILIBILI_HK_MC_TW_NAME,
            Self::ChatGptWeb => chatgpt::CHATGPT_WEB_NAME,
            Self::Claude => claude::CLAUDE_NAME,
            Self::Copilot => copilot::COPILOT_NAME,
            Self::Gemini => gemini::GEMINI_NAME,
            Self::MetaAi => meta_ai::META_AI_NAME,
            Self::MuseAi => muse::MUSE_AI_NAME,
            Self::YouTubePremium => youtube::YOUTUBE_PREMIUM_NAME,
            Self::BahamutAnime => bahamut::BAHAMUT_ANIME_NAME,
            Self::Netflix => netflix::NETFLIX_NAME,
            Self::DisneyPlus => disney_plus::DISNEY_NAME,
            Self::PrimeVideo => prime_video::PRIME_VIDEO_NAME,
            Self::Spotify => spotify::SPOTIFY_NAME,
            Self::TikTok => tiktok::TIKTOK_NAME,
            Self::Reddit => reddit::REDDIT_NAME,
            Self::InstagramAudio => instagram::INSTAGRAM_NAME,
        }
    }

    async fn check(self, client: &Client) -> UnlockItem {
        match self {
            Self::BilibiliChinaMainland => bilibili::check_bilibili_china_mainland(client).await,
            Self::BilibiliHkMcTw => bilibili::check_bilibili_hk_mc_tw(client).await,
            Self::ChatGptWeb => chatgpt::check_chatgpt(client).await,
            Self::Claude => claude::check_claude(client).await,
            Self::Copilot => copilot::check_copilot(client).await,
            Self::Gemini => gemini::check_gemini(client).await,
            Self::MetaAi => meta_ai::check_meta_ai(client).await,
            Self::MuseAi => muse::check_muse_ai(client).await,
            Self::YouTubePremium => youtube::check_youtube_premium(client).await,
            Self::BahamutAnime => bahamut::check_bahamut_anime(client).await,
            Self::Netflix => netflix::check_netflix(client).await,
            Self::DisneyPlus => disney_plus::check_disney_plus(client).await,
            Self::PrimeVideo => prime_video::check_prime_video(client).await,
            Self::Spotify => spotify::check_spotify(client).await,
            Self::TikTok => tiktok::check_tiktok(client).await,
            Self::Reddit => reddit::check_reddit(client).await,
            Self::InstagramAudio => instagram::check_instagram_audio(client).await,
        }
    }

    async fn check_with_timeout(self, client: &Client) -> UnlockItem {
        // Shared budget for every checker; an individual checker's own
        // timeout must not exceed this ceiling or it can never fire.
        tokio::time::timeout(CHECK_BUDGET, self.check(client))
            .await
            .unwrap_or_else(|_| {
                UnlockItem::with_result(
                    self.name(),
                    UnlockState::Failed,
                    None,
                    Some("Check budget exceeded".to_owned()),
                )
            })
    }
}

pub fn default_unlock_items() -> Vec<UnlockItem> {
    UnlockCheck::ALL
        .iter()
        .map(|check| UnlockItem::pending(check.name()))
        .collect()
}

pub async fn check_media_unlock<F>(client: &Client, on_complete: F) -> Vec<UnlockItem>
where
    F: Fn(&UnlockItem) + Send,
{
    let mut tasks = JoinSet::new();
    let mut checks = UnlockCheck::ALL.iter().copied();
    let spawn = |tasks: &mut JoinSet<UnlockItem>, check: UnlockCheck| {
        let client = client.clone();
        tasks.spawn(async move { check.check_with_timeout(&client).await });
    };

    for check in checks.by_ref().take(MAX_CONCURRENT_CHECKS) {
        spawn(&mut tasks, check);
    }

    let mut results = Vec::new();
    while let Some(res) = tasks.join_next().await {
        match res {
            Ok(item) => {
                on_complete(&item);
                results.push(item);
            }
            Err(e) => logging!(error, Type::Network, "任务执行失败: {e}"),
        }

        if let Some(check) = checks.next() {
            spawn(&mut tasks, check);
        }
    }

    results
}

pub async fn check_media_unlock_item(client: &Client, name: &str) -> Result<UnlockItem, String> {
    let check = UnlockCheck::from_name(name).ok_or_else(|| format!("未知的流媒体检测项目: {name}"))?;

    Ok(check.check_with_timeout(client).await)
}

#[cfg(test)]
mod tests {
    use super::utils::{classify_restricted_status, extract_quoted_field};
    use reqwest::StatusCode;

    #[test]
    fn extract_quoted_field_skips_null_and_finds_later_string() {
        let body = r#"{"region": null, "other": 1, "region": "JP"}"#;
        assert_eq!(extract_quoted_field(body, "region"), Some("JP"));
    }

    #[test]
    fn classify_restricted_status_maps_forbidden_and_errors() {
        assert_eq!(classify_restricted_status(StatusCode::FORBIDDEN), Some("No"));
        assert_eq!(
            classify_restricted_status(StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS),
            Some("No")
        );
        assert_eq!(classify_restricted_status(StatusCode::BAD_GATEWAY), Some("Failed"));
        assert_eq!(classify_restricted_status(StatusCode::OK), None);
    }
}
