//! Password hashing and verification using Argon2id, and the throttled check
//! of the main (app-lock) password.

use argon2::{
    // `phc::PasswordHash` rather than the root re-export: password-hash 0.6
    // deprecated the latter, and this crate builds with `-D warnings`.
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};

use crate::db::Database;
use crate::models::error::{AppError, Result};

/// Shortest main password accepted, in characters. The Settings dialog checks
/// the same number for an immediate message; this is the rule that holds.
pub const MIN_MAIN_PASSWORD_CHARS: usize = 6;

/// Reject a new main password shorter than [`MIN_MAIN_PASSWORD_CHARS`].
/// Counts characters, not bytes, so non-ASCII passwords are measured the way
/// the user typed them.
pub fn validate_new_password(password: &str) -> Result<()> {
    if password.chars().count() < MIN_MAIN_PASSWORD_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Password must be at least {MIN_MAIN_PASSWORD_CHARS} characters."
        )));
    }
    Ok(())
}

/// Hash `password` with Argon2id (random salt). Returns a PHC-format string.
pub fn hash_password(password: &str) -> Result<String> {
    // password-hash 0.6 generates the salt itself (getrandom, on by default in
    // argon2 0.6) instead of taking one — same CSPRNG source as the explicit
    // `SaltString::generate(&mut OsRng)` this replaces.
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| AppError::AuthError(format!("Failed to hash password: {e}")))
}

/// Verify `password` against `stored_hash`.
///
/// Only Argon2 PHC strings are accepted; every release has stored those.
///
/// Returns `Ok(true)` on match, `Ok(false)` on mismatch, and `Err` when
/// `stored_hash` matches neither format — a corrupt or truncated record is a
/// different problem from a wrong password and must not masquerade as one.
pub fn verify_password(password: &str, stored_hash: &str) -> Result<bool> {
    if !stored_hash.starts_with("$argon2") {
        return Err(AppError::AuthError(
            "Stored password hash is not in a recognised format. Reset the main password to continue.".to_string(),
        ));
    }
    let parsed =
        PasswordHash::new(stored_hash).map_err(|e| AppError::AuthError(format!("Invalid stored hash: {e}")))?;
    // A PHC string can parse while carrying no hash component at all (e.g.
    // `$argon2id$broken`, where "broken" is read as the salt). `verify_password`
    // reports that as `Error::Password` — indistinguishable from a wrong
    // password — so catch it here instead of telling the user their correct
    // password is wrong, forever.
    if parsed.hash.is_none() {
        return Err(AppError::AuthError(
            "Stored password hash is incomplete. Reset the main password to continue.".to_string(),
        ));
    }
    // Only `Error::Password` means "wrong password". Every other error means the
    // stored PHC string is unusable (missing salt/hash, unknown params), which is
    // a corrupt record — reporting it as a wrong password would lock the user out
    // with no way to tell the difference.
    match Argon2::default().verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        // `Error::Password` in password-hash 0.5.
        Err(argon2::password_hash::Error::PasswordInvalid) => Ok(false),
        Err(e) => Err(AppError::AuthError(format!(
            "Stored password hash is unusable ({e}). Reset the main password to continue."
        ))),
    }
}

pub const MAIN_PASSWORD_KEY: &str = "security.main_password_hash";

pub(crate) const FAILED_ATTEMPTS_KEY: &str = "security.main_password_failed_attempts";
pub(crate) const LAST_FAILED_AT_KEY: &str = "security.main_password_last_failed_at";

/// Wrong main passwords allowed before attempts start being delayed.
const FREE_ATTEMPTS: u32 = 5;
const FIRST_LOCKOUT_SECS: i64 = 30;
const MAX_LOCKOUT_SECS: i64 = 15 * 60;

/// Seconds the lock screen refuses attempts after `failures` consecutive
/// wrong main passwords: none for the first few, then doubling up to a cap.
pub fn lockout_secs(failures: u32) -> i64 {
    if failures < FREE_ATTEMPTS {
        return 0;
    }
    let doublings = (failures - FREE_ATTEMPTS).min(8);
    (FIRST_LOCKOUT_SECS << doublings).min(MAX_LOCKOUT_SECS)
}

