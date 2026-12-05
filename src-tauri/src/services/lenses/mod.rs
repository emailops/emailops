//! Lenses feature: AI-powered views of the mailbox.
//!
//! - `scope`     — evaluate a `LensScope` to the matching `email_id` list.
//! - `extractor` — run the LLM against one email + a Lens schema.
//! - `runner`    — orchestrate backfills, incremental updates, and re-extractions.
//! - `templates` — built-in template manifest (Phase 2; minimal stub in Phase 1).
//!
//! See `docs/lenses-prd.md` for the full design.

pub mod extractor;
pub mod runner;
pub mod scope;
pub mod templates;

use std::sync::Arc;

use crate::services::app_handle::AppHandle;

use crate::db::Database;
use crate::models::error::Result;
use crate::models::lens::{LensRowsPage, LensSummary, SortSpec};

// ── Tool-backing helpers ────────────────────────────────────────────────────
//
// Thin wrappers behind the chat `list_lenses` / `get_lens_data` tools and any
// future read-only command. Keeps the SQL in `db::lenses`.

/// All lenses, ordered as the sidebar would render them (sort_order then
/// created_at). Used by the chat `list_lenses` tool so the LLM can resolve
/// a user-facing name to an id before fetching rows.
pub fn list_lenses(db: &Arc<Database>) -> Result<Vec<LensSummary>> {
    db.list_lenses()
}

/// Lenses visible to `account_id` (global lenses + lenses scoped to that
/// account), with `row_count` restricted to `account_id`'s rows.
pub fn list_lenses_for_account(db: &Arc<Database>, account_id: &str) -> Result<Vec<LensSummary>> {
    db.list_lenses_for_account(account_id)
}

/// Page of persisted lens rows for one lens, enforcing that the lens is
/// visible to `account_id` and returning only rows belonging to `account_id`.
pub fn get_lens_rows_for_account(
    db: &Arc<Database>,
    lens_id: &str,
    account_id: &str,
    sort: Option<&SortSpec>,
    limit: i64,
    offset: i64,
) -> Result<LensRowsPage> {
    let lens = db.get_lens(lens_id)?;
    if lens.account_id.as_deref().is_some_and(|owner| owner != account_id) {
        return Err(crate::models::error::AppError::NotFound(format!(
            "Lens {lens_id} not found"
        )));
    }
    db.get_lens_rows_for_account(lens_id, account_id, sort, limit, offset)
}

/// Page of persisted lens rows for one lens. Reads only — does not trigger
/// extraction even when zero rows exist; that decision is the caller's.
pub fn get_lens_rows(
    db: &Arc<Database>,
    lens_id: &str,
    sort: Option<&SortSpec>,
    limit: i64,
    offset: i64,
) -> Result<LensRowsPage> {
    db.get_lens_rows(lens_id, sort, limit, offset)
}

/// Standard log source for all Lens-related events.
pub const LOG_SOURCE: &str = "lens";

pub(crate) fn emit_log(_app: Option<&AppHandle>, level: &str, message: impl Into<String>) {
    crate::services::logger::log(level, LOG_SOURCE, message);
}
