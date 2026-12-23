use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use uuid::Uuid;

use crate::db::accounts::ImapSettingsRow;
use crate::db::Database;
use crate::models::error::{AppError, Result};
use crate::models::{Account, AccountColor, AccountSentCount, OAuthTokens};
use crate::services::logger;
use crate::sync::gmail::GmailClient;
use crate::sync::imap::{ImapClient, ImapCredentials, SmtpSecurity};
use crate::sync::oauth::{self, OAuthConfig};
use crate::sync::outlook::OutlookClient;
use crate::sync::provider::EmailProvider;
use crate::util::email_addr::parse_account_address;

/// Build an OAuth-based email provider for the given provider name.
/// Returns an error for unsupported providers (e.g. "imap" — use ImapClient directly).
fn build_oauth_provider(
    provider_name: &str,
    access_token: String,
    refresh_token: Option<String>,
    app: Option<crate::services::app_handle::AppHandle>,
    account_id: Option<String>,
) -> Result<Box<dyn EmailProvider>> {
    match provider_name {
        "gmail" => Ok(Box::new(GmailClient::new(access_token, refresh_token, app, account_id))),
        "outlook" => Ok(Box::new(OutlookClient::new(
            access_token,
            refresh_token,
            app,
            account_id,
        ))),
        other => Err(AppError::InvalidInput(format!("Unsupported OAuth provider: {}", other))),
    }
}

const KEYRING_SERVICE: &str = "emailops";

// In-memory token cache to reduce keyring access, scoped by active UserId
// (`None` on desktop/CLI, `Some(uid)` in multi-user server requests) so two
// users in the same process never share cached tokens or refresh locks.
type ScopedAccountKey = (Option<String>, String);

fn scoped_account_key(account_id: &str) -> ScopedAccountKey {
    (crate::runtime::ctx::try_user_id(), account_id.to_string())
}

static TOKEN_CACHE: std::sync::LazyLock<RwLock<HashMap<ScopedAccountKey, OAuthTokens>>> =
    std::sync::LazyLock::new(|| RwLock::new(HashMap::new()));
static TOKEN_DB: std::sync::LazyLock<RwLock<Option<Arc<Database>>>> = std::sync::LazyLock::new(|| RwLock::new(None));
/// Per-account singleflight locks serialising OAuth token refreshes across
/// mail sync, calendar sync, UI commands, and concurrent 401 retries so
/// rotating refresh tokens (Azure AD / Microsoft) are never redeemed twice
/// concurrently or overwritten out of order.
static OAUTH_REFRESH_LOCKS: std::sync::LazyLock<
    std::sync::Mutex<HashMap<ScopedAccountKey, Arc<tokio::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

fn credential_db() -> Option<Arc<Database>> {
    if let Some(core) = crate::runtime::ctx::try_core() {
        return Some(Arc::clone(&core.db));
    }
    TOKEN_DB.read().unwrap_or_else(PoisonError::into_inner).clone()
}

fn refresh_lock_for(account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut map = OAUTH_REFRESH_LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(
        map.entry(scoped_account_key(account_id))
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

/// Serialise OAuth token refresh per account.
///
/// - When `stale_access_token` is `Some(failed)` (a 401 retry): if another
///   caller already rotated the stored access token while we waited on the
///   lock, return the fresh stored tokens without hitting the token endpoint
///   a second time.
/// - When `stale_access_token` is `None` (proactive pre-sync refresh): skip
///   the HTTP exchange if the stored token is still valid for at least 5 min.
/// - Always prefers the latest stored `refresh_token` over `fallback_refresh`
///   so a rotated refresh token from another client is never clobbered.
pub async fn refresh_oauth_tokens_singleflight(
    account_id: &str,
    provider: &str,
    stale_access_token: Option<&str>,
    fallback_refresh: Option<&str>,
) -> Result<OAuthTokens> {
    refresh_oauth_tokens_singleflight_with(
        account_id,
        provider,
        stale_access_token,
        fallback_refresh,
        |refresh_token| async move {
            let config = OAuthConfig::for_provider(provider);
            oauth::refresh_oauth_token(&config, &refresh_token).await
        },
    )
    .await
}

async fn refresh_oauth_tokens_singleflight_with<F, Fut>(
    account_id: &str,
    provider: &str,
    stale_access_token: Option<&str>,
    fallback_refresh: Option<&str>,
    exchange: F,
) -> Result<OAuthTokens>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<OAuthTokens>>,
{
    let lock = refresh_lock_for(account_id);
    let _guard = lock.lock().await;

    let stored = get_tokens(account_id).ok();
    if let Some(current) = &stored {
        match stale_access_token {
            Some(failed) if !current.access_token.is_empty() && current.access_token != failed => {
                return Ok(current.clone());
            }
            None => {
                let still_fresh = current
                    .expires_at
                    .is_some_and(|exp| exp >= chrono::Utc::now().timestamp() + 300);
                if still_fresh && !current.access_token.is_empty() {
                    return Ok(current.clone());
                }
            }
            _ => {}
        }
    }

    let refresh_token = stored
        .as_ref()
        .and_then(|t| t.refresh_token.clone())
        .filter(|rt| !rt.is_empty())
        .or_else(|| fallback_refresh.filter(|rt| !rt.is_empty()).map(str::to_string))
        .ok_or_else(|| {
            let label = match provider {
                "outlook" => "Outlook",
                _ => "Gmail",
            };
            AppError::AuthError(format!(
                "{label} session expired and no refresh token is stored. Please re-authenticate."
            ))
        })?;

    let mut new_tokens = exchange(refresh_token.clone()).await?;
    if new_tokens.refresh_token.as_deref().unwrap_or("").is_empty() {
        new_tokens.refresh_token = Some(refresh_token);
    }
    store_tokens(account_id, &new_tokens)?;
    Ok(new_tokens)
}

/// Forces the keychain-backed credential path in a debug build. Set only by
/// tests: `remove_account`'s ordering guarantee (credentials are torn down
/// *after* the account row is gone) is only observable when credential deletion
/// can actually fail, and the dev `dev_tokens` / `dev_imap_creds` path is a
/// local DB write that effectively cannot.
static FORCE_KEYCHAIN_CREDS: AtomicBool = AtomicBool::new(false);

fn use_dev_tokens() -> bool {
    cfg!(debug_assertions) && !FORCE_KEYCHAIN_CREDS.load(Ordering::Relaxed)
}

/// Route credential reads/writes through the keychain for the duration of a
/// test. Callers must hold `events::seam_test_lock()` and reset this to `false`
/// before releasing it.
#[cfg(test)]
fn force_keychain_creds_for_testing(enabled: bool) {
    FORCE_KEYCHAIN_CREDS.store(enabled, Ordering::Relaxed);
}

pub async fn add_account(db: &Arc<Database>, provider_name: &str, sync_from_timestamp: Option<i64>) -> Result<Account> {
    let config = OAuthConfig::for_provider(provider_name);

    // Start OAuth flow
    let tokens = oauth::start_oauth_flow(&config).await?;

    // Get user profile via provider
    let provider = build_oauth_provider(
        provider_name,
        tokens.access_token.clone(),
        tokens.refresh_token.clone(),
        None,
        None,
    )?;
    let (email, name): (String, String) = provider.get_profile().await?;

    // Check if account already exists
    if db.account_exists_by_email(&email)? {
        return Err(AppError::InvalidInput(format!(
            "Account {} is already connected",
            email
        )));
    }

    let account = Account {
        id: Uuid::new_v4().to_string(),
        provider: provider_name.to_string(),
        email,
        name,
        created_at: chrono::Utc::now().timestamp(),
        sort_order: 0,
        enabled: true,
        sync_from_timestamp,
        color: db.next_account_color()?,
    };

    persist_oauth_account(db, &account, &tokens)?;

    Ok(account)
}

/// Persist a new OAuth account and its tokens, account row first.
///
/// Mirrors [`persist_imap_account`]: in dev mode tokens land in `dev_tokens`
/// (no FK today, but the account-first order keeps the two paths consistent and
/// future-proofs against an FK being added). If token storage fails, the
/// orphaned account row is rolled back so a retry isn't blocked by
/// `account_exists_by_email`.
fn persist_oauth_account(db: &Arc<Database>, account: &Account, tokens: &OAuthTokens) -> Result<()> {
    db.insert_account(account)?;

    if let Err(e) = store_tokens(&account.id, tokens) {
        if let Err(cleanup_err) = db.delete_account(&account.id) {
            eprintln!(
                "[accounts] failed to roll back account {} after token storage error: {cleanup_err}",
                account.id
            );
        }
        return Err(e);
    }

    Ok(())
}

pub fn list_accounts(db: &Arc<Database>) -> Result<Vec<Account>> {
    db.list_accounts()
}

pub fn sent_counts(db: &Arc<Database>) -> Result<Vec<AccountSentCount>> {
    db.sent_counts_by_account()
}

/// Whether `account_id` is safe to join as a single directory segment under
/// `attachments/`. Rejects empty strings, path separators (`/` and `\`),
/// relative traversals (`.` / `..`), drive prefixes, and control characters so
/// `app_data_dir.join("attachments").join(account_id)` can never escape.
fn is_safe_account_dir_segment(account_id: &str) -> bool {
    if account_id.is_empty()
        || account_id.contains('/')
        || account_id.contains('\\')
        || account_id.contains(':')
        || account_id.chars().any(|c| c.is_control())
    {
        return false;
    }
    let mut comps = std::path::Path::new(account_id).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(std::path::Component::Normal(_)), None)
    )
}

