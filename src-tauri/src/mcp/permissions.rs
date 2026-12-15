use super::RuntimePolicy;

/// Permission tier for a registered MCP tool.
///
/// - [`ToolTier::Read`]: read-only inspection tools, always permitted.
/// - [`ToolTier::Control`]: state-changing but reversible operations.
/// - [`ToolTier::HighRisk`]: operations that can significantly alter the
///   local environment; additionally gated by `RuntimePolicy::allow_high_risk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolTier {
    Read,
    Control,
    HighRisk,
}

/// Static classification of ALL registered MCP tools.
pub const TOOL_TIERS: &[(&str, ToolTier)] = &[
    // Read (10)
    ("clash_get_status", ToolTier::Read),
    ("clash_get_verge_config", ToolTier::Read),
    ("clash_get_clash_info", ToolTier::Read),
    ("clash_get_proxy_view", ToolTier::Read),
    ("clash_get_rules", ToolTier::Read),
    ("clash_get_connections", ToolTier::Read),
    ("clash_get_logs", ToolTier::Read),
    ("clash_capture_logs", ToolTier::Read),
    ("clash_diagnose_network", ToolTier::Read),
    ("clash_list_profiles", ToolTier::Read),
    // Control (12)
    ("clash_test_delay", ToolTier::Control),
    ("clash_set_mode", ToolTier::Control),
    ("clash_select_node", ToolTier::Control),
    ("clash_close_connections", ToolTier::Control),
    ("clash_flush_cache", ToolTier::Control),
    ("clash_update_providers", ToolTier::Control),
    ("clash_update_proxy_chain", ToolTier::Control),
    ("clash_switch_profile", ToolTier::Control),
    ("clash_update_profile", ToolTier::Control),
    ("clash_read_profile_file", ToolTier::Control),
    ("clash_patch_clash_config", ToolTier::Control),
    ("clash_lightweight_mode", ToolTier::Control),
    // HighRisk (14)
    ("clash_test_snapshot", ToolTier::HighRisk),
    ("clash_probe_request", ToolTier::HighRisk),
    ("clash_set_system_proxy", ToolTier::HighRisk),
    ("clash_set_tun_mode", ToolTier::HighRisk),
    ("clash_manage_profile", ToolTier::HighRisk),
    ("clash_save_profile_file", ToolTier::HighRisk),
    ("clash_save_script_file", ToolTier::HighRisk),
    ("clash_import_profile_url", ToolTier::HighRisk),
    ("clash_set_dns_override", ToolTier::HighRisk),
    ("clash_save_and_apply_dns", ToolTier::HighRisk),
    ("clash_set_proxy_ports", ToolTier::HighRisk),
    ("clash_patch_verge_settings", ToolTier::HighRisk),
    ("clash_core_control", ToolTier::HighRisk),
    ("clash_backup_manage", ToolTier::HighRisk),
];

/// Permission tier for a registered MCP resource.
///
/// - [`ResourceTier::Read`]: always permitted.
/// - [`ResourceTier::Control`]: sensitive configuration resources; requires
///   token authentication (rejected under `"none"` auth mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResourceTier {
    Read,
    Control,
}

/// Static classification of ALL registered MCP resources.
pub const RESOURCE_TIERS: &[(&str, ResourceTier)] = &[
    ("clash-verge://status", ResourceTier::Read),
    ("clash-verge://verge-config", ResourceTier::Control),
    ("clash-verge://profiles", ResourceTier::Control),
    ("clash-verge://runtime-config", ResourceTier::Control),
];

/// Look up the permission tier of a registered tool.
pub fn tool_tier(name: &str) -> Option<ToolTier> {
    TOOL_TIERS.iter().find(|(tool, _)| *tool == name).map(|(_, tier)| *tier)
}

/// Look up the permission tier of a registered resource URI.
pub fn resource_tier(uri: &str) -> Option<ResourceTier> {
    RESOURCE_TIERS
        .iter()
        .find(|(candidate, _)| *candidate == uri)
        .map(|(_, tier)| *tier)
}

/// Whether the tool is permitted under the given runtime policy.
pub fn is_tool_permitted(name: &str, policy: &RuntimePolicy) -> bool {
    check_tool_permission(name, policy).is_ok()
}

/// Check tool permission against the runtime policy.
///
/// - `"none"` auth mode is read-only: only [`ToolTier::Read`] tools are permitted.
/// - `"token"` auth mode permits [`ToolTier::Read`] and [`ToolTier::Control`];
///   [`ToolTier::HighRisk`] additionally requires `policy.allow_high_risk`.
/// - Unknown tool names are rejected.
pub fn check_tool_permission(name: &str, policy: &RuntimePolicy) -> Result<(), String> {
    let tier = tool_tier(name).ok_or_else(|| format!("Unknown MCP tool: '{name}' (no permission tier registered)"))?;
    match tier {
        ToolTier::Read => Ok(()),
        ToolTier::Control => {
            if policy.auth_mode == "none" {
                Err(format!(
                    "Tool '{name}' requires Control permission, but auth mode 'none' is read-only; switch to 'token' auth mode to use Control tools."
                ))
            } else {
                Ok(())
            }
        }
        ToolTier::HighRisk => match policy.auth_mode.as_str() {
            "none" => Err(format!(
                "Tool '{name}' is HighRisk, but auth mode 'none' is read-only; switch to 'token' auth mode to use HighRisk tools."
            )),
            _ => {
                if policy.allow_high_risk {
                    Ok(())
                } else {
                    Err(format!(
                        "Tool '{name}' is HighRisk and is disabled. Enable 'Allow high-risk MCP operations' in Clash Verge Settings first."
                    ))
                }
            }
        },
    }
}

