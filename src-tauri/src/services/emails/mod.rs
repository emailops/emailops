mod attachment_backfill;
mod compose;
mod delete_forever;
mod draft_files;
mod drafts;
mod events;
mod folders;
mod history_refresh;
mod html_sanitizer;
mod inline_repair;
mod mailbox_state;
mod optimistic;
mod provider;
mod reconcile;
mod redownload;
mod reply_to;
mod send;
mod snooze;
mod spam;
mod state_refresh;
mod sync;
mod thread_actions;
mod uid_validity;

use std::sync::Arc;

use crate::db::emails::list_sort::ListSort;
use crate::db::Database;
use crate::models::error::Result;
use crate::models::{Draft, Email, SaveDraftRequest};

pub use attachment_backfill::{backfill_attachment_meta, backfill_done_key, BackfillOutcome};
pub(crate) use compose::draft_attachments_pulled_key;
pub(crate) use compose::load_attachments as load_draft_attachments;
pub use compose::{
    check_webview_draft_attachments, compose_draft, delete_draft, plan_compose, pull_provider_drafts,
    refresh_provider_drafts, send_draft, ComposeInput, ComposePlan,
};
pub use delete_forever::{
    run_delete_forever, DeleteForeverError, DeleteForeverFailure, DeleteForeverProgress, DeleteForeverReport,
    DeleteForeverRuns, DeleteForeverTicket,
};
pub use draft_files::{store_composer_file, sweep_abandoned_draft_files};
pub use drafts::{generate_draft, generate_new_draft, polish_draft, DraftKind, DraftResult, DraftSource};
pub(crate) use events::emit_account_log;
pub use events::SyncProgress;
pub use folders::{create_folder, delete_folder, move_email, move_emails, rename_folder, MoveFailure, MoveReport};
pub(crate) use history_refresh::history_cursor_key;
pub use html_sanitizer::{sanitize_outgoing_html, sanitize_outgoing_html_with_diagnostics, SanitizedHtmlReport};
pub use inline_repair::body_with_inline_images;
pub use mailbox_state::{delete_email, delete_email_with_provider, mark_as_read, mark_as_read_with_provider};
pub use provider::build_provider;
pub use redownload::{redownload_email, redownload_email_with_provider, redownload_empty_emails};
pub(crate) use send::validate_new_email;
pub use send::{
    outgoing_body, send_new_email, send_new_email_with_provider, send_outgoing, send_reply, send_reply_with_provider,
    APPEND_FOOTER_PREF,
};
pub use snooze::{
    due_snoozes, list_thread_snoozes, snooze_threads, unsnooze_threads, wake_due_snoozes, SnoozesWoken,
    SNOOZES_WOKEN_EVENT,
};
pub use spam::{file_in_spam, restore_from_spam, SpamFiling};
pub(crate) use state_refresh::last_refresh_key as state_refresh_last_key;
pub use sync::{
    enqueue_classification_for_enabled_accounts, reopen_inbox_gap_repair, request_extra_mailbox_backfill_reset,
    request_sync_abort, resync_mailbox_full, sync_account, sync_account_with_contention, sync_account_with_provider,
    SyncContention,
};
pub use thread_actions::{
    apply_thread_action, apply_to_account, has_copy_in_trash, plan_thread_action, read_and_archive_message,
    widen_stars_to_threads, widen_unread_to_threads, ProviderAccess, ThreadAction, ThreadActionFailure,
    ThreadActionReport, ThreadRef,
};

/// List emails for one account, or — when `account_id` is `None` — merged
/// across all enabled accounts (the unified "All accounts" inbox).
/// `unread_only` keeps the unread rows (see `mailbox_scope_sql`); `sort` is
/// the order the list's column headers picked.
#[allow(clippy::too_many_arguments)]
pub fn get_emails(
    db: &Arc<Database>,
    account_id: Option<&str>,
    limit: i32,
    offset: i32,
    mailbox: Option<&str>,
    category: Option<&str>,
    unread_only: bool,
    sort: ListSort,
) -> Result<Vec<Email>> {
    get_emails_filtered(
        db,
        account_id,
        limit,
        offset,
        mailbox,
        category,
        None,
        unread_only,
        sort,
    )
}

/// [`get_emails`] with an optional thread-level [`crate::models::InboxTagFilter`]
/// for virtual categories and secondary inbox tag filter chips.
#[allow(clippy::too_many_arguments)]
pub fn get_emails_filtered(
    db: &Arc<Database>,
    account_id: Option<&str>,
    limit: i32,
    offset: i32,
    mailbox: Option<&str>,
    category: Option<&str>,
    tag_filter: Option<&crate::models::InboxTagFilter>,
    unread_only: bool,
    sort: ListSort,
) -> Result<Vec<Email>> {
    let scope = match account_id {
        Some(id) => crate::db::AccountScope::Account(id),
        None => crate::db::AccountScope::AllEnabled,
    };
    let mut emails = db.get_emails_filtered(scope, limit, offset, mailbox, category, tag_filter, unread_only, sort)?;
    mark_attachments(db, &mut emails)?;
    // The inbox lists one row per conversation: its star is the thread's.
    if matches!(mailbox, None | Some("inbox")) {
        widen_stars_to_threads(db, &mut emails)?;
    }
    // So is its read state, in both thread views, matching the unread filter.
    if matches!(mailbox, None | Some("inbox") | Some("snoozed")) {
        widen_unread_to_threads(db, &mut emails)?;
    }
    Ok(emails)
}

