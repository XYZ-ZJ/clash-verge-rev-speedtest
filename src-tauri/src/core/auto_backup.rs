use crate::{
    config::{Config, IVerge},
    feat::create_local_backup_with_namer,
    process::AsyncHandler,
    utils::dirs::local_backup_dir,
};
use anyhow::Result;
use chrono::Local;
use clash_verge_logging::{Type, logging};
use std::{
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};
use tokio::{
    fs,
    sync::{Mutex, watch},
};

const DEFAULT_INTERVAL_HOURS: u64 = 24;
const MIN_BACKUP_INTERVAL_SECS: i64 = 60;
const AUTO_BACKUP_KEEP: usize = 20;
const AUTO_MARKER: &str = "-auto-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoBackupTrigger {
    Scheduled,
    GlobalMerge,
    GlobalScript,
}

impl AutoBackupTrigger {
    const fn slug(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::GlobalMerge => "merge",
            Self::GlobalScript => "script",
        }
    }

    const fn is_schedule(self) -> bool {
        matches!(self, Self::Scheduled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AutoBackupSettings {
    schedule_enabled: bool,
    interval_hours: u64,
    change_enabled: bool,
}

impl AutoBackupSettings {
    fn from_verge(verge: &IVerge) -> Self {
        let interval = verge
            .auto_backup_interval_hours
            .map(crate::config::clamp_auto_backup_interval)
            .unwrap_or(DEFAULT_INTERVAL_HOURS);

        Self {
            schedule_enabled: verge.enable_auto_backup_schedule.unwrap_or(false),
            interval_hours: interval,
            change_enabled: verge.auto_backup_on_change.unwrap_or(true),
        }
    }
}

impl Default for AutoBackupSettings {
    fn default() -> Self {
        Self {
            schedule_enabled: false,
            interval_hours: DEFAULT_INTERVAL_HOURS,
            change_enabled: true,
        }
    }
}

pub struct AutoBackupManager {
    settings_tx: watch::Sender<AutoBackupSettings>,
    // The watch channel is the single settings store; no duplicate copies.
    settings_rx: watch::Receiver<AutoBackupSettings>,
    runner_started: AtomicBool,
    exec_lock: Mutex<()>,
    last_backup: AtomicI64,
}

impl AutoBackupManager {
    pub fn global() -> &'static Self {
        static INSTANCE: OnceLock<AutoBackupManager> = OnceLock::new();
        INSTANCE.get_or_init(|| {
            let (settings_tx, settings_rx) = watch::channel(AutoBackupSettings::default());
            Self {
                settings_tx,
                settings_rx,
                runner_started: AtomicBool::new(false),
                exec_lock: Mutex::new(()),
                last_backup: AtomicI64::new(0),
            }
        })
    }

    pub async fn init(&self) -> Result<()> {
        let settings = Self::load_settings().await;
        self.apply_settings(settings);
        Ok(())
    }

    pub async fn refresh_settings(&self) -> Result<()> {
        let settings = Self::load_settings().await;
        self.apply_settings(settings);
        Ok(())
    }

    fn apply_settings(&self, settings: AutoBackupSettings) {
        self.settings_tx.send_if_modified(|current| {
            if *current == settings {
                false
            } else {
                *current = settings;
                true
            }
        });
        self.maybe_start_runner(settings);
    }

    pub fn trigger_backup(trigger: AutoBackupTrigger) {
        AsyncHandler::spawn(move || async move {
            if let Err(err) = Self::global().execute_trigger(trigger).await {
                logging!(
                    warn,
                    Type::Backup,
                    "Auto backup execution failed ({:?}): {err:#?}",
                    trigger
                );
            }
        });
    }

    fn maybe_start_runner(&self, settings: AutoBackupSettings) {
        if settings.schedule_enabled {
            self.ensure_runner();
        }
    }

    fn ensure_runner(&self) {
        if self.runner_started.swap(true, Ordering::SeqCst) {
            return;
        }

        let mut rx = self.settings_tx.subscribe();
        AsyncHandler::spawn(move || async move {
            Self::run_scheduler(&mut rx).await;
        });
    }

    async fn run_scheduler(rx: &mut watch::Receiver<AutoBackupSettings>) {
        let mut current = *rx.borrow_and_update();
        let mut cycle_started: Option<tokio::time::Instant> = None;
        loop {
            if !current.schedule_enabled {
                cycle_started = None;
                if rx.changed().await.is_err() {
                    break;
                }
                current = *rx.borrow_and_update();
                continue;
            }

            let deadline = next_cycle_deadline(&mut cycle_started, current.interval_hours, tokio::time::Instant::now());
            let sleeper = tokio::time::sleep_until(deadline);
            tokio::pin!(sleeper);

            tokio::select! {
                _ = &mut sleeper => {
                    cycle_started = None;
                    if let Err(err) = Self::global()
                        .execute_trigger(AutoBackupTrigger::Scheduled)
                        .await
                    {
                        logging!(
                            warn,
                            Type::Backup,
                            "Scheduled auto backup failed: {err:#?}"
                        );
                    }
                    current = *rx.borrow_and_update();
                }
                changed = rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    current = *rx.borrow_and_update();
                }
            }
        }
    }

    async fn execute_trigger(&self, trigger: AutoBackupTrigger) -> Result<()> {
        let snapshot = *self.settings_rx.borrow();

        if trigger.is_schedule() && !snapshot.schedule_enabled {
            return Ok(());
        }
        if !trigger.is_schedule() && !snapshot.change_enabled {
            return Ok(());
        }

        if !self.should_run_now() {
            return Ok(());
        }

        let _guard = self.exec_lock.lock().await;
        if !self.should_run_now() {
            return Ok(());
        }

        let file_name = create_local_backup_with_namer(|name| append_auto_suffix(name, trigger.slug()).into()).await?;
        self.last_backup.store(Local::now().timestamp(), Ordering::Release);

        if let Err(err) = cleanup_auto_backups().await {
            logging!(warn, Type::Backup, "Failed to cleanup old auto backups: {err:#?}");
        }

        logging!(info, Type::Backup, "Auto backup created ({:?}): {}", trigger, file_name);
        Ok(())
    }

    fn should_run_now(&self) -> bool {
        let last = self.last_backup.load(Ordering::Acquire);
        if last == 0 {
            return true;
        }
        let now = Local::now().timestamp();
        now.saturating_sub(last) >= MIN_BACKUP_INTERVAL_SECS
    }

    async fn load_settings() -> AutoBackupSettings {
        let verge = Config::verge().await;
        AutoBackupSettings::from_verge(&verge.latest_arc())
    }
}