/// Whether the resource is permitted under the given runtime policy.
pub fn is_resource_permitted(uri: &str, policy: &RuntimePolicy) -> bool {
    check_resource_permission(uri, policy).is_ok()
}

/// Check resource permission against the runtime policy.
///
/// - [`ResourceTier::Read`] resources are always permitted.
/// - [`ResourceTier::Control`] resources require token authentication and are
///   rejected under `"none"` auth mode.
/// - Unknown resource URIs are rejected.
pub fn check_resource_permission(uri: &str, policy: &RuntimePolicy) -> Result<(), String> {
    let tier = resource_tier(uri).ok_or_else(|| format!("Unknown MCP resource: '{uri}'"))?;
    match tier {
        ResourceTier::Read => Ok(()),
        ResourceTier::Control => {
            if policy.auth_mode == "none" {
                Err(format!(
                    "Resource '{uri}' requires token authentication, but auth mode 'none' is read-only; switch to 'token' auth mode to read this resource."
                ))
            } else {
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(auth_mode: &str, allow_high_risk: bool) -> RuntimePolicy {
        RuntimePolicy {
            enabled: true,
            port: 28890,
            auth_mode: auth_mode.to_owned(),
            token: Some("cv_mcp_test".to_owned()),
            allow_high_risk,
            bridge_discovery: false,
        }
    }

    #[test]
    fn tool_tiers_have_no_duplicates_and_cover_all_registered_tools() {
        let mut seen = std::collections::HashSet::new();
        for (name, _) in TOOL_TIERS {
            assert!(seen.insert(*name), "duplicate tool name in TOOL_TIERS: {name}");
        }
        for def in crate::mcp::tools::all_tool_definitions() {
            let Some(name) = def["name"].as_str() else {
                unreachable!("tool definition without name");
            };
            assert!(
                tool_tier(name).is_some(),
                "registered tool '{name}' has no entry in TOOL_TIERS"
            );
        }
    }

    #[test]
    fn none_mode_allows_only_read_tools() {
        let policy = policy("none", true);
        assert!(is_tool_permitted("clash_get_status", &policy));
        assert!(check_tool_permission("clash_set_mode", &policy).is_err());
        assert!(check_tool_permission("clash_core_control", &policy).is_err());
        let Err(err) = check_tool_permission("clash_set_mode", &policy) else {
            unreachable!("expected error for write tool in none mode");
        };
        assert!(err.contains("read-only"), "unexpected error: {err}");
    }

    #[test]
    fn token_mode_respects_allow_high_risk_flag() {
        let without = policy("token", false);
        assert!(is_tool_permitted("clash_get_status", &without));
        assert!(is_tool_permitted("clash_set_mode", &without));
        assert!(check_tool_permission("clash_core_control", &without).is_err());

        let with = policy("token", true);
        for (name, _) in TOOL_TIERS {
            assert!(
                is_tool_permitted(name, &with),
                "tool '{name}' should be permitted with allow_high_risk=true"
            );
        }
    }

    #[test]
    fn unknown_tool_is_rejected() {
        let policy = policy("token", true);
        let Err(err) = check_tool_permission("clash_unknown_tool", &policy) else {
            unreachable!("expected error for unknown tool");
        };
        assert!(err.contains("Unknown MCP tool"), "unexpected error: {err}");
        assert!(!is_tool_permitted("clash_unknown_tool", &policy));
    }

    #[test]
    fn none_mode_blocks_sensitive_resources_but_allows_status() {
        let policy = policy("none", true);
        assert!(is_resource_permitted("clash-verge://status", &policy));
        for uri in [
            "clash-verge://runtime-config",
            "clash-verge://verge-config",
            "clash-verge://profiles",
        ] {
            assert!(
                check_resource_permission(uri, &policy).is_err(),
                "resource '{uri}' must be rejected under 'none' auth mode"
            );
        }
        let Err(err) = check_resource_permission("clash-verge://runtime-config", &policy) else {
            unreachable!("expected error for sensitive resource in none mode");
        };
        assert!(err.contains("token authentication"), "unexpected error: {err}");
    }

    #[test]
    fn token_mode_permits_all_registered_resources() {
        let policy = policy("token", false);
        for (uri, _) in RESOURCE_TIERS {
            assert!(
                is_resource_permitted(uri, &policy),
                "resource '{uri}' should be permitted with token auth mode"
            );
        }
    }

    #[test]
    fn unknown_resource_is_rejected() {
        let policy = policy("token", true);
        let Err(err) = check_resource_permission("clash-verge://unknown", &policy) else {
            unreachable!("expected error for unknown resource");
        };
        assert!(err.contains("Unknown MCP resource"), "unexpected error: {err}");
        assert!(!is_resource_permitted("clash-verge://unknown", &policy));
    }
}