/// Fill each list row's `has_attachments`: one lookup for the page.
pub fn mark_attachments(db: &Database, emails: &mut [Email]) -> Result<()> {
    let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
    let with = db.email_ids_with_attachments(&ids)?;
    for email in emails.iter_mut() {
        email.has_attachments = Some(with.contains(&email.id));
    }
    Ok(())
}

/// List an account's custom folders for the sidebar. Well-known role folders
/// (Sent/Spam/Trash) are excluded — they already have dedicated views.
pub fn get_folders(db: &Arc<Database>, account_id: &str) -> Result<Vec<crate::models::Folder>> {
    db.list_folders(account_id, Some(crate::models::FolderRole::Custom))
}

pub use reply_to::thread_reply_to;

pub fn get_thread(db: &Arc<Database>, account_id: &str, thread_id: &str) -> Result<Vec<Email>> {
    db.get_thread(account_id, thread_id)
}

/// Message count per `(account_id, thread_id)`. Backs the `messages=N` field
/// on chat search rows.
pub fn thread_sizes(
    db: &Arc<Database>,
    threads: &[(&str, &str)],
) -> Result<std::collections::HashMap<(String, String), i64>> {
    db.thread_sizes(threads)
}

/// Fetch the full body of one email by id. Backs the chat `get_email_body`
/// tool and the redownload flow.
pub fn get_email_body(db: &Arc<Database>, email_id: &str) -> Result<String> {
    db.get_email_body(email_id)
}

/// List the user's saved drafts for an account, newest first. Backs the
/// chat `list_drafts` tool and the existing `list_drafts` command.
pub fn list_drafts(db: &Arc<Database>, account_id: &str) -> Result<Vec<Draft>> {
    db.list_drafts(account_id)
}

/// Insert or upsert a draft row. Backs the chat draft-generation tool
/// (which saves the generated body) and the composer's save action.
pub fn save_draft(db: &Arc<Database>, req: &SaveDraftRequest) -> Result<Draft> {
    db.save_draft(req)
}

/// Most addresses a person's name resolves to. A short name can sit inside
/// others' ("Ana" in "Mariana"): the most frequent senders come first.
const MAX_PARTICIPANT_ADDRESSES: usize = 5;

/// What "emails with X" searches for: X itself, plus — when X is a name —
/// the addresses X has written from, so mail the user sent to those
/// addresses (which rarely carries the name) is found too. An address is
/// searched as it is. Lowercased, without repeats. Pure.
pub fn participant_terms(with: &str, addresses: Vec<String>) -> Vec<String> {
    let with = with.trim().to_lowercase();
    if with.is_empty() {
        return Vec::new();
    }
    if with.contains('@') {
        return vec![with];
    }
    let mut terms = vec![with];
    for address in addresses {
        let address = address.trim().to_lowercase();
        if !address.is_empty() && !terms.contains(&address) {
            terms.push(address);
        }
    }
    terms
}

/// [`participant_terms`] for `with` in this account's mailbox. A failed
/// lookup is logged and falls back to the name alone.
pub fn resolve_participant(db: &Database, account_id: &str, with: &str) -> Vec<String> {
    let addresses = if with.contains('@') {
        Vec::new()
    } else {
        db.sender_addresses_matching(account_id, with, MAX_PARTICIPANT_ADDRESSES)
            .unwrap_or_else(|e| {
                crate::services::logger::log(
                    "warn",
                    "chat",
                    format!("resolving the addresses of a participant failed: {e}"),
                );
                Vec::new()
            })
    };
    participant_terms(with, addresses)
}