pub fn remove_account(db: &Arc<Database>, account_id: &str, app_data_dir: &std::path::Path) -> Result<()> {
    // Require the account to exist in the DB before performing any DB, vault,
    // or filesystem cleanup. Without this, an arbitrary `account_id` passed
    // over IPC (such as `../backups` or an absolute path, or a non-account
    // vault key like `openrouter_api_key`) would still reach the cleanup steps.
    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {account_id} not found")))?;
    let is_imap = account.provider == "imap";
    // Feed rows cascade with the account, their URLs in the vault do not.
    let feed_ids: Vec<String> = match db.list_calendar_feeds(account_id) {
        Ok(feeds) => feeds.into_iter().map(|f| f.id).collect(),
        Err(e) => {
            logger::log(
                "error",
                "account",
                format!("Could not list the account's calendar feeds: {e}"),
            );
            Vec::new()
        }
    };

    // The DB is the source of truth for whether the account exists, so it goes
    // FIRST and its failure aborts the removal. Tearing credentials down first
    // meant any later failure left the account row present but with its secrets
    // already destroyed — unusable and undeletable, because every retry hit the
    // same failure again. (Cascades to attachments and the other
    // account-scoped tables.)
    db.delete_account(account_id)?;

    // Past this point the account is gone. Credential and on-disk cleanup can
    // only leak, never corrupt, so their failures are logged to the output panel
    // instead of returned: an `Err` here would report a deletion that actually
    // succeeded as a failure, and no retry could ever clear it.
    let cred_result = if is_imap {
        delete_imap_credentials(account_id)
    } else {
        delete_tokens(account_id)
    };
    if let Err(e) = cred_result {
        logger::log(
            "error",
            "account",
            format!("Account removed, but clearing its stored credentials failed: {e}"),
        );
    }
    for feed_id in &feed_ids {
        if let Err(e) =
            super::secrets_vault::delete(crate::sync::ics_feed_calendar::CALENDAR_FEED_KEYRING_SERVICE, feed_id)
        {
            logger::log(
                "error",
                "account",
                format!("Account removed, but clearing its calendar feed URL from the vault failed: {e}"),
            );
        }
    }

    // Per-account preferences have no FK to `accounts`, so the cascade above
    // leaves them behind.
    let (exact_keys, prefixes) = account_pref_keys(account_id);
    for key in &exact_keys {
        if let Err(e) = db.delete_preference(key) {
            logger::log(
                "error",
                "account",
                format!("Account removed, but deleting its preference {key} failed: {e}"),
            );
        }
    }
    for prefix in &prefixes {
        if let Err(e) = db.delete_preferences_with_prefix(prefix) {
            logger::log(
                "error",
                "account",
                format!("Account removed, but deleting its preferences {prefix}* failed: {e}"),
            );
        }
    }

    // Delete attachment files from disk — strictly confined to a single
    // non-symlink subdirectory under `app_data_dir/attachments/`.
    if is_safe_account_dir_segment(account_id) {
        let attachments_root = app_data_dir.join("attachments");
        let att_dir = attachments_root.join(account_id);
        match std::fs::symlink_metadata(&att_dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                logger::log(
                    "error",
                    "account",
                    format!("Refused to delete symlinked attachment directory for account {account_id}"),
                );
            }
            Ok(_) => {
                let confined = std::fs::canonicalize(&attachments_root)
                    .ok()
                    .zip(std::fs::canonicalize(&att_dir).ok())
                    .filter(|(root, target)| target.starts_with(root) && target != root);
                match confined {
                    Some((_, target)) => {
                        if let Err(e) = std::fs::remove_dir_all(&target) {
                            logger::log(
                                "error",
                                "account",
                                format!(
                                    "Account removed, but deleting its attachment files at {} failed: {e}",
                                    target.display()
                                ),
                            );
                        }
                    }
                    None => {
                        logger::log(
                            "error",
                            "account",
                            format!(
                                "Refused to delete attachment directory outside attachments root for account {account_id}"
                            ),
                        );
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                logger::log(
                    "error",
                    "account",
                    format!(
                        "Account removed, but inspecting its attachment directory at {} failed: {e}",
                        att_dir.display()
                    ),
                );
            }
        }
    }

    Ok(())
}

/// Every `user_preferences` key the app scopes to one account, as
/// `(exact keys, key prefixes)`. Exact keys are deleted one by one rather than
/// by prefix so `acc-1` never takes `acc-10`'s settings with it; the prefixes
/// end in `:` for the same reason. Keep in sync with the key builders that
/// embed an account id (`grep 'format!("...:{account_id}'`).
fn account_pref_keys(account_id: &str) -> (Vec<String>, Vec<String>) {
    let exact = vec![
        format!("account_settings:{account_id}"),
        crate::db::calendar::calendar_enabled_pref_key(account_id),
        format!("send_as_name_checked:{account_id}"),
        format!("embeddings_categories:{account_id}"),
        format!("extra_mailbox_backfill_reset_pending:{account_id}"),
        format!("spam_reconcile_last:{account_id}"),
        format!("spam_reconcile_gone:{account_id}"),
        crate::services::emails::state_refresh_last_key(account_id),
        crate::services::emails::history_cursor_key(account_id),
        crate::services::emails::backfill_done_key(account_id),
        crate::services::emails::draft_attachments_pulled_key(account_id),
        crate::services::dashboard::server_total_pref_key(account_id),
    ];
    let prefixes = vec![
        format!("extra_mailbox_sync:{account_id}:"),
        format!("extra_mailbox_backfill:{account_id}:"),
        format!("extra_mailbox_backfill_cursor:{account_id}:"),
    ];
    (exact, prefixes)
}

/// The token to revoke at the provider when an account is removed. Only
/// Google exposes a per-app revocation endpoint; revoking the refresh token
/// ends the whole grant (access tokens included).
pub fn revocable_token(provider: &str, tokens: &OAuthTokens) -> Option<String> {
    match provider {
        "gmail" => Some(
            tokens
                .refresh_token
                .clone()
                .unwrap_or_else(|| tokens.access_token.clone()),
        ),
        _ => None,
    }
}

/// Read the token to revoke for `account_id`, before `remove_account` deletes
/// it. `None` when the provider has no revocation endpoint or no tokens are
/// stored (nothing left to revoke).
pub fn revocable_token_for_account(db: &Arc<Database>, account_id: &str) -> Option<String> {
    let provider = db.get_account(account_id).ok().flatten()?.provider;
    if provider != "gmail" {
        return None;
    }
    match get_tokens(account_id) {
        Ok(tokens) => revocable_token(&provider, &tokens),
        Err(AppError::NeedsReauth { .. }) => None,
        Err(e) => {
            logger::log(
                "error",
                "account",
                format!("Could not read the account's tokens to revoke them at Google: {e}"),
            );
            None
        }
    }
}

/// Revoke a removed Gmail account's grant at Google. Best effort: the account
/// is already gone locally, so a failure is logged with the manual fallback.
pub async fn revoke_removed_account_grant(token: &str) {
    match oauth::revoke_token(oauth::GMAIL_REVOKE_URL, token).await {
        Ok(()) => logger::log("success", "account", "Revoked EmailOps' access at Google".to_string()),
        Err(e) => logger::log(
            "error",
            "account",
            format!(
                "Account removed, but revoking EmailOps' access at Google failed ({e}). \
                 Remove it at https://myaccount.google.com/permissions"
            ),
        ),
    }
}

/// What to tell the user after removing an account whose grant EmailOps
/// cannot revoke itself. Microsoft has no per-application revocation: its only
/// API, `revokeSignInSessions`, signs the user out of every app and device,
/// which is far more than removing one account here should do. So for Outlook
/// the user is pointed at the pages where they remove EmailOps' access.
/// `None` for Gmail (revoked through Google's endpoint) and IMAP (no grant).
pub fn manual_revocation_notice(provider: &str) -> Option<String> {
    match provider {
        "outlook" => Some(
            "Account removed from EmailOps. Microsoft does not let an app revoke its own access, so remove \
             EmailOps from your Microsoft account yourself: https://account.live.com/consent/Manage \
             (personal accounts) or https://myapps.microsoft.com (work or school accounts)."
                .to_string(),
        ),
        _ => None,
    }
}

/// Re-authenticate an existing account by triggering OAuth flow and updating tokens.
/// Only valid for OAuth providers (gmail, outlook). IMAP accounts must update
/// credentials via `update_imap_credentials` instead — this function rejects
/// them so a stale OAuth fallback config (gmail) can't pop up the wrong
/// browser flow for an IMAP account.
pub async fn reauthenticate_account(db: &Arc<Database>, account_id: &str) -> Result<()> {
    // Verify account exists
    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    if account.provider == "imap" {
        return Err(AppError::InvalidInput(
            "IMAP accounts cannot be re-authenticated via OAuth. \
             Update credentials in Account Settings instead."
                .to_string(),
        ));
    }

    let config = OAuthConfig::for_provider(&account.provider);

    // Start OAuth flow to get new tokens
    let tokens = oauth::start_oauth_flow(&config).await?;

    // Verify the email matches the existing account
    let provider = build_oauth_provider(
        &account.provider,
        tokens.access_token.clone(),
        tokens.refresh_token.clone(),
        None,
        None,
    )?;
    let (email, _name): (String, String) = provider.get_profile().await?;

    if email != account.email {
        return Err(AppError::InvalidInput(format!(
            "Email mismatch: expected {}, got {}. Please sign in with the correct account.",
            account.email, email
        )));
    }

    // Store new tokens
    store_tokens(account_id, &tokens)?;

    // Drop the scheduler's dedup state so the next auto-sync tick reports
    // again from scratch — the user has just taken action and a stale dedup
    // entry would otherwise silence a *new* error that surfaces post-reauth.
    crate::services::sync_error_dedup::clear_sync_error_dedup(account_id);

    Ok(())
}

pub fn reorder_accounts(db: &Arc<Database>, account_ids: &[String]) -> Result<()> {
    db.update_account_order(account_ids)
}

pub fn set_account_enabled(db: &Arc<Database>, account_id: &str, enabled: bool) -> Result<()> {
    db.update_account_enabled(account_id, enabled)
}

/// What a write to an account's `sync_from_timestamp` actually asks the sync
/// engine to do. See [`plan_sync_from_change`] for the derivation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncFromChange {
    /// The stored range moved, so any in-flight sync is now working to a range
    /// the user no longer wants and must be restarted.
    pub changed: bool,
    /// The new range reaches further back than the old one, so watermarks that
    /// record "swept to the end of history" have to be re-opened.
    pub widened: bool,
}

/// Pure decision: compare two `sync_from_timestamp` values as sync *floors*.
///
/// `None` ("All mail") and `Some(0)` describe the same floor for every provider
/// we ship, so switching between them is not a change — restarting a sync for
/// it would be pure churn.
pub fn plan_sync_from_change(previous: Option<i64>, next: Option<i64>) -> SyncFromChange {
    let previous_floor = previous.unwrap_or(0);
    let next_floor = next.unwrap_or(0);
    SyncFromChange {
        changed: previous_floor != next_floor,
        widened: next_floor < previous_floor,
    }
}

/// Persist a new sync range for `account_id`, returning the updated account
/// alongside what the change means for in-flight and future syncs.
///
/// Widening the range also queues a reset of the extra-mailbox backfill
/// markers: those record "this mailbox has been swept back to the floor",
/// which stops being true the moment the floor moves down. Without the reset,
/// going from "last 7 days" back to "All mail" left Sent/Spam/Trash and every
/// custom folder permanently stuck at the narrower range. The reset is applied
/// by the next sync rather than here, so the run being retired cannot write its
/// stale markers back over it.
pub fn update_account_sync_from(
    db: &Arc<Database>,
    account_id: &str,
    sync_from_timestamp: Option<i64>,
) -> Result<(Account, SyncFromChange)> {
    let previous = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    let change = plan_sync_from_change(previous.sync_from_timestamp, sync_from_timestamp);

    db.update_account_sync_from(account_id, sync_from_timestamp)?;

    if change.widened {
        crate::services::emails::request_extra_mailbox_backfill_reset(db, account_id)?;
    }

    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found after update", account_id)))?;
    Ok((account, change))
}

/// Persist `account_id`'s settings.
///
/// Selecting another Gmail category reopens the whole-inbox listing, so the
/// next sync downloads that category's existing mail rather than only what
/// arrives from now on.
pub fn save_account_settings(db: &Database, account_id: &str, settings: &crate::models::AccountSettings) -> Result<()> {
    let key = format!("account_settings:{account_id}");
    let previous: crate::models::AccountSettings = match db.get_preference(&key)? {
        Some(json) => serde_json::from_str(&json).unwrap_or_default(),
        None => crate::models::AccountSettings::default(),
    };
    let json = serde_json::to_string(settings).map_err(|e| AppError::InvalidInput(e.to_string()))?;
    db.set_preference(&key, &json)?;

    let added_category = settings
        .gmail_categories
        .iter()
        .any(|c| !previous.gmail_categories.contains(c));
    if added_category {
        crate::services::emails::reopen_inbox_gap_repair(db, account_id)?;
    }
    Ok(())
}

