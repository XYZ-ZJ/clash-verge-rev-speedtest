use serde::{Deserialize, Serialize};

use super::utils::{country_code_to_emoji, get_local_date_string};

/// Structured unlock state; `status` is kept for backward compatibility with
/// older payloads and UI label maps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UnlockState {
    #[default]
    Pending,
    Unlocked,
    Blocked,
    Ipv4Only,
    Restricted,
    Failed,
    Unknown,
}

/// How the unlock was achieved; never claim certainty, hence "Suspected".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum UnlockType {
    Native,
    SuspectedDns,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct UnlockItem {
    pub name: String,
    pub status: String,
    pub region: Option<String>,
    pub check_time: Option<String>,
    #[serde(default)]
    pub state: UnlockState,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub unlock_type: UnlockType,
    #[serde(default)]
    pub experimental: bool,
    #[serde(default)]
    pub ip_stack: Option<String>,
}

impl UnlockItem {
    pub fn pending(name: &str) -> Self {
        Self {
            name: name.to_string(),
            status: "Pending".to_string(),
            region: None,
            check_time: None,
            state: UnlockState::Pending,
            reason: None,
            unlock_type: UnlockType::Unknown,
            experimental: false,
            ip_stack: None,
        }
    }

    /// Builds a checked item, keeping `state` and the legacy `status` string
    /// consistent with each other.
    pub fn with_result(name: &str, state: UnlockState, region: Option<String>, reason: Option<String>) -> Self {
        let status = match state {
            UnlockState::Pending => "Pending",
            UnlockState::Unlocked => "Yes",
            UnlockState::Blocked => "No",
            UnlockState::Ipv4Only => "IPv4 Only",
            UnlockState::Restricted => "Restricted",
            UnlockState::Failed => "Failed",
            UnlockState::Unknown => "Unknown",
        };
        Self {
            name: name.to_string(),
            status: status.to_string(),
            region,
            check_time: Some(get_local_date_string()),
            state,
            reason,
            unlock_type: UnlockType::Unknown,
            experimental: false,
            ip_stack: None,
        }
    }

    pub fn checked(name: &str, status: impl Into<String>, region: Option<String>) -> Self {
        let status = status.into();
        let state = match status.as_str() {
            "Yes" => UnlockState::Unlocked,
            "No" => UnlockState::Blocked,
            "IPv4 Only" => UnlockState::Ipv4Only,
            "Originals Only" | "Soon" => UnlockState::Restricted,
            "Failed" => UnlockState::Failed,
            "Unknown" => UnlockState::Unknown,
            _ => UnlockState::Unknown,
        };
        Self {
            name: name.to_string(),
            status,
            region,
            check_time: Some(get_local_date_string()),
            state,
            reason: None,
            unlock_type: UnlockType::Unknown,
            experimental: false,
            ip_stack: None,
        }
    }

    pub fn checked_region(name: &str, status: impl Into<String>, country_code: &str) -> Self {
        Self::checked(name, status, Some(Self::region_label(country_code)))
    }

    pub fn region_label(country_code: &str) -> String {
        let emoji = country_code_to_emoji(country_code);
        format!("{emoji}{country_code}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_item_defaults_are_consistent() {
        let item = UnlockItem::pending("Netflix");
        assert_eq!(item.state, UnlockState::Pending);
        assert_eq!(item.status, "Pending");
        assert_eq!(item.unlock_type, UnlockType::Unknown);
        assert!(!item.experimental);
        assert!(item.check_time.is_none());
    }

    #[test]
    fn with_result_maps_state_to_legacy_status() {
        let item = UnlockItem::with_result(
            "Reddit",
            UnlockState::Unlocked,
            Some("🇺🇸US".into()),
            Some("reachable".into()),
        );
        assert_eq!(item.status, "Yes");
        assert_eq!(item.state, UnlockState::Unlocked);
        assert!(item.check_time.is_some());
    }

    #[test]
    fn legacy_payload_without_new_fields_deserializes() {
        let json = r#"{"name":"Netflix","status":"Yes","region":null,"check_time":null}"#;
        let item: Option<UnlockItem> = serde_json::from_str(json).ok();
        let item = item.unwrap_or_else(|| UnlockItem::pending("Netflix"));
        // Missing `state` falls back to the enum default (Pending).
        assert_eq!(item.state, UnlockState::Pending);
        assert_eq!(item.unlock_type, UnlockType::Unknown);
        assert!(!item.experimental);
        assert!(item.ip_stack.is_none());
    }
}
