use crate::config::Config;
use crate::core::runstate::RUN_STATE;
use crate::feat;
use crate::utils::help;
use anyhow::{Result, bail};
use serde_json::{Value, json};

/// All registered resources, filtered by what the runtime policy permits.
pub fn list_resources(policy: &crate::mcp::RuntimePolicy) -> Vec<Value> {
    vec![
        json!({
            "uri": "clash-verge://status",
            "name": "Clash Verge Runtime Status",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "clash-verge://verge-config",
            "name": "Clash Verge Settings (Sanitized)",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "clash-verge://profiles",
            "name": "Profiles List (Sanitized)",
            "mimeType": "application/json"
        }),
        json!({
            "uri": "clash-verge://runtime-config",
            "name": "Effective Runtime YAML (Sanitized)",
            "mimeType": "application/yaml"
        }),
    ]
    .into_iter()
    .filter(|resource| {
        resource
            .get("uri")
            .and_then(|v| v.as_str())
            .is_some_and(|uri| super::permissions::is_resource_permitted(uri, policy))
    })
    .collect()
}

pub async fn read_resource(uri: &str) -> Result<Vec<Value>> {
    match uri {
        "clash-verge://status" => {
            let run_state = RUN_STATE.settled().await.to_view();
            let verge = Config::verge().await.data_arc();
            let clash = Config::clash().await.data_arc();
            let profiles = Config::profiles().await.data_arc();
            let payload = json!({
                "runningMode": run_state.mode,
                "clashMode": clash.get_mode(),
                "enableSystemProxy": verge.enable_system_proxy.unwrap_or(false),
                "enableTunMode": verge.enable_tun_mode.unwrap_or(false),
                "mixedPort": crate::config::MixedPort::effective().await,
                "currentProfile": profiles.current,
                "mcp": super::runtime_status(),
            });
            Ok(vec![json!({
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&payload)?
            })])
        }
        "clash-verge://verge-config" => {
            let verge = feat::fetch_verge_config().await?;
            let mut value = serde_json::to_value(&*verge)?;
            if let Some(obj) = value.as_object_mut() {
                obj.remove("webdav_url");
                obj.remove("webdav_username");
                obj.remove("webdav_password");
            }
            Ok(vec![json!({
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&value)?
            })])
        }
        "clash-verge://profiles" => {
            let profiles = Config::profiles().await.data_arc();
            let mut value = serde_json::to_value(&*profiles)?;
            if let Some(items) = value.get_mut("items").and_then(|v| v.as_array_mut()) {
                for item in items {
                    if let Some(url) = item.get("url").and_then(|v| v.as_str()).map(help::mask_url)
                        && let Some(obj) = item.as_object_mut()
                    {
                        obj.insert("url".to_owned(), Value::String(url));
                    }
                }
            }
            Ok(vec![json!({
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&value)?
            })])
        }
        "clash-verge://runtime-config" => {
            let runtime = Config::runtime().await.latest_arc();
            let mut mapping = runtime.config.clone().unwrap_or_default();
            mapping.remove("secret");
            let yaml = crate::utils::yaml_emitter::to_mihomo_config_string(&mapping)?;
            let yaml = super::redact::redact_profile_content(&yaml);
            Ok(vec![json!({
                "uri": uri,
                "mimeType": "application/yaml",
                "text": yaml
            })])
        }
        _ => bail!("Unknown resource URI: {uri}"),
    }
}
