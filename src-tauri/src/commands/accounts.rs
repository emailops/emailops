use tauri::{AppHandle, State};

use crate::models::error::AppError;
use crate::models::{
    Account, AccountColor, AccountSentCount, AccountSettings, AccountSignature, SignatureInput, SignatureInspection,
};
use crate::services;
use crate::sync::imap::{ImapCredentials, SmtpSecurity};
use crate::AppState;

#[tauri::command]
pub async fn add_account(
    state: State<'_, AppState>,
    provider: String,
    sync_from_timestamp: Option<i64>,
) -> Result<Account, AppError> {
    let account = match provider.as_str() {
        "gmail" | "outlook" => services::accounts::add_account(&state.db, &provider, sync_from_timestamp).await?,
        _ => return Err(AppError::InvalidInput(format!("Unknown provider: {}", provider))),
    };
    // The scheduler only enumerates accounts at startup, so without this the
    // account just added would have no poll loop for the rest of the session.
    state.scheduler.watch_account(&account);
    Ok(account)
}

#[tauri::command]
pub async fn list_accounts(state: State<'_, AppState>) -> Result<Vec<Account>, AppError> {
    services::accounts::list_accounts(&state.db)
}

/// Sent mail stored per account; Compose orders its From list by it.
#[tauri::command]
pub async fn get_sent_counts(state: State<'_, AppState>) -> Result<Vec<AccountSentCount>, AppError> {
    services::accounts::sent_counts(&state.db)
}

