use crate::{
    config::Config,
    core::{timer::Timer, tray::Tray},
    process::AsyncHandler,
};

use clash_verge_logging::{Type, logging};

use crate::utils::window_manager::WindowManager;
use anyhow::Result;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use tauri::Listener as _;
use tokio::sync::oneshot;
use tokio::time::{Duration, sleep};

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LightweightState {
    Normal = 0,
    In = 1,
    Exiting = 2,
}

impl From<u8> for LightweightState {
    fn from(v: u8) -> Self {
        match v {
            1 => Self::In,
            2 => Self::Exiting,
            _ => Self::Normal,
        }
    }
}

impl LightweightState {
    const fn as_u8(self) -> u8 {
        self as u8
    }
}

static LIGHTWEIGHT_STATE: AtomicU8 = AtomicU8::new(LightweightState::Normal as u8);

struct WindowListener {
    setup_lock: Mutex<()>,
    handler_id: AtomicU32,
    event: &'static str,
    label: &'static str,
}

impl WindowListener {
    fn setup(&self, on_event: impl Fn() + Send + 'static) {
        let _guard = self.setup_lock.lock();
        if let Some(window) = WindowManager::get_main_window() {
            let previous_handler_id = self.handler_id.swap(0, Ordering::AcqRel);
            if previous_handler_id != 0 {
                window.unlisten(previous_handler_id);
                logging!(debug, Type::Lightweight, "Replaced previous {} listener", self.label);
            }
            let handler_id = window.listen(self.event, move |_event| on_event());
            self.handler_id.store(handler_id, Ordering::Release);
        }
    }

    fn cancel(&self) {
        let _guard = self.setup_lock.lock();
        let id = self.handler_id.swap(0, Ordering::AcqRel);
        if id != 0 {
            if let Some(window) = WindowManager::get_main_window() {
                window.unlisten(id);
            }
            logging!(debug, Type::Lightweight, "Cancelled {} listener", self.label);
        }
    }
}

static WINDOW_CLOSE_LISTENER: WindowListener = WindowListener {
    setup_lock: Mutex::new(()),
    handler_id: AtomicU32::new(0),
    event: "tauri://close-requested",
    label: "window close",
};

static WEBVIEW_FOCUS_LISTENER: WindowListener = WindowListener {
    setup_lock: Mutex::new(()),
    handler_id: AtomicU32::new(0),
    event: "tauri://focus",
    label: "window focus",
};

static CANCEL_TX: Mutex<Option<oneshot::Sender<()>>> = Mutex::new(None);

#[inline]
fn get_state() -> LightweightState {
    LIGHTWEIGHT_STATE.load(Ordering::Acquire).into()
}

