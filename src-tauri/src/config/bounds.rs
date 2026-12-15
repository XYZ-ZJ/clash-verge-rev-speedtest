//! Shared numeric clamping and input-bounds helpers.
//!
//! Every helper logs a warning (via `logging!(warn, Type::Config, ...)`) whenever
//! an out-of-range value is adjusted or falls back to a default, so silent
//! coercion never hides misconfiguration.

use anyhow::Result;
use clash_verge_logging::{Type, logging};
use serde_yaml_ng::Mapping;

// ---------------------------------------------------------------------------
// Timeouts & intervals
// ---------------------------------------------------------------------------

pub const DEFAULT_LATENCY_TIMEOUT_MS: i16 = 10_000;
pub const LATENCY_TIMEOUT_MIN_MS: i16 = 500;
pub const LATENCY_TIMEOUT_MAX_MS: i16 = 30_000;

/// Clamps the latency probe timeout into `500..=30_000` ms.
/// Non-positive values fall back to [`DEFAULT_LATENCY_TIMEOUT_MS`].
pub fn clamp_latency_timeout(raw: i16) -> i16 {
    if raw <= 0 {
        logging!(
            warn,
            Type::Config,
            "Latency timeout {raw}ms is out of range, falling back to {DEFAULT_LATENCY_TIMEOUT_MS}ms"
        );
        return DEFAULT_LATENCY_TIMEOUT_MS;
    }
    let clamped = raw.clamp(LATENCY_TIMEOUT_MIN_MS, LATENCY_TIMEOUT_MAX_MS);
    if clamped != raw {
        logging!(
            warn,
            Type::Config,
            "Latency timeout {raw}ms adjusted to {clamped}ms (valid range {}..={})",
            LATENCY_TIMEOUT_MIN_MS,
            LATENCY_TIMEOUT_MAX_MS
        );
    }
    clamped
}

pub const AUTO_DELAY_INTERVAL_MIN: u64 = 1;
pub const AUTO_DELAY_INTERVAL_MAX: u64 = 1_440;

/// Clamps the auto delay-detection interval into `1..=1_440` minutes.
pub fn clamp_auto_delay_interval(raw: u64) -> u64 {
    let clamped = raw.clamp(AUTO_DELAY_INTERVAL_MIN, AUTO_DELAY_INTERVAL_MAX);
    if clamped != raw {
        logging!(
            warn,
            Type::Config,
            "Auto delay interval {raw}min adjusted to {clamped}min (valid range {}..={})",
            AUTO_DELAY_INTERVAL_MIN,
            AUTO_DELAY_INTERVAL_MAX
        );
    }
    clamped
}

pub const AUTO_BACKUP_INTERVAL_MIN: u64 = 1;
pub const AUTO_BACKUP_INTERVAL_MAX: u64 = 168;

/// Clamps the auto backup interval into `1..=168` hours (one week).
pub fn clamp_auto_backup_interval(raw: u64) -> u64 {
    let clamped = raw.clamp(AUTO_BACKUP_INTERVAL_MIN, AUTO_BACKUP_INTERVAL_MAX);
    if clamped != raw {
        logging!(
            warn,
            Type::Config,
            "Auto backup interval {raw}h adjusted to {clamped}h (valid range {}..={})",
            AUTO_BACKUP_INTERVAL_MIN,
            AUTO_BACKUP_INTERVAL_MAX
        );
    }
    clamped
}

pub const PROFILE_TIMEOUT_MIN_SECS: u64 = 5;
pub const PROFILE_TIMEOUT_MAX_SECS: u64 = 120;
pub const PROFILE_TIMEOUT_DEFAULT_SECS: u64 = 20;