/// Low-level mailbox search with explicit filters. Distinct from
/// `services::list::list_threads`, which lists conversations for the app —
/// this one is the raw FTS+filter path the chat `search_emails` tool needs.
/// Keeps the SQL in `db::emails::search`.
#[allow(clippy::too_many_arguments)]
pub fn search_emails_filtered(
    db: &Arc<Database>,
    account_id: &str,
    query: &str,
    categories: Option<&[String]>,
    from_filter: Option<&str>,
    to_filter: Option<&str>,
    subject_filter: Option<&str>,
    after_timestamp: Option<i64>,
    before_timestamp: Option<i64>,
    tag_filters: Option<&[crate::db::emails::search::TagQuery]>,
    limit: i32,
    // `true` returns oldest-first — needed to answer "first / primer correo".
    // Default callers pass `false` (newest-first, the historical behaviour).
    ascending: bool,
    // `true` keeps only mail the user has not read (filtered in SQL).
    unread_only: bool,
    // `true` keeps only mail the user received, not their own sent mail
    // (filtered in SQL, so the limit and a count see the same set).
    received_only: bool,
    // "Emails exchanged with X": the person's name plus the addresses it
    // resolves to; see `Database::search_emails_ordered`.
    participants: Option<&[String]>,
) -> Result<Vec<Email>> {
    db.search_emails_ordered(
        account_id,
        query,
        categories,
        from_filter,
        to_filter,
        subject_filter,
        after_timestamp,
        before_timestamp,
        tag_filters,
        limit,
        ascending,
        // Chat never wants spam or phishing in its results.
        true,
        unread_only,
        received_only,
        participants,
    )
}

#[cfg(test)]
mod participant_tests {
    use super::participant_terms;

    #[test]
    fn a_name_is_searched_with_the_addresses_it_writes_from() {
        assert_eq!(
            participant_terms("Ana", vec!["ar@client.example".into(), "ana@home.example".into()]),
            vec!["ana", "ar@client.example", "ana@home.example"]
        );
    }

    #[test]
    fn an_address_is_searched_as_it_is() {
        assert_eq!(
            participant_terms(" AR@Client.example ", vec!["other@x.example".into()]),
            vec!["ar@client.example"]
        );
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;
    use crate::db::emails::list_sort::ListSortKey;

    fn inbox_message(id: &str, timestamp: i64, is_starred: bool) -> Email {
        Email {
            id: id.into(),
            account_id: "acc-1".into(),
            thread_id: "t-1".into(),
            message_id: None,
            references: None,
            subject: "Project update".into(),
            sender: "Sender".into(),
            sender_email: "sender@example.com".into(),
            recipients: vec![],
            cc: vec![],
            body: String::new(),
            snippet: String::new(),
            timestamp,
            is_read: false,
            triage_status: None,
            category: "primary".into(),
            mailbox: "inbox".into(),
            is_sent: false,
            is_starred,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    #[test]
    fn a_listed_row_says_whether_its_message_has_attachments() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc-1");
        let mut with = inbox_message("with", 200, false);
        with.thread_id = "t-with".into();
        let mut without = inbox_message("without", 100, false);
        without.thread_id = "t-without".into();
        db.insert_emails_batch(&[with, without]).unwrap();
        db.insert_email_attachment_meta("with", "acc-1", "att-1", "report.pdf", "application/pdf", 1_200)
            .unwrap();
        let db = Arc::new(db);

        let listed = get_emails(&db, Some("acc-1"), 50, 0, None, None, false, ListSort::default()).unwrap();

        let flag = |id: &str| listed.iter().find(|e| e.id == id).unwrap().has_attachments;
        assert_eq!(flag("with"), Some(true));
        assert_eq!(flag("without"), Some(false));
    }

    #[test]
    fn the_list_comes_back_in_the_chosen_order() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc-1");
        let mut zed = inbox_message("zed", 200, false);
        zed.thread_id = "t-zed".into();
        zed.subject = "Zinc".into();
        let mut ann = inbox_message("ann", 100, false);
        ann.thread_id = "t-ann".into();
        ann.subject = "Argon".into();
        db.insert_emails_batch(&[zed, ann]).unwrap();
        let db = Arc::new(db);
        let by_subject = ListSort {
            key: ListSortKey::Subject,
            ascending: true,
        };

        let listed = get_emails(&db, Some("acc-1"), 50, 0, None, None, false, by_subject).unwrap();

        let ids: Vec<&str> = listed.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["ann", "zed"]);
    }

    #[test]
    fn the_inbox_lists_a_conversation_once_starred_when_any_message_is() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc-1");
        db.insert_emails_batch(&[inbox_message("old", 100, true), inbox_message("new", 200, false)])
            .unwrap();
        let db = Arc::new(db);

        let listed = get_emails(&db, Some("acc-1"), 50, 0, None, None, false, ListSort::default()).unwrap();

        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(listed[0].id, "new");
        assert!(listed[0].is_starred, "the thread's star");
    }

    #[test]
    fn an_inbox_conversation_is_unread_when_any_message_is() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc-1");
        let mut newer_read = inbox_message("new", 200, false);
        newer_read.is_read = true;
        db.insert_emails_batch(&[inbox_message("old", 100, false), newer_read])
            .unwrap();
        let db = Arc::new(db);

        for unread_only in [false, true] {
            let listed = get_emails(&db, Some("acc-1"), 50, 0, None, None, unread_only, ListSort::default()).unwrap();

            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_eq!(listed[0].id, "new");
            assert!(
                !listed[0].is_read,
                "the thread's read state (unread_only={unread_only})"
            );
        }
    }
}