/// Serializes password verification attempts so concurrent IPC calls cannot
/// race past `FREE_ATTEMPTS` before the failure counter is incremented.
static VERIFY_LOCK: std::sync::LazyLock<std::sync::Mutex<()>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(()));

/// IPC commands allowed before the user unlocks the main password lock screen.
const PRE_UNLOCK_COMMANDS: &[&str] = &[
    "has_main_password",
    "verify_main_password",
    "get_system_locale",
    "get_system_region",
    "get_pref",
];

/// Preference keys readable via `get_pref` while the app is locked (only the
/// non-sensitive UI bootstrap settings needed to render the lock screen).
const PRE_UNLOCK_PREF_KEYS: &[&str] = &["ui_language", "ui_theme"];

/// Whether `cmd` may execute before the session is unlocked.
pub fn is_command_allowed_while_locked(cmd: &str) -> bool {
    PRE_UNLOCK_COMMANDS.contains(&cmd)
}

/// Whether `get_pref(key)` may return a value while the session is locked.
pub fn is_pref_allowed_while_locked(key: &str) -> bool {
    PRE_UNLOCK_PREF_KEYS.contains(&key)
}

/// Verify the main password, throttled by consecutive failures. The counter
/// lives in the DB so restarting the app does not reset it. Attempts made
/// during a lockout are refused without being checked.
pub fn verify_main_password(db: &Database, password: &str, now: i64) -> Result<bool> {
    let _guard = VERIFY_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let failures: u32 = db
        .get_preference(FAILED_ATTEMPTS_KEY)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let last_failed_at: i64 = db
        .get_preference(LAST_FAILED_AT_KEY)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let lockout = lockout_secs(failures);
    // If the wall clock moved backward past `last_failed_at`, rebase the stored
    // failure timestamp to `now` so the lockout lasts `lockout` seconds from
    // `now` instead of pinning the user out until the clock catches up.
    let elapsed = if now >= last_failed_at {
        now.saturating_sub(last_failed_at)
    } else {
        if lockout > 0 {
            db.set_preference(LAST_FAILED_AT_KEY, &now.to_string())?;
        }
        0
    };
    let wait = lockout.saturating_sub(elapsed);
    if wait > 0 {
        return Err(AppError::AuthError(format!(
            "Too many incorrect attempts. Try again in {wait} s."
        )));
    }

    let Some(stored) = db.get_preference(MAIN_PASSWORD_KEY)?.filter(|v| !v.is_empty()) else {
        return Ok(false);
    };
    if verify_password(password, &stored)? {
        db.set_preference(FAILED_ATTEMPTS_KEY, "0")?;
        mark_session_unlocked();
        Ok(true)
    } else {
        db.set_preference(FAILED_ATTEMPTS_KEY, &failures.saturating_add(1).to_string())?;
        db.set_preference(LAST_FAILED_AT_KEY, &now.to_string())?;
        Ok(false)
    }
}

/// Whether the user has proven, in this process, that they know the main
/// password (unlocked the lock screen, or set/changed the password). False at
/// start-up and again once the window is closed to the background.
static SESSION_UNLOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const HAS_PASSWORD_UNKNOWN: u8 = 0;
const HAS_PASSWORD_NO: u8 = 1;
const HAS_PASSWORD_YES: u8 = 2;

/// In-memory mirror of whether `MAIN_PASSWORD_KEY` is configured so the
/// synchronous Tauri IPC invoke handler never hits SQLite on the main thread.
static HAS_PASSWORD_CACHE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(HAS_PASSWORD_UNKNOWN);

/// Record that the lock screen was passed (or the password just set).
pub fn mark_session_unlocked() {
    SESSION_UNLOCKED.store(true, std::sync::atomic::Ordering::Release);
}

/// The lock the UI is still saving its work for; 0 when none is.
static LOCK_DUE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static LAST_LOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Start asking for the main password again, as a fresh start would. A locked
/// session refuses every command, so the UI first saves what it holds; then
/// [`finish_locking`]. `None`, and nothing to do, when no password is set or
/// the app is locked already.
pub fn begin_locking() -> Option<u64> {
    let unlocked = SESSION_UNLOCKED.load(std::sync::atomic::Ordering::Acquire);
    let has_password = HAS_PASSWORD_CACHE.load(std::sync::atomic::Ordering::Acquire) == HAS_PASSWORD_YES;
    if !has_password || !unlocked {
        return None;
    }
    let lock = LAST_LOCK.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
    LOCK_DUE.store(lock, std::sync::atomic::Ordering::Release);
    Some(lock)
}

