//! `emailops-cli doctor` — a fast, read-only environment readiness check.
//!
//! It answers "is this CLI pointed at a usable EmailOps install?" without
//! loading any AI model or touching the network: it reports the data dir, the
//! DB schema version against this build's latest migration, the DB
//! email/account counts, and the configured AI provider/model from
//! preferences. An agent runs `doctor --json` before driving real commands to
//! confirm the environment is wired up, and before pointing a branch build at
//! a data dir to see whether it would migrate that DB.

use std::path::Path;

use serde::Serialize;

use crate::db::Database;
use crate::models::error::Result;

use super::output;
use super::OutputMode;

/// Structured readiness report. `ok` is true when the install is usable for the
/// common commands: a reachable DB this build need not migrate, and at least
/// one enabled account.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    pub ok: bool,
    pub data_dir: String,
    /// Highest migration applied to the DB; `None` when none is recorded.
    pub schema_version: Option<i64>,
    /// Highest migration this build embeds. Above `schema_version`, this
    /// build's app or write commands would migrate the DB.
    pub latest_migration: i64,
    /// `None` when the DB is behind this build: the counts are not read then.
    pub email_count: Option<i64>,
    pub accounts_total: Option<usize>,
    pub accounts_enabled: Option<usize>,
    pub ai_enabled: bool,
    pub provider: String,
    pub model: String,
    pub embedding_model: String,
    /// Non-fatal issues an agent or user may want to fix (e.g. no enabled
    /// account, AI disabled).
    pub warnings: Vec<String>,
}

/// Build the report from the DB. Pure aside from read-only DB queries — no model
/// load, no network — so it stays fast and safe to run against a live install.
///
/// The schema version is read first. When the DB is behind this build, the
/// account and email queries may name columns it does not have yet, so they are
/// skipped and the report says why instead of failing on them.
pub fn build_report(db: &Database, data_dir: &Path, model: &str) -> Result<DoctorReport> {
    let schema_version = db.applied_schema_version()?;
    let latest_migration = crate::db::latest_migration_version();

    let mut warnings = Vec::new();
    let (email_count, accounts_total, accounts_enabled) = if schema_version.is_none_or(|v| v < latest_migration) {
        warnings.push(format!(
            "DB schema is at V{} and this build ships V{latest_migration}: the app or a write command from this \
             build would migrate it, and releases without those migrations then refuse it — account and email \
             checks skipped",
            schema_version.unwrap_or(0)
        ));
        (None, None, None)
    } else {
        if let Some(v) = schema_version.filter(|v| *v > latest_migration) {
            warnings.push(format!(
                "DB schema V{v} is newer than this build (V{latest_migration}): this build's app and write \
                 commands refuse it"
            ));
        }
        let email_count: i64 = db.reader().query_row("SELECT COUNT(*) FROM emails", [], |r| r.get(0))?;
        let accounts = db.list_accounts()?;
        let enabled = accounts.iter().filter(|a| a.enabled).count();
        if enabled == 0 {
            warnings.push("no enabled accounts — add or enable an account in the desktop app".to_string());
        }
        (Some(email_count), Some(accounts.len()), Some(enabled))
    };

    let ai_enabled = db.is_ai_enabled()?;
    let provider = db
        .get_preference("ai_provider")?
        .unwrap_or_else(|| "llamacpp".to_string());
    let embedding_model = db
        .get_preference("ai_embedding_model")?
        .unwrap_or_else(|| "nomic-embed-text-v1.5-q4_k_m".to_string());

    if !ai_enabled {
        warnings.push("AI is disabled in Settings — chat/classify/embed will fail".to_string());
    }

    Ok(DoctorReport {
        ok: accounts_enabled.is_some_and(|n| n >= 1),
        data_dir: data_dir.display().to_string(),
        schema_version,
        latest_migration,
        email_count,
        accounts_total,
        accounts_enabled,
        ai_enabled,
        provider,
        model: model.to_string(),
        embedding_model,
        warnings,
    })
}