/// Name for the From header of mail sent from `account`, or `None` when the
/// account has no real display name — accounts added without one store their
/// address as the name.
pub fn sender_display_name(account: &Account) -> Option<&str> {
    let name = account.name.trim();
    if name.is_empty() || name.eq_ignore_ascii_case(&account.email) {
        None
    } else {
        Some(name)
    }
}

/// Rename `account_id`. The name is the sender name on every message sent from
/// the account, so line breaks and other control characters are rejected. A
/// blank name is stored as no name; readers fall back to the address.
pub fn update_account_name(db: &Arc<Database>, account_id: &str, name: &str) -> Result<Account> {
    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    let name = name.trim();
    if name.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "Sender name must not contain line breaks or control characters".to_string(),
        ));
    }
    let name = name.to_string();

    db.update_account_name(account_id, &name)?;
    Ok(Account { name, ..account })
}

/// Recolour `account_id` — the colour that marks it in the sidebar, the
/// unified inbox and the "All accounts" calendar.
pub fn set_account_color(db: &Arc<Database>, account_id: &str, color: AccountColor) -> Result<Account> {
    if !db.set_account_color(account_id, color)? {
        return Err(AppError::NotFound(format!("Account {} not found", account_id)));
    }
    db.get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))
}

/// Whether `account` should take its name from Gmail's "Send mail as" setting:
/// a Gmail account with no name that has not been checked yet.
pub fn needs_send_as_name(account: &Account, already_checked: bool) -> bool {
    account.provider == "gmail" && !already_checked && sender_display_name(account).is_none()
}

/// Name a Gmail account connected before the app read the "Send mail as" name.
/// Runs once per account, and never replaces a name — not even one set after
/// `account` was read.
pub async fn backfill_send_as_name(
    db: &Arc<Database>,
    account: &Account,
    provider: &dyn crate::sync::provider::EmailProvider,
) -> Result<()> {
    let key = format!("send_as_name_checked:{}", account.id);
    if !needs_send_as_name(account, db.get_preference(&key)?.is_some()) {
        return Ok(());
    }

    let (_, name) = provider.get_profile().await?;
    let name = name.trim();
    if !name.is_empty() {
        db.fill_account_name_if_missing(&account.id, name)?;
    }
    db.set_preference(&key, "1")?;
    Ok(())
}

/// Register the database that backs dev-mode credential storage.
///
/// Every credential read goes through this global in debug builds, so any
/// process that resolves account credentials must bind it before syncing or
/// chatting — including headless ones (`emailops-cli`) that never warm the
/// cache. Binding is deliberately separate from [`warm_token_cache`]: warming
/// reads the keychain for every account, which a one-shot CLI command has no
/// reason to pay for.
pub fn bind_credential_db(db: &Arc<Database>) {
    let mut db_ref = TOKEN_DB.write().unwrap_or_else(PoisonError::into_inner);
    *db_ref = Some(Arc::clone(db));
}

/// Pre-load tokens for all accounts into the in-memory cache.
/// Call once at startup so the keychain is accessed in a single batch,
/// producing at most one macOS authorization prompt.
pub fn warm_token_cache(db: &Arc<Database>) {
    bind_credential_db(db);

    #[cfg(debug_assertions)]
    eprintln!("[dev] Using SQLite for credential storage (no keychain)");

    let accounts = match db.list_accounts() {
        Ok(a) => a,
        Err(_) => return,
    };
    for account in &accounts {
        if account.provider == "imap" {
            continue; // IMAP credentials are fetched on demand, not cached as OAuthTokens
        }
        let _ = get_tokens(&account.id);
    }
}

pub fn get_tokens(account_id: &str) -> Result<OAuthTokens> {
    let cache_key = scoped_account_key(account_id);
    // Check cache first
    {
        let cache = TOKEN_CACHE.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(tokens) = cache.get(&cache_key) {
            return Ok(tokens.clone());
        }
    }

    let json = zeroize::Zeroizing::new(if use_dev_tokens() {
        // Read from SQLite
        let db = credential_db()
            .ok_or_else(|| AppError::KeyringError("DB not initialized for dev token storage".to_string()))?;
        // Missing dev-token row → user-recoverable: needs re-auth.
        db.get_dev_tokens(account_id)?.ok_or_else(|| AppError::NeedsReauth {
            account_id: account_id.to_string(),
        })?
    } else {
        // Read via the secrets vault (single keychain item → single macOS
        // prompt). `Ok(None)` means the entry is missing (user-recoverable,
        // needs re-auth); `Err(...)` means the keychain backend itself failed
        // (infrastructure problem the user can't fix).
        match super::secrets_vault::get(KEYRING_SERVICE, account_id)? {
            Some(p) => p,
            None => {
                return Err(AppError::NeedsReauth {
                    account_id: account_id.to_string(),
                });
            }
        }
    });

    let tokens: OAuthTokens = serde_json::from_str(&json).map_err(AppError::JsonError)?;

    // Store in cache
    {
        let mut cache = TOKEN_CACHE.write().unwrap_or_else(PoisonError::into_inner);
        cache.insert(cache_key, tokens.clone());
    }

    Ok(tokens)
}

pub fn store_tokens(account_id: &str, tokens: &OAuthTokens) -> Result<()> {
    // A token refresh still in flight when its account is removed would
    // otherwise re-create the credential right after `remove_account` cleared
    // it, leaving a live secret for an account that no longer exists.
    if let Some(db) = credential_db() {
        if db.get_account(account_id)?.is_none() {
            return Err(AppError::NotFound(format!(
                "Account {account_id} no longer exists; not storing its tokens"
            )));
        }
    }

    let json = zeroize::Zeroizing::new(serde_json::to_string(tokens)?);

    if use_dev_tokens() {
        // Store in SQLite
        let db = credential_db()
            .ok_or_else(|| AppError::KeyringError("DB not initialized for dev token storage".to_string()))?;
        db.store_dev_tokens(account_id, &json)?;
    } else {
        // Store via the secrets vault.
        super::secrets_vault::set(KEYRING_SERVICE, account_id, &json)?;
    }

    // Update cache
    {
        let mut cache = TOKEN_CACHE.write().unwrap_or_else(PoisonError::into_inner);
        cache.insert(scoped_account_key(account_id), tokens.clone());
    }

    Ok(())
}

fn delete_tokens(account_id: &str) -> Result<()> {
    // Remove from cache
    {
        let mut cache = TOKEN_CACHE.write().unwrap_or_else(PoisonError::into_inner);
        cache.remove(&scoped_account_key(account_id));
    }

    if use_dev_tokens() {
        if let Some(db) = credential_db() {
            db.delete_dev_tokens(account_id)?;
        }
    } else {
        super::secrets_vault::delete(KEYRING_SERVICE, account_id)?;
    }

    Ok(())
}

// ── IMAP credential helpers ───────────────────────────────────────────────────

const IMAP_KEYRING_PREFIX: &str = "emailops-imap";

/// The non-secret part of `creds`, as mirrored in `imap_account_settings`.
fn settings_row(creds: &ImapCredentials) -> ImapSettingsRow {
    ImapSettingsRow {
        imap_host: creds.host.clone(),
        imap_port: creds.port,
        imap_username: creds.username.clone(),
        smtp_host: creds.smtp_host.clone(),
        smtp_port: creds.smtp_port,
        smtp_security: creds.smtp_security,
        smtp_auth: creds.smtp_auth,
    }
}

pub fn get_imap_credentials(account_id: &str) -> Result<ImapCredentials> {
    if use_dev_tokens() {
        let db = credential_db()
            .ok_or_else(|| AppError::KeyringError("DB not initialized for dev credential storage".to_string()))?;
        let json =
            zeroize::Zeroizing::new(
                db.get_dev_imap_creds(account_id)?
                    .ok_or_else(|| AppError::NeedsReauth {
                        account_id: account_id.to_string(),
                    })?,
            );
        return serde_json::from_str(&json).map_err(AppError::JsonError);
    }
    let json = zeroize::Zeroizing::new(super::secrets_vault::get(IMAP_KEYRING_PREFIX, account_id)?.ok_or_else(
        || AppError::NeedsReauth {
            account_id: account_id.to_string(),
        },
    )?);
    serde_json::from_str(&json).map_err(AppError::JsonError)
}

pub fn store_imap_credentials(account_id: &str, creds: &ImapCredentials) -> Result<()> {
    crate::sync::imap::check_smtp_options(creds)?;
    let json = zeroize::Zeroizing::new(serde_json::to_string(creds)?);
    if use_dev_tokens() {
        let db = credential_db()
            .ok_or_else(|| AppError::KeyringError("DB not initialized for dev credential storage".to_string()))?;
        // Mirror non-secret fields to imap_account_settings so the re-auth
        // dialog can pre-fill them even if dev_imap_creds is later cleared.
        db.upsert_imap_settings(account_id, &settings_row(creds))?;
        return db.store_dev_imap_creds(account_id, &json);
    }
    super::secrets_vault::set(IMAP_KEYRING_PREFIX, account_id, &json)?;
    // Mirror non-secret fields to imap_account_settings (see comment above).
    // Done after the keychain write so a keychain failure short-circuits before
    // we record settings for an account whose password we couldn't save.
    if let Some(db) = credential_db() {
        db.upsert_imap_settings(account_id, &settings_row(creds))?;
    }
    Ok(())
}

/// IMAP server settings for the re-auth/edit dialog. Always returns the
/// non-secret fields (loaded from the DB, falling back to the keychain blob
/// for legacy accounts). `password` is populated only when the keychain entry
/// is intact; otherwise it is empty and `has_password` is false so the UI can
/// prompt the user to retype it.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapEditSettings {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: SmtpSecurity,
    pub smtp_auth: bool,
    /// Whether a usable password is stored. The password itself is deliberately
    /// NOT included: the dialog only needs to know whether to say "leave blank
    /// to keep the current password", and shipping the plaintext secret to the
    /// webview would expose it to the same renderer that displays untrusted
    /// email HTML. A blank password on save reuses the stored one — see
    /// [`resolve_update_password`].
    pub has_password: bool,
    /// Set when the keychain could not be read at all (as opposed to simply
    /// having no entry). The server fields below still come from the DB mirror;
    /// this tells the UI to explain *why* the password is unavailable instead of
    /// implying the user never saved one.
    pub keychain_error: Option<String>,
}

