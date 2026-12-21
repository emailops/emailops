//! Settings → System: staying in the background, opening at sign-in and email links.

use tauri::{AppHandle, Manager, State};

use crate::commands::run_blocking;
use crate::models::error::{AppError, Result};
use crate::services::{background_mode, mailto_requests};
use crate::util::{autostart, default_mail_app};
use crate::AppState;

/// `None` marks what this system or package cannot do.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemIntegration {
    pub keep_running: Option<bool>,
    pub open_at_login: bool,
    pub default_mail_app: Option<bool>,
}

fn config_dirs(app: &AppHandle) -> Result<(std::path::PathBuf, std::path::PathBuf)> {
    let io = |e: tauri::Error| AppError::IoError(e.to_string());
    Ok((app.path().home_dir().map_err(io)?, app.path().config_dir().map_err(io)?))
}

#[tauri::command]
pub async fn get_system_integration(app: AppHandle, state: State<'_, AppState>) -> Result<SystemIntegration> {
    let db = state.db.clone();
    let (home, config) = config_dirs(&app)?;
    run_blocking(move || {
        Ok(SystemIntegration {
            keep_running: background_mode::SUPPORTED
                .then(|| db.get_preference(background_mode::KEEP_RUNNING_PREF))
                .transpose()?
                .map(|pref| pref.as_deref() != Some("false")),
            open_at_login: autostart::is_enabled(&home, &config)?,
            default_mail_app: default_mail_app::is_default()?,
        })
    })
    .await
}

#[tauri::command]
pub async fn set_open_at_login(app: AppHandle, enabled: bool) -> Result<()> {
    let (home, config) = config_dirs(&app)?;
    run_blocking(move || autostart::set_enabled(&home, &config, enabled)).await
}

#[tauri::command]
pub async fn request_default_mail_app() -> Result<()> {
    run_blocking(default_mail_app::request).await
}

/// The `mailto:` links waiting to be opened, each handed out once.
#[tauri::command]
pub async fn take_mailto_requests() -> Result<Vec<String>> {
    Ok(mailto_requests::take())
}