#[inline]
fn try_transition(from: LightweightState, to: LightweightState) -> bool {
    LIGHTWEIGHT_STATE
        .compare_exchange(from.as_u8(), to.as_u8(), Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
}

#[inline]
fn record_state_and_log(state: LightweightState) {
    LIGHTWEIGHT_STATE.store(state.as_u8(), Ordering::Release);
    match state {
        LightweightState::Normal => logging!(info, Type::Lightweight, "Lightweight mode disabled"),
        LightweightState::In => logging!(info, Type::Lightweight, "Lightweight mode enabled"),
        LightweightState::Exiting => logging!(info, Type::Lightweight, "Exiting lightweight mode"),
    }
}

#[inline]
pub fn is_in_lightweight_mode() -> bool {
    get_state() == LightweightState::In
}

async fn refresh_lightweight_tray_state() {
    if let Err(err) = Tray::global().update_menu().await {
        logging!(
            warn,
            Type::Lightweight,
            "Failed to update tray lightweight mode state: {err}"
        );
    }
}

pub async fn auto_lightweight_boot() -> Result<()> {
    let verge_config = Config::verge().await;
    let is_enable_auto = verge_config.data_arc().enable_auto_light_weight_mode.unwrap_or(false);
    let is_silent_start = verge_config.data_arc().enable_silent_start.unwrap_or(false);
    if is_enable_auto {
        enable_auto_light_weight_mode().await;
    }
    if is_silent_start {
        entry_lightweight_mode().await;
    }
    Ok(())
}

pub async fn enable_auto_light_weight_mode() {
    if let Err(e) = Timer::global().init().await {
        logging!(error, Type::Lightweight, "Failed to initialize timer: {e}");
        return;
    }
    logging!(info, Type::Lightweight, "Enabling auto lightweight mode");
    setup_window_close_listener();
    setup_webview_focus_listener();
}

pub fn disable_auto_light_weight_mode() {
    logging!(info, Type::Lightweight, "Disabling auto lightweight mode");
    cancel_light_weight_timer();
    cancel_window_close_listener();
    cancel_webview_focus_listener();
}

pub async fn entry_lightweight_mode() -> bool {
    if !try_transition(LightweightState::Normal, LightweightState::In) {
        logging!(
            debug,
            Type::Lightweight,
            "Not in Normal state; skipping lightweight mode entry"
        );
        refresh_lightweight_tray_state().await;
        return false;
    }
    record_state_and_log(LightweightState::In);
    WindowManager::destroy_main_window();
    cancel_light_weight_timer();
    refresh_lightweight_tray_state().await;
    true
}

pub async fn exit_lightweight_mode() -> bool {
    if !try_transition(LightweightState::In, LightweightState::Exiting) {
        logging!(
            debug,
            Type::Lightweight,
            "Not in lightweight mode (already exited or exiting); skipping exit"
        );
        refresh_lightweight_tray_state().await;
        return false;
    }
    record_state_and_log(LightweightState::Exiting);
    WindowManager::show_main_window().await;
    let enable_auto_light_weight_mode = Config::verge()
        .await
        .data_arc()
        .enable_auto_light_weight_mode
        .unwrap_or(false);
    if enable_auto_light_weight_mode {
        setup_window_close_listener();
        setup_webview_focus_listener();
    }
    cancel_light_weight_timer();
    record_state_and_log(LightweightState::Normal);
    refresh_lightweight_tray_state().await;
    true
}

#[cfg(target_os = "macos")]
pub async fn add_light_weight_timer() {
    setup_light_weight_timer().await;
}

fn setup_window_close_listener() {
    WINDOW_CLOSE_LISTENER.setup(|| {
        std::mem::drop(AsyncHandler::spawn(|| async {
            setup_light_weight_timer().await;
        }));
        logging!(
            info,
            Type::Lightweight,
            "Close requested; starting lightweight mode timer"
        );
    });
}

fn cancel_window_close_listener() {
    WINDOW_CLOSE_LISTENER.cancel();
}

fn setup_webview_focus_listener() {
    WEBVIEW_FOCUS_LISTENER.setup(|| {
        cancel_light_weight_timer();
        logging!(
            debug,
            Type::Lightweight,
            "Window focused; cancelling lightweight mode timer"
        );
    });
}

fn cancel_webview_focus_listener() {
    WEBVIEW_FOCUS_LISTENER.cancel();
}

async fn setup_light_weight_timer() {
    let once_by_minutes = Config::verge()
        .await
        .data_arc()
        .auto_light_weight_minutes
        .unwrap_or(10)
        .clamp(1, 1_440);

    let mut cancel_tx_guard = CANCEL_TX.lock();
    if cancel_tx_guard.is_some() {
        logging!(
            debug,
            Type::Timer,
            "Lightweight mode timer already exists, skipping setup"
        );
        return;
    }

    let (tx, rx) = oneshot::channel::<()>();
    *cancel_tx_guard = Some(tx);
    drop(cancel_tx_guard);

    AsyncHandler::spawn(move || async move {
        tokio::select! {
            _ = sleep(Duration::from_secs(once_by_minutes.saturating_mul(60))) => {
                {
                    let mut guard = CANCEL_TX.lock();
                    *guard = None;
                }
                if WindowManager::is_main_window_focused(WindowManager::get_main_window().as_ref()) {
                    logging!(debug, Type::Timer, "Main window is focused, skipping lightweight mode entry");
                } else {
                    logging!(info, Type::Timer, "Lightweight mode timer expired, entering lightweight mode");
                    entry_lightweight_mode().await;
                }
            }
            _ = rx => {
                logging!(debug, Type::Timer, "Received cancel signal, stopping lightweight mode timer");
            }
        }
    });

    logging!(
        info,
        Type::Timer,
        "Lightweight mode timer set, entering lightweight mode in {} minutes",
        once_by_minutes
    );
}

fn cancel_light_weight_timer() {
    let mut cancel_tx_guard = CANCEL_TX.lock();
    if let Some(tx) = cancel_tx_guard.take() {
        let _ = tx.send(());
        logging!(debug, Type::Timer, "Timer cancelled");
    }
}