/// Load IMAP settings for the re-auth dialog. Pulls server settings from the DB
/// (falling back to the keychain blob when the DB row is missing — typical for
/// accounts created before the DB-backed settings table existed) and the
/// password from the keychain. Returns partial data with `has_password: false`
/// when only the password is missing, so the dialog can pre-fill server fields
/// and prompt for the password instead of opening empty.
pub fn load_imap_settings_for_edit(db: &Arc<Database>, account_id: &str) -> Result<ImapEditSettings> {
    // Try keychain first — if it succeeds we have everything *and* can
    // opportunistically backfill the DB for next time.
    match get_imap_credentials(account_id) {
        Ok(mut creds) => {
            // Backfill DB so future loads don't depend on the keychain entry.
            // A failure here is not fatal (the settings are already in hand) but
            // must not be silent — a mirror that never gets written is exactly
            // what leaves the re-auth dialog empty later on.
            if let Err(e) = db.upsert_imap_settings(account_id, &settings_row(&creds)) {
                crate::services::logger::log(
                    "error",
                    "account",
                    format!("could not mirror IMAP settings for {account_id}: {e}"),
                );
            }
            Ok(ImapEditSettings {
                host: std::mem::take(&mut creds.host),
                port: creds.port,
                username: std::mem::take(&mut creds.username),
                smtp_host: std::mem::take(&mut creds.smtp_host),
                smtp_port: creds.smtp_port,
                smtp_security: creds.smtp_security,
                smtp_auth: creds.smtp_auth,
                has_password: true,
                keychain_error: None,
            })
        }
        // Two distinct failures, one response: the password is unavailable but
        // the *server* settings are not secret and live in the DB mirror, so
        // the dialog can pre-fill everything except the password.
        //
        // `NeedsReauth` — no keychain entry (cleared, or a provider rotated an
        // app password). `KeyringError` — the keychain exists but could not be
        // read (locked, or the running binary's code signature no longer
        // matches the item's ACL; macOS reports both as errSecAuthFailed).
        // Propagating the latter used to blank the server fields.
        Err(e @ (AppError::NeedsReauth { .. } | AppError::KeyringError(_))) => {
            let keychain_error = match &e {
                AppError::KeyringError(_) => Some(e.to_string()),
                _ => None,
            };
            let settings = db.get_imap_settings(account_id)?.unwrap_or_else(|| ImapSettingsRow {
                imap_host: String::new(),
                imap_port: 993,
                imap_username: String::new(),
                smtp_host: String::new(),
                smtp_port: 465,
                smtp_security: SmtpSecurity::Auto,
                smtp_auth: true,
            });
            Ok(ImapEditSettings {
                host: settings.imap_host,
                port: settings.imap_port,
                username: settings.imap_username,
                smtp_host: settings.smtp_host,
                smtp_port: settings.smtp_port,
                smtp_security: settings.smtp_security,
                smtp_auth: settings.smtp_auth,
                has_password: false,
                keychain_error,
            })
        }
        Err(e) => Err(e),
    }
}

/// Target connection settings for an IMAP credential update.
///
/// Reusing the stored password when the caller leaves the password box blank
/// is only permitted while the server hosts, login identity, and TLS posture
/// still match the stored credential — otherwise a caller could redirect
/// `host`/`smtp_host` at an attacker-controlled server with a blank password
/// and capture the stored secret during `test_imap_connection`.
pub struct ImapUpdateTarget<'a> {
    pub host: &'a str,
    pub port: u16,
    pub username: &'a str,
    pub smtp_host: &'a str,
    pub smtp_port: u16,
    pub smtp_security: SmtpSecurity,
    pub smtp_auth: bool,
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn can_reuse_imap_password(stored: &ImapCredentials, target: &ImapUpdateTarget<'_>) -> bool {
    let hosts_match = target.host.trim().eq_ignore_ascii_case(stored.host.trim())
        && target.smtp_host.trim().eq_ignore_ascii_case(stored.smtp_host.trim());
    let user_matches = target.username.trim() == stored.username.trim();
    if !hosts_match || !user_matches {
        return false;
    }
    // Never reuse the stored password when downgrading authenticated SMTP to
    // unencrypted `Unencrypted`.
    if target.smtp_auth
        && target.smtp_security == SmtpSecurity::Unencrypted
        && stored.smtp_security != SmtpSecurity::Unencrypted
    {
        return false;
    }
    // Changing ports on a loopback host (where another local process may bind
    // another port) or to a non-standard port requires re-entering the secret.
    if target.port != stored.port && (is_loopback_host(target.host) || target.port != 993) {
        return false;
    }
    if target.smtp_port != stored.smtp_port
        && (is_loopback_host(target.smtp_host) || !matches!(target.smtp_port, 465 | 587))
    {
        return false;
    }
    true
}

/// Resolve the password to store for an IMAP settings update.
///
/// An empty `provided` means "the user left the password box alone" — reuse the
/// stored secret only if `target` still points at the same IMAP/SMTP hosts and
/// username without downgrading TLS. This is what lets [`ImapEditSettings`]
/// omit the password entirely without allowing a redirected host to harvest
/// the stored secret. A blank box with nothing stored is a user error, not a
/// licence to save an empty credential.
pub fn resolve_update_password(account_id: &str, provided: &str, target: &ImapUpdateTarget<'_>) -> Result<String> {
    if !provided.is_empty() {
        return Ok(provided.to_string());
    }
    match get_imap_credentials(account_id) {
        Ok(mut creds) if !creds.password.is_empty() => {
            if !can_reuse_imap_password(&creds, target) {
                return Err(AppError::InvalidInput(
                    "Re-enter your password when changing the server host, port, username, or disabling TLS."
                        .to_string(),
                ));
            }
            Ok(std::mem::take(&mut creds.password))
        }
        Ok(_) | Err(AppError::NeedsReauth { .. }) => Err(AppError::InvalidInput(
            "No password is stored for this account — enter one to continue.".to_string(),
        )),
        Err(e) => Err(e),
    }
}

/// Backfill `imap_account_settings` for accounts whose keychain entry still
/// exists but predates the DB-backed table. Best-effort: failures for any
/// single account are logged and skipped so a stuck keychain can't block app
/// startup.
pub fn backfill_imap_settings(db: &Arc<Database>) {
    let accounts = match db.list_accounts() {
        Ok(a) => a,
        Err(e) => {
            crate::services::logger::log("error", "account", format!("imap-backfill: list_accounts failed: {e}"));
            return;
        }
    };
    for account in accounts.into_iter().filter(|a| a.provider == "imap") {
        match db.get_imap_settings(&account.id) {
            Ok(Some(_)) => continue, // already migrated
            Ok(None) => {}
            Err(e) => {
                crate::services::logger::log(
                    "error",
                    "account",
                    format!("imap-backfill: get_imap_settings({}) failed: {e}", account.id),
                );
                continue;
            }
        }
        match get_imap_credentials(&account.id) {
            Ok(creds) => {
                if let Err(e) = db.upsert_imap_settings(&account.id, &settings_row(&creds)) {
                    crate::services::logger::log(
                        "error",
                        "account",
                        format!("imap-backfill: upsert for {} failed: {e}", account.id),
                    );
                }
            }
            Err(AppError::NeedsReauth { .. }) => {
                // Nothing in the keychain either — nothing to migrate. The
                // user will have to re-enter everything when they next open
                // the re-auth dialog.
            }
            Err(e) => {
                crate::services::logger::log(
                    "error",
                    "account",
                    format!("imap-backfill: keychain read for {} failed: {e}", account.id),
                );
            }
        }
    }
}

fn delete_imap_credentials(account_id: &str) -> Result<()> {
    if use_dev_tokens() {
        if let Some(db) = credential_db() {
            db.delete_dev_imap_creds(account_id)?;
        }
        return Ok(());
    }
    super::secrets_vault::delete(IMAP_KEYRING_PREFIX, account_id)
}

/// Test IMAP + SMTP credentials without saving anything.
/// Returns `Ok(())` if both succeed, or an `Err` describing the first failure.
pub async fn test_imap_connection(credentials: ImapCredentials) -> Result<()> {
    // The connection test never sends mail, so the account address is unused here.
    let client = ImapClient::new(credentials, String::new(), String::new(), String::new());
    client.test_connection().await
}

/// The two identities an IMAP account carries. They coincide for most
/// providers; for a server whose login is a bare name they do not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapIdentity {
    /// The account's own address — stored as `accounts.email`, sent as the
    /// `From` address, and compared against on every "is this me?" check.
    pub email: String,
    /// The SASL login sent to the IMAP and SMTP servers.
    pub username: String,
}

/// The single user-facing wording for "that is not an address". `lettre`'s own
/// parse errors name no field, and this message lands verbatim in the Add
/// Account modal's error banner and on the CLI's stderr, so it has to say
/// which box to fix.
fn invalid_address_error(raw: &str) -> AppError {
    AppError::InvalidInput(format!(
        "\"{}\" is not a valid email address. Enter the address people write to; if your server's login is different, put that in Username.",
        raw.trim()
    ))
}

/// Decide the address/login pair for a new IMAP account.
///
/// The address is required: it is the account's identity — the `From` on
/// everything it sends and the key every "is this me?" check compares against —
/// so it is never derived from the login. A blank or absent `username` means
/// "the login is the address", the same defaulting the Add Account modal
/// applies, and the defaulting only ever runs in that direction.
pub fn resolve_imap_identity(email: &str, username: Option<&str>) -> Result<ImapIdentity> {
    let username = username.map(str::trim).filter(|u| !u.is_empty());
    let address = email.trim();
    if address.is_empty() {
        return Err(AppError::InvalidInput(
            "An email address is required. Enter the address people write to; if your server's login is different, put that in Username."
                .to_string(),
        ));
    }

    let email = parse_account_address(address).ok_or_else(|| invalid_address_error(address))?;
    let username = username.unwrap_or(email.as_str()).to_string();
    Ok(ImapIdentity { email, username })
}

/// Add an IMAP account. Verifies credentials by logging in before saving.
///
/// `email` is the account's own address; `credentials.username` is the server
/// login. They are separate values — see [`resolve_imap_identity`].
pub async fn add_imap_account(
    db: &Arc<Database>,
    email: &str,
    credentials: ImapCredentials,
    display_name: Option<String>,
    sync_from_timestamp: Option<i64>,
) -> Result<Account> {
    // Validated before the login round-trip, so a typo costs no network call —
    // and no caller can reach the DB with an address the send path would reject.
    let email = parse_account_address(email).ok_or_else(|| invalid_address_error(email))?;
    // No display name is stored as none; readers fall back to the address.
    let display = display_name.unwrap_or_default();

    // Verify credentials work by actually connecting (no account_id needed for login test)
    let client = ImapClient::new(credentials.clone(), email.clone(), display.clone(), String::new());
    client.login_raw().await?;

    // Check if account already exists
    if db.account_exists_by_email(&email)? {
        return Err(AppError::InvalidInput(format!(
            "Account {} is already connected",
            email
        )));
    }

    let account = Account {
        id: uuid::Uuid::new_v4().to_string(),
        provider: "imap".to_string(),
        email,
        name: display,
        created_at: chrono::Utc::now().timestamp(),
        sort_order: 0,
        enabled: true,
        sync_from_timestamp,
        color: db.next_account_color()?,
    };

    persist_imap_account(db, &account, &credentials)?;
    Ok(account)
}

/// Persist a new IMAP account and its credentials.
///
/// Order matters: `imap_account_settings` and `dev_imap_creds` carry a
/// `FOREIGN KEY` to `accounts(id)`, so the account row must exist before
/// `store_imap_credentials` runs. If credential storage fails, the orphaned
/// account row is rolled back so a retry isn't blocked by `account_exists_by_email`.
fn persist_imap_account(db: &Arc<Database>, account: &Account, credentials: &ImapCredentials) -> Result<()> {
    db.insert_account(account)?;

    if let Err(e) = store_imap_credentials(&account.id, credentials) {
        // Best-effort rollback of the account row we just inserted. If cleanup
        // also fails, surface the original credential error — it's the more
        // actionable one — but record the cleanup failure so the orphan is visible.
        if let Err(cleanup_err) = db.delete_account(&account.id) {
            eprintln!(
                "[accounts] failed to roll back account {} after credential storage error: {cleanup_err}",
                account.id
            );
        }
        return Err(e);
    }

    Ok(())
}

