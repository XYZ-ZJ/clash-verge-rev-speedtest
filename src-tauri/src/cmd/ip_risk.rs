use super::CmdResult;
use crate::{
    cmd::StringifyErr as _,
    feat::{
        egress::{BackendEgressProbe, CardIpInfo},
        ip_risk::{IpRiskKeyStatus, IpRiskReport, RiskSourceId},
    },
};

#[tauri::command]
#[specta::specta]
pub async fn query_ip_risk(
    ip: String,
    enabled_sources: Option<Vec<RiskSourceId>>,
    force_refresh: Option<bool>,
) -> CmdResult<IpRiskReport> {
    crate::feat::ip_risk::query_ip_risk(ip, enabled_sources, force_refresh)
        .await
        .stringify_err()
}

#[tauri::command]
#[specta::specta]
pub async fn get_ip_risk_key_status() -> CmdResult<Vec<IpRiskKeyStatus>> {
    crate::feat::ip_risk::get_ip_risk_key_status().await.stringify_err()
}

#[tauri::command]
#[specta::specta]
pub async fn set_ip_risk_api_key(source: RiskSourceId, key: String) -> CmdResult {
    crate::feat::ip_risk::save_ip_risk_api_key(source, key)
        .await
        .stringify_err()
}

#[tauri::command]
#[specta::specta]
pub async fn probe_egress_endpoints(force_refresh: Option<bool>) -> CmdResult<BackendEgressProbe> {
    crate::feat::egress::probe_backend_egress(force_refresh)
        .await
        .stringify_err()
}

#[tauri::command]
#[specta::specta]
pub async fn get_card_ip_info(force_refresh: Option<bool>) -> CmdResult<CardIpInfo> {
    crate::feat::egress::get_card_ip_info(force_refresh)
        .await
        .stringify_err()
}