/// Lock now, if a lock is still due. `only`: the lock a time limit was set for,
/// which must neither lock a session unlocked since nor cut a later one short.
pub fn finish_locking(only: Option<u64>) -> bool {
    use std::sync::atomic::Ordering::{AcqRel, Acquire, Release};
    let due = match only {
        Some(lock) => LOCK_DUE.compare_exchange(lock, 0, AcqRel, Acquire).is_ok(),
        None => LOCK_DUE.swap(0, AcqRel) != 0,
    };
    if due {
        SESSION_UNLOCKED.store(false, Release);
    }
    due
}

/// Update the in-memory main-password presence cache when a password is set or
/// removed at runtime.
pub fn set_has_password_cache(has_password: bool) {
    HAS_PASSWORD_CACHE.store(
        if has_password {
            HAS_PASSWORD_YES
        } else {
            HAS_PASSWORD_NO
        },
        std::sync::atomic::Ordering::Release,
    );
}

/// Populate the in-memory lock cache once at startup from SQLite so subsequent
/// IPC dispatch checks never touch the database.
pub fn init_lock_state(db: &Database) -> Result<()> {
    let has_password = db.get_preference(MAIN_PASSWORD_KEY)?.is_some_and(|v| !v.is_empty());
    set_has_password_cache(has_password);
    Ok(())
}

/// Zero-I/O lock check for the synchronous Tauri IPC dispatch hook.
/// Checks `SESSION_UNLOCKED` first so unlocked sessions and users without a
/// main password pay two atomic loads and zero SQLite reads.
pub fn is_app_locked_fast() -> bool {
    if SESSION_UNLOCKED.load(std::sync::atomic::Ordering::Acquire) {
        return false;
    }
    HAS_PASSWORD_CACHE.load(std::sync::atomic::Ordering::Acquire) == HAS_PASSWORD_YES
}

/// Enforce the backend IPC lock policy for app command `cmd`.
pub fn check_ipc_command_lock(cmd: &str, locked: bool) -> Result<()> {
    if locked && !is_command_allowed_while_locked(cmd) {
        return Err(AppError::AuthError(
            "Application is locked. Unlock with the main password first.".to_string(),
        ));
    }
    Ok(())
}

/// Pure rule: the app is locked when a main password exists and this session
/// has not been unlocked with it.
pub fn app_locked(has_main_password: bool, session_unlocked: bool) -> bool {
    has_main_password && !session_unlocked
}

/// Whether the lock screen is (or would be) up right now. Background work that
/// could reveal mail content outside the window — desktop notifications —
/// checks this and hides the content while locked.
pub fn is_app_locked(db: &Database) -> Result<bool> {
    if SESSION_UNLOCKED.load(std::sync::atomic::Ordering::Acquire) {
        return Ok(false);
    }
    let has_password = db.get_preference(MAIN_PASSWORD_KEY)?.is_some_and(|v| !v.is_empty());
    Ok(app_locked(has_password, false))
}

/// Tests only: start from a locked session, holding the guard that every test
/// unlocking the session must hold — the flag is process-wide and the test
/// runner is multi-threaded.
#[cfg(test)]
fn locked_session_for_testing() -> std::sync::MutexGuard<'static, ()> {
    static M: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = M.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    SESSION_UNLOCKED.store(false, std::sync::atomic::Ordering::Release);
    HAS_PASSWORD_CACHE.store(HAS_PASSWORD_UNKNOWN, std::sync::atomic::Ordering::Release);
    guard
}

#[cfg(test)]
mod lock_state_tests {
    #[test]
    fn locked_only_with_a_password_and_no_unlock_this_session() {
        assert!(super::app_locked(true, false));
        assert!(!super::app_locked(true, true));
        assert!(!super::app_locked(false, false));
        assert!(!super::app_locked(false, true));
    }