/// Called by `remove_account` for IMAP accounts to clean up keychain entry.
pub fn remove_imap_credentials_on_delete(account_id: &str) {
    let _ = delete_imap_credentials(account_id);
}

// ── Per-account inbox category set ───────────────────────────────────────────

/// Pure decision: which inbox categories are valid filter chips for an account
/// of the given provider, given that account's saved `gmail_categories`
/// preference (only consulted for Gmail). The Inbox component renders one tab
/// per returned value.
///
/// * Gmail: the user's opted-in categories (Primary / Updates / Promotions /
///   Social / Forums). Defaults to ["primary"] if the user hasn't picked any.
/// * Outlook: the fixed two-tab mapping the sync layer assigns —
///   `inferenceClassification: focused → primary`, `other → updates`. See
///   `sync/outlook.rs` for the source of truth.
/// * IMAP / unknown: no categories. The Inbox UI hides the tab strip.
pub fn available_categories(provider: &str, gmail_categories: &[String]) -> Vec<String> {
    match provider {
        "gmail" => {
            if gmail_categories.is_empty() {
                vec!["primary".to_string()]
            } else {
                gmail_categories.to_vec()
            }
        }
        "outlook" => vec!["primary".to_string(), "updates".to_string()],
        _ => Vec::new(),
    }
}

