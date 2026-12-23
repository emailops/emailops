//! The window side of [`services::background_mode`](crate::services::background_mode):
//! hiding instead of quitting, coming back, the Windows tray icon, and links
//! handed over by the system or by a second launch.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Manager};

use crate::services::{background_mode, chat::research, events, logger, mailto_requests, password};
use crate::AppState;

/// True from a start with `--hidden` until the window is first asked for: the
/// page finishing to load must not bring it up.
static STARTED_HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn start_hidden() {
    STARTED_HIDDEN.store(true, Ordering::Relaxed);
}

pub fn stays_hidden() -> bool {
    STARTED_HIDDEN.load(Ordering::Relaxed)
}

/// How long the UI has to save its work before the app locks without waiting.
/// Long enough for a slow provider to take a draft; the mailbox is covered
/// meanwhile.
const LOCK_TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether quitting now must ask first.
pub fn exit_decision() -> research::ExitDecision {
    background_mode::exit_decision(research::exit_decision(), password::is_app_locked_fast())
}

/// macOS, at a hidden start: hide the application and leave its window in
/// place, so ⌘Tab and a notification click bring it up like any hidden app.
#[cfg(target_os = "macos")]
pub fn wait_hidden(app: &AppHandle) {
    let hidden = app
        .hide()
        .and_then(|()| app.webview_windows().values().try_for_each(|window| window.show()));
    if let Err(e) = hidden {
        logger::log("error", "system", format!("Could not start hidden: {e}"));
    }
}

/// What closing the window does right now. A preference that cannot be read
/// quits, as closing always did.
pub fn close_action(app: &AppHandle) -> background_mode::CloseAction {
    let keep_running = app.try_state::<AppState>().is_some_and(|state| {
        background_mode::is_enabled(&state.db).unwrap_or_else(|e| {
            logger::log("error", "system", format!("Could not read the background setting: {e}"));
            false
        })
    });
    background_mode::plan_close(keep_running, exit_decision())
}

/// Hide the app. A main password is asked for again on the way back, as it was
/// when closing the window quit the app.
pub fn hide(app: &AppHandle) {
    if let Err(e) = hide_windows(app) {
        logger::log("error", "system", format!("Could not hide the window: {e}"));
        return;
    }
    if let Some(lock) = password::begin_locking() {
        events::emit("app-locking", ());
        std::thread::spawn(move || {
            std::thread::sleep(LOCK_TIME_LIMIT);
            finish_locking(Some(lock));
        });
    }
    logger::log(
        "info",
        "system",
        "Window closed; EmailOps keeps running in the background".to_string(),
    );
    if let Some(state) = app.try_state::<AppState>() {
        match background_mode::take_notice(&state.db) {
            Ok(true) => show_notice(app, &state),
            Ok(false) => {}
            Err(e) => logger::log(
                "error",
                "system",
                format!("Could not record the background notice: {e}"),
            ),
        }
    }
}

/// Lock the app, unless it was done already (see [`password::finish_locking`]).
pub fn finish_locking(only: Option<u64>) {
    if password::finish_locking(only) {
        events::emit("app-locked", ());
    }
}

/// macOS hides the application, not the window, so the Dock icon, ⌘Tab and a
/// notification click all bring it back, from full screen too.
#[cfg(target_os = "macos")]
fn hide_windows(app: &AppHandle) -> tauri::Result<()> {
    app.hide()
}

#[cfg(not(target_os = "macos"))]
fn hide_windows(app: &AppHandle) -> tauri::Result<()> {
    app.webview_windows().values().try_for_each(|window| window.hide())
}

fn show_notice(app: &AppHandle, state: &AppState) {
    use tauri_plugin_notification::NotificationExt;
    let texts = background_mode::texts(crate::services::mail_notifications::ui_language(&state.db));
    if let Err(e) = app.notification().builder().title(texts.title).body(texts.body).show() {
        logger::log("warn", "system", format!("Could not show the background notice: {e}"));
    }
}

/// Bring the window back to the front.
pub fn show(app: &AppHandle) {
    STARTED_HIDDEN.store(false, Ordering::Relaxed);
    #[cfg(target_os = "macos")]
    if let Err(e) = app.show() {
        logger::log("error", "system", format!("Could not show EmailOps: {e}"));
    }
    for window in app.webview_windows().values() {
        if let Err(e) = window
            .show()
            .and_then(|()| window.unminimize())
            .and_then(|()| window.set_focus())
        {
            logger::log("error", "system", format!("Could not show the window: {e}"));
        }
    }
}

/// Queue a `mailto:` link and let the UI open it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn open_link(app: &AppHandle, link: String) {
    mailto_requests::push(link);
    show(app);
    events::emit("mailto-requested", ());
}

/// Windows and Linux: answer second launches of the app, which leave a file
/// (see [`mailto_requests`]). macOS sends events to the running app instead.
#[cfg(not(target_os = "macos"))]
pub fn watch_second_launches(app: AppHandle, data_dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        let mut failing = false;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            match mailto_requests::take_requests(&data_dir) {
                Ok(requests) => {
                    failing = false;
                    for request in requests {
                        match request {
                            Some(link) => open_link(&app, link),
                            None => show(&app),
                        }
                    }
                }
                // Once per outage, not twice a second.
                Err(e) if !failing => {
                    failing = true;
                    logger::log("error", "system", format!("Could not read launch requests: {e}"));
                }
                Err(_) => {}
            }
        }
    });
}

/// Windows has no Dock: the tray icon is how a hidden EmailOps is reopened or quit.
#[cfg(target_os = "windows")]
pub fn create_tray(app: &AppHandle, language: crate::services::i18n::Language) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let texts = background_mode::texts(language);
    let open = MenuItem::with_id(app, "open", texts.open, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", texts.quit, true, None::<&str>)?;
    let mut tray = TrayIconBuilder::new()
        .tooltip("EmailOps")
        .menu(&Menu::with_items(app, &[&open, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            // The research question, if one is due, needs the window.
            "quit" => {
                if exit_decision() == research::ExitDecision::Ask {
                    show(app);
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}