    #[test]
    fn pre_unlock_allowlist_only_permits_bootstrap_and_unlock_commands() {
        assert!(super::is_command_allowed_while_locked("has_main_password"));
        assert!(super::is_command_allowed_while_locked("verify_main_password"));
        assert!(super::is_command_allowed_while_locked("get_system_locale"));
        assert!(super::is_command_allowed_while_locked("get_system_region"));
        assert!(super::is_command_allowed_while_locked("get_pref"));

        assert!(!super::is_command_allowed_while_locked("get_emails"));
        assert!(!super::is_command_allowed_while_locked("send_new_email"));
        assert!(!super::is_command_allowed_while_locked("open_attachment_externally"));
        assert!(!super::is_command_allowed_while_locked("restore_local_backup"));
        assert!(!super::is_command_allowed_while_locked("set_pref"));

        assert!(super::is_pref_allowed_while_locked("ui_language"));
        assert!(super::is_pref_allowed_while_locked("ui_theme"));
        assert!(!super::is_pref_allowed_while_locked("openai_compatible_base_url"));
    }

    #[test]
    fn locking_the_session_asks_for_the_password_again() {
        let _guard = super::locked_session_for_testing();
        super::set_has_password_cache(true);
        super::mark_session_unlocked();
        assert!(super::begin_locking().is_some());
        assert!(!super::is_app_locked_fast(), "the UI is still saving");
        assert!(super::finish_locking(None));
        assert!(super::is_app_locked_fast());
    }

    #[test]
    fn the_time_limit_does_not_lock_a_session_unlocked_in_between() {
        let _guard = super::locked_session_for_testing();
        super::set_has_password_cache(true);
        super::mark_session_unlocked();
        let first = super::begin_locking();
        super::finish_locking(None);
        super::mark_session_unlocked();
        assert!(!super::finish_locking(first));
        assert!(!super::is_app_locked_fast());

        let second = super::begin_locking();
        assert!(!super::finish_locking(first), "the UI is still saving for the second");
        assert!(super::finish_locking(second));
        assert!(super::is_app_locked_fast());
    }

    #[test]
    fn closing_an_already_locked_window_starts_nothing() {
        let _guard = super::locked_session_for_testing();
        super::set_has_password_cache(true);
        assert!(super::begin_locking().is_none());
        assert!(!super::finish_locking(None));
        assert!(super::is_app_locked_fast());
    }

    #[test]
    fn a_session_without_a_password_is_never_locked() {
        let _guard = super::locked_session_for_testing();
        super::set_has_password_cache(false);
        assert!(super::begin_locking().is_none());
        assert!(!super::finish_locking(None));
        assert!(!super::is_app_locked_fast());
    }

    #[test]
    fn clock_rollback_rebases_lockout_and_recovers_after_wait() {
        let _guard = super::locked_session_for_testing();
        let db = crate::db::Database::new_for_testing().unwrap();
        let hash = super::hash_password("correct-pw").unwrap();
        db.set_preference(super::MAIN_PASSWORD_KEY, &hash).unwrap();
        db.set_preference(super::FAILED_ATTEMPTS_KEY, "5").unwrap();
        db.set_preference(super::LAST_FAILED_AT_KEY, "1000000").unwrap();

        // Clock jumped backward by 100_000 s: wait must be exactly 30 s (not 100030 s),
        // and the stored timestamp must rebase to 900_000 so 31 s later succeeds.
        let err = super::verify_main_password(&db, "wrong", 900_000)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "Authentication failed: Too many incorrect attempts. Try again in 30 s."
        );
        assert_eq!(
            db.get_preference(super::LAST_FAILED_AT_KEY).unwrap().as_deref(),
            Some("900000")
        );