/// Thin executor that loads the account + its saved settings and delegates
/// the decision to [`available_categories`]. Returns `NotFound` if the
/// account id doesn't exist.
pub fn available_categories_for_account(db: &Database, account_id: &str) -> Result<Vec<String>> {
    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account '{}' not found", account_id)))?;
    let settings_key = format!("account_settings:{}", account_id);
    let gmail_categories = match db.get_preference(&settings_key)? {
        Some(json) => {
            let s: crate::models::AccountSettings = serde_json::from_str(&json).unwrap_or_default();
            s.gmail_categories
        }
        None => Vec::new(),
    };
    Ok(available_categories(&account.provider, &gmail_categories))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(refresh: Option<&str>) -> OAuthTokens {
        OAuthTokens {
            access_token: "access-1".to_string(),
            refresh_token: refresh.map(str::to_string),
            expires_at: None,
        }
    }

    #[test]
    fn revocable_token_prefers_the_gmail_refresh_token() {
        assert_eq!(
            revocable_token("gmail", &tokens(Some("refresh-1"))),
            Some("refresh-1".to_string())
        );
    }

    #[test]
    fn revocable_token_falls_back_to_the_gmail_access_token() {
        assert_eq!(revocable_token("gmail", &tokens(None)), Some("access-1".to_string()));
    }

    #[test]
    fn an_outlook_account_gets_manual_revocation_links() {
        let notice = manual_revocation_notice("outlook").expect("outlook has a notice");
        assert!(notice.contains("https://account.live.com/consent/Manage"), "{notice}");
        assert!(notice.contains("https://myapps.microsoft.com"), "{notice}");
    }

    #[test]
    fn providers_without_a_grant_to_remove_by_hand_get_no_notice() {
        // Gmail is revoked through Google's endpoint; IMAP has no OAuth grant.
        assert_eq!(manual_revocation_notice("gmail"), None);
        assert_eq!(manual_revocation_notice("imap"), None);
    }

    #[test]
    fn revocable_token_is_none_for_providers_without_revocation() {
        assert_eq!(revocable_token("outlook", &tokens(Some("refresh-1"))), None);
        assert_eq!(revocable_token("imap", &tokens(Some("refresh-1"))), None);
    }
    use crate::models::AppLogEvent;
    use crate::services::events::seam_test_lock;
    use crate::services::keychain::{self, Keychain};
    use crate::services::secrets_vault;
    use std::sync::Mutex;

    // `store_imap_credentials` reads the process-global `TOKEN_DB` in dev mode,
    // so credential-store tests must not run concurrently against different DBs.
    static CRED_STORE_LOCK: Mutex<()> = Mutex::new(());

    fn imap_creds() -> ImapCredentials {
        ImapCredentials {
            host: "imap.example.com".into(),
            port: 993,
            username: "hello@example.com".into(),
            password: "app-password".into(),
            smtp_host: "smtp.example.com".into(),
            smtp_port: 465,
            smtp_security: crate::sync::imap::SmtpSecurity::Auto,
            smtp_auth: true,
        }
    }

    // The feature: a server whose login is a bare name (`alex`) keeps that
    // login, while the account's own address stays a real address.
    #[test]
    fn imap_identity_keeps_a_separate_login_username() {
        let identity = resolve_imap_identity("alex@example.de", Some("alex")).expect("valid address");
        assert_eq!(identity.email, "alex@example.de");
        assert_eq!(identity.username, "alex");
    }

    #[test]
    fn imap_identity_defaults_username_to_the_address() {
        let identity = resolve_imap_identity("alex@example.de", None).expect("valid address");
        assert_eq!(identity.email, "alex@example.de");
        assert_eq!(identity.username, "alex@example.de");
    }

    // The modal sends "" for an optional field the user never touched.
    #[test]
    fn imap_identity_treats_a_blank_username_as_absent() {
        let identity = resolve_imap_identity("alex@example.de", Some("   ")).expect("valid address");
        assert_eq!(identity.username, "alex@example.de");
    }

    // The bug: a login name is not an address, and storing it as one produces
    // an account that can never send.
    #[test]
    fn imap_identity_rejects_a_login_name_as_the_address() {
        let err = resolve_imap_identity("alex", None).expect_err("a bare login is not an address");
        assert!(
            matches!(err, AppError::InvalidInput(_)),
            "expected InvalidInput, got {err:?}"
        );
    }

    // A login is never promoted to an address, so the only thing left to reject
    // is an empty address -- with the "required" wording, not "not valid".
    #[test]
    fn imap_identity_rejects_a_blank_address() {
        for blank in ["", "   "] {
            let err = resolve_imap_identity(blank, Some("alex")).expect_err("an address is required");
            match err {
                AppError::InvalidInput(msg) => assert!(
                    msg.contains("is required"),
                    "expected the required-address wording, got {msg:?}"
                ),
                other => panic!("expected InvalidInput, got {other:?}"),
            }
        }
    }

    // RFC 5321 makes the local-part case-sensitive; some servers' logins are
    // case-sensitive too. Neither value may be folded on the way in.
    #[test]
    fn imap_identity_does_not_lowercase_the_login() {
        let identity = resolve_imap_identity("Alex.Doe@Example.de", Some("Alex")).expect("valid address");
        assert_eq!(identity.email, "Alex.Doe@Example.de");
        assert_eq!(identity.username, "Alex");
    }

    #[test]
    fn switching_between_all_mail_spellings_is_not_a_change() {
        // `None` and `Some(0)` are the same floor. Treating the swap as a change
        // would abort a healthy sync and start another for no reason.
        assert_eq!(
            plan_sync_from_change(None, Some(0)),
            SyncFromChange {
                changed: false,
                widened: false
            }
        );
        assert_eq!(
            plan_sync_from_change(Some(0), None),
            SyncFromChange {
                changed: false,
                widened: false
            }
        );
    }

    #[test]
    fn narrowing_the_range_is_a_change_but_not_a_widening() {
        // "All mail" → "last 7 days": the in-flight sync is now fetching mail
        // the user no longer wants, but nothing already swept is invalidated.
        assert_eq!(
            plan_sync_from_change(None, Some(1_700_000_000)),
            SyncFromChange {
                changed: true,
                widened: false
            }
        );
    }

    #[test]
    fn reaching_further_back_widens_the_range() {
        assert_eq!(
            plan_sync_from_change(Some(1_700_000_000), Some(1_500_000_000)),
            SyncFromChange {
                changed: true,
                widened: true
            }
        );
        assert_eq!(
            plan_sync_from_change(Some(1_700_000_000), None),
            SyncFromChange {
                changed: true,
                widened: true
            }
        );
    }

    #[test]
    fn widening_the_range_queues_the_extra_mailbox_backfill_reset() {
        // Regression for #50: Sent/Spam/Trash record "swept back to the floor".
        // Left in place, that marker pins those mailboxes to the narrow range
        // the user has just abandoned.
        //
        // The reset is queued, not applied here: a sync may still be running to
        // the old range, and it would write its stale markers back over an
        // immediate reset. The next sync applies it under the account lock.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.insert_account(&imap_account("acc-w", "w@example.com"))
            .expect("seed account");
        db.update_account_sync_from("acc-w", Some(1_700_000_000))
            .expect("narrow first");

        let (account, change) = update_account_sync_from(&db, "acc-w", None).expect("widen");

        assert_eq!(account.sync_from_timestamp, None);
        assert!(change.changed && change.widened);
        assert_eq!(
            db.get_preference("extra_mailbox_backfill_reset_pending:acc-w")
                .expect("read"),
            Some("1".to_string()),
            "the next sync must be told to reopen the backfill"
        );
    }

    #[test]
    fn narrowing_the_range_keeps_the_extra_mailbox_backfill_markers() {
        // Narrowing needs no reset: the backfill loop already stops at the
        // (now higher) floor on its own.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.insert_account(&imap_account("acc-n", "n@example.com"))
            .expect("seed account");
        db.set_preference("extra_mailbox_backfill:acc-n:sent", "1")
            .expect("mark swept");

        let (_, change) = update_account_sync_from(&db, "acc-n", Some(1_700_000_000)).expect("narrow");

        assert!(change.changed && !change.widened);
        assert_eq!(
            db.get_preference("extra_mailbox_backfill:acc-n:sent").expect("read"),
            Some("1".to_string())
        );
        assert_eq!(
            db.get_preference("extra_mailbox_backfill_reset_pending:acc-n")
                .expect("read"),
            None,
            "nothing to reopen, so the next sync must not be asked to"
        );
    }

    #[test]
    fn sender_display_name_is_the_trimmed_account_name() {
        let account = Account {
            name: " Ada Example ".into(),
            ..imap_account("a", "ada@example.com")
        };
        assert_eq!(sender_display_name(&account), Some("Ada Example"));
    }

    #[test]
    fn an_account_named_after_its_address_has_no_sender_display_name() {
        // Accounts added without a display name store the address as their
        // name; putting it in the From header would only repeat the address.
        for name in ["ada@example.com", "ADA@Example.com", "   "] {
            let account = Account {
                name: name.into(),
                ..imap_account("a", "ada@example.com")
            };
            assert_eq!(sender_display_name(&account), None, "name {name:?}");
        }
    }

    #[test]
    fn set_account_color_returns_the_recoloured_account() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.insert_account(&imap_account("acc-c", "c@example.com"))
            .expect("seed account");

        let account = set_account_color(&db, "acc-c", AccountColor::Indigo).expect("recolour");

        assert_eq!(account.color, AccountColor::Indigo);
    }

    #[test]
    fn set_account_color_on_an_unknown_account_is_not_found() {
        let db = Arc::new(Database::new_for_testing().expect("db"));

        let err = set_account_color(&db, "missing", AccountColor::Indigo).unwrap_err();

        assert!(matches!(err, AppError::NotFound(_)), "got {err:?}");
    }

    #[test]
    fn update_account_name_stores_the_trimmed_name() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.insert_account(&imap_account("acc-r", "r@example.com"))
            .expect("seed account");

        let account = update_account_name(&db, "acc-r", "  Ada Example ").expect("rename");

        assert_eq!(account.name, "Ada Example");
        assert_eq!(
            db.get_account("acc-r").expect("read").expect("account").name,
            "Ada Example"
        );
    }

    #[test]
    fn clearing_the_account_name_stores_no_name() {
        // "No name" is stored as such; readers fall back to the address.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.insert_account(&imap_account("acc-c", "c@example.com"))
            .expect("seed account");
        update_account_name(&db, "acc-c", "Ada Example").expect("name");

        let account = update_account_name(&db, "acc-c", "   ").expect("clear");

        assert_eq!(account.name, "");
        assert_eq!(db.get_account("acc-c").expect("read").expect("account").name, "");
        assert_eq!(sender_display_name(&account), None);
    }

    #[test]
    fn only_a_nameless_gmail_account_not_yet_checked_needs_the_send_as_name() {
        let gmail = |name: &str| Account {
            name: name.into(),
            ..oauth_account("g", "g@example.com")
        };
        assert!(needs_send_as_name(&gmail(""), false));
        assert!(
            needs_send_as_name(&gmail("g@example.com"), false),
            "older rows store the address as the name"
        );
        assert!(!needs_send_as_name(&gmail(""), true), "checked once per account");
        assert!(
            !needs_send_as_name(&gmail("Ada Example"), false),
            "never replaces a name"
        );
        assert!(
            !needs_send_as_name(&imap_account("i", "i@example.com"), false),
            "only Gmail has send-as settings"
        );
    }

    #[tokio::test]
    async fn backfill_names_a_nameless_gmail_account_after_its_send_as_setting() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = oauth_account("acc-g", "g@example.com");
        db.insert_account(&account).expect("seed account");
        let provider = crate::sync::provider::FakeEmailProvider::new("g@example.com", "Ada Example");

        backfill_send_as_name(&db, &account, &provider).await.expect("backfill");

        assert_eq!(
            db.get_account("acc-g").expect("read").expect("account").name,
            "Ada Example"
        );
    }

    #[tokio::test]
    async fn backfill_checks_each_account_only_once() {
        // A Gmail account with no send-as name must not cost a request per sync.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = oauth_account("acc-o", "o@example.com");
        db.insert_account(&account).expect("seed account");

        let unnamed = crate::sync::provider::FakeEmailProvider::new("o@example.com", "");
        backfill_send_as_name(&db, &account, &unnamed).await.expect("first");
        let named = crate::sync::provider::FakeEmailProvider::new("o@example.com", "Ada Example");
        backfill_send_as_name(&db, &account, &named).await.expect("second");

        assert_eq!(
            db.get_account("acc-o").expect("read").expect("account").name,
            "o@example.com"
        );
    }

    #[tokio::test]
    async fn backfill_never_replaces_a_name_set_meanwhile() {
        // The sync holds a copy of the account read before the user renamed it.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let stale = oauth_account("acc-m", "m@example.com");
        db.insert_account(&stale).expect("seed account");
        update_account_name(&db, "acc-m", "Chosen Name").expect("rename");
        let provider = crate::sync::provider::FakeEmailProvider::new("m@example.com", "Ada Example");

        backfill_send_as_name(&db, &stale, &provider).await.expect("backfill");

        assert_eq!(
            db.get_account("acc-m").expect("read").expect("account").name,
            "Chosen Name"
        );
    }

    #[test]
    fn update_account_name_rejects_line_breaks() {
        // The name goes into the From header of every message sent.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.insert_account(&imap_account("acc-i", "i@example.com"))
            .expect("seed account");

        let err = update_account_name(&db, "acc-i", "Ada\r\nBcc: x@example.com").unwrap_err();

        assert!(matches!(err, AppError::InvalidInput(_)), "got {err:?}");
        assert_eq!(
            db.get_account("acc-i").expect("read").expect("account").name,
            "i@example.com"
        );
    }

    #[test]
    fn update_account_name_on_an_unknown_account_is_not_found() {
        let db = Arc::new(Database::new_for_testing().expect("db"));

        let err = update_account_name(&db, "missing", "Ada Example").unwrap_err();

        assert!(matches!(err, AppError::NotFound(_)), "got {err:?}");
    }

    fn imap_account(id: &str, email: &str) -> Account {
        Account {
            id: id.into(),
            provider: "imap".into(),
            email: email.into(),
            name: email.into(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: None,
            color: AccountColor::Blue,
        }
    }

    fn oauth_account(id: &str, email: &str) -> Account {
        Account {
            provider: "gmail".into(),
            ..imap_account(id, email)
        }
    }

    // A `{:?}` on a credential struct — in a log line, a panic message, or a
    // tracing span — must not print the secret. Both types derived Debug, so any
    // future debug-print would have leaked one.
    #[test]
    fn credential_debug_output_redacts_secrets() {
        let creds = imap_creds();
        let rendered = format!("{creds:?}");
        assert!(
            !rendered.contains("app-password"),
            "IMAP password leaked into Debug output: {rendered}"
        );
        // The non-secret fields are what make a log line useful — keep them.
        assert!(rendered.contains("imap.example.com"), "host should still be visible");
        assert!(rendered.contains("<set>"), "presence of a password should be visible");

        let tokens = OAuthTokens {
            access_token: "ya29.super-secret".into(),
            refresh_token: Some("1//refresh-secret".into()),
            expires_at: Some(42),
        };
        let rendered = format!("{tokens:?}");
        assert!(
            !rendered.contains("super-secret") && !rendered.contains("refresh-secret"),
            "OAuth tokens leaked into Debug output: {rendered}"
        );
        assert!(rendered.contains("42"), "non-secret expiry should still be visible");
    }

    // Redaction must not break the keychain round-trip: Serialize still has to
    // emit the real values.
    #[test]
    fn credential_serialization_still_carries_the_secret() {
        let json = serde_json::to_string(&imap_creds()).expect("serialize");
        assert!(
            json.contains("app-password"),
            "the keychain blob must contain the real password"
        );
    }

    // Regression: the re-auth dialog blanked the IMAP server fields whenever the
    // keychain returned an *error* rather than "no entry". Only
    // `AppError::NeedsReauth` fell back to the `imap_account_settings` mirror;
    // every `KeyringError` propagated, so a keychain that was present but
    // unreadable (locked, or an app whose code signature no longer matches the
    // item's ACL — macOS reports both as errSecAuthFailed) produced empty
    // host/port/SMTP inputs even though those non-secret values were sitting in
    // the DB. The mirror exists precisely so the user only has to retype the
    // password.
    #[test]
    fn imap_edit_settings_fall_back_to_the_db_mirror_when_the_keychain_errors() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        // Populate the DB mirror through the normal dev-storage path.
        let account = imap_account("acct-1", "hello@example.com");
        persist_imap_account(&db, &account, &imap_creds()).expect("persist should succeed");

        // Now make the keychain fail every read, and force the keychain path.
        keychain::install(Arc::new(FailingKeychain));
        secrets_vault::reset_for_testing();
        force_keychain_creds_for_testing(true);

        let loaded = load_imap_settings_for_edit(&db, "acct-1");

        force_keychain_creds_for_testing(false);
        keychain::install(Arc::new(keychain::InMemoryKeychain::new()));
        secrets_vault::reset_for_testing();

        let settings = loaded.expect("a keychain error must not blank the stored server settings");
        assert_eq!(
            settings.host, "imap.example.com",
            "IMAP host must survive a keychain error"
        );
        assert_eq!(settings.port, 993);
        assert_eq!(settings.username, "hello@example.com");
        assert_eq!(settings.smtp_host, "smtp.example.com");
        assert_eq!(settings.smtp_port, 465);
        assert!(!settings.has_password, "the password is genuinely unavailable");
        assert!(
            settings.keychain_error.is_some(),
            "the keychain failure must still be reported, not silently swallowed"
        );
    }

    // Issue #351: the dialog must show the SMTP security and login choice that
    // is stored, from the keychain blob or, when that is unreadable, the mirror.
    #[test]
    fn imap_edit_settings_carry_the_smtp_security_and_login_choice() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);
        let account = imap_account("acct-relay", "hello@example.com");
        let creds = ImapCredentials {
            host: "imap.example.com".into(),
            port: 993,
            username: "hello@example.com".into(),
            password: "app-password".into(),
            smtp_host: "smtp.example.com".into(),
            smtp_port: 25,
            smtp_security: crate::sync::imap::SmtpSecurity::Unencrypted,
            smtp_auth: false,
        };
        persist_imap_account(&db, &account, &creds).expect("persist should succeed");

        let from_keychain = load_imap_settings_for_edit(&db, "acct-relay").expect("settings load");
        keychain::install(Arc::new(FailingKeychain));
        secrets_vault::reset_for_testing();
        force_keychain_creds_for_testing(true);
        let from_mirror = load_imap_settings_for_edit(&db, "acct-relay");
        force_keychain_creds_for_testing(false);
        keychain::install(Arc::new(keychain::InMemoryKeychain::new()));
        secrets_vault::reset_for_testing();
        let from_mirror = from_mirror.expect("the mirror must answer when the keychain errors");

        for settings in [from_keychain, from_mirror] {
            assert_eq!(settings.smtp_security, crate::sync::imap::SmtpSecurity::Unencrypted);
            assert!(!settings.smtp_auth);
        }
    }

    // Logging in over unencrypted SMTP would send the password in clear: such
    // credentials are never stored, and the account row is rolled back.
    #[test]
    fn persist_imap_account_refuses_a_login_over_unencrypted_smtp() {
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);
        let account = imap_account("acct-clear", "hello@example.com");
        let creds = ImapCredentials {
            host: "imap.example.com".into(),
            port: 993,
            username: "hello@example.com".into(),
            password: "app-password".into(),
            smtp_host: "smtp.example.com".into(),
            smtp_port: 25,
            smtp_security: crate::sync::imap::SmtpSecurity::Unencrypted,
            smtp_auth: true,
        };

        let err = persist_imap_account(&db, &account, &creds).expect_err("a clear-text login must be refused");

        assert!(
            matches!(err, AppError::InvalidInput(_)),
            "expected InvalidInput, got {err:?}"
        );
        assert!(db.get_account("acct-clear").expect("get_account").is_none());
    }

    // The re-auth dialog only ever needs to know *whether* a password exists —
    // shipping the plaintext one to the webview put a live credential in the
    // same renderer that displays untrusted email HTML.
    #[test]
    fn imap_edit_settings_never_carry_a_plaintext_password() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        let account = imap_account("acct-2", "hello@example.com");
        persist_imap_account(&db, &account, &imap_creds()).expect("persist should succeed");

        let settings = load_imap_settings_for_edit(&db, "acct-2").expect("settings load");

        assert!(settings.has_password, "the stored password is intact");
        let serialized = serde_json::to_string(&settings).expect("serialize");
        assert!(
            !serialized.contains("app-password"),
            "the plaintext password must never cross the IPC boundary: {serialized}"
        );
    }

    // A save that leaves the password box untouched must reuse the stored
    // secret rather than overwrite it with an empty string. This is what makes
    // it safe to stop sending the password to the frontend at all.
    #[test]
    fn blank_password_on_update_reuses_the_stored_one() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        let account = imap_account("acct-3", "hello@example.com");
        persist_imap_account(&db, &account, &imap_creds()).expect("persist should succeed");

        let creds = imap_creds();
        let target = ImapUpdateTarget {
            host: &creds.host,
            port: creds.port,
            username: &creds.username,
            smtp_host: &creds.smtp_host,
            smtp_port: creds.smtp_port,
            smtp_security: creds.smtp_security,
            smtp_auth: creds.smtp_auth,
        };
        let resolved =
            resolve_update_password("acct-3", "", &target).expect("blank password must resolve to the stored one");
        assert_eq!(resolved, "app-password");

        let typed = resolve_update_password("acct-3", "freshly-typed", &target).expect("a typed password wins");
        assert_eq!(typed, "freshly-typed");
    }

    #[test]
    fn blank_password_is_rejected_when_host_username_or_tls_changes() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        let account = imap_account("acct-sec04", "hello@example.com");
        let creds = imap_creds();
        persist_imap_account(&db, &account, &creds).expect("persist should succeed");

        let base = |host, port, username, smtp_host, smtp_port, smtp_security| ImapUpdateTarget {
            host,
            port,
            username,
            smtp_host,
            smtp_port,
            smtp_security,
            smtp_auth: true,
        };

        // Redirecting IMAP or SMTP host, changing username, downgrading SMTP
        // to Plain, or pointing at a non-standard port must refuse password reuse.
        for bad in [
            base(
                "evil.example",
                creds.port,
                &creds.username,
                &creds.smtp_host,
                creds.smtp_port,
                creds.smtp_security,
            ),
            base(
                &creds.host,
                creds.port,
                &creds.username,
                "evil.example",
                creds.smtp_port,
                creds.smtp_security,
            ),
            base(
                &creds.host,
                creds.port,
                "other@example.com",
                &creds.smtp_host,
                creds.smtp_port,
                creds.smtp_security,
            ),
            base(
                &creds.host,
                creds.port,
                &creds.username,
                &creds.smtp_host,
                creds.smtp_port,
                SmtpSecurity::Unencrypted,
            ),
            base(
                &creds.host,
                1993,
                &creds.username,
                &creds.smtp_host,
                creds.smtp_port,
                creds.smtp_security,
            ),
        ] {
            let err = resolve_update_password("acct-sec04", "", &bad)
                .expect_err("must not reuse stored password for changed endpoint");
            assert!(matches!(err, AppError::InvalidInput(_)), "got {err:?}");
            // Explicitly typing a password still succeeds.
            assert_eq!(
                resolve_update_password("acct-sec04", "typed-secret", &bad).expect("typed password"),
                "typed-secret"
            );
        }

        // Switching SMTP 587 <-> 465 or Auto -> ImplicitTls on the same host still works.
        let same_host_tls = base(
            &creds.host,
            creds.port,
            &creds.username,
            &creds.smtp_host,
            587,
            SmtpSecurity::StartTls,
        );
        assert_eq!(
            resolve_update_password("acct-sec04", "", &same_host_tls).expect("same-host TLS change allowed"),
            "app-password"
        );
    }

    // ...but a blank password with nothing stored is a user error, not an
    // invitation to save an empty credential.
    #[test]
    fn blank_password_with_nothing_stored_is_rejected() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        let creds = imap_creds();
        let target = ImapUpdateTarget {
            host: &creds.host,
            port: creds.port,
            username: &creds.username,
            smtp_host: &creds.smtp_host,
            smtp_port: creds.smtp_port,
            smtp_security: creds.smtp_security,
            smtp_auth: creds.smtp_auth,
        };
        let err = resolve_update_password("no-such-account", "", &target)
            .expect_err("a blank password with no stored credential must fail");
        assert!(
            matches!(err, AppError::InvalidInput(_)),
            "expected InvalidInput, got {err:?}"
        );
    }

    // Regression: adding an IMAP account stored credentials *before* inserting
    // the account row. `imap_account_settings` has a FOREIGN KEY to accounts(id),
    // so the write failed with "FOREIGN KEY constraint failed" and no account
    // was ever created. The account row must be inserted first.
    #[test]
    fn persist_imap_account_inserts_account_before_credentials() {
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        warm_token_cache(&db);

        let account = imap_account("acc-1", "hello@example.com");
        let creds = imap_creds();

        persist_imap_account(&db, &account, &creds).expect("persist should succeed");

        assert!(
            db.get_account("acc-1").expect("get_account").is_some(),
            "account row must exist after persisting"
        );
        assert!(
            db.get_imap_settings("acc-1").expect("get_imap_settings").is_some(),
            "imap_account_settings row must exist after persisting"
        );
    }

    // Regression: `emailops-cli` builds its own `Database` and never called
    // `warm_token_cache`, so the process-global credential DB stayed empty and
    // every credential read failed with "DB not initialized for dev credential
    // storage" — `emailops-cli sync` could not authenticate against ANY account
    // in a dev build. Binding must be separable from warming, because the CLI
    // must not touch the keychain for accounts a one-shot command never uses.
    #[test]
    fn bind_credential_db_makes_stored_imap_credentials_readable() {
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        let account = imap_account("cli-1", "hello@example.com");
        persist_imap_account(&db, &account, &imap_creds()).expect("persist should succeed");

        let creds = get_imap_credentials("cli-1").expect("credentials must resolve after binding");
        assert_eq!(creds.host, "imap.example.com");
        assert_eq!(creds.username, "hello@example.com");
    }

    // The storage guarantee behind the address/login split: the address lands on
    // the account row, the login in the credential store and its DB mirror, and
    // neither overwrites the other. Both used to be `credentials.username`.
    #[test]
    fn persist_imap_account_stores_address_and_login_separately() {
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        let account = imap_account("imap-split", "alex@example.de");
        let mut creds = imap_creds();
        creds.username = "alex".into();

        persist_imap_account(&db, &account, &creds).expect("persist should succeed");

        let stored = db
            .get_account("imap-split")
            .expect("get_account")
            .expect("account row must exist");
        assert_eq!(
            stored.email, "alex@example.de",
            "the address belongs on the account row"
        );

        let resolved = get_imap_credentials("imap-split").expect("credentials must resolve");
        assert_eq!(resolved.username, "alex", "the login belongs in the credential store");

        let mirrored = db
            .get_imap_settings("imap-split")
            .expect("get_imap_settings")
            .expect("settings row must exist");
        assert_eq!(
            mirrored.imap_username, "alex",
            "the DB mirror must keep the login, not the address"
        );
    }

    // Consistency with the IMAP path: the account row must be inserted before
    // tokens are stored. Tokens land in `dev_tokens` (no FK today), but keeping
    // both account-creation paths account-first guards against future FK drift.
    #[test]
    fn persist_oauth_account_inserts_account_before_tokens() {
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        warm_token_cache(&db);

        let account = imap_account("oauth-1", "gmail-user@example.com");
        let tokens = OAuthTokens {
            access_token: "access".into(),
            refresh_token: Some("refresh".into()),
            expires_at: Some(0),
        };

        persist_oauth_account(&db, &account, &tokens).expect("persist should succeed");

        assert!(
            db.get_account("oauth-1").expect("get_account").is_some(),
            "account row must exist after persisting"
        );
        assert!(
            db.get_dev_tokens("oauth-1").expect("get_dev_tokens").is_some(),
            "dev_tokens row must exist after persisting"
        );
    }

    /// Keychain backend that fails every operation, standing in for a locked or
    /// otherwise unavailable OS keychain.
    struct FailingKeychain;

    impl Keychain for FailingKeychain {
        fn get_password(&self, _service: &str, _account: &str) -> Result<Option<String>> {
            Err(AppError::KeyringError("keychain unavailable".into()))
        }
        fn set_password(&self, _service: &str, _account: &str, _password: &str) -> Result<()> {
            Err(AppError::KeyringError("keychain unavailable".into()))
        }
        fn delete_password(&self, _service: &str, _account: &str) -> Result<()> {
            Err(AppError::KeyringError("keychain unavailable".into()))
        }
    }

    /// Run `remove_account` with the keychain path forced on and a failing
    /// keychain installed, returning the result plus every log event emitted.
    /// Resets the credential-path override before returning so a failed
    /// assertion can't leak keychain mode into another test.
    fn remove_with_failing_keychain(db: &Arc<Database>, account_id: &str) -> (Result<()>, Vec<AppLogEvent>) {
        keychain::install(Arc::new(FailingKeychain));
        secrets_vault::reset_for_testing();
        let logs = logger::install_for_testing();
        force_keychain_creds_for_testing(true);

        let result = remove_account(db, account_id, std::path::Path::new("/nonexistent"));

        force_keychain_creds_for_testing(false);
        (result, logs.events())
    }

    // Regression: `remove_account` tore credentials down *before* the DB
    // transaction, so a failure anywhere after that point (an FK violation, a
    // locked keychain) left the account row present but with its secrets gone —
    // unusable AND undeletable, because every retry hit the same failure. The DB
    // is the source of truth, so it must go first; credential cleanup afterwards
    // can only leak, never block the delete.
    #[test]
    fn remove_account_clears_calendar_feed_urls_from_the_vault() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        keychain::install(Arc::new(keychain::InMemoryKeychain::new()));
        secrets_vault::reset_for_testing();
        db.seed_test_account_with_provider("acc-feeds", "imap");
        db.insert_calendar_feed(&crate::models::CalendarFeed {
            id: "feed-1".into(),
            account_id: "acc-feeds".into(),
            label: "Shared".into(),
            host: "cal.example.com".into(),
            created_at: 1,
        })
        .expect("insert feed");
        let service = crate::sync::ics_feed_calendar::CALENDAR_FEED_KEYRING_SERVICE;
        secrets_vault::set(service, "feed-1", "https://cal.example.com/x.ics").expect("vault");

        remove_account(&db, "acc-feeds", std::path::Path::new("/nonexistent")).expect("remove");

        assert_eq!(secrets_vault::get(service, "feed-1").expect("vault"), None);
        assert!(db.get_account("acc-feeds").expect("get").is_none());
    }

    #[test]
    fn remove_account_rejects_unknown_id_and_never_deletes_arbitrary_paths_or_vault_keys() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        keychain::install(Arc::new(keychain::InMemoryKeychain::new()));
        secrets_vault::reset_for_testing();
        force_keychain_creds_for_testing(true);

        let tmp = tempfile::tempdir().expect("tempdir");
        let app_data_dir = tmp.path().join("data");
        let victim_dir = tmp.path().join("victim");
        let backup_dir = app_data_dir.join("backups");
        std::fs::create_dir_all(app_data_dir.join("attachments")).expect("attachments");
        std::fs::create_dir_all(&victim_dir).expect("victim");
        std::fs::create_dir_all(&backup_dir).expect("backups");
        std::fs::write(victim_dir.join("keep.txt"), b"important").expect("write victim");
        std::fs::write(backup_dir.join("keep.db"), b"backup").expect("write backup");
        secrets_vault::set(KEYRING_SERVICE, "openrouter_api_key", "sk-test-secret").expect("set key");

        for malicious_id in [
            victim_dir.to_string_lossy().into_owned(),
            "../backups".to_string(),
            "openrouter_api_key".to_string(),
        ] {
            let err = remove_account(&db, &malicious_id, &app_data_dir)
                .expect_err("unknown/malicious account_id must be rejected");
            assert!(matches!(err, AppError::NotFound(_)), "got {err:?}");
        }

        assert!(victim_dir.join("keep.txt").exists(), "victim dir must survive");
        assert!(backup_dir.join("keep.db").exists(), "backup dir must survive");
        assert_eq!(
            secrets_vault::get(KEYRING_SERVICE, "openrouter_api_key").expect("vault"),
            Some("sk-test-secret".to_string()),
            "non-account vault entry must survive"
        );
        force_keychain_creds_for_testing(false);
    }

    #[test]
    fn singleflight_oauth_refresh_coalesces_concurrent_401s_and_keeps_rotated_refresh_token() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Hold both test locks synchronously around a local runtime so another
        // parallel test cannot rebind `TOKEN_DB` mid-await.
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        let account_id = "acct-sf-1";
        db.seed_test_account(account_id);
        bind_credential_db(&db);
        store_tokens(
            account_id,
            &OAuthTokens {
                access_token: "old-access".to_string(),
                refresh_token: Some("rt-v1".to_string()),
                expires_at: Some(0),
            },
        )
        .expect("seed tokens");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build test runtime");

        rt.block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let seen_rts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

            let make_exchange = |calls: Arc<AtomicUsize>, seen: Arc<std::sync::Mutex<Vec<String>>>| {
                move |rt: String| async move {
                    let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                    seen.lock().unwrap_or_else(PoisonError::into_inner).push(rt);
                    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    Ok(OAuthTokens {
                        access_token: format!("access-v{n}"),
                        refresh_token: Some(format!("rt-v{}", n + 1)),
                        expires_at: Some(chrono::Utc::now().timestamp() + 3600),
                    })
                }
            };

            // Two concurrent callers fail with `old-access`: only ONE exchange runs.
            let (r1, r2) = tokio::join!(
                refresh_oauth_tokens_singleflight_with(
                    account_id,
                    "outlook",
                    Some("old-access"),
                    Some("rt-v1"),
                    make_exchange(Arc::clone(&calls), Arc::clone(&seen_rts)),
                ),
                refresh_oauth_tokens_singleflight_with(
                    account_id,
                    "outlook",
                    Some("old-access"),
                    Some("rt-v1"),
                    make_exchange(Arc::clone(&calls), Arc::clone(&seen_rts)),
                ),
            );
            let t1 = r1.expect("first caller");
            let t2 = r2.expect("second caller");
            assert_eq!(calls.load(Ordering::SeqCst), 1, "concurrent 401s must coalesce");
            assert_eq!(t1.access_token, "access-v1");
            assert_eq!(t2.access_token, "access-v1");
            assert_eq!(t2.refresh_token.as_deref(), Some("rt-v2"));

            // A later refresh when `access-v1` expires MUST use rotated `rt-v2`,
            // even if the caller passes stale fallback `rt-v1`.
            let t3 = refresh_oauth_tokens_singleflight_with(
                account_id,
                "outlook",
                Some("access-v1"),
                Some("rt-v1"),
                make_exchange(Arc::clone(&calls), Arc::clone(&seen_rts)),
            )
            .await
            .expect("second refresh");
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            assert_eq!(t3.access_token, "access-v2");
            assert_eq!(
                *seen_rts.lock().unwrap_or_else(PoisonError::into_inner),
                vec!["rt-v1".to_string(), "rt-v2".to_string()]
            );
        });
    }

    #[test]
    fn remove_account_deletes_the_account_even_when_keychain_teardown_fails() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        db.insert_account(&oauth_account("gmail-gone", "gone@example.com"))
            .expect("insert account");

        let (result, _logs) = remove_with_failing_keychain(&db, "gmail-gone");

        result.expect("a keychain failure must not block removing the account");
        assert!(
            db.get_account("gmail-gone").expect("get_account").is_none(),
            "account row must be gone even though credential teardown failed"
        );
    }

    // The IMAP branch did `let _ = delete_imap_credentials(...)`, discarding the
    // error entirely — the repo forbids dropping errors on the floor, and it
    // meant a leaked keychain item left no trace for the user or a bug report.
    #[test]
    fn remove_account_logs_imap_credential_failure_instead_of_discarding_it() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        db.insert_account(&imap_account("imap-gone", "imap@example.com"))
            .expect("insert account");

        let (result, logs) = remove_with_failing_keychain(&db, "imap-gone");

        result.expect("removal succeeds despite the credential failure");
        assert!(
            logs.iter().any(|e| e.level == "error" && e.source == "account"),
            "IMAP credential teardown failure must be logged, got: {logs:?}"
        );
    }

    /// Every per-account preference family the app writes, keyed for `id`.
    fn per_account_pref_keys(id: &str) -> Vec<String> {
        vec![
            format!("account_settings:{id}"),
            format!("calendar.enabled:{id}"),
            format!("send_as_name_checked:{id}"),
            format!("embeddings_categories:{id}"),
            format!("extra_mailbox_sync:{id}:sent"),
            format!("extra_mailbox_backfill:{id}:folder:Team"),
            format!("extra_mailbox_backfill_cursor:{id}:spam"),
            format!("extra_mailbox_backfill_reset_pending:{id}"),
            format!("spam_reconcile_last:{id}"),
            format!("spam_reconcile_gone:{id}"),
            format!("mailbox_state_refresh_last:{id}"),
            format!("mailbox_history_cursor:{id}"),
            format!("attachment_meta_backfill_done:{id}"),
            format!("dashboard.server_total.{id}"),
        ]
    }

    // Removing an account left every per-account preference behind, so a
    // re-added account with a recycled id (or any code listing prefs) saw stale
    // settings, sync watermarks and calendar opt-ins of the deleted one.
    #[test]
    fn remove_account_deletes_its_per_account_preferences() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);
        db.insert_account(&imap_account("acc-1", "one@example.com"))
            .expect("insert account");
        // `acc-10` shares `acc-1` as a string prefix: exact keys must not be
        // prefix-deleted into a neighbour's settings.
        for id in ["acc-1", "acc-10"] {
            for key in per_account_pref_keys(id) {
                db.set_preference(&key, "1").expect("seed pref");
            }
        }

        remove_account(&db, "acc-1", std::path::Path::new("/nonexistent")).expect("remove");

        for key in per_account_pref_keys("acc-1") {
            assert_eq!(db.get_preference(&key).expect("read"), None, "{key} must be deleted");
        }
        for key in per_account_pref_keys("acc-10") {
            assert_eq!(
                db.get_preference(&key).expect("read"),
                Some("1".to_string()),
                "{key} belongs to another account and must survive"
            );
        }
    }

    // An in-flight token refresh that finishes after the account was removed
    // re-created its vault entry, leaking a live credential for an account that
    // no longer exists.
    #[test]
    fn store_tokens_refuses_an_account_that_no_longer_exists() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);

        let result = store_tokens("removed-acct", &tokens(Some("refresh-1")));

        assert!(matches!(result, Err(AppError::NotFound(_))), "got {result:?}");
        assert!(
            db.get_dev_tokens("removed-acct").expect("get_dev_tokens").is_none(),
            "no credential row may be created for a removed account"
        );
    }

    #[test]
    fn store_tokens_refuses_to_recreate_a_vault_entry_for_a_removed_account() {
        let _seam = seam_test_lock();
        let _guard = CRED_STORE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        bind_credential_db(&db);
        keychain::install(Arc::new(keychain::InMemoryKeychain::new()));
        secrets_vault::reset_for_testing();
        force_keychain_creds_for_testing(true);

        let result = store_tokens("removed-acct", &tokens(Some("refresh-1")));
        let stored = secrets_vault::get(KEYRING_SERVICE, "removed-acct");

        force_keychain_creds_for_testing(false);
        assert!(matches!(result, Err(AppError::NotFound(_))), "got {result:?}");
        assert!(
            matches!(stored, Ok(None)),
            "no vault entry may be created for a removed account, got {stored:?}"
        );
    }

    #[test]
    fn gmail_returns_users_opted_in_categories() {
        let got = available_categories("gmail", &["primary".into(), "updates".into()]);
        assert_eq!(got, vec!["primary", "updates"]);
    }

    #[test]
    fn gmail_with_empty_pref_defaults_to_primary() {
        // First-run / migrated DBs may have no saved categories. The UI must
        // still render at least the Primary tab so the inbox isn't blank.
        let got = available_categories("gmail", &[]);
        assert_eq!(got, vec!["primary"]);
    }

    #[test]
    fn outlook_returns_the_focused_other_pair_regardless_of_pref() {
        // Outlook ignores gmail_categories entirely — its tabs come from
        // inferenceClassification (focused / other), mapped 1:1 by the sync
        // layer to primary / updates. Even if a stray pref leaks in from a
        // re-used account row, it must not influence Outlook's tab set.
        let got = available_categories("outlook", &["promotions".into(), "social".into()]);
        assert_eq!(got, vec!["primary", "updates"]);
    }

    #[test]
    fn imap_has_no_category_tabs() {
        // IMAP servers don't expose a category taxonomy. The Inbox hides
        // the tab strip when this returns empty.
        let got = available_categories("imap", &["primary".into()]);
        assert!(got.is_empty(), "expected empty, got {:?}", got);
    }

    #[test]
    fn unknown_provider_has_no_category_tabs() {
        let got = available_categories("brand-new-protocol", &[]);
        assert!(got.is_empty(), "expected empty, got {:?}", got);
    }

    fn gmail_settings(categories: &[&str]) -> crate::models::AccountSettings {
        crate::models::AccountSettings {
            gmail_categories: categories.iter().map(|c| c.to_string()).collect(),
            auto_download_attachment_categories: vec![],
        }
    }

    const GAP_REPAIR_KEY: &str = "inbox_gap_repair_v1:acc-g";

    #[test]
    fn adding_a_gmail_category_reopens_the_inbox_gap_repair() {
        // Regression: the incremental pass only lists mail newer than the
        // newest stored message, so mail of a newly selected category that
        // arrived before that point was never fetched.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        save_account_settings(&db, "acc-g", &gmail_settings(&["primary", "updates"])).expect("save");
        db.set_preference(GAP_REPAIR_KEY, "1").expect("mark repaired");

        save_account_settings(&db, "acc-g", &gmail_settings(&["primary", "updates", "forums"])).expect("widen");

        assert_eq!(
            db.get_preference(GAP_REPAIR_KEY).expect("read"),
            None,
            "the next sync must list the whole inbox again"
        );
    }

    #[test]
    fn removing_a_gmail_category_keeps_the_inbox_gap_repair() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        save_account_settings(&db, "acc-g", &gmail_settings(&["primary", "updates"])).expect("save");
        db.set_preference(GAP_REPAIR_KEY, "1").expect("mark repaired");

        save_account_settings(&db, "acc-g", &gmail_settings(&["primary"])).expect("narrow");

        assert_eq!(db.get_preference(GAP_REPAIR_KEY).expect("read"), Some("1".to_string()));
    }

    #[test]
    fn first_save_compares_against_the_default_categories() {
        // An account that never saved settings syncs the default (Primary).
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.set_preference(GAP_REPAIR_KEY, "1").expect("mark repaired");

        save_account_settings(&db, "acc-g", &gmail_settings(&["primary", "updates"])).expect("save");

        assert_eq!(db.get_preference(GAP_REPAIR_KEY).expect("read"), None);
    }
}
