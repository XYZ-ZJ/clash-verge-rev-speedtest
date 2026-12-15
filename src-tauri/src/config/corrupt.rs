use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Back up a corrupt config file to `<file_name>.corrupt.<timestamp>` in the
/// same directory. The original file is never modified or removed; the backup
/// name is collision-safe so repeated failures keep every snapshot.
pub fn backup_corrupt_config_file(path: &Path) -> Result<Option<PathBuf>> {
    if !path.exists() || !path.is_file() {
        return Ok(None);
    }
    let parent = path.parent().context("corrupt config file has no parent directory")?;
    let file_name = path
        .file_name()
        .context("corrupt config file has no file name")?
        .to_string_lossy();
    let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S");

    // Collision-safe suffix: append a counter when the same second repeats.
    let mut candidate = parent.join(format!("{file_name}.corrupt.{timestamp}"));
    let mut counter = 0_u32;
    while candidate.exists() {
        counter += 1;
        candidate = parent.join(format!("{file_name}.corrupt.{timestamp}.{counter}"));
    }

    std::fs::copy(path, &candidate).with_context(|| format!("failed to back up corrupt config {}", path.display()))?;
    Ok(Some(candidate))
}

/// A pending notice describing one corrupt config file and its backup.
#[derive(Debug, Serialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CorruptConfigNotice {
    pub file: String,
    pub backup_path: String,
    pub error: String,
}

static CORRUPT_CONFIG_NOTICES: Mutex<Vec<CorruptConfigNotice>> = Mutex::new(Vec::new());

/// Queue a corrupt config notice for the frontend to consume on startup.
pub fn record_corrupt_config_notice(file: String, backup_path: String, error: String) {
    CORRUPT_CONFIG_NOTICES.lock().push(CorruptConfigNotice {
        file,
        backup_path,
        error,
    });
}

/// Drain and return every pending corrupt config notice.
pub fn take_corrupt_config_notices() -> Vec<CorruptConfigNotice> {
    let mut notices = CORRUPT_CONFIG_NOTICES.lock();
    std::mem::take(&mut *notices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn backup_corrupt_config_file_preserves_original_and_uses_timestamp_suffix() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "clash-verge-corrupt-test-{}-{}",
            std::process::id(),
            nanoid::nanoid!(8)
        ));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("profiles.yaml");
        let original = b"this is not valid yaml: [\n";
        std::fs::write(&path, original)?;

        let Some(backup) = backup_corrupt_config_file(&path)? else {
            unreachable!("existing file should be backed up");
        };

        assert!(backup.starts_with(&dir));
        let backup_name = backup
            .file_name()
            .and_then(|n| n.to_str())
            .context("backup name should be utf-8")?;
        assert!(backup_name.starts_with("profiles.yaml.corrupt."));
        // The original corrupt bytes must survive untouched.
        assert_eq!(std::fs::read(&path)?, original);
        assert_eq!(std::fs::read(&backup)?, original);

        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn backup_corrupt_config_file_skips_missing_paths() -> Result<()> {
        let missing = std::env::temp_dir().join("definitely-missing-corrupt-config.yaml");
        let backup = backup_corrupt_config_file(&missing)?;
        assert!(backup.is_none());
        Ok(())
    }
}