/// Clamps the profile fetch timeout into `5..=120` seconds.
/// Zero falls back to [`PROFILE_TIMEOUT_DEFAULT_SECS`].
pub fn clamp_profile_timeout_secs(raw: u64) -> u64 {
    if raw == 0 {
        logging!(
            warn,
            Type::Config,
            "Profile timeout 0s is out of range, falling back to {PROFILE_TIMEOUT_DEFAULT_SECS}s"
        );
        return PROFILE_TIMEOUT_DEFAULT_SECS;
    }
    let clamped = raw.clamp(PROFILE_TIMEOUT_MIN_SECS, PROFILE_TIMEOUT_MAX_SECS);
    if clamped != raw {
        logging!(
            warn,
            Type::Config,
            "Profile timeout {raw}s adjusted to {clamped}s (valid range {}..={})",
            PROFILE_TIMEOUT_MIN_SECS,
            PROFILE_TIMEOUT_MAX_SECS
        );
    }
    clamped
}

/// One year in minutes; the ceiling for profile auto-update intervals.
pub const MAX_UPDATE_INTERVAL_MINUTES: u64 = 525_600;

/// Clamps a profile auto-update interval in minutes.
/// `0` means "auto-update disabled" and is preserved; values above one year
/// are clamped to [`MAX_UPDATE_INTERVAL_MINUTES`].
pub fn clamp_update_interval_minutes(raw: u64) -> u64 {
    if raw == 0 {
        return 0;
    }
    let clamped = raw.min(MAX_UPDATE_INTERVAL_MINUTES);
    if clamped != raw {
        logging!(
            warn,
            Type::Config,
            "Update interval {raw}min adjusted to {clamped}min (max {})",
            MAX_UPDATE_INTERVAL_MINUTES
        );
    }
    clamped
}

// ---------------------------------------------------------------------------
// Log retention bounds
// ---------------------------------------------------------------------------

pub const APP_LOG_MAX_SIZE_KB_MIN: u64 = 16;
pub const APP_LOG_MAX_SIZE_KB_MAX: u64 = 102_400;

/// Clamps the app log max size into `16..=102_400` KiB (16 KiB .. 100 MiB).
pub fn clamp_log_max_size_kb(raw: u64) -> u64 {
    let clamped = raw.clamp(APP_LOG_MAX_SIZE_KB_MIN, APP_LOG_MAX_SIZE_KB_MAX);
    if clamped != raw {
        logging!(
            warn,
            Type::Config,
            "Log max size {raw}KiB adjusted to {clamped}KiB (valid range {}..={})",
            APP_LOG_MAX_SIZE_KB_MIN,
            APP_LOG_MAX_SIZE_KB_MAX
        );
    }
    clamped
}

pub const APP_LOG_MAX_COUNT_MIN: usize = 1;
pub const APP_LOG_MAX_COUNT_MAX: usize = 64;

/// Clamps the app log max file count into `1..=64`.
pub fn clamp_log_max_count(raw: usize) -> usize {
    let clamped = raw.clamp(APP_LOG_MAX_COUNT_MIN, APP_LOG_MAX_COUNT_MAX);
    if clamped != raw {
        logging!(
            warn,
            Type::Config,
            "Log max count {raw} adjusted to {clamped} (valid range {}..={})",
            APP_LOG_MAX_COUNT_MIN,
            APP_LOG_MAX_COUNT_MAX
        );
    }
    clamped
}

// ---------------------------------------------------------------------------
// Ports
// ---------------------------------------------------------------------------

/// Returns `port` when non-zero, otherwise logs a warning and falls back to
/// `default`. `field` names the offending setting in the log message.
pub fn normalize_port(port: u16, default: u16, field: &str) -> u16 {
    if port == 0 {
        logging!(
            warn,
            Type::Config,
            "{field} port 0 is invalid, falling back to default {default}"
        );
        return default;
    }
    port
}

// ---------------------------------------------------------------------------
// Profile / YAML safety limits
// ---------------------------------------------------------------------------

/// 32 MiB ceiling for a single profile YAML document.
pub const MAX_PROFILE_YAML_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_PROFILE_RULES: usize = 200_000;
pub const MAX_PROFILE_PROXIES: usize = 50_000;
pub const MAX_PROFILE_GROUPS: usize = 2_000;