        assert!(super::verify_main_password(&db, "correct-pw", 900_031).unwrap());
    }

    #[test]
    fn fast_ipc_lock_check_tracks_startup_unlock_and_removal_without_db_reads() {
        let _guard = super::locked_session_for_testing();
        let db = crate::db::Database::new_for_testing().unwrap();

        // No password configured -> unlocked immediately.
        super::init_lock_state(&db).unwrap();
        assert!(!super::is_app_locked_fast());
        assert!(super::check_ipc_command_lock("get_emails", super::is_app_locked_fast()).is_ok());

        // Password configured -> locked until session unlocked.
        let hash = super::hash_password("secret-pw").unwrap();
        db.set_preference(super::MAIN_PASSWORD_KEY, &hash).unwrap();
        super::init_lock_state(&db).unwrap();
        assert!(super::is_app_locked_fast());
        assert!(super::check_ipc_command_lock("get_emails", super::is_app_locked_fast()).is_err());
        assert!(super::check_ipc_command_lock("verify_main_password", super::is_app_locked_fast()).is_ok());

        // Clearing the password cache while SESSION_UNLOCKED is still false must unlock immediately.
        super::set_has_password_cache(false);
        assert!(!super::is_app_locked_fast());

        // Re-enabling password cache re-locks until mark_session_unlocked() flips SESSION_UNLOCKED.
        super::set_has_password_cache(true);
        assert!(super::is_app_locked_fast());
        super::mark_session_unlocked();
        assert!(!super::is_app_locked_fast());
        assert!(super::check_ipc_command_lock("get_emails", super::is_app_locked_fast()).is_ok());
    }
}

#[cfg(test)]
mod tests {
    /// A PHC string produced by argon2 0.5 — the version every existing
    /// install hashed its main password with. Verification reads its
    /// parameters (m=19456, t=2, p=1) out of the string itself rather than
    /// from the crate's current defaults, so a version bump must keep
    /// accepting it. If this ever fails, the upgrade locks every user out of
    /// their vault with no way back.
    const HASH_FROM_ARGON2_0_5: &str =
        "$argon2id$v=19$m=19456,t=2,p=1$Xvs3i2UkHxTx49tD9UKLlw$WHMpw4/HziB9dtLLh4BkIyQvIgQ/g5MES0vHGPs+r4c";
    const PASSWORD_FOR_THAT_HASH: &str = "correct horse battery staple";

    #[test]
    fn new_hashes_keep_the_same_argon2id_parameters() {
        // Deliberate tripwire. Verification reads parameters from the stored
        // string, so a change here would not lock anyone out — but it silently
        // alters the cost of every new password, in either direction. If
        // upstream moves its defaults, that should be an accepted change rather
        // than something noticed later.
        let fresh = super::hash_password("whatever").expect("hash");
        assert!(
            fresh.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "argon2 defaults moved: {fresh}"
        );
    }

    #[test]
    fn a_hash_written_by_the_previous_argon2_still_verifies() {
        assert!(super::verify_password(PASSWORD_FOR_THAT_HASH, HASH_FROM_ARGON2_0_5).expect("verify"));
    }

    #[test]
    fn a_wrong_password_against_a_previous_argon2_hash_is_still_a_mismatch() {
        // Not an error — the caller distinguishes "wrong password" from
        // "unusable record", and conflating them either locks users out or
        // hides corruption.
        assert!(!super::verify_password("wrong password", HASH_FROM_ARGON2_0_5).expect("verify"));
    }

    use super::*;