/// Render the report: a success envelope in JSON mode, an aligned section in
/// pretty mode. Always returns `Ok(())` — the report's `ok` field (and the
/// warnings list) carries the verdict, so a "not ready" install does not also
/// surface as a process error.
pub fn render(report: &DoctorReport, mode: OutputMode) -> Result<()> {
    if mode == OutputMode::Json {
        return output::emit_ok(report);
    }
    println!("EmailOps doctor — {}", if report.ok { "ready" } else { "NOT ready" });
    println!("  data dir:        {}", report.data_dir);
    println!(
        "  schema:          V{} (this build: V{})",
        report.schema_version.unwrap_or(0),
        report.latest_migration
    );
    match (report.email_count, report.accounts_total, report.accounts_enabled) {
        (Some(emails), Some(total), Some(enabled)) => {
            println!("  emails:          {emails}");
            println!("  accounts:        {total} ({enabled} enabled)");
        }
        _ => println!("  emails/accounts: not read (see warnings)"),
    }
    println!("  ai enabled:      {}", report.ai_enabled);
    println!("  provider:        {}", report.provider);
    println!("  model:           {}", report.model);
    println!("  embedding model: {}", report.embedding_model);
    if !report.warnings.is_empty() {
        println!("  warnings:");
        for w in &report.warnings {
            println!("    - {w}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn seed_account(db: &Arc<Database>, id: &str, email: &str, enabled: bool) {
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, 'gmail', ?2, ?2, 0, 0, ?3)",
                rusqlite::params![id, email, enabled as i32],
            )
            .expect("seed account");
    }

    #[test]
    fn report_is_ok_with_an_enabled_account() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        seed_account(&db, "a1", "solo@example.com", true);
        let report = build_report(&db, Path::new("/tmp/x"), "m").expect("report");
        assert!(report.ok);
        assert_eq!(report.accounts_enabled, Some(1));
        assert!(report.warnings.iter().all(|w| !w.contains("no enabled accounts")));
    }

    #[test]
    fn report_warns_and_not_ok_without_enabled_accounts() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        seed_account(&db, "a1", "off@example.com", false);
        let report = build_report(&db, Path::new("/tmp/x"), "m").expect("report");
        assert!(!report.ok);
        assert_eq!(report.accounts_total, Some(1));
        assert_eq!(report.accounts_enabled, Some(0));
        assert!(report.warnings.iter().any(|w| w.contains("no enabled accounts")));
    }

    #[test]
    fn report_warns_when_ai_disabled() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        seed_account(&db, "a1", "solo@example.com", true);
        db.set_preference("ai_enabled", "false").expect("set pref");
        let report = build_report(&db, Path::new("/tmp/x"), "m").expect("report");
        assert!(!report.ai_enabled);
        assert!(report.warnings.iter().any(|w| w.contains("AI is disabled")));
        // an enabled account still makes the install "ok" overall
        assert!(report.ok);
    }

    #[test]
    fn report_carries_the_db_schema_and_this_builds_latest_migration() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        seed_account(&db, "a1", "solo@example.com", true);

        let report = build_report(&db, Path::new("/tmp/x"), "m").expect("report");

        assert_eq!(report.latest_migration, crate::db::latest_migration_version());
        assert_eq!(report.schema_version, Some(report.latest_migration));
        assert!(report.warnings.iter().all(|w| !w.contains("schema")));
    }

    // A build from a branch with a new migration, pointed at a DB that lacks
    // it: its account/email queries may name columns the DB does not have yet,
    // so doctor reports the schema gap instead of failing on them.
    #[test]
    fn report_skips_table_reads_and_is_not_ok_when_the_db_is_behind_this_build() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        seed_account(&db, "a1", "solo@example.com", true);
        db.connection()
            .execute(
                "DELETE FROM refinery_schema_history WHERE version = (SELECT MAX(version) FROM refinery_schema_history)",
                [],
            )
            .expect("drop newest migration record");

        let report = build_report(&db, Path::new("/tmp/x"), "m").expect("report");

        assert!(report.schema_version < Some(report.latest_migration));
        assert!(!report.ok);
        assert_eq!(report.email_count, None);
        assert_eq!(report.accounts_total, None);
        assert_eq!(report.accounts_enabled, None);
        assert!(report.warnings.iter().any(|w| w.contains("would migrate it")));
    }

    #[test]
    fn report_warns_when_the_db_is_newer_than_this_build() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        seed_account(&db, "a1", "solo@example.com", true);
        db.connection()
            .execute(
                "INSERT INTO refinery_schema_history (version, name, applied_on, checksum) VALUES (?1, 'future', '', '0')",
                [crate::db::latest_migration_version() + 1],
            )
            .expect("record a future migration");

        let report = build_report(&db, Path::new("/tmp/x"), "m").expect("report");

        assert_eq!(report.schema_version, Some(report.latest_migration + 1));
        assert_eq!(report.accounts_enabled, Some(1));
        assert!(report.warnings.iter().any(|w| w.contains("newer than this build")));
    }

    #[test]
    fn report_reflects_provider_and_model_preferences() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        seed_account(&db, "a1", "solo@example.com", true);
        db.set_preference("ai_provider", "openrouter").expect("set pref");
        let report = build_report(&db, Path::new("/tmp/x"), "claude-3").expect("report");
        assert_eq!(report.provider, "openrouter");
        assert_eq!(report.model, "claude-3");
    }
}