/// Rejects oversized profile documents before they are expanded in memory.
///
/// Checks the raw byte length plus the sequence lengths of `rules`, `proxies`
/// and `proxy-groups` against the shared safety limits.
pub fn validate_profile_yaml_limits(byte_len: usize, yaml: &Mapping) -> Result<()> {
    if byte_len > MAX_PROFILE_YAML_BYTES {
        anyhow::bail!("profile YAML exceeds the {MAX_PROFILE_YAML_BYTES} byte limit (got {byte_len} bytes)");
    }

    fn check_seq_limit(yaml: &Mapping, key: &str, limit: usize) -> Result<()> {
        if let Some(serde_yaml_ng::Value::Sequence(seq)) = yaml.get(key)
            && seq.len() > limit
        {
            anyhow::bail!("profile `{key}` exceeds the {limit} entry limit (got {})", seq.len());
        }
        Ok(())
    }

    check_seq_limit(yaml, "rules", MAX_PROFILE_RULES)?;
    check_seq_limit(yaml, "proxies", MAX_PROFILE_PROXIES)?;
    check_seq_limit(yaml, "proxy-groups", MAX_PROFILE_GROUPS)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_yaml_ng::Value;

    fn seq(n: usize) -> Value {
        Value::Sequence((0..n).map(|i| Value::Number(i.into())).collect())
    }

    #[test]
    fn clamp_latency_timeout_bounds() {
        assert_eq!(clamp_latency_timeout(0), DEFAULT_LATENCY_TIMEOUT_MS);
        assert_eq!(clamp_latency_timeout(-1), DEFAULT_LATENCY_TIMEOUT_MS);
        assert_eq!(clamp_latency_timeout(i16::MIN), DEFAULT_LATENCY_TIMEOUT_MS);
        assert_eq!(clamp_latency_timeout(100), LATENCY_TIMEOUT_MIN_MS);
        assert_eq!(clamp_latency_timeout(500), 500);
        assert_eq!(clamp_latency_timeout(10_000), 10_000);
        assert_eq!(clamp_latency_timeout(30_000), 30_000);
        assert_eq!(clamp_latency_timeout(32_000), LATENCY_TIMEOUT_MAX_MS);
        assert_eq!(clamp_latency_timeout(i16::MAX), LATENCY_TIMEOUT_MAX_MS);
    }

    #[test]
    fn clamp_auto_delay_interval_bounds() {
        assert_eq!(clamp_auto_delay_interval(0), AUTO_DELAY_INTERVAL_MIN);
        assert_eq!(clamp_auto_delay_interval(1), 1);
        assert_eq!(clamp_auto_delay_interval(5), 5);
        assert_eq!(clamp_auto_delay_interval(1_440), 1_440);
        assert_eq!(clamp_auto_delay_interval(10_000), AUTO_DELAY_INTERVAL_MAX);
        assert_eq!(clamp_auto_delay_interval(u64::MAX), AUTO_DELAY_INTERVAL_MAX);
    }

    #[test]
    fn clamp_auto_backup_interval_bounds() {
        assert_eq!(clamp_auto_backup_interval(0), AUTO_BACKUP_INTERVAL_MIN);
        assert_eq!(clamp_auto_backup_interval(1), 1);
        assert_eq!(clamp_auto_backup_interval(24), 24);
        assert_eq!(clamp_auto_backup_interval(168), 168);
        assert_eq!(clamp_auto_backup_interval(1_000), AUTO_BACKUP_INTERVAL_MAX);
        assert_eq!(clamp_auto_backup_interval(u64::MAX), AUTO_BACKUP_INTERVAL_MAX);
    }

    #[test]
    fn clamp_profile_timeout_secs_bounds() {
        assert_eq!(clamp_profile_timeout_secs(0), PROFILE_TIMEOUT_DEFAULT_SECS);
        assert_eq!(clamp_profile_timeout_secs(1), PROFILE_TIMEOUT_MIN_SECS);
        assert_eq!(clamp_profile_timeout_secs(20), 20);
        assert_eq!(clamp_profile_timeout_secs(120), 120);
        assert_eq!(clamp_profile_timeout_secs(3_600), PROFILE_TIMEOUT_MAX_SECS);
        assert_eq!(clamp_profile_timeout_secs(u64::MAX), PROFILE_TIMEOUT_MAX_SECS);
    }

    #[test]
    fn clamp_update_interval_minutes_bounds() {
        // 0 means disabled and must be preserved.
        assert_eq!(clamp_update_interval_minutes(0), 0);
        // Small positive values stay untouched.
        assert_eq!(clamp_update_interval_minutes(30), 30);
        assert_eq!(clamp_update_interval_minutes(60), 60);
        assert_eq!(clamp_update_interval_minutes(1_440), 1_440);
        assert_eq!(
            clamp_update_interval_minutes(MAX_UPDATE_INTERVAL_MINUTES),
            MAX_UPDATE_INTERVAL_MINUTES
        );
        assert_eq!(
            clamp_update_interval_minutes(MAX_UPDATE_INTERVAL_MINUTES + 1),
            MAX_UPDATE_INTERVAL_MINUTES
        );
        assert_eq!(clamp_update_interval_minutes(u64::MAX), MAX_UPDATE_INTERVAL_MINUTES);
    }

    #[test]
    fn clamp_log_bounds() {
        assert_eq!(clamp_log_max_size_kb(0), APP_LOG_MAX_SIZE_KB_MIN);
        assert_eq!(clamp_log_max_size_kb(1), APP_LOG_MAX_SIZE_KB_MIN);
        assert_eq!(clamp_log_max_size_kb(128), 128);
        assert_eq!(clamp_log_max_size_kb(102_400), 102_400);
        assert_eq!(clamp_log_max_size_kb(u64::MAX), APP_LOG_MAX_SIZE_KB_MAX);

        assert_eq!(clamp_log_max_count(0), APP_LOG_MAX_COUNT_MIN);
        assert_eq!(clamp_log_max_count(8), 8);
        assert_eq!(clamp_log_max_count(64), 64);
        assert_eq!(clamp_log_max_count(usize::MAX), APP_LOG_MAX_COUNT_MAX);
    }

    #[test]
    fn normalize_port_falls_back_on_zero() {
        assert_eq!(normalize_port(0, 7897, "mixed"), 7897);
        assert_eq!(normalize_port(8888, 7897, "mixed"), 8888);
        assert_eq!(normalize_port(u16::MAX, 7897, "mixed"), u16::MAX);
    }

    #[test]
    fn validate_profile_yaml_limits_rejects_oversized_bytes() {
        let yaml = Mapping::new();
        assert!(validate_profile_yaml_limits(MAX_PROFILE_YAML_BYTES, &yaml).is_ok());
        assert!(validate_profile_yaml_limits(MAX_PROFILE_YAML_BYTES + 1, &yaml).is_err());
    }

    #[test]
    fn validate_profile_yaml_limits_rejects_oversized_sequences() {
        let mut yaml = Mapping::new();
        yaml.insert("rules".into(), seq(MAX_PROFILE_RULES + 1));
        assert!(validate_profile_yaml_limits(100, &yaml).is_err());

        let mut yaml = Mapping::new();
        yaml.insert("proxies".into(), seq(MAX_PROFILE_PROXIES + 1));
        assert!(validate_profile_yaml_limits(100, &yaml).is_err());

        let mut yaml = Mapping::new();
        yaml.insert("proxy-groups".into(), seq(MAX_PROFILE_GROUPS + 1));
        assert!(validate_profile_yaml_limits(100, &yaml).is_err());
    }

    #[test]
    fn validate_profile_yaml_limits_accepts_normal_profile() {
        let mut yaml = Mapping::new();
        yaml.insert("rules".into(), seq(10));
        yaml.insert("proxies".into(), seq(5));
        yaml.insert("proxy-groups".into(), seq(3));
        assert!(validate_profile_yaml_limits(1_024, &yaml).is_ok());
    }
}
