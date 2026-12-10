use std::collections::BTreeMap;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Authentication failed: {0}")]
    AuthError(String),

    #[error("Database error: {0}")]
    DbError(#[from] rusqlite::Error),

    #[error("HTTP request failed: {0}")]
    HttpError(#[from] reqwest::Error),

    #[error("JSON parsing error: {0}")]
    JsonError(#[from] serde_json::Error),

    #[error("OAuth error: {0}")]
    OAuthError(String),

    #[error("Sync error: {0}")]
    SyncError(String),

    #[error("Keyring error: {0}")]
    KeyringError(String),

    /// The account's stored credentials are missing or unreadable in a way
    /// that requires the user to re-authenticate (e.g. keychain entry was
    /// removed, or tokens were never persisted to the active backend).
    /// This is distinct from `KeyringError`, which represents an infrastructure
    /// failure where the keychain itself is unavailable.
    /// Display message contains "authentication" so frontend ErrorBanner's
    /// auth-substring detection surfaces the "Sign in again" button.
    #[error("Authentication required for account {account_id} — please sign in again")]
    NeedsReauth { account_id: String },

    /// The account's token is valid but was never granted calendar access
    /// (scope unchecked on the consent screen, or the token predates the
    /// calendar scopes). Distinct from `NeedsReauth`: the scheduler
    /// auto-disables the calendar integration on this error, while transient
    /// auth failures must never flip the user's calendar toggle.
    /// Display message contains "sign in" so auth-substring detection still
    /// offers the re-auth action.
    #[error("Account {account_id} has not granted calendar permission — sign in again and allow calendar access")]
    CalendarPermissionDenied { account_id: String },

    #[error("Not found: {0}")]
    NotFound(String),

    /// The calendar is a subscribed ICS feed (read-only by nature): events can
    /// only be changed where the feed is published.
    #[error("This calendar is a read-only subscription — change the event where it is published")]
    ReadOnlyCalendar,

    #[error("Invalid input: {0}")]
    InvalidInput(String),

    #[error("AI error: {0}")]
    AiError(String),

    #[error("AI features are disabled in Settings")]
    AiDisabled,

    /// The embedded runtime's chat model is not on disk yet: it is still
    /// downloading, the download stopped, or none was configured. `model` is
    /// the catalog display name, the file's id outside the catalog, or empty
    /// when no chat model is configured. Callers that can wait (background
    /// classification) treat it as "pending", not as a failure.
    #[error("The AI model {model} is not ready yet: it is still downloading or was not downloaded")]
    AiModelNotReady { model: String },

    /// OpenRouter has no provider for `model` that meets EmailOps' data policy
    /// (no training on prompts, plus zero retention when the user asked for
    /// it). The user has to pick another model; the request is never retried
    /// under a looser policy.
    #[error("The model {model} is not available under EmailOps' data policy — choose another model in Settings")]
    AiDataPolicy { model: String },

    /// The server refused a request longer than the context window its model
    /// is loaded with.
    #[error("The request is longer than the context window the model is loaded with — raise the model's context on the server, or lower the context window in Settings → AI")]
    AiContextExceeded,

    #[error("IO error: {0}")]
    IoError(String),

    #[error("Budget exceeded: {0}")]
    BudgetExceeded(String),

    #[error("Cancelled by user")]
    Cancelled,

    /// Archiving on an IMAP account that has neither a `\Archive`
    /// special-use folder nor one named like an archive. Refused rather than
    /// archived locally only, which would silently diverge from the server.
    #[error("This account has no Archive folder — create a folder named Archive to archive mail")]
    NoArchiveFolder,

    /// Filing a message as spam on an IMAP account with no Junk/Spam folder
    /// (neither a `\Junk` special-use folder nor one named like it).
    #[error("This account has no Junk folder to file spam in")]
    NoSpamFolder,

    /// Deleting forever on an IMAP server without UIDPLUS while other
    /// messages of the folder are flagged `\Deleted`: the plain `EXPUNGE`
    /// it would need removes those too, so nothing is deleted.
    #[error("This mail server can only delete forever every message marked for deletion in the folder at once, and other messages there are marked too — nothing was deleted")]
    ExpungeNotSafe,

    /// Undo, edit, delete or "send now" on an outbox message that is no
    /// longer waiting: the dispatcher has already started sending it (or it
    /// was sent or cancelled meanwhile).
    #[error("This message is already being sent and can no longer be changed")]
    OutboxNotPending,

    /// Opening `filename` with the default app needs the user's explicit
    /// confirmation: its type (`kind`, a `DangerKind` identifier) runs code or
    /// opens another location. The frontend asks and repeats the call with
    /// the confirmation set.
    #[error("Opening {filename} needs confirmation: it arrived by email and is of a type ({kind}) that can run code")]
    AttachmentConfirmationRequired { filename: String, kind: &'static str },

    /// `filename` is kept in iCloud Drive or another cloud folder with only a
    /// placeholder on disk, and it did not download in time to be read.
    #[error("{filename} is still in the cloud and has not downloaded — download it in Finder and try again")]
    FileNotDownloaded { filename: String },

    /// A skill could not be loaded, saved, created or deleted; the problem
    /// carries its own translation code (`skill_*`) and params.
    #[error("{0}")]
    Skill(#[from] crate::services::skills::SkillProblem),

    /// The data folder could not be moved; the problem carries its own
    /// translation code (`data_move_*`) and params.
    #[error("{0}")]
    DataMove(#[from] crate::services::data_move::MoveProblem),

    /// An external tool server could not be added, refreshed or called; the
    /// problem carries its own translation code (`mcp_*`) and params.
    #[error("{0}")]
    Mcp(#[from] crate::services::mcp::McpProblem),
}

impl AppError {
    /// Stable, machine-readable identifier for this error variant. Used as the
    /// translation key under the `errors:` namespace on the frontend
    /// (e.g. `t("errors:codes." + code, params)`). Codes are stable across
    /// releases — renaming a code is a breaking change for translation files.
    pub fn code(&self) -> &'static str {
        match self {
            AppError::AuthError(_) => "auth",
            AppError::DbError(_) => "database",
            AppError::HttpError(_) => "http",
            AppError::JsonError(_) => "json",
            AppError::OAuthError(_) => "oauth",
            AppError::SyncError(_) => "sync",
            AppError::KeyringError(_) => "keyring",
            AppError::NeedsReauth { .. } => "needs_reauth",
            AppError::CalendarPermissionDenied { .. } => "calendar_permission_denied",
            AppError::NotFound(_) => "not_found",
            AppError::ReadOnlyCalendar => "read_only_calendar",
            AppError::InvalidInput(_) => "invalid_input",
            AppError::AiError(_) => "ai",
            AppError::AiDisabled => "ai_disabled",
            AppError::AiModelNotReady { .. } => "ai_model_not_ready",
            AppError::AiDataPolicy { .. } => "ai_data_policy",
            AppError::AiContextExceeded => "ai_context_exceeded",
            AppError::IoError(_) => "io",
            AppError::BudgetExceeded(_) => "budget_exceeded",
            AppError::Cancelled => "cancelled",
            AppError::NoArchiveFolder => "no_archive_folder",
            AppError::NoSpamFolder => "no_spam_folder",
            AppError::ExpungeNotSafe => "expunge_not_safe",
            AppError::OutboxNotPending => "outbox_not_pending",
            AppError::AttachmentConfirmationRequired { .. } => "attachment_confirmation_required",
            AppError::FileNotDownloaded { .. } => "file_not_downloaded",
            AppError::Skill(problem) => problem.code(),
            AppError::DataMove(problem) => problem.code(),
            AppError::Mcp(problem) => problem.code(),
        }
    }

    /// Structured parameters interpolated into the localized message. Keys are
    /// stable per `code()` (e.g. `needs_reauth` always carries `accountId`).
    /// Variants without structured fields populate `detail` with the raw
    /// underlying message so localized templates can still render context.
    pub fn params(&self) -> BTreeMap<&'static str, String> {
        let mut p = BTreeMap::new();
        match self {
            AppError::AuthError(detail)
            | AppError::OAuthError(detail)
            | AppError::SyncError(detail)
            | AppError::KeyringError(detail)
            | AppError::NotFound(detail)
            | AppError::InvalidInput(detail)
            | AppError::AiError(detail)
            | AppError::IoError(detail)
            | AppError::BudgetExceeded(detail) => {
                p.insert("detail", detail.clone());
            }
            AppError::DbError(e) => {
                p.insert("detail", e.to_string());
            }
            AppError::HttpError(e) => {
                p.insert("detail", e.to_string());
            }
            AppError::JsonError(e) => {
                p.insert("detail", e.to_string());
            }
            AppError::NeedsReauth { account_id } | AppError::CalendarPermissionDenied { account_id } => {
                p.insert("accountId", account_id.clone());
            }
            AppError::AiDataPolicy { model } | AppError::AiModelNotReady { model } => {
                p.insert("model", model.clone());
            }
            AppError::AiDisabled
            | AppError::AiContextExceeded
            | AppError::ReadOnlyCalendar
            | AppError::Cancelled
            | AppError::NoArchiveFolder
            | AppError::NoSpamFolder
            | AppError::ExpungeNotSafe
            | AppError::OutboxNotPending => {}
            AppError::FileNotDownloaded { filename } => {
                p.insert("filename", filename.clone());
            }
            AppError::AttachmentConfirmationRequired { filename, kind } => {
                p.insert("filename", filename.clone());
                p.insert("kind", (*kind).to_string());
            }
            AppError::Skill(problem) => {
                p = problem.params();
            }
            AppError::DataMove(problem) => {
                p = problem.params();
            }
            AppError::Mcp(problem) => {
                p = problem.params();
            }
        }
        p
    }
}

/// Wire format for `AppError` at the Tauri command boundary. The frontend reads
/// `code` + `params` for localized rendering (via the `errors:` namespace) and
/// falls back to `message` when no translation is available.
///
/// Kept manual rather than `#[derive(Serialize)]` on `AppError` itself so the
/// shape is independent of the variant layout — adding a new variant only
/// requires extending `code()`/`params()`.
impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut params = self.params();
        let message = match self.internal_summary() {
            Some(summary) => {
                // The detail stays on this machine, in the output panel; the
                // webview only gets the generic summary.
                crate::services::logger::log("error", "system", format!("{}: {self}", self.code()));
                params.remove("detail");
                summary.to_string()
            }
            None => self.to_string(),
        };
        let mut s = serializer.serialize_struct("AppError", 3)?;
        s.serialize_field("code", self.code())?;
        s.serialize_field("params", &params)?;
        s.serialize_field("message", &message)?;
        s.end()
    }
}

impl AppError {
    /// Generic user-facing summary for variants whose detail is raw text from a
    /// library or the OS — SQLite messages, file paths, HTTP client internals,
    /// keychain backend errors. That text must not reach the UI
    /// (CASA/DASA 1.8.1); `None` for variants whose detail is written for the
    /// user.
    fn internal_summary(&self) -> Option<&'static str> {
        match self {
            AppError::DbError(_) => Some("Local database error"),
            AppError::HttpError(_) => Some("Network request failed"),
            AppError::JsonError(_) => Some("Could not read the server response"),
            AppError::IoError(_) => Some("File error"),
            AppError::KeyringError(_) => Some("Keychain error"),
            _ => None,
        }
    }

    /// Full, unredacted `{code, params, message}` for developer surfaces (the
    /// CLI's `--json` envelope), where the raw detail is what an agent needs.
    pub fn diagnostic_json(&self) -> serde_json::Value {
        serde_json::json!({ "code": self.code(), "params": self.params(), "message": self.to_string() })
    }
}

pub type Result<T> = std::result::Result<T, AppError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_policy_block_carries_the_model() {
        let e = AppError::AiDataPolicy {
            model: "vendor/model".into(),
        };
        assert_eq!(e.code(), "ai_data_policy");
        assert_eq!(e.params().get("model").map(String::as_str), Some("vendor/model"));
    }

    #[test]
    fn a_model_not_ready_error_carries_the_model() {
        let e = AppError::AiModelNotReady {
            model: "Qwen 3.5 9B".into(),
        };
        assert_eq!(e.code(), "ai_model_not_ready");
        assert_eq!(e.params().get("model").map(String::as_str), Some("Qwen 3.5 9B"));
        let v: serde_json::Value = serde_json::to_value(&e).expect("serialize");
        assert_eq!(v["code"], "ai_model_not_ready");
        assert_eq!(v["params"]["model"], "Qwen 3.5 9B");
        assert!(
            v["message"].as_str().unwrap().contains("not ready"),
            "message: {}",
            v["message"]
        );
    }

    #[test]
    fn code_is_stable_per_variant() {
        assert_eq!(AppError::AuthError("x".into()).code(), "auth");
        assert_eq!(AppError::AiDisabled.code(), "ai_disabled");
        assert_eq!(AppError::AiContextExceeded.code(), "ai_context_exceeded");
        assert_eq!(AppError::Cancelled.code(), "cancelled");
        assert_eq!(AppError::NoArchiveFolder.code(), "no_archive_folder");
        assert_eq!(AppError::NoSpamFolder.code(), "no_spam_folder");
        assert_eq!(AppError::ExpungeNotSafe.code(), "expunge_not_safe");
        assert_eq!(AppError::OutboxNotPending.code(), "outbox_not_pending");
        assert_eq!(
            AppError::FileNotDownloaded {
                filename: "a.docx".into()
            }
            .code(),
            "file_not_downloaded"
        );
        assert_eq!(AppError::NeedsReauth { account_id: "a".into() }.code(), "needs_reauth");
        assert_eq!(
            AppError::CalendarPermissionDenied { account_id: "a".into() }.code(),
            "calendar_permission_denied"
        );
    }

    #[test]
    fn calendar_permission_denied_serializes_account_id_param() {
        let err = AppError::CalendarPermissionDenied {
            account_id: "acct-9".into(),
        };
        let v: serde_json::Value = serde_json::to_value(&err).expect("serialize");
        assert_eq!(v["code"], "calendar_permission_denied");
        assert_eq!(v["params"]["accountId"], "acct-9");
        // Auth-substring fallback in the frontend keys off "sign in".
        assert!(v["message"].as_str().unwrap().contains("sign in"));
    }

    #[test]
    fn needs_reauth_serializes_account_id_param() {
        let err = AppError::NeedsReauth {
            account_id: "acct-7".into(),
        };
        let v: serde_json::Value = serde_json::to_value(&err).expect("serialize");
        assert_eq!(v["code"], "needs_reauth");
        assert_eq!(v["params"]["accountId"], "acct-7");
        assert!(v["message"].as_str().unwrap().contains("acct-7"));
    }

    #[test]
    fn detail_carrying_variants_expose_detail_param() {
        let err = AppError::SyncError("Gmail returned 503".into());
        let v: serde_json::Value = serde_json::to_value(&err).expect("serialize");
        assert_eq!(v["code"], "sync");
        assert_eq!(v["params"]["detail"], "Gmail returned 503");
    }

    #[test]
    fn parameterless_variants_emit_empty_params() {
        let v: serde_json::Value = serde_json::to_value(AppError::AiDisabled).expect("serialize");
        assert_eq!(v["code"], "ai_disabled");
        assert!(v["params"].as_object().unwrap().is_empty());
        assert!(v["message"].is_string());
    }

    #[test]
    fn invalid_input_carries_detail() {
        let err = AppError::InvalidInput("bad value".into());
        let v: serde_json::Value = serde_json::to_value(&err).expect("serialize");
        assert_eq!(v["code"], "invalid_input");
        assert_eq!(v["params"]["detail"], "bad value");
    }

    #[test]
    fn database_error_reaches_the_webview_without_its_detail() {
        let err = AppError::DbError(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(1),
            Some("no such column: emails.secret_col".into()),
        ));
        let v: serde_json::Value = serde_json::to_value(&err).expect("serialize");
        assert_eq!(v["code"], "database");
        assert!(v["params"].get("detail").is_none(), "params: {}", v["params"]);
        assert!(!v.to_string().contains("secret_col"), "leaked: {v}");
    }

    #[test]
    fn io_error_reaches_the_webview_without_the_file_path() {
        let err = AppError::IoError("Failed to read attachment /Users/someone/private/report.pdf: denied".into());
        let v: serde_json::Value = serde_json::to_value(&err).expect("serialize");
        assert_eq!(v["code"], "io");
        assert!(!v.to_string().contains("/Users/someone"), "leaked: {v}");
    }

    #[test]
    fn keyring_and_json_errors_drop_their_detail_too() {
        for err in [
            AppError::KeyringError("backend said: item at /tmp/x locked".into()),
            AppError::JsonError(serde_json::from_str::<u8>("\"nope\"").expect_err("bad json")),
        ] {
            let v: serde_json::Value = serde_json::to_value(&err).expect("serialize");
            assert!(v["params"].get("detail").is_none(), "{}: {v}", err.code());
        }
    }

    #[test]
    fn diagnostic_json_keeps_the_detail_for_the_cli() {
        let err = AppError::IoError("Failed to read attachment /tmp/report.pdf".into());
        let v = err.diagnostic_json();
        assert_eq!(v["code"], "io");
        assert_eq!(v["params"]["detail"], "Failed to read attachment /tmp/report.pdf");
        assert!(v["message"].as_str().unwrap().contains("/tmp/report.pdf"));
    }
}