    /// The unsalted SHA-256 hex digest pre-0.5.0 builds stored.
    fn legacy_hash(password: &str) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(password.as_bytes()))
    }

    #[test]
    fn hash_produces_argon2id_format() {
        let h = hash_password("secret").unwrap();
        assert!(h.starts_with("$argon2id$"), "expected argon2id format, got: {h}");
    }

    #[test]
    fn verify_correct_argon2_password_returns_true() {
        let h = hash_password("correct").unwrap();
        assert!(verify_password("correct", &h).unwrap());
    }

    #[test]
    fn verify_wrong_argon2_password_returns_false() {
        let h = hash_password("correct").unwrap();
        assert!(!verify_password("wrong", &h).unwrap());
    }

    #[test]
    fn different_calls_produce_different_hashes_but_both_verify() {
        let h1 = hash_password("pass").unwrap();
        let h2 = hash_password("pass").unwrap();
        assert_ne!(h1, h2, "random salt means different PHC strings");
        assert!(verify_password("pass", &h1).unwrap());
        assert!(verify_password("pass", &h2).unwrap());
    }

    #[test]
    fn a_new_main_password_needs_at_least_six_characters() {
        for (password, accepted) in [
            ("", false),
            ("abc", false),
            ("abcde", false),
            ("abcdef", true),
            ("a much longer passphrase", true),
            // Characters, not bytes: five accented letters are ten UTF-8 bytes
            // and still too short; six are enough.
            ("ééééé", false),
            ("éééééé", true),
        ] {
            let result = super::validate_new_password(password);
            assert_eq!(result.is_ok(), accepted, "{password:?}");
            if !accepted {
                assert!(matches!(result, Err(super::AppError::InvalidInput(_))), "{password:?}");
            }
        }
    }

    #[test]
    fn a_legacy_unsalted_sha256_digest_is_rejected() {
        // Every release since 0.5.0 stores Argon2id; an unsalted digest is
        // not an acceptable stored form (CASA 1.1.3), so it must not verify.
        let stored = legacy_hash("legacy");
        assert!(verify_password("legacy", &stored).is_err());
    }

    // Regression: anything not starting with `$argon2` was treated as a legacy
    // SHA-256 hex digest, so a truncated or garbled stored hash silently became
    // a comparison that could never match. The user was told "Password is
    // incorrect" forever with no way to tell a wrong password from a corrupt
    // record — and the doc comment claimed an `Err` was returned for exactly
    // this case, which was unreachable.
    #[test]
    fn verify_rejects_a_stored_hash_that_is_neither_format() {
        for stored in [
            "",                 // empty
            "not-a-hash",       // garbage
            "abc123",           // too short to be a sha256 hex digest
            &"a".repeat(63),    // one nibble short
            &"a".repeat(65),    // one nibble long
            &"A".repeat(64),    // uppercase — not the format we ever wrote
            &"z".repeat(64),    // right length, not hex
            "$argon2id$broken", // argon2-shaped but unparseable
        ] {
            let result = verify_password("whatever", stored);
            assert!(
                result.is_err(),
                "a stored hash of {stored:?} must be reported as invalid, not as a failed match"
            );
        }
    }

    // --- main password throttling ---

    fn db_with_main_password(password: &str) -> Database {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference(MAIN_PASSWORD_KEY, &hash_password(password).unwrap())
            .unwrap();
        db
    }

    #[test]
    fn lockout_starts_after_the_free_attempts_and_doubles_up_to_a_cap() {
        assert_eq!(lockout_secs(0), 0);
        assert_eq!(lockout_secs(4), 0);
        assert_eq!(lockout_secs(5), 30);
        assert_eq!(lockout_secs(6), 60);
        assert_eq!(lockout_secs(7), 120);
        assert_eq!(lockout_secs(12), 900);
        assert_eq!(lockout_secs(u32::MAX), 900);
    }

    #[test]
    fn the_right_password_unlocks() {
        let _session = locked_session_for_testing();
        let db = db_with_main_password("right");
        assert!(verify_main_password(&db, "right", 1_000).unwrap());
        assert!(!is_app_locked(&db).unwrap(), "unlocked for the rest of the session");
    }

    #[test]
    fn a_main_password_locks_the_app_until_this_session_unlocks_it() {
        let _session = locked_session_for_testing();
        let db = db_with_main_password("right");
        assert!(is_app_locked(&db).unwrap());
    }

    #[test]
    fn attempts_are_refused_during_a_lockout_even_with_the_right_password() {
        let db = db_with_main_password("right");
        for _ in 0..5 {
            assert!(!verify_main_password(&db, "wrong", 1_000).unwrap());
        }
        let result = verify_main_password(&db, "right", 1_010);
        assert!(matches!(result, Err(AppError::AuthError(_))), "{result:?}");
    }

    #[test]
    fn the_lockout_ends_after_its_delay() {
        let _session = locked_session_for_testing();
        let db = db_with_main_password("right");
        for _ in 0..5 {
            assert!(!verify_main_password(&db, "wrong", 1_000).unwrap());
        }
        assert!(verify_main_password(&db, "right", 1_030).unwrap());
    }

    #[test]
    fn a_success_resets_the_failure_count() {
        let _session = locked_session_for_testing();
        let db = db_with_main_password("right");
        for _ in 0..4 {
            assert!(!verify_main_password(&db, "wrong", 1_000).unwrap());
        }
        assert!(verify_main_password(&db, "right", 1_000).unwrap());
        for _ in 0..4 {
            assert!(!verify_main_password(&db, "wrong", 1_000).unwrap());
        }
        assert!(verify_main_password(&db, "right", 1_000).unwrap());
    }
}