#[tauri::command]
pub async fn remove_account(state: State<'_, AppState>, account_id: String) -> Result<(), AppError> {
    let account = state
        .db
        .get_account(&account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {account_id} not found")))?;
    // Signal any in-progress sync for this account to abort at the next batch boundary.
    services::emails::request_sync_abort(&state.sync_abort_flags, &account_id);
    // Stop the background loops before the data goes away, so no IDLE watcher
    // or poll tick keeps running against an account that no longer exists.
    state.scheduler.unwatch_account(&account_id);
    // Read the Google grant before the tokens are deleted, revoke it after.
    let revocable = services::accounts::revocable_token_for_account(&state.db, &account_id);
    let provider = Some(account.provider);
    let db = state.db.clone();
    let remove_id = account_id.clone();
    let app_data_dir = state.app_data_dir.clone();
    crate::commands::run_blocking(move || services::accounts::remove_account(&db, &remove_id, &app_data_dir)).await?;
    // Drop the per-account queue/lock/abort-flag entries the sync paths created.
    state.forget_account(&account_id);
    if let Some(token) = revocable {
        services::accounts::revoke_removed_account_grant(&token).await;
    }
    if let Some(notice) = provider
        .as_deref()
        .and_then(services::accounts::manual_revocation_notice)
    {
        services::logger::log("warn", "account", notice);
    }
    Ok(())
}

#[tauri::command]
pub async fn reauthenticate_account(state: State<'_, AppState>, account_id: String) -> Result<(), AppError> {
    services::accounts::reauthenticate_account(&state.db, &account_id).await
}

#[tauri::command]
pub async fn reorder_accounts(state: State<'_, AppState>, account_ids: Vec<String>) -> Result<(), AppError> {
    services::accounts::reorder_accounts(&state.db, &account_ids)
}

#[tauri::command]
pub async fn set_account_enabled(
    state: State<'_, AppState>,
    account_id: String,
    enabled: bool,
) -> Result<(), AppError> {
    services::accounts::set_account_enabled(&state.db, &account_id, enabled)?;
    // Keep the watched set in step with the `enabled` filter `start()` applies,
    // so toggling an account takes effect without restarting the app.
    if enabled {
        match state.db.get_account(&account_id) {
            Ok(Some(account)) => state.scheduler.watch_account(&account),
            Ok(None) => services::logger::log(
                "error",
                "account",
                format!("enabled {account_id} but it no longer exists — background sync not started"),
            ),
            Err(e) => services::logger::log(
                "error",
                "account",
                format!("enabled {account_id} but could not start its background sync: {e}"),
            ),
        }
    } else {
        state.scheduler.unwatch_account(&account_id);
    }
    Ok(())
}

#[tauri::command]
pub async fn test_imap_connection(
    host: String,
    port: u16,
    username: String,
    password: String,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: SmtpSecurity,
    smtp_auth: bool,
) -> Result<(), AppError> {
    let credentials = ImapCredentials {
        host,
        port,
        username,
        password,
        smtp_host,
        smtp_port,
        smtp_security,
        smtp_auth,
    };
    services::accounts::test_imap_connection(credentials).await
}

/// Load IMAP server settings for the re-auth/edit dialog.
///
/// Never returns the password — only `hasPassword`, so the dialog knows whether
/// to offer "leave blank to keep the current password". When the keychain is
/// missing *or* unreadable, the server fields still come back from the DB mirror
/// and `keychainError` explains why the password is unavailable.
#[tauri::command]
pub async fn get_imap_settings(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<services::accounts::ImapEditSettings, AppError> {
    services::accounts::load_imap_settings_for_edit(&state.db, &account_id)
}

#[tauri::command]
pub async fn update_imap_credentials(
    state: State<'_, AppState>,
    account_id: String,
    host: String,
    port: u16,
    username: String,
    password: String,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: SmtpSecurity,
    smtp_auth: bool,
) -> Result<(), AppError> {
    // Ensure the account exists and is IMAP
    let accounts = services::accounts::list_accounts(&state.db)?;
    let account = accounts
        .into_iter()
        .find(|a| a.id == account_id)
        .ok_or_else(|| AppError::InvalidInput(format!("Unknown account: {}", account_id)))?;
    if account.provider != "imap" {
        return Err(AppError::InvalidInput("Account is not an IMAP account".to_string()));
    }

    // An empty password means the user left the box untouched — the dialog is
    // never given the stored password to echo back, so reuse it here only when
    // the connection target still matches the stored account endpoint.
    let target = services::accounts::ImapUpdateTarget {
        host: &host,
        port,
        username: &username,
        smtp_host: &smtp_host,
        smtp_port,
        smtp_security,
        smtp_auth,
    };
    let password = services::accounts::resolve_update_password(&account_id, &password, &target)?;

    let credentials = ImapCredentials {
        host,
        port,
        username,
        password,
        smtp_host,
        smtp_port,
        smtp_security,
        smtp_auth,
    };

    // Verify credentials work before saving.
    services::accounts::test_imap_connection(credentials.clone()).await?;
    services::accounts::store_imap_credentials(&account_id, &credentials)?;
    // The running IDLE watcher holds the credentials it was started with.
    state.scheduler.unwatch_account(&account_id);
    state.scheduler.watch_account(&account);
    Ok(())
}

#[tauri::command]
pub async fn add_imap_account(
    state: State<'_, AppState>,
    email: String,
    host: String,
    port: u16,
    username: Option<String>,
    password: String,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: SmtpSecurity,
    smtp_auth: bool,
    display_name: Option<String>,
    sync_from_timestamp: Option<i64>,
) -> Result<Account, AppError> {
    let identity = services::accounts::resolve_imap_identity(&email, username.as_deref())?;
    let credentials = ImapCredentials {
        host,
        port,
        username: identity.username,
        password,
        smtp_host,
        smtp_port,
        smtp_security,
        smtp_auth,
    };
    let account = services::accounts::add_imap_account(
        &state.db,
        &identity.email,
        credentials,
        display_name,
        sync_from_timestamp,
    )
    .await?;
    // Start this account's IMAP IDLE watcher now; the scheduler's own account
    // enumeration only ever runs at startup.
    state.scheduler.watch_account(&account);
    Ok(account)
}

/// Persist a new sync range and make it take effect *now*.
///
/// A range change that only lands in the DB is invisible for as long as the
/// current sync runs, and for an IMAP account until its next IDLE notification
/// or periodic sync after that. The in-flight run
/// is therefore asked to stop at its next batch boundary (already-downloaded
/// emails are kept) and a replacement sync is queued behind it, which reads the
/// new range when it starts.
#[tauri::command]
pub async fn update_account_sync_from(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    sync_from_timestamp: Option<i64>,
) -> Result<Account, AppError> {
    let (account, change) = services::accounts::update_account_sync_from(&state.db, &account_id, sync_from_timestamp)?;

    if change.changed {
        services::emails::request_sync_abort(&state.sync_abort_flags, &account_id);
        crate::commands::emails::enqueue_account_sync_with_contention(
            &app,
            &state,
            account_id,
            services::emails::SyncContention::Wait,
        )
        .await;
    }

    Ok(account)
}

/// Rename an account. The name is the sender name on mail sent from it.
#[tauri::command]
pub async fn update_account_name(
    state: State<'_, AppState>,
    account_id: String,
    name: String,
) -> Result<Account, AppError> {
    services::accounts::update_account_name(&state.db, &account_id, &name)
}

/// Recolour an account (sidebar dot, unified-inbox marker, calendar events).
#[tauri::command]
pub async fn set_account_color(
    state: State<'_, AppState>,
    account_id: String,
    color: AccountColor,
) -> Result<Account, AppError> {
    services::accounts::set_account_color(&state.db, &account_id, color)
}

#[tauri::command]
pub async fn get_account_settings(state: State<'_, AppState>, account_id: String) -> Result<AccountSettings, AppError> {
    let key = format!("account_settings:{}", account_id);
    match state.db.get_preference(&key)? {
        Some(json) => Ok(serde_json::from_str(&json).unwrap_or_default()),
        None => Ok(AccountSettings::default()),
    }
}

#[tauri::command]
pub async fn set_account_settings(
    state: State<'_, AppState>,
    account_id: String,
    settings: AccountSettings,
) -> Result<(), AppError> {
    services::accounts::save_account_settings(&state.db, &account_id, &settings)
}

/// The account's email signature (defaults when it never saved one).
#[tauri::command]
pub async fn get_account_signature(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<AccountSignature, AppError> {
    services::signatures::get_signature(&state.db, &account_id)
}

/// Save the account's email signature; the HTML is sanitized before storing.
#[tauri::command]
pub async fn save_account_signature(
    state: State<'_, AppState>,
    account_id: String,
    signature: SignatureInput,
) -> Result<AccountSignature, AppError> {
    let saved =
        services::signatures::save_signature(&state.db, &account_id, signature, crate::services::clock::now_secs())?;
    let remote_count = services::signatures::extract_remote_image_urls(&saved.html).len();
    services::logger::log(
        "success",
        "account",
        format!(
            "Signature saved ({} bytes, {} remote images)",
            saved.html.len(),
            remote_count
        ),
    );
    Ok(saved)
}

/// Pure read-only inspection of candidate signature HTML before saving:
/// sanitizes with the exact send allowlist, reports stripped markup/styles,
/// remote image URLs, size cap, and embedded image issues.
#[tauri::command]
pub async fn inspect_signature_html(html: String) -> Result<SignatureInspection, AppError> {
    crate::commands::run_blocking(move || Ok(services::signatures::inspect_signature_html(&html))).await
}

/// The signature the provider's own client uses for this account (Gmail
/// only), sanitized and not saved. `None` when there is none.
#[tauri::command]
pub async fn import_provider_signature(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Option<String>, AppError> {
    let account = state
        .db
        .get_account(&account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {account_id} not found")))?;
    let provider = services::emails::build_provider(&account, Some(app)).await?;
    services::signatures::import_provider_signature(&state.db, &account_id, provider.as_ref()).await
}

/// Categories that should appear as Inbox filter tabs for the given account.
/// Provider-aware: Gmail uses the user's opt-in list, Outlook returns its
/// fixed focused/other pair, IMAP returns empty. See
/// `services::accounts::available_categories` for the decision logic.
#[tauri::command]
pub async fn get_available_categories(state: State<'_, AppState>, account_id: String) -> Result<Vec<String>, AppError> {
    services::accounts::available_categories_for_account(&state.db, &account_id)
}
