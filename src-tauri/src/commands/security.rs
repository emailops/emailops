use tauri::State;

use crate::models::error::{AppError, Result};
use crate::services::{clock, password};
use crate::AppState;

const PREF_KEY: &str = password::MAIN_PASSWORD_KEY;

#[tauri::command]
pub async fn has_main_password(state: State<'_, AppState>) -> Result<bool> {
    Ok(state
        .db
        .get_preference(PREF_KEY)?
        .map(|v| !v.is_empty())
        .unwrap_or(false))
}

/// Set or change the main password.
/// - If no password is currently set, `current_password` may be `None`.
/// - If one is already set, `current_password` must match it.
#[tauri::command]
pub async fn set_main_password(
    state: State<'_, AppState>,
    current_password: Option<String>,
    new_password: String,
) -> Result<()> {
    password::validate_new_password(&new_password)?;
    let db = state.db.clone();
    crate::commands::run_blocking(move || {
        let existing = db.get_preference(PREF_KEY)?.filter(|v| !v.is_empty());

        if existing.is_some() {
            let current = current_password
                .ok_or_else(|| AppError::InvalidInput("Current password is required to change it.".into()))?;
            if !password::verify_main_password(&db, &current, clock::now_secs())? {
                return Err(AppError::AuthError("Current password is incorrect.".into()));
            }
        }

        db.set_preference(PREF_KEY, &password::hash_password(&new_password)?)?;
        password::set_has_password_cache(true);
        // Whoever just set the password is the user: setting it mid-session must
        // not make background work treat the open app as locked.
        password::mark_session_unlocked();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn verify_main_password(state: State<'_, AppState>, password: String) -> Result<bool> {
    let db = state.db.clone();
    crate::commands::run_blocking(move || password::verify_main_password(&db, &password, clock::now_secs())).await
}

/// Remove the main password. Requires the current password to confirm.
#[tauri::command]
pub async fn remove_main_password(state: State<'_, AppState>, password: String) -> Result<()> {
    let db = state.db.clone();
    crate::commands::run_blocking(move || {
        if db.get_preference(PREF_KEY)?.filter(|v| !v.is_empty()).is_none() {
            return Err(AppError::InvalidInput("No main password is currently set.".into()));
        }

        if !password::verify_main_password(&db, &password, clock::now_secs())? {
            return Err(AppError::AuthError("Password is incorrect.".into()));
        }

        db.set_preference(PREF_KEY, "")?;
        password::set_has_password_cache(false);
        Ok(())
    })
    .await
}