fn next_cycle_deadline(
    cycle_started: &mut Option<tokio::time::Instant>,
    interval_hours: u64,
    now: tokio::time::Instant,
) -> tokio::time::Instant {
    let start = *cycle_started.get_or_insert(now);
    start + Duration::from_secs(interval_hours.saturating_mul(3600))
}

fn append_auto_suffix(file_name: &str, slug: &str) -> String {
    match file_name.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem}{AUTO_MARKER}{slug}.{ext}"),
        None => format!("{file_name}{AUTO_MARKER}{slug}"),
    }
}

async fn cleanup_auto_backups() -> Result<()> {
    if AUTO_BACKUP_KEEP == 0 {
        return Ok(());
    }

    let backup_dir = local_backup_dir()?;
    if !backup_dir.exists() {
        return Ok(());
    }

    let mut entries = match fs::read_dir(&backup_dir).await {
        Ok(dir) => dir,
        Err(err) => {
            logging!(warn, Type::Backup, "Failed to read backup directory: {err:#?}");
            return Ok(());
        }
    };

    let mut files: Vec<(PathBuf, u64)> = Vec::new();

    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }

        let file_name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(_) => continue,
        };

        if !file_name.contains(AUTO_MARKER) {
            continue;
        }

        let modified = entry
            .metadata()
            .await
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|dur| dur.as_secs())
            .unwrap_or(0);

        files.push((path, modified));
    }

    if files.len() <= AUTO_BACKUP_KEEP {
        return Ok(());
    }

    files.sort_by_key(|(_, ts)| *ts);
    let remove_count = files.len() - AUTO_BACKUP_KEEP;
    for (path, _) in files.into_iter().take(remove_count) {
        if let Err(err) = fs::remove_file(&path).await {
            logging!(
                warn,
                Type::Backup,
                "Failed to remove auto backup {}: {err:#?}",
                path.display()
            );
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_manager() -> AutoBackupManager {
        let (settings_tx, settings_rx) = watch::channel(AutoBackupSettings::default());
        AutoBackupManager {
            settings_tx,
            settings_rx,
            runner_started: AtomicBool::new(false),
            exec_lock: Mutex::new(()),
            last_backup: AtomicI64::new(0),
        }
    }

    #[tokio::test]
    async fn identical_settings_update_does_not_notify_watcher() {
        let manager = test_manager();
        // Prevent `maybe_start_runner` from spawning the global scheduler.
        manager.runner_started.store(true, Ordering::SeqCst);

        let mut rx = manager.settings_tx.subscribe();
        let initial = AutoBackupSettings {
            schedule_enabled: true,
            interval_hours: 12,
            change_enabled: true,
        };
        manager.apply_settings(initial);
        assert!(matches!(rx.has_changed(), Ok(true)));
        assert_eq!(*rx.borrow_and_update(), initial);

        manager.apply_settings(initial);
        assert!(matches!(rx.has_changed(), Ok(false)));

        let updated = AutoBackupSettings {
            change_enabled: false,
            ..initial
        };
        manager.apply_settings(updated);
        assert!(matches!(rx.has_changed(), Ok(true)));
        assert_eq!(*rx.borrow_and_update(), updated);
    }

    #[test]
    fn next_cycle_deadline_preserves_elapsed_wait_until_cycle_resets() {
        let t0 = tokio::time::Instant::now();
        let mut cycle_started = None;

        let d1 = next_cycle_deadline(&mut cycle_started, 24, t0);
        assert_eq!(d1, t0 + Duration::from_secs(24 * 3600));

        // Unrelated settings change 6h later preserves `t0` as the cycle origin.
        let t1 = t0 + Duration::from_secs(6 * 3600);
        let d2 = next_cycle_deadline(&mut cycle_started, 12, t1);
        assert_eq!(d2, t0 + Duration::from_secs(12 * 3600));

        // After a scheduled backup fires, clearing `cycle_started` begins a fresh interval.
        cycle_started = None;
        let d3 = next_cycle_deadline(&mut cycle_started, 12, t1);
        assert_eq!(d3, t1 + Duration::from_secs(12 * 3600));
    }
}
