use super::CmdResult;
use crate::cmd::StringifyErr as _;
use crate::config::Config;
use crate::mcp::{
    self, McpRuntimeStatus,
    prompt::{McpOnboardingInfo, build_onboarding_prompt},
    secret,
};

#[tauri::command]
#[specta::specta]
pub fn get_mcp_status() -> McpRuntimeStatus {
    mcp::runtime_status()
}

#[tauri::command]
#[specta::specta]
pub async fn regenerate_mcp_key() -> CmdResult<String> {
    let key = secret::regenerate_key().await.stringify_err()?;
    mcp::reload_token_in_memory(key.clone());
    Ok(key)
}

#[tauri::command]
#[specta::specta]
pub async fn ensure_mcp_key() -> CmdResult<String> {
    let key = secret::ensure_key_exists().await.stringify_err()?;
    mcp::reload_token_in_memory(key.clone());
    Ok(key)
}

#[tauri::command]
#[specta::specta]
pub async fn get_mcp_onboarding_prompt() -> CmdResult<McpOnboardingInfo> {
    let verge = Config::verge().await.data_arc();
    let port = mcp::active_port().unwrap_or_else(|| verge.mcp_port.unwrap_or(mcp::DEFAULT_MCP_PORT));
    let auth_mode = mcp::normalize_auth_mode(verge.mcp_auth_mode.as_deref());
    let token = if auth_mode == "token" {
        Some(secret::ensure_key_exists().await.stringify_err()?)
    } else {
        None
    };
    Ok(build_onboarding_prompt(port, &auth_mode, token.as_deref()))
}
