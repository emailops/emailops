// Integration tests for the DB and service layers.
//
// Each test gets an isolated `Database::new_for_testing()` (in-memory SQLite
// with the full production schema). Tests never share state — no global mutexes,
// no shared DBs — so they can run fully in parallel.
//
// Run all:
//   cargo test --manifest-path src-tauri/Cargo.toml
// Fast iteration (skip llama-cpp build):
//   cargo test --manifest-path src-tauri/Cargo.toml --no-default-features

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use emailops_lib::ai::provider::FakeAiProvider;
use emailops_lib::db::accounts::ImapSettingsRow;
use emailops_lib::db::emails::list::ListPlan;
use emailops_lib::db::Database;
use emailops_lib::models::error::AppError;
use emailops_lib::models::lens::{CreateLensInput, LensColumn, LensColumnType, LensSchema, LensScope};
use emailops_lib::models::{Account, AccountColor, Email, SaveDraftRequest};
use emailops_lib::services::background_tasks::{BackgroundTask, FakeDispatcher, TaskDispatcher};
use emailops_lib::services::emails::{compose_draft, pull_provider_drafts, ComposeInput};
use emailops_lib::services::task_queue::TaskQueue;
use emailops_lib::sync::imap::SmtpSecurity;
use emailops_lib::sync::provider::{
    AttachmentInfo, EmailAttachment, EmailCategory, EmailProvider, ExtraMailbox, FakeEmailProvider, MessageRef,
};

mod common;

// ── helpers ────────────────────────────────────────────────────────────────

fn test_db() -> Arc<Database> {
    Arc::new(Database::new_for_testing().expect("in-memory test DB"))
}

fn make_account(id: &str, email: &str) -> Account {
    Account {
        id: id.to_string(),
        provider: "gmail".to_string(),
        email: email.to_string(),
        name: "Test User".to_string(),
        created_at: 1_000_000,
        sort_order: 0,
        enabled: true,
        sync_from_timestamp: None,
        color: AccountColor::Blue,
    }
}

fn make_email(id: &str, account_id: &str, timestamp: i64) -> Email {
    Email {
        id: id.to_string(),
        account_id: account_id.to_string(),
        thread_id: format!("thread-{id}"),
        message_id: None,
        references: None,
        subject: format!("Subject {id}"),
        sender: "Test Sender".to_string(),
        sender_email: "sender@example.com".to_string(),
        recipients: vec!["recipient@example.com".to_string()],
        cc: vec![],
        body: format!("Body of email {id}"),
        snippet: format!("Snippet {id}"),
        timestamp,
        is_read: false,
        triage_status: None,
        category: "primary".to_string(),
        mailbox: "inbox".to_string(),
        is_sent: false,
        is_starred: false,
        size_bytes: None,
        has_attachments: None,
        headers: None,
    }
}

fn make_lens_input(name: &str) -> CreateLensInput {
    CreateLensInput {
        name: name.to_string(),
        icon: None,
        template_key: None,
        account_id: None,
        scope: LensScope::default(),
        schema: LensSchema {
            columns: vec![LensColumn {
                key: "amount".to_string(),
                label: "Amount".to_string(),
                column_type: LensColumnType::Number,
                description: "Invoice amount".to_string(),
                enum_values: None,
                required: false,
                is_unique_key: false,
            }],
        },
        prompt_text: "Extract the invoice amount.".to_string(),
        model_provider: None,
        model_name: None,
    }
}

// ── accounts ───────────────────────────────────────────────────────────────

#[test]
fn list_accounts_empty_db() {
    let db = test_db();
    let accounts = db.list_accounts().expect("list_accounts");
    assert!(accounts.is_empty());
}

#[test]
fn insert_and_list_account() {
    let db = test_db();
    db.insert_account(&make_account("acc-1", "alice@example.com"))
        .expect("insert");
    let list = db.list_accounts().expect("list_accounts");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].email, "alice@example.com");
    assert_eq!(list[0].id, "acc-1");
}

#[test]
fn insert_two_accounts_and_list_both() {
    let db = test_db();
    db.insert_account(&make_account("a1", "a@example.com"))
        .expect("insert a1");
    db.insert_account(&make_account("a2", "b@example.com"))
        .expect("insert a2");
    let list = db.list_accounts().expect("list");
    assert_eq!(list.len(), 2);
    let ids: Vec<&str> = list.iter().map(|a| a.id.as_str()).collect();
    assert!(ids.contains(&"a1"));
    assert!(ids.contains(&"a2"));
}

#[test]
fn delete_account_removes_it() {
    let db = test_db();
    db.insert_account(&make_account("acc-del", "del@example.com"))
        .expect("insert");
    db.delete_account("acc-del").expect("delete_account");
    let list = db.list_accounts().expect("list");
    assert!(list.is_empty());
}

#[test]
fn account_exists_by_email_false_when_absent() {
    let db = test_db();
    assert!(!db.account_exists_by_email("missing@example.com").expect("check"));
}

#[test]
fn account_exists_by_email_true_after_insert() {
    let db = test_db();
    db.insert_account(&make_account("acc-chk", "chk@example.com"))
        .expect("insert");
    assert!(db.account_exists_by_email("chk@example.com").expect("check"));
}

// A server login is not unique to one address: two accounts on the same server
// can share it (and one mailbox can have several addresses behind one login).
// The address lives on the account row and the login in the IMAP settings
// mirror, so the two never collide.
#[test]
fn two_imap_accounts_can_share_a_login_username() {
    let db = test_db();
    let first = Account {
        provider: "imap".to_string(),
        ..make_account("imap-1", "alex@example.de")
    };
    let second = Account {
        provider: "imap".to_string(),
        ..make_account("imap-2", "sales@example.de")
    };
    db.insert_account(&first).expect("insert first");
    db.insert_account(&second).expect("insert second");

    let shared_login = ImapSettingsRow {
        imap_host: "imap.example.com".to_string(),
        imap_port: 993,
        imap_username: "alex".to_string(),
        smtp_host: "smtp.example.com".to_string(),
        smtp_port: 465,
        smtp_security: SmtpSecurity::Auto,
        smtp_auth: true,
    };
    db.upsert_imap_settings("imap-1", &shared_login)
        .expect("settings for first");
    db.upsert_imap_settings("imap-2", &shared_login)
        .expect("settings for second");

    let list = db.list_accounts().expect("list");
    assert_eq!(list.len(), 2, "both accounts must survive");
    let emails: Vec<&str> = list.iter().map(|a| a.email.as_str()).collect();
    assert!(emails.contains(&"alex@example.de"));
    assert!(emails.contains(&"sales@example.de"));

    for id in ["imap-1", "imap-2"] {
        let settings = db
            .get_imap_settings(id)
            .expect("get_imap_settings")
            .expect("settings row");
        assert_eq!(settings.imap_username, "alex", "each account keeps the shared login");
    }
}

#[test]
fn get_account_returns_correct_record() {
    let db = test_db();
    let acc = make_account("acc-get", "get@example.com");
    db.insert_account(&acc).expect("insert");
    let fetched = db.get_account("acc-get").expect("get").expect("Some");
    assert_eq!(fetched.email, "get@example.com");
    assert_eq!(fetched.provider, "gmail");
    assert!(fetched.enabled);
}

#[test]
fn get_account_missing_returns_none() {
    let db = test_db();
    let result = db.get_account("no-such-id").expect("get");
    assert!(result.is_none());
}

// ── preferences ────────────────────────────────────────────────────────────

#[test]
fn preference_missing_returns_none() {
    let db = test_db();
    let val = db.get_preference("no_such_key").expect("get");
    assert!(val.is_none());
}

#[test]
fn set_and_get_preference_roundtrips() {
    let db = test_db();
    db.set_preference("theme", "dark").expect("set");
    let val = db.get_preference("theme").expect("get").expect("Some");
    assert_eq!(val, "dark");
}

#[test]
fn set_preference_twice_keeps_last_value() {
    let db = test_db();
    db.set_preference("k", "first").expect("set 1");
    db.set_preference("k", "second").expect("set 2");
    let val = db.get_preference("k").expect("get").expect("Some");
    assert_eq!(val, "second");
}

#[test]
fn multiple_independent_preferences() {
    let db = test_db();
    db.set_preference("theme", "dark").expect("set theme");
    db.set_preference("locale", "en-US").expect("set locale");
    assert_eq!(db.get_preference("theme").unwrap().unwrap(), "dark");
    assert_eq!(db.get_preference("locale").unwrap().unwrap(), "en-US");
}

// ── lenses ─────────────────────────────────────────────────────────────────

#[test]
fn list_lenses_empty_db() {
    let db = test_db();
    assert!(db.list_lenses().expect("list").is_empty());
}

#[test]
fn create_lens_returns_correct_fields() {
    let db = test_db();
    let lens = db.create_lens(&make_lens_input("Invoice Tracker")).expect("create");
    assert_eq!(lens.name, "Invoice Tracker");
    assert!(!lens.id.is_empty());
    assert!(lens.is_enabled);
    assert_eq!(lens.schema.columns.len(), 1);
    assert_eq!(lens.schema.columns[0].key, "amount");
}

#[test]
fn create_and_list_lens() {
    let db = test_db();
    db.create_lens(&make_lens_input("Payments")).expect("create");
    let list = db.list_lenses().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Payments");
}

#[test]
fn get_lens_returns_full_record() {
    let db = test_db();
    let created = db.create_lens(&make_lens_input("Payment Lens")).expect("create");
    let fetched = db.get_lens(&created.id).expect("get");
    assert_eq!(fetched.id, created.id);
    assert_eq!(fetched.name, "Payment Lens");
    assert_eq!(fetched.schema.columns.len(), 1);
}

#[test]
fn delete_lens_removes_from_list() {
    let db = test_db();
    let lens = db.create_lens(&make_lens_input("Temp")).expect("create");
    db.delete_lens(&lens.id).expect("delete");
    assert!(db.list_lenses().expect("list").is_empty());
}

#[test]
fn multiple_lenses_all_returned() {
    let db = test_db();
    db.create_lens(&make_lens_input("Alpha")).expect("create 1");
    db.create_lens(&make_lens_input("Beta")).expect("create 2");
    db.create_lens(&make_lens_input("Gamma")).expect("create 3");
    let list = db.list_lenses().expect("list");
    assert_eq!(list.len(), 3);
    let names: Vec<&str> = list.iter().map(|l| l.name.as_str()).collect();
    assert!(names.contains(&"Alpha"));
    assert!(names.contains(&"Beta"));
    assert!(names.contains(&"Gamma"));
}

#[test]
fn lens_row_count_starts_at_zero() {
    let db = test_db();
    let lens = db.create_lens(&make_lens_input("Empty Lens")).expect("create");
    let summaries = db.list_lenses().expect("list");
    let summary = summaries.iter().find(|s| s.id == lens.id).expect("found");
    assert_eq!(summary.row_count, 0);
}

// ── emails ─────────────────────────────────────────────────────────────────

#[test]
fn insert_email_and_get_by_id() {
    let db = test_db();
    db.insert_account(&make_account("acc-1", "a@example.com"))
        .expect("account");
    let email = make_email("email-1", "acc-1", 1_000_000);
    db.insert_email(&email).expect("insert");
    let fetched = db.get_email_by_id("email-1").expect("get").expect("Some");
    assert_eq!(fetched.id, "email-1");
    assert_eq!(fetched.subject, "Subject email-1");
    assert_eq!(fetched.account_id, "acc-1");
    assert!(!fetched.is_read);
}

#[test]
fn get_email_by_id_missing_returns_none() {
    let db = test_db();
    assert!(db.get_email_by_id("nonexistent").expect("ok").is_none());
}

#[test]
fn get_emails_returns_correct_account_only() {
    let db = test_db();
    db.insert_account(&make_account("acc-A", "a@example.com"))
        .expect("acc-A");
    db.insert_account(&make_account("acc-B", "b@example.com"))
        .expect("acc-B");
    db.insert_email(&make_email("e-1", "acc-A", 1000)).expect("insert e-1");
    db.insert_email(&make_email("e-2", "acc-A", 900)).expect("insert e-2");
    db.insert_email(&make_email("e-3", "acc-B", 800)).expect("insert e-3");

    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-A"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .expect("get");
    assert_eq!(emails.len(), 2);
    let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"e-1") && ids.contains(&"e-2"));
    assert!(!ids.contains(&"e-3"));
}

#[test]
fn get_emails_empty_for_unknown_account() {
    let db = test_db();
    // No emails for "acc-other" — no account needed, just expect empty.
    let result = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-other"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .expect("get");
    assert!(result.is_empty());
}

#[test]
fn get_emails_respects_limit() {
    let db = test_db();
    db.insert_account(&make_account("acc-lim", "lim@example.com"))
        .expect("account");
    for i in 0..10_i64 {
        db.insert_email(&make_email(&format!("e-{i}"), "acc-lim", (10 - i) * 100))
            .expect("insert");
    }
    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-lim"),
            3,
            0,
            None,
            None,
            None,
            false,
        )
        .expect("get");
    assert_eq!(emails.len(), 3);
}

#[test]
fn get_emails_ordered_newest_first() {
    let db = test_db();
    db.insert_account(&make_account("acc-ord", "ord@example.com"))
        .expect("account");
    db.insert_email(&make_email("e-old", "acc-ord", 1000))
        .expect("insert old");
    db.insert_email(&make_email("e-new", "acc-ord", 9000))
        .expect("insert new");
    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-ord"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .expect("get");
    assert_eq!(emails.len(), 2);
    assert_eq!(emails[0].id, "e-new", "newest first");
    assert_eq!(emails[1].id, "e-old");
}

#[test]
fn insert_email_replaces_on_conflict() {
    let db = test_db();
    db.insert_account(&make_account("acc-dup", "dup@example.com"))
        .expect("account");
    let mut email = make_email("e-dup", "acc-dup", 1000);
    db.insert_email(&email).expect("insert first");
    email.subject = "Updated Subject".to_string();
    db.insert_email(&email).expect("insert again (replace)");

    let fetched = db.get_email_by_id("e-dup").expect("get").expect("Some");
    assert_eq!(fetched.subject, "Updated Subject");
}

// ── sync status ────────────────────────────────────────────────────────────

#[test]
fn sync_status_defaults_to_idle() {
    let db = test_db();
    let status = db.get_sync_status("acc-new").expect("get");
    assert_eq!(status.status, "idle");
    assert!(status.last_sync_at.is_none());
    assert!(status.error.is_none());
}

#[test]
fn upsert_sync_status_persists() {
    let db = test_db();
    db.insert_account(&make_account("acc-s", "s@example.com"))
        .expect("account");
    db.upsert_sync_status("acc-s", "syncing", None, None).expect("upsert");
    let s = db.get_sync_status("acc-s").expect("get");
    assert_eq!(s.status, "syncing");
    assert_eq!(s.account_id, "acc-s");
}

#[test]
fn sync_status_error_message_stored() {
    let db = test_db();
    db.insert_account(&make_account("acc-err", "err@example.com"))
        .expect("account");
    db.upsert_sync_status("acc-err", "error", None, Some("auth failed"))
        .expect("upsert");
    let s = db.get_sync_status("acc-err").expect("get");
    assert_eq!(s.status, "error");
    assert_eq!(s.error.as_deref(), Some("auth failed"));
}

#[test]
fn sync_status_transition_idle_to_syncing_to_idle() {
    let db = test_db();
    db.insert_account(&make_account("acc-t", "t@example.com"))
        .expect("account");
    let ts = 1_700_000_000_i64;
    db.upsert_sync_status("acc-t", "syncing", None, None).expect("syncing");
    db.upsert_sync_status("acc-t", "idle", Some(ts), None).expect("idle");
    let s = db.get_sync_status("acc-t").expect("get");
    assert_eq!(s.status, "idle");
    assert_eq!(s.last_sync_at, Some(ts));
    assert!(s.error.is_none());
}

// ── background task dispatcher ─────────────────────────────────────────────

#[tokio::test]
async fn fake_dispatcher_starts_empty() {
    let d = FakeDispatcher::new();
    assert!(d.recorded().is_empty());
}

#[tokio::test]
async fn fake_dispatcher_records_task_without_running_future() {
    let d = FakeDispatcher::new();

    d.dispatch(
        BackgroundTask::GenerateDraft {
            email_id: "e-draft".into(),
            request_id: "r-1".into(),
        },
        Box::new(|| Box::pin(async { panic!("must not run") })),
    )
    .await;

    let recorded = d.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0],
        BackgroundTask::GenerateDraft {
            email_id: "e-draft".into(),
            request_id: "r-1".into()
        }
    );
}

#[tokio::test]
async fn fake_dispatcher_preserves_order() {
    let d = FakeDispatcher::new();

    d.dispatch(
        BackgroundTask::ClassifyEmails {
            account_id: "acc-1".into(),
            request_id: "r1".into(),
        },
        Box::new(|| Box::pin(async {})),
    )
    .await;

    d.dispatch(
        BackgroundTask::RunLens { lens_id: 3, run_id: 7 },
        Box::new(|| Box::pin(async {})),
    )
    .await;

    d.dispatch(
        BackgroundTask::SyncAccount {
            account_id: "acc-2".into(),
            request_id: "r3".into(),
        },
        Box::new(|| Box::pin(async {})),
    )
    .await;

    let recorded = d.recorded();
    assert_eq!(recorded.len(), 3);
    assert!(matches!(recorded[0], BackgroundTask::ClassifyEmails { .. }));
    assert!(matches!(recorded[1], BackgroundTask::RunLens { lens_id: 3, run_id: 7 }));
    assert!(matches!(recorded[2], BackgroundTask::SyncAccount { .. }));
}

#[tokio::test]
async fn fake_dispatcher_recorded_returns_clone_not_drain() {
    let d = FakeDispatcher::new();
    d.dispatch(
        BackgroundTask::DownloadModel {
            model_id: "gemma-2b".into(),
        },
        Box::new(|| Box::pin(async {})),
    )
    .await;

    // Calling recorded() twice must return the same content both times.
    let first = d.recorded();
    let second = d.recorded();
    assert_eq!(first, second);
}

// ── lens run lifecycle ──────────────────────────────────────────────────────

#[test]
fn lens_run_insert_and_finish() {
    use emailops_lib::models::lens::LensRunKind;

    let db = test_db();
    let lens = db.create_lens(&make_lens_input("Run Test")).expect("create");

    let run_id = db
        .insert_lens_run(&lens.id, LensRunKind::Backfill, 42)
        .expect("insert_run");
    assert!(!run_id.is_empty());

    // LensRunProgress = (run_id, kind, processed, total, succeeded, failed)
    let run = db.current_lens_run(&lens.id).expect("current_run").expect("Some");
    assert_eq!(run.0, run_id); // run_id matches
    assert_eq!(run.1, "backfill"); // kind
    assert_eq!(run.3, 42); // total stored at insert time

    db.finish_lens_run(&run_id, "succeeded", None).expect("finish");
    // Finished run is no longer "running" — current_lens_run returns None.
    assert!(db.current_lens_run(&lens.id).expect("after finish").is_none());
}

#[test]
fn orphan_lens_run_reset() {
    use emailops_lib::models::lens::LensRunKind;

    let db = test_db();
    let lens = db.create_lens(&make_lens_input("Orphan Test")).expect("create");
    let _run_id = db
        .insert_lens_run(&lens.id, LensRunKind::Incremental, 0)
        .expect("insert");

    // reset_orphan_lens_runs marks every in-progress run as failed.
    let count = db.reset_orphan_lens_runs().expect("reset_orphans");
    assert_eq!(count, 1, "exactly one running run should have been reset");

    // After reset there is no in-progress run.
    assert!(db.current_lens_run(&lens.id).expect("current").is_none());
}

// ── helpers for new test sections ──────────────────────────────────────────

fn make_draft(account_id: &str) -> SaveDraftRequest {
    SaveDraftRequest {
        id: None,
        email_id: None,
        account_id: account_id.to_string(),
        to_addresses: vec!["recipient@example.com".to_string()],
        cc_addresses: Vec::new(),
        bcc_addresses: Vec::new(),
        subject: "Draft Subject".to_string(),
        body: "Draft body text.".to_string(),
        body_html: None,
        provider_draft_id: None,
        attachments: None,
    }
}

fn make_draft_with_id(id: &str, account_id: &str) -> SaveDraftRequest {
    SaveDraftRequest {
        id: Some(id.to_string()),
        ..make_draft(account_id)
    }
}

/// Email with configurable sender_email and mailbox for mailbox-view tests.
fn make_email_with(id: &str, account_id: &str, timestamp: i64, sender_email: &str, mailbox: &str) -> Email {
    Email {
        id: id.to_string(),
        account_id: account_id.to_string(),
        thread_id: format!("thread-{id}"),
        message_id: None,
        references: None,
        subject: format!("Subject {id}"),
        sender: "Test Sender".to_string(),
        sender_email: sender_email.to_string(),
        recipients: vec!["recipient@example.com".to_string()],
        cc: vec![],
        body: format!("Body of email {id}"),
        snippet: format!("Snippet {id}"),
        timestamp,
        is_read: false,
        triage_status: None,
        category: "primary".to_string(),
        mailbox: mailbox.to_string(),
        is_sent: mailbox == "sent",
        is_starred: false,
        size_bytes: None,
        has_attachments: None,
        headers: None,
    }
}

// ── P0: draft lifecycle ────────────────────────────────────────────────────

#[test]
fn save_draft_creates_with_status_draft() {
    let db = test_db();
    db.insert_account(&make_account("acc-d", "d@example.com")).unwrap();
    let draft = db.save_draft(&make_draft("acc-d")).unwrap();
    assert_eq!(draft.status, "draft");
    assert!(!draft.id.is_empty());
    assert_eq!(draft.account_id, "acc-d");
}

#[test]
fn save_draft_roundtrips_fields() {
    let db = test_db();
    db.insert_account(&make_account("acc-d", "d@example.com")).unwrap();
    let req = SaveDraftRequest {
        id: None,
        email_id: None,
        account_id: "acc-d".to_string(),
        to_addresses: vec!["a@x.com".to_string(), "b@y.com".to_string()],
        cc_addresses: Vec::new(),
        bcc_addresses: Vec::new(),
        subject: "Hello".to_string(),
        body: "World".to_string(),
        body_html: None,
        provider_draft_id: None,
        attachments: None,
    };
    let draft = db.save_draft(&req).unwrap();
    assert_eq!(draft.subject, "Hello");
    assert_eq!(draft.body, "World");
    assert_eq!(draft.to_addresses, vec!["a@x.com", "b@y.com"]);
    assert!(!draft.ai_generated);
}

#[test]
fn save_draft_update_by_id_changes_body() {
    let db = test_db();
    db.insert_account(&make_account("acc-d", "d@example.com")).unwrap();
    let created = db.save_draft(&make_draft_with_id("draft-1", "acc-d")).unwrap();
    assert_eq!(created.body, "Draft body text.");

    let updated = db
        .save_draft(&SaveDraftRequest {
            id: Some("draft-1".to_string()),
            body: "Updated body".to_string(),
            ..make_draft("acc-d")
        })
        .unwrap();
    assert_eq!(updated.id, "draft-1");
    assert_eq!(updated.body, "Updated body");
}

#[test]
fn save_draft_preserves_created_at_on_update() {
    let db = test_db();
    db.insert_account(&make_account("acc-d", "d@example.com")).unwrap();
    let created = db.save_draft(&make_draft_with_id("draft-2", "acc-d")).unwrap();
    let original_created_at = created.created_at;

    let updated = db
        .save_draft(&SaveDraftRequest {
            id: Some("draft-2".to_string()),
            body: "Changed".to_string(),
            ..make_draft("acc-d")
        })
        .unwrap();
    assert_eq!(
        updated.created_at, original_created_at,
        "created_at must not change on update"
    );
}

#[test]
fn save_draft_with_multiple_recipients_roundtrips() {
    let db = test_db();
    db.insert_account(&make_account("acc-d", "d@example.com")).unwrap();
    let req = SaveDraftRequest {
        id: None,
        email_id: None,
        account_id: "acc-d".to_string(),
        to_addresses: vec!["x@a.com".to_string(), "y@b.com".to_string(), "z@c.com".to_string()],
        cc_addresses: Vec::new(),
        bcc_addresses: Vec::new(),
        subject: "Multi-recipient".to_string(),
        body: "body".to_string(),
        body_html: None,
        provider_draft_id: None,
        attachments: None,
    };
    let draft = db.save_draft(&req).unwrap();
    assert_eq!(draft.to_addresses.len(), 3);
    assert!(draft.to_addresses.contains(&"y@b.com".to_string()));
}

#[test]
fn list_drafts_empty_when_no_drafts() {
    let db = test_db();
    db.insert_account(&make_account("acc-d", "d@example.com")).unwrap();
    let drafts = db.list_drafts("acc-d").unwrap();
    assert!(drafts.is_empty());
}

#[test]
fn list_drafts_scoped_to_account() {
    let db = test_db();
    db.insert_account(&make_account("acc-1", "a1@example.com")).unwrap();
    db.insert_account(&make_account("acc-2", "a2@example.com")).unwrap();
    db.save_draft(&make_draft("acc-1")).unwrap();
    db.save_draft(&make_draft("acc-2")).unwrap();

    let acc1_drafts = db.list_drafts("acc-1").unwrap();
    let acc2_drafts = db.list_drafts("acc-2").unwrap();
    assert_eq!(acc1_drafts.len(), 1);
    assert_eq!(acc2_drafts.len(), 1);
    assert_eq!(acc1_drafts[0].account_id, "acc-1");
    assert_eq!(acc2_drafts[0].account_id, "acc-2");
}

#[test]
fn delete_draft_removes_from_list() {
    let db = test_db();
    db.insert_account(&make_account("acc-d", "d@example.com")).unwrap();
    let d1 = db.save_draft(&make_draft("acc-d")).unwrap();
    let d2 = db.save_draft(&make_draft("acc-d")).unwrap();
    assert_eq!(db.list_drafts("acc-d").unwrap().len(), 2);

    db.delete_draft(&d1.id, "acc-d").unwrap();
    let remaining = db.list_drafts("acc-d").unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, d2.id);
}

#[test]
fn delete_draft_wrong_account_does_not_delete() {
    let db = test_db();
    db.insert_account(&make_account("acc-owner", "owner@example.com"))
        .unwrap();
    db.insert_account(&make_account("acc-other", "other@example.com"))
        .unwrap();
    let draft = db.save_draft(&make_draft_with_id("d-owned", "acc-owner")).unwrap();

    // Deleting with a different account_id must be a no-op
    db.delete_draft(&draft.id, "acc-other").unwrap();
    let remaining = db.list_drafts("acc-owner").unwrap();
    assert_eq!(
        remaining.len(),
        1,
        "draft must still exist after wrong-account delete attempt"
    );
}

// ── Drafts edited on two devices ───────────────────────────────────────────
//
// The rule under test: a local draft with edits the provider has not received
// is never pruned or overwritten. It wins a conflict and is pushed; if its
// provider copy is gone it is created again.

fn compose_input(account_id: &str, draft_id: Option<&str>, subject: &str, body: &str) -> ComposeInput {
    ComposeInput {
        draft_id: draft_id.map(String::from),
        account_id: account_id.to_string(),
        email_id: None,
        to: vec!["recipient@example.com".to_string()],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: subject.to_string(),
        body: body.to_string(),
        body_html: None,
        attachments: None,
    }
}

fn draft_account(db: &Database) -> Account {
    let account = make_account("acc-d", "d@example.com");
    db.insert_account(&account).unwrap();
    account
}

#[tokio::test]
async fn saving_a_draft_deleted_upstream_recreates_it_instead_of_failing() {
    let db = test_db();
    let account = draft_account(&db);
    let provider = FakeEmailProvider::new("d@example.com", "D");
    let draft = compose_draft(
        &db,
        &account,
        compose_input("acc-d", None, "Plan", "v1"),
        Some(&provider),
    )
    .await
    .unwrap();
    let stale_id = draft.provider_draft_id.clone().expect("pushed");

    // Another device sends or deletes the draft.
    provider.delete_draft(&stale_id).await.unwrap();

    let saved = compose_draft(
        &db,
        &account,
        compose_input("acc-d", Some(&draft.id), "Plan", "v2"),
        Some(&provider),
    )
    .await
    .expect("a save must not fail because the provider copy is gone");

    let upstream = provider.provider_drafts();
    assert_eq!(upstream.len(), 1, "re-created upstream");
    assert_eq!(upstream[0].body, "v2");
    assert_ne!(
        saved.provider_draft_id.as_deref(),
        Some(stale_id.as_str()),
        "stale id dropped"
    );
    assert_eq!(
        saved.provider_draft_id.as_deref(),
        Some(upstream[0].provider_draft_id.as_str())
    );
}

#[tokio::test]
async fn unpushed_edits_survive_an_upstream_delete_and_are_recreated_on_sync() {
    let db = test_db();
    let account = draft_account(&db);
    let provider = FakeEmailProvider::new("d@example.com", "D");
    let draft = compose_draft(
        &db,
        &account,
        compose_input("acc-d", None, "Plan", "v1"),
        Some(&provider),
    )
    .await
    .unwrap();
    let stale_id = draft.provider_draft_id.clone().expect("pushed");

    // Edited offline here while another device deletes the provider copy.
    compose_draft(
        &db,
        &account,
        compose_input("acc-d", Some(&draft.id), "Plan", "v2 offline"),
        None,
    )
    .await
    .unwrap();
    provider.delete_draft(&stale_id).await.unwrap();

    pull_provider_drafts(&db, &account, &provider).await.unwrap();

    let local = db
        .get_draft(&draft.id)
        .unwrap()
        .expect("the local draft must not be pruned");
    assert_eq!(local.body, "v2 offline");
    let upstream = provider.provider_drafts();
    assert_eq!(upstream.len(), 1, "re-created upstream");
    assert_eq!(upstream[0].body, "v2 offline");
    assert_eq!(
        local.provider_draft_id.as_deref(),
        Some(upstream[0].provider_draft_id.as_str())
    );
    assert_ne!(local.provider_draft_id.as_deref(), Some(stale_id.as_str()));
    assert_eq!(db.list_drafts("acc-d").unwrap().len(), 1, "no duplicate local row");
}

#[tokio::test]
async fn a_draft_saved_offline_is_pushed_on_the_next_sync() {
    let db = test_db();
    let account = draft_account(&db);
    let provider = FakeEmailProvider::new("d@example.com", "D");
    let draft = compose_draft(
        &db,
        &account,
        compose_input("acc-d", None, "Offline", "written on a plane"),
        None,
    )
    .await
    .unwrap();
    assert!(draft.provider_draft_id.is_none());

    pull_provider_drafts(&db, &account, &provider).await.unwrap();

    let upstream = provider.provider_drafts();
    assert_eq!(upstream.len(), 1, "pushed by the sync");
    assert_eq!(upstream[0].body, "written on a plane");
    let drafts = db.list_drafts("acc-d").unwrap();
    assert_eq!(drafts.len(), 1, "linked in place, not imported as a second draft");
    assert_eq!(drafts[0].id, draft.id);
    assert_eq!(
        drafts[0].provider_draft_id.as_deref(),
        Some(upstream[0].provider_draft_id.as_str())
    );

    // Once pushed it is clean: later syncs must not push it again.
    pull_provider_drafts(&db, &account, &provider).await.unwrap();
    let token = provider.provider_drafts()[0].provider_message_id.clone();
    pull_provider_drafts(&db, &account, &provider).await.unwrap();
    assert_eq!(
        provider.provider_drafts()[0].provider_message_id,
        token,
        "no repeat push"
    );
    assert_eq!(db.list_drafts("acc-d").unwrap().len(), 1);
}

#[tokio::test]
async fn a_save_the_provider_refused_is_pushed_on_the_next_sync() {
    let db = test_db();
    let account = draft_account(&db);
    let provider = FakeEmailProvider::new("d@example.com", "D");
    let draft = compose_draft(
        &db,
        &account,
        compose_input("acc-d", None, "Plan", "v1"),
        Some(&provider),
    )
    .await
    .unwrap();

    provider.fail_draft_writes(Some("backend unavailable"));
    let refused = compose_draft(
        &db,
        &account,
        compose_input("acc-d", Some(&draft.id), "Plan", "v2"),
        Some(&provider),
    )
    .await;
    assert!(refused.is_err(), "the failed push is reported");
    assert_eq!(
        db.get_draft(&draft.id).unwrap().unwrap().body,
        "v2",
        "saved locally anyway"
    );

    provider.fail_draft_writes(None);
    pull_provider_drafts(&db, &account, &provider).await.unwrap();

    assert_eq!(
        db.get_draft(&draft.id).unwrap().unwrap().body,
        "v2",
        "not overwritten by the pull"
    );
    assert_eq!(provider.provider_drafts()[0].body, "v2", "pushed by the sync");
}

#[tokio::test]
async fn when_both_sides_edited_a_draft_the_local_one_wins_and_is_pushed() {
    let db = test_db();
    let account = draft_account(&db);
    let provider = FakeEmailProvider::new("d@example.com", "D");
    let draft = compose_draft(
        &db,
        &account,
        compose_input("acc-d", None, "Plan", "v1"),
        Some(&provider),
    )
    .await
    .unwrap();
    let provider_id = draft.provider_draft_id.clone().expect("pushed");
    pull_provider_drafts(&db, &account, &provider).await.unwrap();

    // Edited on another device...
    provider.add_provider_draft(emailops_lib::models::ProviderDraft {
        provider_draft_id: provider_id.clone(),
        to_addresses: vec!["recipient@example.com".to_string()],
        cc_addresses: Vec::new(),
        bcc_addresses: Vec::new(),
        subject: "Plan".to_string(),
        body: "edited elsewhere".to_string(),
        body_html: None,
        updated_at: Some(1_700_000_500),
        provider_message_id: Some("msg-elsewhere".to_string()),
        in_reply_to: None,
        attachments: Vec::new(),
    });
    // ...and offline here.
    compose_draft(
        &db,
        &account,
        compose_input("acc-d", Some(&draft.id), "Plan", "edited here"),
        None,
    )
    .await
    .unwrap();

    pull_provider_drafts(&db, &account, &provider).await.unwrap();

    assert_eq!(db.get_draft(&draft.id).unwrap().unwrap().body, "edited here");
    let upstream = provider.provider_drafts();
    assert_eq!(upstream.len(), 1, "same provider draft, updated in place");
    assert_eq!(upstream[0].provider_draft_id, provider_id);
    assert_eq!(upstream[0].body, "edited here");
}

#[tokio::test]
async fn a_clean_draft_deleted_upstream_is_pruned() {
    let db = test_db();
    let account = draft_account(&db);
    let provider = FakeEmailProvider::new("d@example.com", "D");
    let draft = compose_draft(
        &db,
        &account,
        compose_input("acc-d", None, "Plan", "v1"),
        Some(&provider),
    )
    .await
    .unwrap();
    let provider_id = draft.provider_draft_id.clone().expect("pushed");

    provider.delete_draft(&provider_id).await.unwrap();
    pull_provider_drafts(&db, &account, &provider).await.unwrap();

    assert!(
        db.get_draft(&draft.id).unwrap().is_none(),
        "nothing unpushed to protect"
    );
    assert!(
        provider.provider_drafts().is_empty(),
        "and it is not resurrected upstream"
    );
}

#[tokio::test]
async fn a_clean_draft_edited_upstream_is_pulled() {
    let db = test_db();
    let account = draft_account(&db);
    let provider = FakeEmailProvider::new("d@example.com", "D");
    let draft = compose_draft(
        &db,
        &account,
        compose_input("acc-d", None, "Plan", "v1"),
        Some(&provider),
    )
    .await
    .unwrap();
    provider.add_provider_draft(emailops_lib::models::ProviderDraft {
        provider_draft_id: draft.provider_draft_id.clone().expect("pushed"),
        to_addresses: vec!["recipient@example.com".to_string()],
        cc_addresses: Vec::new(),
        bcc_addresses: Vec::new(),
        subject: "Plan".to_string(),
        body: "edited elsewhere".to_string(),
        body_html: None,
        updated_at: Some(1_700_000_500),
        provider_message_id: Some("msg-elsewhere".to_string()),
        in_reply_to: None,
        attachments: Vec::new(),
    });

    pull_provider_drafts(&db, &account, &provider).await.unwrap();

    assert_eq!(db.get_draft(&draft.id).unwrap().unwrap().body, "edited elsewhere");
}

// ── P0: send contract via FakeEmailProvider ────────────────────────────────
//
// The service functions `send_reply` / `send_new_email` in
// `services/emails/send.rs` require a Tauri `AppHandle` (via `emit_progress`
// in `events.rs`). Until `emit_progress` is refactored to use the Logger seam,
// those functions cannot be called from integration tests. These tests verify
// the provider seam contract — the surface that the service layer calls into.

#[tokio::test]
async fn fake_provider_send_reply_records_all_fields() {
    use emailops_lib::sync::provider::EmailBody;
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider
        .send_reply(
            "me@example.com",
            None,
            &["them@example.com".to_string()],
            &["cc@example.com".to_string()],
            &[],
            &emailops_lib::sync::provider::ReplyTarget {
                provider_message_id: "provider-item-id",
                thread_id: "thread-xyz",
                message_id: Some("orig-msg-id"),
                references: Some("<root@example.com>"),
            },
            "Re: Hello",
            &EmailBody::plain("reply body"),
            &[],
        )
        .await
        .unwrap();

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    let msg = &sent[0];
    assert_eq!(msg.from_email, "me@example.com");
    assert_eq!(msg.to_emails, vec!["them@example.com"]);
    assert_eq!(msg.cc_emails, vec!["cc@example.com"]);
    assert_eq!(msg.thread_id.as_deref(), Some("thread-xyz"));
    assert_eq!(msg.original_message_id.as_deref(), Some("orig-msg-id"));
    assert_eq!(msg.original_references.as_deref(), Some("<root@example.com>"));
    assert_eq!(msg.provider_message_id.as_deref(), Some("provider-item-id"));
    assert_eq!(msg.subject, "Re: Hello");
    assert_eq!(msg.body.text, "reply body");
    assert!(msg.body.html.is_none());
}

/// Regression: a reply must hand the provider the parent's whole `References`
/// chain, so the outgoing message continues the thread.
///
/// Sending only the parent's Message-ID makes every reply declare itself a new
/// thread root — and the break is contagious, because the recipient's client
/// builds its next reply's chain from ours. The reported symptom was one
/// conversation showing up as separate rows, splitting into pairs of messages.
#[tokio::test]
async fn a_reply_hands_the_provider_the_parents_reference_chain() {
    use emailops_lib::sync::provider::EmailBody;
    let db = test_db();
    db.insert_account(&make_account("acc-ref", "me@example.com")).unwrap();

    let mut parent = make_email_with("parent", "acc-ref", 1_700_000_000, "them@example.com", "inbox");
    parent.message_id = Some("<parent@example.com>".to_string());
    parent.references = Some("<root@example.com> <middle@example.com>".to_string());
    db.insert_email(&parent).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "parent",
        &EmailBody::plain("ok"),
        None,
        None,
        None,
        Vec::new(),
        None,
        Vec::new(),
        &provider,
    )
    .await
    .unwrap();

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].original_references.as_deref(),
        Some("<root@example.com> <middle@example.com>"),
        "the parent's chain must reach the provider, not just its Message-ID"
    );
    assert_eq!(sent[0].original_message_id.as_deref(), Some("<parent@example.com>"));
}

/// Regression: Graph's `/me/messages/{id}/reply` addresses the parent by item
/// id, so that — not `internetMessageId` — is what a provider must receive.
///
/// The service used to hand over `email.message_id` (`<abc@host>`) for every
/// provider. Outlook put it straight into the URL path, addressing a resource
/// that does not exist; and because `internetMessageId` is `NULL` on many rows,
/// the same path also rejected perfectly replyable messages before reaching the
/// network.
#[tokio::test]
async fn a_reply_addresses_the_parent_by_its_provider_id() {
    use emailops_lib::sync::provider::EmailBody;
    let db = test_db();
    db.insert_account(&make_account("acc-pid", "me@example.com")).unwrap();

    let mut parent = make_email_with("AQMkAD-item-id", "acc-pid", 1_700_000_000, "them@example.com", "inbox");
    parent.message_id = None; // exactly the case that used to hard-error
    db.insert_email(&parent).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "AQMkAD-item-id",
        &EmailBody::plain("ok"),
        None,
        None,
        None,
        Vec::new(),
        None,
        Vec::new(),
        &provider,
    )
    .await
    .unwrap();

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].provider_message_id.as_deref(),
        Some("AQMkAD-item-id"),
        "the provider must be handed the id it addresses the parent by"
    );
}

/// Regression: replying from an account other than the one that received the
/// parent failed with "not found".
///
/// The parent's provider id and thread id belong to the receiving mailbox;
/// handed to the sending account's provider they addressed nothing (Gmail
/// `threadId` and Graph `/messages/{id}/reply` both 404). Only the RFC
/// headers, which are global, may cross accounts.
#[tokio::test]
async fn a_reply_from_another_account_hands_over_only_the_rfc_headers() {
    use emailops_lib::sync::provider::EmailBody;
    let db = test_db();
    db.insert_account(&make_account("acc-recv", "received@example.com"))
        .unwrap();
    db.insert_account(&make_account("acc-send", "sender@example.com"))
        .unwrap();

    let mut parent = make_email_with("recv-item-id", "acc-recv", 1_700_000_000, "them@example.com", "inbox");
    parent.thread_id = "recv-thread".to_string();
    parent.message_id = Some("<parent@example.com>".to_string());
    parent.references = Some("<root@example.com>".to_string());
    db.insert_email(&parent).unwrap();

    let provider = FakeEmailProvider::new("sender@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "recv-item-id",
        &EmailBody::plain("ok"),
        Some("acc-send"),
        None,
        None,
        Vec::new(),
        None,
        Vec::new(),
        &provider,
    )
    .await
    .unwrap();

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].from_email, "sender@example.com");
    assert_eq!(sent[0].provider_message_id.as_deref(), Some(""));
    assert_eq!(sent[0].thread_id.as_deref(), Some(""));
    assert_eq!(sent[0].original_message_id.as_deref(), Some("<parent@example.com>"));
    assert_eq!(sent[0].original_references.as_deref(), Some("<root@example.com>"));
}

/// Regression: every provider's replies get the `Re:` prefix.
///
/// Gmail normalized the subject inside its own send path and IMAP did not, so
/// the same reply went out as "Re: x" or bare "x" purely depending on which
/// account sent it.
#[tokio::test]
async fn a_reply_subject_is_prefixed_regardless_of_provider() {
    use emailops_lib::sync::provider::EmailBody;
    let db = test_db();
    db.insert_account(&make_account("acc-subj", "me@example.com")).unwrap();

    let mut parent = make_email_with("parent-subj", "acc-subj", 1_700_000_000, "them@example.com", "inbox");
    parent.subject = "Quarterly numbers".to_string();
    db.insert_email(&parent).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "parent-subj",
        &EmailBody::plain("ok"),
        None,
        None,
        None,
        Vec::new(),
        None,
        Vec::new(),
        &provider,
    )
    .await
    .unwrap();

    assert_eq!(provider.sent()[0].subject, "Re: Quarterly numbers");
}

/// An already-prefixed subject must not collect a second `Re:`.
#[tokio::test]
async fn a_reply_subject_is_not_prefixed_twice() {
    use emailops_lib::sync::provider::EmailBody;
    let db = test_db();
    db.insert_account(&make_account("acc-subj2", "me@example.com")).unwrap();

    let mut parent = make_email_with("parent-subj2", "acc-subj2", 1_700_000_000, "them@example.com", "inbox");
    parent.subject = "Re: Quarterly numbers".to_string();
    db.insert_email(&parent).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "parent-subj2",
        &EmailBody::plain("ok"),
        None,
        None,
        None,
        Vec::new(),
        None,
        Vec::new(),
        &provider,
    )
    .await
    .unwrap();

    assert_eq!(provider.sent()[0].subject, "Re: Quarterly numbers");
}

/// Regression: a draft started from a message must be *sent* as a reply.
///
/// `send_draft` routed every draft through the new-message path and never read
/// `draft.email_id`, so a reply saved as a draft shipped with no In-Reply-To,
/// no References and no Gmail `threadId` at all — a guaranteed new thread,
/// worse than the partial break a directly-sent reply had.
#[tokio::test]
async fn a_drafted_reply_is_sent_as_a_reply() {
    let db = test_db();
    let account = make_account("acc-draft", "me@example.com");
    db.insert_account(&account).unwrap();

    let mut parent = make_email_with("parent-draft", "acc-draft", 1_700_000_000, "them@example.com", "inbox");
    parent.message_id = Some("<parent@example.com>".to_string());
    parent.references = Some("<root@example.com>".to_string());
    parent.thread_id = "thread-draft".to_string();
    db.insert_email(&parent).unwrap();

    let draft = db
        .save_draft(&emailops_lib::models::SaveDraftRequest {
            id: None,
            email_id: Some("parent-draft".to_string()),
            account_id: "acc-draft".to_string(),
            to_addresses: vec!["them@example.com".to_string()],
            cc_addresses: Vec::new(),
            bcc_addresses: Vec::new(),
            subject: "Re: Quarterly numbers".to_string(),
            body: "sending later".to_string(),
            body_html: None,
            provider_draft_id: None,
            attachments: None,
        })
        .unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_draft(&db, &account, &draft.id, &provider)
        .await
        .unwrap();

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    let msg = &sent[0];
    assert_eq!(
        msg.original_message_id.as_deref(),
        Some("<parent@example.com>"),
        "a drafted reply must carry In-Reply-To"
    );
    assert_eq!(
        msg.original_references.as_deref(),
        Some("<root@example.com>"),
        "a drafted reply must continue the parent's chain"
    );
    assert_eq!(msg.thread_id.as_deref(), Some("thread-draft"));
    assert_eq!(msg.provider_message_id.as_deref(), Some("parent-draft"));
}

/// A drafted reply keeps the subject the user typed.
///
/// Routing the draft through the reply path must not silently swap in the
/// parent's subject — `drafts.subject` is editable in the composer.
#[tokio::test]
async fn a_drafted_reply_keeps_its_own_subject() {
    let db = test_db();
    let account = make_account("acc-subj3", "me@example.com");
    db.insert_account(&account).unwrap();

    let mut parent = make_email_with("parent-subj3", "acc-subj3", 1_700_000_000, "them@example.com", "inbox");
    parent.subject = "Original subject".to_string();
    db.insert_email(&parent).unwrap();

    let draft = db
        .save_draft(&emailops_lib::models::SaveDraftRequest {
            id: None,
            email_id: Some("parent-subj3".to_string()),
            account_id: "acc-subj3".to_string(),
            to_addresses: vec!["them@example.com".to_string()],
            cc_addresses: Vec::new(),
            bcc_addresses: Vec::new(),
            subject: "Edited by the user".to_string(),
            body: "body".to_string(),
            body_html: None,
            provider_draft_id: None,
            attachments: None,
        })
        .unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_draft(&db, &account, &draft.id, &provider)
        .await
        .unwrap();

    assert_eq!(provider.sent()[0].subject, "Re: Edited by the user");
}

/// The chain has to survive a round trip through SQLite, not just live on the
/// struct: it was parsed on ingest and dropped before V023, which is why there
/// was nothing to carry forward.
#[test]
fn a_stored_email_keeps_its_reference_chain() {
    let db = test_db();
    db.insert_account(&make_account("acc-rt", "me@example.com")).unwrap();

    let mut email = make_email_with("round-trip", "acc-rt", 1_700_000_000, "them@example.com", "inbox");
    email.references = Some("<root@example.com> <middle@example.com>".to_string());
    db.insert_email(&email).unwrap();

    let stored = db.get_email("round-trip").unwrap().expect("email must be stored");
    assert_eq!(
        stored.references.as_deref(),
        Some("<root@example.com> <middle@example.com>")
    );
}

#[tokio::test]
async fn fake_provider_send_new_email_records_attachments() {
    use emailops_lib::sync::provider::EmailBody;
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    let attach = EmailAttachment {
        filename: "report.pdf".to_string(),
        mime_type: "application/pdf".to_string(),
        data: "base64data".to_string(),
        content_id: None,
        is_inline: false,
    };
    provider
        .send_new_email(
            "me@example.com",
            None,
            &["x@y.com".to_string()],
            &[],
            &[],
            "Report",
            &EmailBody::plain("see attached"),
            &[attach],
        )
        .await
        .unwrap();

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].thread_id.is_none(), "new email must not have a thread_id");
    assert_eq!(sent[0].attachments.len(), 1);
    assert_eq!(sent[0].attachments[0].filename, "report.pdf");
}

// ── P1: account CRUD cascade ───────────────────────────────────────────────

#[test]
fn delete_account_cascades_emails() {
    let db = test_db();
    db.insert_account(&make_account("acc-c", "c@example.com")).unwrap();
    db.insert_email(&make_email("e-c1", "acc-c", 1000)).unwrap();
    db.insert_email(&make_email("e-c2", "acc-c", 2000)).unwrap();

    db.delete_account("acc-c").unwrap();

    // Emails must be gone (get_email uses a reader and includes soft-deleted rows)
    assert!(db.get_email("e-c1").unwrap().is_none());
    assert!(db.get_email("e-c2").unwrap().is_none());
}

#[test]
fn delete_account_cascades_sync_state() {
    let db = test_db();
    db.insert_account(&make_account("acc-c", "c@example.com")).unwrap();
    db.upsert_sync_status("acc-c", "syncing", None, None).unwrap();

    db.delete_account("acc-c").unwrap();

    // Sync status after deletion should default to idle (no stored row)
    let status = db.get_sync_status("acc-c").unwrap();
    assert_eq!(
        status.status, "idle",
        "sync_state row must be gone after account deletion"
    );
    assert!(status.last_sync_at.is_none());
}

#[test]
fn delete_account_cascades_drafts() {
    let db = test_db();
    db.insert_account(&make_account("acc-c", "c@example.com")).unwrap();
    db.save_draft(&make_draft_with_id("draft-c", "acc-c")).unwrap();

    db.delete_account("acc-c").unwrap();

    let drafts = db.list_drafts("acc-c").unwrap();
    assert!(drafts.is_empty(), "drafts must be removed when account is deleted");
}

#[test]
fn delete_account_removes_reply_draft_referencing_own_email() {
    // A reply draft carries `email_id` pointing at the email it answers, and
    // that FK has no ON DELETE action. Deleting `emails` before `drafts` makes
    // SQLite raise FOREIGN KEY constraint failed and roll the whole
    // transaction back, leaving the account permanently undeletable.
    let db = test_db();
    db.insert_account(&make_account("acc-reply", "reply@example.com"))
        .unwrap();
    db.insert_email(&make_email("email-reply", "acc-reply", 1000)).unwrap();
    db.save_draft(&SaveDraftRequest {
        email_id: Some("email-reply".to_string()),
        ..make_draft_with_id("draft-reply", "acc-reply")
    })
    .unwrap();

    db.delete_account("acc-reply")
        .expect("account with a reply draft must be deletable");

    assert!(
        db.get_account("acc-reply").unwrap().is_none(),
        "account row must be gone after deletion"
    );
    assert!(
        db.list_drafts("acc-reply").unwrap().is_empty(),
        "reply draft must be removed with the account"
    );
}

#[test]
fn update_account_enabled_persists() {
    let db = test_db();
    db.insert_account(&make_account("acc-e", "e@example.com")).unwrap();

    db.update_account_enabled("acc-e", false).unwrap();
    let fetched = db.get_account("acc-e").unwrap().unwrap();
    assert!(!fetched.enabled, "account must be disabled after update");

    db.update_account_enabled("acc-e", true).unwrap();
    let fetched2 = db.get_account("acc-e").unwrap().unwrap();
    assert!(fetched2.enabled, "account must be re-enabled after second update");
}

#[test]
fn reorder_accounts_persists_sort_order() {
    let db = test_db();
    db.insert_account(&make_account("acc-r1", "r1@example.com")).unwrap();
    db.insert_account(&make_account("acc-r2", "r2@example.com")).unwrap();

    // Reverse order: r2 first, r1 second
    db.update_account_order(&["acc-r2".to_string(), "acc-r1".to_string()])
        .unwrap();

    let list = db.list_accounts().unwrap();
    assert_eq!(list[0].id, "acc-r2", "acc-r2 should be first after reorder");
    assert_eq!(list[1].id, "acc-r1", "acc-r1 should be second after reorder");
}

#[test]
fn update_account_sync_from_persists() {
    let db = test_db();
    db.insert_account(&make_account("acc-sf", "sf@example.com")).unwrap();

    let ts: i64 = 1_700_000_000;
    db.update_account_sync_from("acc-sf", Some(ts)).unwrap();
    let fetched = db.get_account("acc-sf").unwrap().unwrap();
    assert_eq!(fetched.sync_from_timestamp, Some(ts));

    db.update_account_sync_from("acc-sf", None).unwrap();
    let fetched2 = db.get_account("acc-sf").unwrap().unwrap();
    assert!(fetched2.sync_from_timestamp.is_none());
}

// ── P1: filter evaluation ──────────────────────────────────────────────────

#[test]
fn pin_filter_sets_status_pinned() {
    let db = test_db();
    db.insert_account(&make_account("acc-f", "f@example.com")).unwrap();

    emailops_lib::services::filters::pin_filter(&db, Some("acc-f"), "domain", "gmail.com").unwrap();

    let prefs = db.get_filter_prefs("acc-f").unwrap();
    let pref = prefs.iter().find(|p| p.filter_value == "gmail.com").unwrap();
    assert_eq!(pref.status, "pinned");
    assert_eq!(pref.filter_type, "domain");
    assert_eq!(pref.account_id, "acc-f");
}

#[test]
fn remove_filter_sets_status_removed() {
    let db = test_db();
    db.insert_account(&make_account("acc-f", "f@example.com")).unwrap();

    emailops_lib::services::filters::remove_filter(&db, Some("acc-f"), "sender", "boss@corp.com").unwrap();

    let prefs = db.get_filter_prefs("acc-f").unwrap();
    let pref = prefs.iter().find(|p| p.filter_value == "boss@corp.com").unwrap();
    assert_eq!(pref.status, "removed");
}

#[test]
fn delete_filter_pref_removes_row() {
    let db = test_db();
    db.insert_account(&make_account("acc-f", "f@example.com")).unwrap();
    emailops_lib::services::filters::pin_filter(&db, Some("acc-f"), "domain", "github.com").unwrap();

    assert_eq!(db.get_filter_prefs("acc-f").unwrap().len(), 1);

    emailops_lib::services::filters::delete_filter_pref(&db, Some("acc-f"), "domain", "github.com").unwrap();
    assert!(db.get_filter_prefs("acc-f").unwrap().is_empty());
}

// Regression test for bug: filter pref id did not include account_id, so two accounts
// pinning the same filter would overwrite each other's row in the DB.
#[test]
fn pin_filter_two_accounts_same_value_are_independent() {
    let db = test_db();
    db.insert_account(&make_account("acc-1", "a1@example.com")).unwrap();
    db.insert_account(&make_account("acc-2", "a2@example.com")).unwrap();

    emailops_lib::services::filters::pin_filter(&db, Some("acc-1"), "domain", "gmail.com").unwrap();
    emailops_lib::services::filters::pin_filter(&db, Some("acc-2"), "domain", "gmail.com").unwrap();

    let prefs1 = db.get_filter_prefs("acc-1").unwrap();
    let prefs2 = db.get_filter_prefs("acc-2").unwrap();

    assert_eq!(prefs1.len(), 1, "acc-1 must retain its own pin");
    assert_eq!(prefs2.len(), 1, "acc-2 must have its own pin");
    assert_eq!(prefs1[0].account_id, "acc-1");
    assert_eq!(prefs2[0].account_id, "acc-2");
}

#[test]
fn removed_filter_excluded_from_quick_filter_stats() {
    let db = test_db();
    db.insert_account(&make_account("acc-f", "f@example.com")).unwrap();
    // Insert emails from two domains
    db.insert_email(&make_email_with("e1", "acc-f", 1000, "a@gmail.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e2", "acc-f", 2000, "b@github.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e3", "acc-f", 3000, "c@github.com", "inbox"))
        .unwrap();

    // Mark gmail.com as removed
    emailops_lib::services::filters::remove_filter(&db, Some("acc-f"), "domain", "gmail.com").unwrap();

    let prefs = db.get_filter_prefs("acc-f").unwrap();
    let excluded_domains: Vec<String> = prefs
        .iter()
        .filter(|p| p.status == "removed" && p.filter_type == "domain")
        .map(|p| p.filter_value.clone())
        .collect();

    let stats = db
        .get_quick_filter_stats(emailops_lib::db::AccountScope::Account("acc-f"), &excluded_domains, &[])
        .unwrap();
    let domain_values: Vec<&str> = stats.top_domains.iter().map(|d| d.value.as_str()).collect();

    assert!(
        !domain_values.contains(&"gmail.com"),
        "removed domain must not appear in suggestions"
    );
    assert!(
        domain_values.contains(&"github.com"),
        "non-removed domain must appear in suggestions"
    );
}

#[test]
fn get_filtered_emails_by_domain_returns_matching_threads() {
    let db = test_db();
    db.insert_account(&make_account("acc-f", "f@example.com")).unwrap();

    // Two emails from gmail.com, one from outlook.com
    db.insert_email(&make_email_with("e1", "acc-f", 1000, "x@gmail.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e2", "acc-f", 2000, "y@gmail.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e3", "acc-f", 3000, "z@outlook.com", "inbox"))
        .unwrap();

    let result = db
        .list_threads(
            &ListPlan {
                domain: Some("gmail.com".into()),
                ..ListPlan::default()
            },
            emailops_lib::db::AccountScope::Account("acc-f"),
            None,
            50,
        )
        .unwrap();
    let ids: Vec<&str> = result.emails.iter().map(|e| e.id.as_str()).collect();
    assert!(
        ids.contains(&"e1") || ids.contains(&"e2"),
        "at least one gmail.com email must match"
    );
    assert!(
        !ids.contains(&"e3"),
        "outlook.com email must not match gmail.com filter"
    );
}

#[test]
fn get_filtered_emails_by_sender_returns_matching_threads() {
    let db = test_db();
    db.insert_account(&make_account("acc-f", "f@example.com")).unwrap();

    db.insert_email(&make_email_with("e1", "acc-f", 1000, "boss@empresa.example", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e2", "acc-f", 2000, "other@empresa.example", "inbox"))
        .unwrap();

    let result = db
        .list_threads(
            &ListPlan {
                from_exact: Some("boss@empresa.example".into()),
                ..ListPlan::default()
            },
            emailops_lib::db::AccountScope::Account("acc-f"),
            None,
            50,
        )
        .unwrap();
    let ids: Vec<&str> = result.emails.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"e1"), "boss@empresa.example email must match");
    assert!(!ids.contains(&"e2"), "other@empresa.example email must not match");
}

// ── P1: email CRUD edge cases ──────────────────────────────────────────────

#[test]
fn emails_exist_batch_handles_empty_input() {
    let db = test_db();
    let result = db.emails_exist_batch(&[]).unwrap();
    assert!(result.is_empty(), "empty input must produce empty result");
}

#[test]
fn emails_exist_batch_includes_soft_deleted() {
    let db = test_db();
    db.insert_account(&make_account("acc-b", "b@example.com")).unwrap();
    db.insert_email(&make_email("e-del", "acc-b", 1000)).unwrap();
    db.delete_email("e-del").unwrap();

    let ids = vec!["e-del".to_string()];
    let existing = db.emails_exist_batch(&ids).unwrap();
    assert!(
        existing.contains("e-del"),
        "soft-deleted email must still appear in batch check to prevent re-download"
    );
}

#[test]
fn emails_exist_batch_returns_only_existing_ids() {
    let db = test_db();
    db.insert_account(&make_account("acc-b", "b@example.com")).unwrap();
    db.insert_email(&make_email("e-yes", "acc-b", 1000)).unwrap();

    let ids = vec!["e-yes".to_string(), "e-no".to_string()];
    let existing = db.emails_exist_batch(&ids).unwrap();
    assert!(existing.contains("e-yes"));
    assert!(!existing.contains("e-no"));
    assert_eq!(existing.len(), 1);
}

#[test]
fn get_email_body_returns_empty_string_when_missing() {
    // get_email_body must return "" for an email that has no body row yet
    // (e.g. sync downloaded metadata but body fetch failed)
    let db = test_db();
    let body = db.get_email_body("nonexistent-email-id").unwrap();
    assert_eq!(body, "", "missing body must return empty string, not an error");
}

#[test]
fn get_emails_sent_view_filters_by_sender_address() {
    let db = test_db();
    // Account email is "me@example.com"
    db.insert_account(&make_account("acc-s", "me@example.com")).unwrap();
    // Email sent by me
    db.insert_email(&make_email_with("e-sent", "acc-s", 2000, "me@example.com", "inbox"))
        .unwrap();
    // Email received from someone else
    db.insert_email(&make_email_with("e-recv", "acc-s", 1000, "other@example.com", "inbox"))
        .unwrap();

    let sent = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-s"),
            50,
            0,
            None,
            Some("sent"),
            None,
            false,
        )
        .unwrap();
    let ids: Vec<&str> = sent.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"e-sent"), "email sent by me must appear in sent view");
    assert!(
        !ids.contains(&"e-recv"),
        "email received from others must not appear in sent view"
    );
}

#[test]
fn get_emails_spam_view_filters_by_mailbox() {
    let db = test_db();
    db.insert_account(&make_account("acc-sp", "sp@example.com")).unwrap();
    db.insert_email(&make_email_with("e-spam", "acc-sp", 1000, "spammer@bad.com", "spam"))
        .unwrap();
    db.insert_email(&make_email_with("e-inbox", "acc-sp", 2000, "good@example.com", "inbox"))
        .unwrap();

    let spam = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-sp"),
            50,
            0,
            None,
            Some("spam"),
            None,
            false,
        )
        .unwrap();
    let ids: Vec<&str> = spam.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"e-spam"), "spam mailbox email must appear in spam view");
    assert!(!ids.contains(&"e-inbox"), "inbox email must not appear in spam view");
}

#[test]
fn count_emails_counts_inbox_threads_only() {
    let db = test_db();
    db.insert_account(&make_account("acc-cnt", "cnt@example.com")).unwrap();

    // 2 inbox emails in different threads
    db.insert_email(&make_email_with("e1", "acc-cnt", 1000, "a@x.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e2", "acc-cnt", 2000, "b@x.com", "inbox"))
        .unwrap();
    // 1 spam email (must NOT be counted)
    db.insert_email(&make_email_with("e3", "acc-cnt", 3000, "s@spam.com", "spam"))
        .unwrap();

    let count = db
        .count_emails(emailops_lib::db::AccountScope::Account("acc-cnt"), None, false)
        .unwrap();
    assert_eq!(count, 2, "count_emails must only count inbox threads, not spam");

    let spam_count = db
        .count_emails(emailops_lib::db::AccountScope::Account("acc-cnt"), Some("spam"), false)
        .unwrap();
    assert_eq!(spam_count, 1, "the spam view counts spam, not inbox threads");
}

// ── P0: send service (via FakeEmailProvider) ──────────────────────────────

#[tokio::test]
async fn send_reply_with_provider_routes_to_provider() {
    let db = test_db();
    db.insert_account(&make_account("acc-s", "me@example.com")).unwrap();
    let email = make_email_with("orig-1", "acc-s", 1000, "sender@other.com", "inbox");
    db.insert_email(&email).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-1",
        &emailops_lib::sync::provider::EmailBody::plain("Hello back!"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![],
        &provider,
    )
    .await
    .expect("send_reply_with_provider");

    let sent = provider.sent();
    assert_eq!(sent.len(), 1, "exactly one message must be recorded");
    assert_eq!(sent[0].body.text, "Hello back!");
    assert_eq!(sent[0].from_email, "me@example.com");
    // When to_emails is None, defaults to the original sender
    assert_eq!(sent[0].to_emails, vec!["sender@other.com"]);
}

#[tokio::test]
async fn send_reply_with_provider_sends_the_account_name_as_sender_name() {
    let db = test_db();
    db.insert_account(&make_account("acc-n1", "named@example.com")).unwrap();
    let email = make_email_with("orig-n1", "acc-n1", 1000, "sender@other.com", "inbox");
    db.insert_email(&email).unwrap();

    let provider = FakeEmailProvider::new("named@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-n1",
        &emailops_lib::sync::provider::EmailBody::plain("Hello back!"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![],
        &provider,
    )
    .await
    .expect("send_reply_with_provider");

    assert_eq!(provider.sent()[0].from_name.as_deref(), Some("Test User"));
}

#[tokio::test]
async fn send_new_email_with_provider_omits_a_sender_name_equal_to_the_address() {
    let db = test_db();
    db.insert_account(&Account {
        name: "bare@example.com".to_string(),
        ..make_account("acc-n2", "bare@example.com")
    })
    .unwrap();

    let provider = FakeEmailProvider::new("bare@example.com", "Me");
    emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-n2",
        vec!["x@example.com".to_string()],
        vec![],
        Vec::new(),
        "Hello",
        &emailops_lib::sync::provider::EmailBody::plain("hi"),
        vec![],
        &provider,
    )
    .await
    .expect("send_new_email_with_provider");

    assert_eq!(provider.sent()[0].from_name, None);
}

#[tokio::test]
async fn send_reply_with_provider_uses_explicit_to() {
    let db = test_db();
    db.insert_account(&make_account("acc-s2", "me2@example.com")).unwrap();
    let email = make_email_with("orig-2", "acc-s2", 1000, "original@other.com", "inbox");
    db.insert_email(&email).unwrap();

    let provider = FakeEmailProvider::new("me2@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-2",
        &emailops_lib::sync::provider::EmailBody::plain("Explicit reply"),
        None,
        Some(vec!["override@dest.com".to_string()]),
        None,
        Vec::new(),
        None,
        vec![],
        &provider,
    )
    .await
    .expect("send_reply_with_provider");

    let sent = provider.sent();
    assert_eq!(sent[0].to_emails, vec!["override@dest.com"]);
    assert_eq!(sent[0].cc_emails.len(), 0);
}

#[tokio::test]
async fn send_reply_with_provider_forwards_attachments() {
    let db = test_db();
    db.insert_account(&make_account("acc-ra", "me@example.com")).unwrap();
    let email = make_email_with("orig-ra", "acc-ra", 1000, "sender@other.com", "inbox");
    db.insert_email(&email).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    let attachment = EmailAttachment {
        filename: "report.pdf".to_string(),
        mime_type: "application/pdf".to_string(),
        data: "QUFB".to_string(),
        content_id: None,
        is_inline: false,
    };
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-ra",
        &emailops_lib::sync::provider::EmailBody::plain("see attached"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![attachment],
        &provider,
    )
    .await
    .expect("send_reply_with_provider");

    let sent = provider.sent();
    assert_eq!(sent.len(), 1, "exactly one message must be recorded");
    assert_eq!(sent[0].attachments.len(), 1, "attachment must reach the provider");
    assert_eq!(sent[0].attachments[0].filename, "report.pdf");
    assert_eq!(sent[0].attachments[0].mime_type, "application/pdf");
    assert!(sent[0].original_message_id.is_some() || sent[0].thread_id.is_some());
}

#[tokio::test]
async fn send_reply_with_provider_inserts_optimistic_row_in_thread_and_sent_view() {
    let db = test_db();
    db.insert_account(&make_account("acc-opt", "me@example.com")).unwrap();
    let email = make_email_with("orig-opt", "acc-opt", 1000, "sender@other.com", "inbox");
    db.insert_email(&email).unwrap();

    // Default fake meta = Outlook-shaped (no provider id) → synthetic pending row.
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-opt",
        &emailops_lib::sync::provider::EmailBody::plain("On my way"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![],
        &provider,
    )
    .await
    .expect("send_reply_with_provider");

    // The reply appears in the local thread immediately.
    let thread = db.get_thread("acc-opt", "thread-orig-opt").unwrap();
    assert_eq!(thread.len(), 2, "thread must contain the original and the sent reply");
    let reply = &thread[1];
    assert!(reply.id.starts_with("local-sent-"), "synthetic id, got {}", reply.id);
    assert_eq!(reply.sender_email, "me@example.com");
    assert_eq!(reply.mailbox, "sent");
    assert_eq!(reply.subject, "Re: Subject orig-opt");
    assert!(reply.is_read);
    assert!(
        db.get_email_body(&reply.id).unwrap().starts_with("On my way"),
        "body stored for the optimistic row"
    );

    // ...and in the Sent view.
    let sent_view = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-opt"),
            50,
            0,
            None,
            Some("sent"),
            None,
            false,
        )
        .unwrap();
    assert!(
        sent_view.iter().any(|e| e.id == reply.id),
        "optimistic row must show in the Sent view"
    );

    // ...and is flagged for reconciliation.
    let pending = db.get_pending_sent_emails("acc-opt").unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, reply.id);
}

#[tokio::test]
async fn send_new_email_with_provider_inserts_optimistic_row() {
    let db = test_db();
    db.insert_account(&make_account("acc-optn", "me@example.com")).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-optn",
        vec!["them@dest.com".to_string()],
        vec![],
        Vec::new(),
        "Project kickoff",
        &emailops_lib::sync::provider::EmailBody::plain("Let's begin"),
        vec![],
        &provider,
    )
    .await
    .expect("send_new_email_with_provider");

    let pending = db.get_pending_sent_emails("acc-optn").unwrap();
    assert_eq!(pending.len(), 1);
    let row = &pending[0];
    assert_eq!(row.subject, "Project kickoff");
    assert_eq!(row.recipients, vec!["them@dest.com"]);
    assert_eq!(row.thread_id, row.id, "new mail threads under its own id");
}

#[tokio::test]
async fn a_reply_carries_the_app_footer_unless_the_user_turned_it_off() {
    let db = test_db();
    db.insert_account(&make_account("acc-ft", "me@example.com")).unwrap();
    let provider = FakeEmailProvider::new("me@example.com", "Me");

    // One thread per case: the optimistic copies share a timestamp, so their
    // order inside one thread is not defined.
    for (orig, pref, footer) in [
        ("orig-ft-1", None, true),
        ("orig-ft-2", Some("false"), false),
        ("orig-ft-3", Some("true"), true),
    ] {
        db.insert_email(&make_email_with(orig, "acc-ft", 1000, "sender@example.com", "inbox"))
            .unwrap();
        if let Some(value) = pref {
            db.set_preference(emailops_lib::services::emails::APPEND_FOOTER_PREF, value)
                .unwrap();
        }
        emailops_lib::services::emails::send_reply_with_provider(
            &db,
            orig,
            &emailops_lib::sync::provider::EmailBody::plain("On my way"),
            None,
            None,
            None,
            Vec::new(),
            None,
            vec![],
            &provider,
        )
        .await
        .expect("send_reply_with_provider");

        let sent = provider.sent();
        assert_eq!(sent.last().unwrap().body.append_footer, footer, "pref {pref:?}");
        let thread = db.get_thread("acc-ft", &format!("thread-{orig}")).unwrap();
        let reply = thread
            .iter()
            .find(|e| e.mailbox == "sent")
            .expect("optimistic Sent copy");
        let body = db.get_email_body(&reply.id).unwrap();
        assert_eq!(
            body.contains("getemailops.com"),
            footer,
            "the local Sent copy matches what went out (pref {pref:?}): {body}"
        );
    }
}

#[tokio::test]
async fn a_new_message_goes_out_without_the_app_footer_when_turned_off() {
    let db = test_db();
    db.insert_account(&make_account("acc-ftn", "me@example.com")).unwrap();
    db.set_preference(emailops_lib::services::emails::APPEND_FOOTER_PREF, "false")
        .unwrap();
    let provider = FakeEmailProvider::new("me@example.com", "Me");

    emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-ftn",
        vec!["them@example.com".to_string()],
        vec![],
        Vec::new(),
        "Project kickoff",
        &emailops_lib::sync::provider::EmailBody::plain("Let's begin"),
        vec![],
        &provider,
    )
    .await
    .expect("send_new_email_with_provider");

    assert!(!provider.sent()[0].body.append_footer);
    let row = &db.get_pending_sent_emails("acc-ftn").unwrap()[0];
    let body = db.get_email_body(&row.id).unwrap();
    assert!(!body.contains("getemailops.com"), "{body}");
}

#[tokio::test]
async fn send_reply_with_gmail_meta_uses_provider_ids_not_pending() {
    let db = test_db();
    db.insert_account(&make_account("acc-optg", "me@example.com")).unwrap();
    let email = make_email_with("orig-optg", "acc-optg", 1000, "sender@other.com", "inbox");
    db.insert_email(&email).unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.set_send_meta(emailops_lib::sync::provider::SentMessageMeta {
        provider_message_id: Some("gm-real-1".to_string()),
        provider_thread_id: Some("thread-orig-optg".to_string()),
        message_id_header: Some("<mid-1@local>".to_string()),
    });
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-optg",
        &emailops_lib::sync::provider::EmailBody::plain("ack"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![],
        &provider,
    )
    .await
    .expect("send_reply_with_provider");

    let stored = db.get_email("gm-real-1").unwrap().expect("row keyed by provider id");
    assert_eq!(stored.thread_id, "thread-orig-optg");
    assert_eq!(stored.message_id.as_deref(), Some("<mid-1@local>"));
    assert!(
        db.get_pending_sent_emails("acc-optg").unwrap().is_empty(),
        "provider-keyed rows are permanent, not pending"
    );
}

#[tokio::test]
async fn send_failure_does_not_insert_optimistic_row() {
    let db = test_db();
    db.insert_account(&make_account("acc-optf", "me@example.com")).unwrap();
    let email = make_email_with("orig-optf", "acc-optf", 1000, "sender@other.com", "inbox");
    db.insert_email(&email).unwrap();

    let result = emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-optf",
        &emailops_lib::sync::provider::EmailBody::plain("won't go"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![],
        &FailingEmailProvider,
    )
    .await;
    assert!(result.is_err(), "provider failure must propagate");

    let thread = db.get_thread("acc-optf", "thread-orig-optf").unwrap();
    assert_eq!(thread.len(), 1, "no optimistic row on send failure");
}

#[tokio::test]
async fn send_reply_with_provider_fails_when_email_missing() {
    let db = test_db();
    db.insert_account(&make_account("acc-s3", "s3@example.com")).unwrap();

    let provider = FakeEmailProvider::new("s3@example.com", "Me");
    let result = emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "no-such-email",
        &emailops_lib::sync::provider::EmailBody::plain("body"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![],
        &provider,
    )
    .await;

    assert!(result.is_err(), "must fail when email does not exist");
}

#[tokio::test]
async fn send_new_email_with_provider_records_message() {
    let db = test_db();
    db.insert_account(&make_account("acc-n", "from@example.com")).unwrap();

    let provider = FakeEmailProvider::new("from@example.com", "Me");
    emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-n",
        vec!["to1@dest.com".to_string(), "to2@dest.com".to_string()],
        vec!["cc@dest.com".to_string()],
        Vec::new(),
        "Test Subject",
        &emailops_lib::sync::provider::EmailBody::plain("Test body"),
        vec![],
        &provider,
    )
    .await
    .expect("send_new_email_with_provider");

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].subject, "Test Subject");
    assert_eq!(sent[0].body.text, "Test body");
    assert_eq!(sent[0].from_email, "from@example.com");
    assert_eq!(sent[0].to_emails, vec!["to1@dest.com", "to2@dest.com"]);
    assert_eq!(sent[0].cc_emails, vec!["cc@dest.com"]);
    assert!(sent[0].thread_id.is_none(), "new email has no thread_id");
}

/// A message may go only to blind copies (#270).
#[tokio::test]
async fn a_new_message_with_only_a_bcc_reaches_the_provider() {
    let db = test_db();
    db.insert_account(&make_account("acc-b", "from@example.com")).unwrap();

    let provider = FakeEmailProvider::new("from@example.com", "Me");
    emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-b",
        vec![],
        vec![],
        vec!["hidden@example.com".to_string()],
        "Quiet note",
        &emailops_lib::sync::provider::EmailBody::plain("body"),
        vec![],
        &provider,
    )
    .await
    .expect("a Bcc-only message is valid");

    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].to_emails.is_empty());
    assert_eq!(sent[0].bcc_emails, vec!["hidden@example.com"]);
}

#[tokio::test]
async fn a_reply_carries_its_bcc() {
    let db = test_db();
    db.insert_account(&make_account("acc-rb", "me@example.com")).unwrap();
    db.insert_email(&make_email_with(
        "e-rb",
        "acc-rb",
        1_700_000_000,
        "sender@example.com",
        "inbox",
    ))
    .unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "e-rb",
        &emailops_lib::sync::provider::EmailBody::plain("reply"),
        None,
        Some(vec!["sender@example.com".to_string()]),
        None,
        vec!["hidden@example.com".to_string()],
        None,
        vec![],
        &provider,
    )
    .await
    .expect("send_reply_with_provider");

    let sent = provider.sent();
    assert_eq!(sent[0].bcc_emails, vec!["hidden@example.com"]);
}

#[tokio::test]
async fn send_applies_ui_language_to_footer() {
    // The "Sent with EmailOps" footer must follow the user's UI-language
    // preference. The service resolves it and stamps it onto the EmailBody the
    // provider receives; the MIME builder then renders the localized footer.
    let db = test_db();
    db.insert_account(&make_account("acc-es", "from@example.com")).unwrap();
    db.set_preference("ui_language", "es").unwrap();

    let provider = FakeEmailProvider::new("from@example.com", "Me");
    emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-es",
        vec!["to@dest.com".to_string()],
        vec![],
        Vec::new(),
        "Hola",
        &emailops_lib::sync::provider::EmailBody::plain("cuerpo"),
        vec![],
        &provider,
    )
    .await
    .expect("send_new_email_with_provider");

    let sent = provider.sent();
    assert_eq!(
        sent[0].body.language,
        emailops_lib::services::i18n::Language::Es,
        "footer language must follow the UI-language preference"
    );
    // Body text itself is untouched — the footer is added at the MIME layer.
    assert_eq!(sent[0].body.text, "cuerpo");
}

#[tokio::test]
async fn send_new_email_with_provider_fails_for_unknown_account() {
    let db = test_db();
    let provider = FakeEmailProvider::new("x@example.com", "X");
    let result = emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "no-such-account",
        vec!["to@dest.com".to_string()],
        vec![],
        Vec::new(),
        "Subject",
        &emailops_lib::sync::provider::EmailBody::plain("Body"),
        vec![],
        &provider,
    )
    .await;
    assert!(result.is_err(), "must fail when account does not exist");
}

// ── P0: sync service (via FakeEmailProvider) ──────────────────────────────

/// Helper: empty sync infrastructure for tests (no concurrency controls needed).
/// The return type mirrors what production sync code constructs in `lib.rs`;
/// extracting a type alias just for the test would obscure that parallel.
#[allow(clippy::type_complexity)]
fn test_sync_state() -> (Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>, TaskQueue) {
    let abort_flags = Arc::new(Mutex::new(HashMap::new()));
    let ai_queue = TaskQueue::new(1, "test-ai");
    (abort_flags, ai_queue)
}

#[tokio::test]
async fn sync_with_provider_stores_new_emails() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-sy", "sy@example.com")).unwrap();
    let account = db.get_account("acc-sy").unwrap().unwrap();

    // FakeEmailProvider has two messages available
    let provider = FakeEmailProvider::new("sy@example.com", "Sy");
    provider.add_message(
        make_email_with("msg-1", "acc-sy", 1000, "a@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        make_email_with("msg-2", "acc-sy", 2000, "b@y.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-sy"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    assert_eq!(emails.len(), 2, "both new emails must be stored");
}

/// New-mail notifications: the first sync of an account never notifies; a
/// later sync notifies only unread inbox mail that is not from a blocked
/// sender (the blocked-sender hook runs first and marks it junk).
#[tokio::test]
async fn sync_notifies_only_genuinely_new_mail() {
    use emailops_lib::services::notifier;
    emailops_lib::services::logger::install_for_testing();
    let shown = Arc::new(notifier::VecNotifier::new());
    notifier::install(shown.clone());

    let db = test_db();
    db.insert_account(&make_account("acc-nt", "nt@example.com")).unwrap();
    let account = db.get_account("acc-nt").unwrap().unwrap();
    db.insert_blocked_sender("acc-nt", "deals@shop.example", 1).unwrap();

    let old = || make_email_with("nt-old", "acc-nt", 1000, "friend@example.com", "inbox");
    let first = FakeEmailProvider::new("nt@example.com", "Nt");
    first.add_message(old(), EmailCategory::Primary, vec![]);
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue.clone(),
        abort_flags.clone(),
        Box::new(first),
    )
    .await
    .expect("first sync");
    let ours = |shown: &notifier::VecNotifier| {
        shown
            .shown()
            .into_iter()
            .filter_map(|n| n.thread)
            .filter(|t| t.account_id == "acc-nt")
            .map(|t| t.thread_id)
            .collect::<Vec<_>>()
    };
    assert!(ours(&shown).is_empty(), "the first sync never notifies");

    let second = FakeEmailProvider::new("nt@example.com", "Nt");
    second.add_message(old(), EmailCategory::Primary, vec![]);
    second.add_message(
        make_email_with("nt-new", "acc-nt", 5000, "friend@example.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    second.add_message(
        make_email_with("nt-blocked", "acc-nt", 5001, "deals@shop.example", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    let mut read = make_email_with("nt-read", "acc-nt", 5002, "friend@example.com", "inbox");
    read.is_read = true;
    second.add_message(read, EmailCategory::Primary, vec![]);
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(second),
    )
    .await
    .expect("second sync");

    assert_eq!(ours(&shown), vec!["thread-nt-new".to_string()]);
}

/// Block sender: mail from a blocked address that arrives in a sync never
/// stays in the inbox — it is marked junk and filed in the provider's Spam.
#[tokio::test]
async fn sync_files_new_mail_from_a_blocked_sender_as_spam() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-bl", "bl@example.com")).unwrap();
    let account = db.get_account("acc-bl").unwrap().unwrap();
    db.insert_blocked_sender("acc-bl", "deals@shop.example", 1).unwrap();

    let provider = FakeEmailProvider::new("bl@example.com", "Bl");
    provider.add_message(
        make_email_with("blocked-1", "acc-bl", 1000, "Deals@Shop.example", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        make_email_with("friend-1", "acc-bl", 2000, "friend@example.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    assert_eq!(db.get_email("blocked-1").unwrap().unwrap().mailbox, "spam");
    assert_eq!(db.get_email("friend-1").unwrap().unwrap().mailbox, "inbox");
    let inbox = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-bl"),
            50,
            0,
            None,
            Some("inbox"),
            None,
            false,
        )
        .unwrap();
    assert_eq!(
        inbox.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["friend-1"]
    );
}

/// Shared documents: a sync merges the `.eodoc` messages into their document.
/// An invitation stays in the inbox for the user to see; a later change to a
/// known document is archived out of it.
#[tokio::test]
async fn sync_applies_shared_document_messages_and_archives_the_updates() {
    use base64::Engine;
    use emailops_lib::models::shared_docs::{DocKind, DocStatus};
    use emailops_lib::services::shared_docs::{crdt, envelope, SHARED_DOCS_ENABLED_PREF};

    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-sd", "bob@example.org")).unwrap();
    db.set_preference(SHARED_DOCS_ENABLED_PREF, "true").unwrap();
    let account = db.get_account("acc-sd").unwrap().unwrap();

    let doc_id = "6f1c2a7e-3b4d-4e5f-8a9b-0c1d2e3f4a5b";
    let attachment = |purpose| {
        let bytes = envelope::encode(&envelope::Envelope {
            purpose,
            doc_id: doc_id.into(),
            kind: DocKind::Doc,
            title: "Plan".into(),
            participants: vec!["alice@example.com".into(), "bob@example.org".into()],
            state_vector: crdt::empty_state_vector(),
            update: crdt::empty_state(),
        })
        .unwrap();
        AttachmentInfo {
            attachment_id: "att-1".into(),
            filename: envelope::file_name(doc_id),
            mime_type: envelope::ENVELOPE_MIME.into(),
            size: bytes.len() as i64,
            inline_data: Some(base64::engine::general_purpose::STANDARD.encode(&bytes)),
        }
    };
    let provider = FakeEmailProvider::new("bob@example.org", "Bob");
    provider.add_message(
        make_email_with("invite", "acc-sd", 1000, "alice@example.com", "inbox"),
        EmailCategory::Primary,
        vec![attachment(envelope::Purpose::Invitation)],
    );
    provider.add_message(
        make_email_with("change", "acc-sd", 2000, "alice@example.com", "inbox"),
        EmailCategory::Primary,
        vec![attachment(envelope::Purpose::Update)],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let doc = db.get_shared_doc(doc_id).unwrap().expect("the invitation is stored");
    assert_eq!(doc.status, DocStatus::Invited);
    assert_eq!(db.get_email("invite").unwrap().unwrap().mailbox, "inbox");
    let change = db.get_email("change").unwrap().unwrap();
    assert_eq!((change.mailbox.as_str(), change.is_read), ("archive", true));
}

/// Regression for #50: an account narrowed to a recent window must stop
/// re-listing its whole history on every sync.
///
/// The account already holds mail from 2018 (a first "All mail" sync that ran
/// before the user changed their mind), so the inbox watermark sits far below
/// the new floor. The incremental pass used to anchor on that watermark alone
/// and kept pulling everything since 2018 — even across an app restart, which
/// is exactly what the reporter saw.
#[tokio::test]
async fn narrowing_the_sync_range_stops_the_next_sync_re_listing_old_mail() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-nr", "nr@example.com")).unwrap();

    // Mail from the abandoned "All mail" sync.
    db.insert_email(&make_email_with(
        "old-stored",
        "acc-nr",
        1_500_000_000,
        "a@x.com",
        "inbox",
    ))
    .unwrap();

    // The user picks a much more recent start date.
    let floor = 1_700_000_000;
    db.update_account_sync_from("acc-nr", Some(floor)).unwrap();
    let account = db.get_account("acc-nr").unwrap().unwrap();

    let provider = FakeEmailProvider::new("nr@example.com", "Nr");
    provider.add_message(
        make_email_with("below-floor", "acc-nr", 1_600_000_000, "b@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        make_email_with("above-floor", "acc-nr", 1_800_000_000, "c@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let stored: Vec<String> = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-nr"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();

    assert!(
        stored.iter().any(|id| id == "above-floor"),
        "mail inside the chosen range must still sync, got {stored:?}"
    );
    assert!(
        !stored.iter().any(|id| id == "below-floor"),
        "mail older than the chosen range must not be pulled again, got {stored:?}"
    );
}

/// A sync that has been asked to stop must do so before downloading anything
/// else, and must consume the request so the *next* sync runs normally. This is
/// the mechanism the settings dialog leans on to retire a sync that is working
/// to a range the user has just replaced.
#[tokio::test]
async fn an_abort_request_stops_the_sync_and_is_consumed() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-ab", "ab@example.com")).unwrap();
    let account = db.get_account("acc-ab").unwrap().unwrap();

    let provider = FakeEmailProvider::new("ab@example.com", "Ab");
    provider.add_message(
        make_email_with("ab-1", "acc-ab", 1_000, "a@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::request_sync_abort(&abort_flags, "acc-ab");

    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags.clone(),
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let stored = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-ab"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    assert!(stored.is_empty(), "an aborted sync must not keep downloading");
    assert!(
        !abort_flags.lock().unwrap().contains_key("acc-ab"),
        "the request must be consumed so the replacement sync is not aborted too"
    );
}

/// Regression: widening the sync range while a sync is in flight must still
/// reopen the extra-mailbox backfill.
///
/// The reset used to run in the settings command, before the in-flight sync was
/// even asked to stop. That run keeps the `Account` snapshot it started with —
/// the old, narrower floor — and its extra-mailbox phase never looks at the
/// abort flag, so it could write the "swept back to the floor" marker straight
/// back after the reset had dropped it. Sent/Spam/Trash then stayed pinned to
/// the range the user had just abandoned (the tail of issue #50).
#[tokio::test]
async fn widening_the_range_reopens_the_backfill_even_when_the_retired_sync_rewrites_the_marker() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-wr", "wr@example.com")).unwrap();

    let floor = 1_700_000_000;
    db.update_account_sync_from("acc-wr", Some(floor)).unwrap();

    // A completed sweep under the narrow floor: Sent is marked done, and its
    // forward watermark sits at the floor so only the backfill can reach older
    // mail.
    let done_key = "extra_mailbox_backfill:acc-wr:sent";
    db.set_preference(done_key, "1").unwrap();
    db.set_preference("extra_mailbox_sync:acc-wr:sent", &floor.to_string())
        .unwrap();

    // The user switches back to "All mail".
    emailops_lib::services::accounts::update_account_sync_from(&db, "acc-wr", None).expect("widen");

    // The sync being retired persists its last batch and rewrites the marker
    // from its stale snapshot before it notices the abort request.
    db.set_preference(done_key, "1").unwrap();

    let provider = FakeEmailProvider::new("wr@example.com", "Wr");
    provider.add_message(
        make_email_with("sent-old", "acc-wr", floor - 400_000, "wr@example.com", "sent"),
        EmailCategory::Primary,
        vec![],
    );

    let account = db.get_account("acc-wr").unwrap().unwrap();
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("replacement sync");

    let stored: Vec<String> = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-wr"),
            50,
            0,
            None,
            Some("sent"),
            None,
            false,
        )
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert!(
        stored.iter().any(|id| id == "sent-old"),
        "widening must let the backfill walk past the abandoned floor, got {stored:?}"
    );
}

/// A sync that arrives while another one holds the account must give up — the
/// default for scheduler ticks and manual refreshes.
#[tokio::test]
async fn a_second_sync_skips_while_the_account_is_busy() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-sk", "sk@example.com")).unwrap();
    let (abort_flags, ai_queue) = test_sync_state();

    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let sync_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        Arc::new(Mutex::new(HashMap::from([("acc-sk".to_string(), lock.clone())])));
    let _held = lock.lock().await;

    // Raised before the call: a run that reaches the body clears it, so the
    // flag surviving proves this call never got past the lock.
    emailops_lib::services::emails::request_sync_abort(&abort_flags, "acc-sk");

    emailops_lib::services::emails::sync_account_with_contention(
        &db,
        "acc-sk",
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags.clone(),
        sync_locks,
        emailops_lib::services::emails::SyncContention::Skip,
    )
    .await
    .expect("a skipped sync is not an error");

    assert!(
        abort_flags.lock().unwrap().contains_key("acc-sk"),
        "Skip must return before touching the account"
    );
}

/// A sync whose settings the user has just replaced must *queue* behind the
/// run it retired instead of skipping — skipping would leave the account on the
/// settings the user replaced, which is the whole of issue #50.
#[tokio::test]
async fn a_replacement_sync_queues_behind_the_run_it_retired() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-wt", "wt@example.com")).unwrap();
    let (abort_flags, ai_queue) = test_sync_state();

    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let sync_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        Arc::new(Mutex::new(HashMap::from([("acc-wt".to_string(), lock.clone())])));
    let held = lock.lock().await;

    emailops_lib::services::emails::request_sync_abort(&abort_flags, "acc-wt");

    let flags_for_task = abort_flags.clone();
    let db_for_task = db.clone();
    let replacement = tokio::spawn(async move {
        // Errors once past the lock (no credentials in a test keychain) — the
        // point under test is *when* it gets there, not what it syncs.
        let _ = emailops_lib::services::emails::sync_account_with_contention(
            &db_for_task,
            "acc-wt",
            std::path::Path::new("/tmp"),
            None,
            ai_queue,
            flags_for_task,
            sync_locks,
            emailops_lib::services::emails::SyncContention::Wait,
        )
        .await;
    });

    // While the retired run holds the account, the replacement is parked: the
    // abort request it raised is still outstanding.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(
        abort_flags.lock().unwrap().contains_key("acc-wt"),
        "the replacement must wait, not run alongside the sync it retired"
    );
    assert!(!replacement.is_finished(), "the replacement must not have given up");

    // The retired run stops; the replacement takes the account and consumes the
    // abort request that belonged to the run that just ended.
    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(5), replacement)
        .await
        .expect("the replacement must start once the account is free")
        .expect("replacement task panicked");
    assert!(
        !abort_flags.lock().unwrap().contains_key("acc-wt"),
        "the replacement must clear the request so it does not abort itself"
    );
}

/// Regression: a large backfill must put mail on screen while it is still
/// listing, not after.
///
/// The listing loop used to run to completion before downloading anything. On a
/// mailbox needing hundreds of pages that is many minutes during which nothing
/// is written — and the inbox only refreshes when a batch lands, so the user
/// saw an empty list behind a spinner (the reported symptom). The sync now
/// lists a slice, downloads it, and repeats.
#[tokio::test]
async fn a_large_backfill_downloads_while_it_is_still_listing() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-il", "il@example.com")).unwrap();

    // An email already stored puts the account into backfill mode (there is
    // history below the oldest known message).
    db.insert_email(&make_email_with(
        "anchor",
        "acc-il",
        1_800_000_000,
        "anchor@x.com",
        "inbox",
    ))
    .unwrap();

    // More history than one slice can list: PAGE_SIZE is 100 and a slice is 10
    // pages, so 1200 messages force at least two slices.
    let provider = FakeEmailProvider::new("il@example.com", "Il");
    for i in 0..1200 {
        provider.add_message(
            make_email_with(
                &format!("old-{i}"),
                "acc-il",
                1_700_000_000 + i as i64,
                "sender@x.com",
                "inbox",
            ),
            EmailCategory::Primary,
            vec![],
        );
    }

    let (abort_flags, ai_queue) = test_sync_state();
    let calls_handle = provider.call_log();
    let account = db.get_account("acc-il").unwrap().unwrap();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    let calls = calls_handle.read().unwrap().clone();
    let first_fetch = calls
        .iter()
        .position(|c| c == "batch_get_messages")
        .expect("downloaded something");
    let lists_before_first_fetch = calls[..first_fetch].iter().filter(|c| *c == "list_messages").count();

    // 1200 messages is 12 pages, and a slice is 10 — so the old
    // enumerate-everything-first loop listed all 12 before fetching, while the
    // sliced one fetches after 10. Asserting only "a list happens after a
    // fetch" would pass either way, because the incremental pass always lists
    // once more after the backfill has downloaded.
    assert!(
        lists_before_first_fetch <= 10,
        "downloading must start after one slice, not after the whole mailbox is enumerated \
         ({lists_before_first_fetch} list calls came first): {calls:?}"
    );
    assert!(
        calls.iter().filter(|c| *c == "list_messages").count() > lists_before_first_fetch,
        "the run must keep listing after the first download, so one sync still finishes the history: {calls:?}"
    );
}

/// The Graph `$batch` path end to end: one POST answers a whole chunk, and the
/// out-of-order responses land in the caller's slots.
///
/// The cassette deliberately answers slot 1 before slot 0 — Graph does not
/// promise response order, and matching by position would swap the two emails.
#[tokio::test]
async fn outlook_batch_get_messages_against_cassette_mock() {
    use emailops_lib::sync::outlook::OutlookClient;
    use emailops_lib::sync::provider::EmailProvider;
    use std::path::Path;

    let mock = common::mock_server::MockProviderServer::from_cassette_path(Path::new(
        "tests/fixtures/cassettes/outlook/batch_get_two_messages.json",
    ))
    .await;

    let client = OutlookClient::new("dummy-token".into(), None, None, None).with_base_url(mock.base_url());

    let results = client
        .batch_get_messages(&["AAMkAD-msg-001", "AAMkAD-msg-002"])
        .await
        .expect("batch_get_messages against cassette");

    assert_eq!(results.len(), 2);
    let first = results[0].as_ref().expect("slot 0 fetched");
    let second = results[1].as_ref().expect("slot 1 fetched");
    assert_eq!(first.0.id, "AAMkAD-msg-001", "slot 0 must hold the first requested id");
    assert_eq!(first.0.subject, "First message");
    assert_eq!(
        second.0.id, "AAMkAD-msg-002",
        "slot 1 must hold the second requested id"
    );
    assert_eq!(second.0.subject, "Second message");
}

// ── Custom IMAP folder sync ────────────────────────────────────────────────

fn listed_folder(name: &str, attrs: &[&str]) -> emailops_lib::sync::folder_plan::ListedFolder {
    emailops_lib::sync::folder_plan::ListedFolder {
        raw_name: name.to_string(),
        delimiter: Some(".".to_string()),
        attributes: attrs.iter().map(|a| a.to_string()).collect(),
    }
}

#[tokio::test]
async fn custom_folder_sync_creates_folder_rows_emails_and_watermark() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-cf", "cf@example.com")).unwrap();
    let account = db.get_account("acc-cf").unwrap().unwrap();

    let provider = FakeEmailProvider::new("cf@example.com", "Cf");
    provider.set_folders(vec![
        listed_folder("INBOX", &["\\HasChildren"]),
        listed_folder("Patienten", &[]),
    ]);
    provider.add_message(
        make_email_with("pf-1", "acc-cf", 1000, "a@x.com", "folder:Patienten"),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        make_email_with("pf-2", "acc-cf", 2000, "b@x.com", "folder:Patienten"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    // Folder row persisted as custom.
    let custom = db
        .list_folders("acc-cf", Some(emailops_lib::models::FolderRole::Custom))
        .unwrap();
    assert_eq!(custom.len(), 1, "one custom folder row");
    assert_eq!(custom[0].server_path, "Patienten");

    // Emails stored under the folder mailbox — not clamped into the inbox.
    let folder_emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-cf"),
            50,
            0,
            None,
            Some("folder:Patienten"),
            None,
            false,
        )
        .unwrap();
    assert_eq!(folder_emails.len(), 2, "both folder emails stored");
    let inbox_emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-cf"),
            50,
            0,
            None,
            Some("inbox"),
            None,
            false,
        )
        .unwrap();
    assert!(inbox_emails.is_empty(), "folder mail must not leak into inbox view");

    // Forward watermark persisted under the folder-scoped key.
    let watermark = db.get_preference("extra_mailbox_sync:acc-cf:folder:Patienten").unwrap();
    assert_eq!(watermark.as_deref(), Some("2000"));
}

#[tokio::test]
async fn custom_folder_second_sync_inserts_nothing_new() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-cf2", "cf2@example.com")).unwrap();
    let account = db.get_account("acc-cf2").unwrap().unwrap();

    let make_provider = || {
        let p = FakeEmailProvider::new("cf2@example.com", "Cf2");
        p.set_folders(vec![listed_folder("Projekte", &[])]);
        p.add_message(
            make_email_with("pj-1", "acc-cf2", 1500, "a@x.com", "folder:Projekte"),
            EmailCategory::Primary,
            vec![],
        );
        p
    };

    for _ in 0..2 {
        let (abort_flags, ai_queue) = test_sync_state();
        emailops_lib::services::emails::sync_account_with_provider(
            &db,
            &account,
            std::path::Path::new("/tmp"),
            None,
            ai_queue,
            abort_flags,
            Box::new(make_provider()),
        )
        .await
        .expect("sync_account_with_provider");
    }

    let folder_emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-cf2"),
            50,
            0,
            None,
            Some("folder:Projekte"),
            None,
            false,
        )
        .unwrap();
    assert_eq!(folder_emails.len(), 1, "second sync must not duplicate");
}

#[tokio::test]
async fn german_role_folders_persisted_with_roles_not_custom() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-de", "de@example.com")).unwrap();
    let account = db.get_account("acc-de").unwrap().unwrap();

    let provider = FakeEmailProvider::new("de@example.com", "De");
    // IONOS-shaped German server, no SPECIAL-USE attributes.
    provider.set_folders(vec![
        listed_folder("INBOX", &["\\HasChildren"]),
        listed_folder("Gesendete Objekte", &[]),
        listed_folder("Papierkorb", &[]),
        listed_folder("Entw\u{fc}rfe", &[]),
        listed_folder("Kunden", &[]),
    ]);

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let all = db.list_folders("acc-de", None).unwrap();
    let by_path = |p: &str| all.iter().find(|f| f.server_path == p);
    assert_eq!(by_path("Gesendete Objekte").expect("sent row").role, "sent");
    assert_eq!(by_path("Papierkorb").expect("trash row").role, "trash");
    assert!(by_path("Entwürfe").is_none(), "drafts folder must not be synced");
    let custom = db
        .list_folders("acc-de", Some(emailops_lib::models::FolderRole::Custom))
        .unwrap();
    let custom_paths: Vec<&str> = custom.iter().map(|f| f.server_path.as_str()).collect();
    assert_eq!(custom_paths, vec!["Kunden"], "only the user folder is custom");
}

#[tokio::test]
async fn folder_removed_from_server_prunes_row_but_keeps_emails() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rm", "rm@example.com")).unwrap();
    let account = db.get_account("acc-rm").unwrap().unwrap();

    // First sync: folder exists with one message.
    let p1 = FakeEmailProvider::new("rm@example.com", "Rm");
    p1.set_folders(vec![listed_folder("Alt", &[])]);
    p1.add_message(
        make_email_with("alt-1", "acc-rm", 1200, "a@x.com", "folder:Alt"),
        EmailCategory::Primary,
        vec![],
    );
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(p1),
    )
    .await
    .expect("first sync");

    // Second sync: server no longer reports the folder.
    let p2 = FakeEmailProvider::new("rm@example.com", "Rm");
    p2.set_folders(vec![listed_folder("Neu", &[])]);
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(p2),
    )
    .await
    .expect("second sync");

    let custom = db
        .list_folders("acc-rm", Some(emailops_lib::models::FolderRole::Custom))
        .unwrap();
    let paths: Vec<&str> = custom.iter().map(|f| f.server_path.as_str()).collect();
    assert_eq!(paths, vec!["Neu"], "removed folder row pruned, new one added");

    // The already-synced email survives (still searchable / in threads).
    assert!(
        db.get_email("alt-1").unwrap().is_some(),
        "emails of pruned folders must be kept"
    );
}

#[test]
fn get_folders_service_returns_custom_only_sorted() {
    let db = test_db();
    db.insert_account(&make_account("acc-gf", "gf@example.com")).unwrap();
    db.upsert_folders_for_account(
        "acc-gf",
        &[
            emailops_lib::db::folders::FolderUpsert {
                server_path: "Gesendete Objekte".to_string(),
                display_name: "Gesendete Objekte".to_string(),
                role: emailops_lib::models::FolderRole::Sent,
                delimiter: Some(".".to_string()),
            },
            emailops_lib::db::folders::FolderUpsert {
                server_path: "Zulieferer".to_string(),
                display_name: "Zulieferer".to_string(),
                role: emailops_lib::models::FolderRole::Custom,
                delimiter: Some(".".to_string()),
            },
            emailops_lib::db::folders::FolderUpsert {
                server_path: "Patienten".to_string(),
                display_name: "Patienten".to_string(),
                role: emailops_lib::models::FolderRole::Custom,
                delimiter: Some(".".to_string()),
            },
        ],
    )
    .unwrap();

    let folders = emailops_lib::services::emails::get_folders(&db, "acc-gf").unwrap();
    let names: Vec<&str> = folders.iter().map(|f| f.display_name.as_str()).collect();
    assert_eq!(
        names,
        vec!["Patienten", "Zulieferer"],
        "custom folders only, sorted by display name — role folders stay hidden"
    );
}

// ── P0: reconciliation of optimistic sent rows during sync ─────────────────

#[tokio::test]
async fn sync_reconciles_pending_imap_row_by_message_id() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rec1", "me@example.com")).unwrap();
    let account = db.get_account("acc-rec1").unwrap().unwrap();
    let now = chrono::Utc::now().timestamp();

    // Optimistic pending row from an IMAP send (carries our Message-ID).
    let mut pending = make_email_with("local-sent-abc", "acc-rec1", now, "me@example.com", "sent");
    pending.thread_id = "t-conversation".to_string();
    pending.message_id = Some("<m1@local>".to_string());
    pending.subject = "Re: Plan".to_string();
    db.insert_sent_email_local(&pending, true).unwrap();

    // The provider's Sent folder later serves the real copy — same
    // Message-ID, but a divergent thread id (IMAP References-hash).
    let mut sent_copy = make_email_with("imap-sent-7", "acc-rec1", now + 5, "me@example.com", "sent");
    sent_copy.thread_id = "t-divergent-hash".to_string();
    sent_copy.message_id = Some("<m1@local>".to_string());
    sent_copy.subject = "Re: Plan".to_string();
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.add_message(sent_copy, EmailCategory::Primary, vec![]);

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    assert!(
        db.get_pending_sent_emails("acc-rec1").unwrap().is_empty(),
        "pending row must be reconciled away"
    );
    assert!(
        db.get_email("local-sent-abc").unwrap().is_none(),
        "synthetic row must be deleted"
    );
    let real = db.get_email("imap-sent-7").unwrap().expect("provider row stored");
    assert_eq!(
        real.thread_id, "t-conversation",
        "incoming row must adopt the local conversation's thread"
    );
    let thread = db.get_thread("acc-rec1", "t-conversation").unwrap();
    assert_eq!(thread.len(), 1, "exactly one copy of the reply in the thread");
}

#[tokio::test]
async fn sync_reconciles_outlook_row_by_heuristic() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rec2", "me@example.com")).unwrap();
    let account = db.get_account("acc-rec2").unwrap().unwrap();
    let now = chrono::Utc::now().timestamp();

    // Outlook pending row: Graph reports nothing at send time → no Message-ID.
    let mut pending = make_email_with("local-sent-out", "acc-rec2", now, "me@example.com", "sent");
    pending.thread_id = "conv-1".to_string();
    pending.message_id = None;
    pending.subject = "Re: Budget".to_string();
    pending.recipients = vec!["ada@x.com".to_string()];
    db.insert_sent_email_local(&pending, true).unwrap();

    // Graph's Sent Items copy: server-assigned ids, display-form recipient.
    let mut sent_copy = make_email_with("graph-77", "acc-rec2", now + 30, "me@example.com", "sent");
    sent_copy.thread_id = "conv-1".to_string();
    sent_copy.message_id = Some("<server-generated@outlook.com>".to_string());
    sent_copy.subject = "RE: Budget".to_string();
    sent_copy.recipients = vec!["Ada L <Ada@X.com>".to_string()];
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.add_message(sent_copy, EmailCategory::Primary, vec![]);

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    assert!(
        db.get_email("local-sent-out").unwrap().is_none(),
        "heuristic match must remove the synthetic row"
    );
    assert!(db.get_email("graph-77").unwrap().is_some());
    let thread = db.get_thread("acc-rec2", "conv-1").unwrap();
    assert_eq!(thread.len(), 1, "no duplicate in the conversation");
}

#[tokio::test]
async fn sync_does_not_duplicate_gmail_optimistic_row() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rec3", "me@example.com")).unwrap();
    let account = db.get_account("acc-rec3").unwrap().unwrap();
    let now = chrono::Utc::now().timestamp();

    // Gmail optimistic row is keyed by the REAL provider id (not pending).
    let mut optimistic = make_email_with("gm-real-9", "acc-rec3", now, "me@example.com", "inbox");
    optimistic.body = "optimistic body".to_string();
    db.insert_sent_email_local(&optimistic, false).unwrap();

    // The main pass later lists the same id (Gmail's in:sent shows the copy).
    let mut provider_copy = make_email_with("gm-real-9", "acc-rec3", now, "me@example.com", "inbox");
    provider_copy.body = "provider body".to_string();
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.add_message(provider_copy, EmailCategory::Primary, vec![]);

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let all = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-rec3"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    assert_eq!(all.len(), 1, "existing-id dedup keeps a single row");
    assert_eq!(
        db.get_email_body("gm-real-9").unwrap(),
        "optimistic body",
        "already-stored row is not re-downloaded"
    );
}

#[tokio::test]
async fn sync_unflags_stale_pending_rows_instead_of_leaving_them_in_limbo() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rec4", "me@example.com")).unwrap();
    let account = db.get_account("acc-rec4").unwrap().unwrap();

    // A pending row from >24h ago that reconciliation never matched.
    let stale = make_email_with("local-sent-old", "acc-rec4", 1000, "me@example.com", "sent");
    db.insert_sent_email_local(&stale, true).unwrap();

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(FakeEmailProvider::new("me@example.com", "Me")),
    )
    .await
    .expect("sync_account_with_provider");

    assert!(
        db.get_pending_sent_emails("acc-rec4").unwrap().is_empty(),
        "stale pending flag must be cleared"
    );
    assert!(
        db.get_email("local-sent-old").unwrap().is_some(),
        "the email itself is kept — it was genuinely sent"
    );
}

#[tokio::test]
async fn sync_with_provider_deduplicates_existing_emails() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-dd", "dd@example.com")).unwrap();
    let account = db.get_account("acc-dd").unwrap().unwrap();

    // Pre-populate with one email that already exists
    let existing = make_email_with("existing-1", "acc-dd", 1000, "old@x.com", "inbox");
    db.insert_email(&existing).unwrap();

    // FakeEmailProvider returns the same existing email PLUS one new one
    let provider = FakeEmailProvider::new("dd@example.com", "Dd");
    provider.add_message(existing.clone(), EmailCategory::Primary, vec![]);
    provider.add_message(
        make_email_with("new-1", "acc-dd", 2000, "new@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-dd"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    assert_eq!(
        emails.len(),
        2,
        "existing email must not be duplicated; only the new one is added"
    );
    let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"existing-1"));
    assert!(ids.contains(&"new-1"));
}

#[tokio::test]
async fn sync_with_provider_incremental_uses_latest_timestamp() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-inc", "inc@example.com")).unwrap();
    let account = db.get_account("acc-inc").unwrap().unwrap();

    // Pre-populate with an email at timestamp 1000
    db.insert_email(&make_email_with("old-1", "acc-inc", 1000, "old@x.com", "inbox"))
        .unwrap();

    // Provider has one old message (ts=1000) and one new (ts=2000)
    let provider = FakeEmailProvider::new("inc@example.com", "Inc");
    provider.add_message(
        make_email_with("old-1", "acc-inc", 1000, "old@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        make_email_with("new-2", "acc-inc", 2000, "new@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    // Only the new email should be added (old-1 is already there)
    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-inc"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    assert_eq!(emails.len(), 2, "total must be old + new");
    let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"new-2"), "new email must be synced");
}

#[tokio::test]
async fn sync_with_provider_no_new_emails_leaves_db_unchanged() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-noop", "noop@example.com"))
        .unwrap();
    let account = db.get_account("acc-noop").unwrap().unwrap();

    let existing = make_email_with("e-existing", "acc-noop", 1000, "x@x.com", "inbox");
    db.insert_email(&existing).unwrap();

    // Provider only returns already-known email
    let provider = FakeEmailProvider::new("noop@example.com", "Noop");
    provider.add_message(existing, EmailCategory::Primary, vec![]);

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-noop"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    assert_eq!(emails.len(), 1, "no emails must be added when nothing is new");
}

#[tokio::test]
async fn inbox_incremental_watermark_is_not_poisoned_by_sent_timestamp() {
    // Regression for: "Gmail last received email never appears."
    //
    // The incremental sync watermark must be the latest INBOX timestamp,
    // not the latest timestamp across all mailboxes. Otherwise sending a
    // reply pushes the watermark ahead of any received emails that
    // landed between syncs but before the sent email's timestamp, and
    // those received emails are silently missed forever.
    //
    // Scenario:
    //   - DB has one received inbox email at ts=1000 (last sync).
    //   - User sends a reply at ts=5000 — stored locally with mailbox='sent'.
    //   - Meanwhile a new email arrives in inbox at ts=2000 (1000 < 2000 < 5000).
    //   - Next sync: provider's `list_messages(after_timestamp=?)` is
    //     called with the inbox watermark. With the bug it's `after:5000`
    //     and the ts=2000 email is filtered out at the provider; with the
    //     fix it's `after:1000` and the ts=2000 email is picked up.
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-watermark", "wm@example.com"))
        .unwrap();
    let account = db.get_account("acc-watermark").unwrap().unwrap();

    // Pre-existing state: one received email at ts=1000 + one locally
    // stored sent email at ts=5000.
    db.insert_email(&make_email_with(
        "received-old",
        "acc-watermark",
        1000,
        "external@x.com",
        "inbox",
    ))
    .unwrap();
    db.insert_email(&make_email_with(
        "sent-reply",
        "acc-watermark",
        5000,
        "wm@example.com",
        "sent",
    ))
    .unwrap();

    // Provider has the existing received email + a NEW inbox email at
    // ts=2000 (between the two existing timestamps).
    let provider = FakeEmailProvider::new("wm@example.com", "Wm");
    provider.add_message(
        make_email_with("received-old", "acc-watermark", 1000, "external@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        make_email_with("received-new", "acc-watermark", 2000, "another@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-watermark"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    let ids: std::collections::HashSet<&str> = emails.iter().map(|e| e.id.as_str()).collect();
    assert!(
        ids.contains("received-new"),
        "new inbox email at ts=2000 MUST be synced even though a locally \
         stored sent email at ts=5000 has a later timestamp — got {:?}",
        ids
    );
}

// ── Failing email provider for send/sync error-path tests ──────────────────

struct FailingEmailProvider;

#[async_trait::async_trait]
impl EmailProvider for FailingEmailProvider {
    async fn get_profile(&self) -> emailops_lib::models::error::Result<(String, String)> {
        Ok(("fail@example.com".to_string(), "Failing Provider".to_string()))
    }

    async fn list_messages(
        &self,
        _max_results: u32,
        _page_token: Option<&str>,
        _after_timestamp: Option<i64>,
        _before_timestamp: Option<i64>,
        _label_filter: Option<&str>,
    ) -> emailops_lib::models::error::Result<(Vec<MessageRef>, Option<String>)> {
        Ok((Vec::new(), None))
    }

    async fn get_message(
        &self,
        message_id: &str,
    ) -> emailops_lib::models::error::Result<(emailops_lib::models::Email, EmailCategory, Vec<AttachmentInfo>)> {
        Err(AppError::NotFound(format!("message not found: {message_id}")))
    }

    async fn send_reply(
        &self,
        _from_email: &str,
        _from_name: Option<&str>,
        _to_emails: &[String],
        _cc_emails: &[String],
        _bcc_emails: &[String],
        _target: &emailops_lib::sync::provider::ReplyTarget<'_>,
        _subject: &str,
        _body: &emailops_lib::sync::provider::EmailBody,
        _attachments: &[EmailAttachment],
    ) -> emailops_lib::models::error::Result<emailops_lib::sync::provider::SentMessageMeta> {
        Err(AppError::SyncError("Deliberate provider send failure".to_string()))
    }

    async fn send_new_email(
        &self,
        _from_email: &str,
        _from_name: Option<&str>,
        _to_emails: &[String],
        _cc_emails: &[String],
        _bcc_emails: &[String],
        _subject: &str,
        _body: &emailops_lib::sync::provider::EmailBody,
        _attachments: &[EmailAttachment],
    ) -> emailops_lib::models::error::Result<emailops_lib::sync::provider::SentMessageMeta> {
        Err(AppError::SyncError("Deliberate provider send failure".to_string()))
    }

    async fn fetch_attachment_bytes(
        &self,
        _message_id: &str,
        _attachment_id: &str,
    ) -> emailops_lib::models::error::Result<Vec<u8>> {
        Ok(Vec::new())
    }

    async fn list_mailbox_messages(
        &self,
        _mailbox: ExtraMailbox,
        _max_results: u32,
        _after_timestamp: Option<i64>,
        _before_timestamp: Option<i64>,
    ) -> emailops_lib::models::error::Result<Vec<MessageRef>> {
        Ok(Vec::new())
    }
}

// ── P1: email CRUD — mark as read / soft delete ────────────────────────────

#[tokio::test]
async fn mark_as_read_flips_is_read_flag() {
    let db = test_db();
    db.insert_account(&make_account("acc-r", "r@example.com")).unwrap();
    let email = make_email("e-unread", "acc-r", 1000);
    db.insert_email(&email).unwrap();

    // Starts unread
    let before = db.get_email_by_id("e-unread").unwrap().unwrap();
    assert!(!before.is_read, "email must start unread");

    emailops_lib::services::emails::mark_as_read_with_provider(&db, "e-unread", None)
        .await
        .unwrap();

    let after = db.get_email_by_id("e-unread").unwrap().unwrap();
    assert!(after.is_read, "email must be read after mark_as_read");
    // Other fields unchanged
    assert_eq!(after.subject, before.subject);
    assert_eq!(after.sender_email, before.sender_email);
}

#[tokio::test]
async fn mark_as_read_is_idempotent() {
    let db = test_db();
    db.insert_account(&make_account("acc-r2", "r2@example.com")).unwrap();
    db.insert_email(&make_email("e-r2", "acc-r2", 1000)).unwrap();

    emailops_lib::services::emails::mark_as_read_with_provider(&db, "e-r2", None)
        .await
        .unwrap();
    // Second call must not error
    emailops_lib::services::emails::mark_as_read_with_provider(&db, "e-r2", None)
        .await
        .unwrap();
    assert!(db.get_email_by_id("e-r2").unwrap().unwrap().is_read);
}

// A read-state push that failed (offline, 5xx) used to be lost: the row was
// read locally and unread in every other client, forever.
#[tokio::test]
async fn a_failed_read_push_is_delivered_by_the_next_sync() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rp", "rp@example.com")).unwrap();
    let account = db.get_account("acc-rp").unwrap().unwrap();
    db.insert_email(&make_email("e-rp", "acc-rp", 1000)).unwrap();

    let offline = FakeEmailProvider::new("rp@example.com", "Rp");
    offline.fail_mailbox_writes("network unreachable");
    emailops_lib::services::emails::mark_as_read_with_provider(&db, "e-rp", Some(&offline))
        .await
        .unwrap();
    assert_eq!(db.pending_read_pushes("acc-rp", 10).unwrap().len(), 1);

    let online = FakeEmailProvider::new("rp@example.com", "Rp");
    let calls = online.call_log();
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(online),
    )
    .await
    .expect("sync_account_with_provider");

    assert!(
        calls.read().unwrap().iter().any(|c| c == "set_read_state"),
        "the sync must retry the push"
    );
    assert!(db.pending_read_pushes("acc-rp", 10).unwrap().is_empty());
}

// IMAP ids embed a UID. After the server rebuilt the inbox, a new message
// landed on a UID the app already had a row for — and was dropped as "already
// synced", while the stored row pointed at the wrong message.
#[tokio::test]
async fn a_renumbered_imap_inbox_keeps_its_rows_and_still_receives_new_mail() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    let mut account = make_account("acc-uv", "uv@example.com");
    account.provider = "imap".to_string();
    db.insert_account(&account).unwrap();
    let account = db.get_account("acc-uv").unwrap().unwrap();

    let mut stored = make_email_with("acc-uv::5", "acc-uv", 1_000, "a@example.com", "inbox");
    stored.message_id = Some("<old@example.com>".to_string());
    stored.subject = "stored before the rebuild".to_string();
    stored.is_read = true;
    db.insert_email(&stored).unwrap();
    db.set_folder_uid_validity("acc-uv", "inbox", 100).unwrap();

    // The rebuilt mailbox: the stored message now sits at UID 9, and UID 5
    // belongs to a message that arrived afterwards.
    let provider = FakeEmailProvider::new("uv@example.com", "Uv");
    provider.set_folder_uid_validity("inbox", "acc-uv::", 200);
    let mut moved = stored.clone();
    moved.id = "acc-uv::9".to_string();
    provider.add_message(moved, EmailCategory::Primary, vec![]);
    let mut arrived = make_email_with("acc-uv::5", "acc-uv", 2_000, "b@example.com", "inbox");
    arrived.message_id = Some("<new@example.com>".to_string());
    arrived.subject = "arrived after the rebuild".to_string();
    provider.add_message(arrived, EmailCategory::Primary, vec![]);

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let at_nine = db.get_email_by_id("acc-uv::9").unwrap().expect("re-keyed row");
    assert_eq!(at_nine.subject, "stored before the rebuild");
    assert!(at_nine.is_read, "local state travels with the row");
    let at_five = db.get_email_by_id("acc-uv::5").unwrap().expect("new mail stored");
    assert_eq!(
        at_five.subject, "arrived after the rebuild",
        "the new message must not be dropped as already synced"
    );
    assert_eq!(db.get_folder_uid_validity("acc-uv", "inbox").unwrap(), Some(200));
}

#[test]
fn delete_email_hides_it_from_get_emails() {
    let db = test_db();
    db.insert_account(&make_account("acc-del", "del@example.com")).unwrap();
    db.insert_email(&make_email("e-to-delete", "acc-del", 1000)).unwrap();
    db.insert_email(&make_email("e-keep", "acc-del", 2000)).unwrap();

    db.delete_email("e-to-delete").unwrap();

    // get_emails must exclude the soft-deleted email
    let emails = db
        .get_emails(
            emailops_lib::db::AccountScope::Account("acc-del"),
            50,
            0,
            None,
            None,
            None,
            false,
        )
        .unwrap();
    let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
    assert!(
        !ids.contains(&"e-to-delete"),
        "soft-deleted email must be excluded from listing"
    );
    assert!(ids.contains(&"e-keep"), "non-deleted email must still appear");
}

#[test]
fn delete_email_still_visible_in_exist_batch() {
    // emails_exist_batch must return true for soft-deleted rows so the sync
    // layer never re-downloads an email the user has deleted.
    let db = test_db();
    db.insert_account(&make_account("acc-eb", "eb@example.com")).unwrap();
    db.insert_email(&make_email("e-soft", "acc-eb", 1000)).unwrap();
    db.delete_email("e-soft").unwrap();

    let existing = db.emails_exist_batch(&["e-soft".to_string()]).unwrap();
    assert!(
        existing.contains("e-soft"),
        "soft-deleted email must appear in exist_batch to prevent re-download"
    );
}

// ── P1: account re-add after delete ───────────────────────────────────────

#[test]
fn re_add_same_email_after_account_delete_succeeds() {
    let db = test_db();
    db.insert_account(&make_account("acc-orig", "same@example.com"))
        .unwrap();
    db.delete_account("acc-orig").unwrap();

    // Re-inserting with the same email address (new ID) must not fail
    let new_acc = Account {
        id: "acc-new".to_string(),
        provider: "gmail".to_string(),
        email: "same@example.com".to_string(),
        name: "Re-added User".to_string(),
        created_at: 2_000_000,
        sort_order: 0,
        enabled: true,
        sync_from_timestamp: None,
        color: AccountColor::Blue,
    };
    db.insert_account(&new_acc).unwrap();

    assert!(db.account_exists_by_email("same@example.com").unwrap());
    let fetched = db.get_account("acc-new").unwrap().unwrap();
    assert_eq!(fetched.name, "Re-added User");
}

// ── P0: sync sets status to idle on success ───────────────────────────────

#[tokio::test]
async fn sync_sets_status_idle_on_success() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-si", "si@example.com")).unwrap();
    let account = db.get_account("acc-si").unwrap().unwrap();

    let provider = FakeEmailProvider::new("si@example.com", "Si");
    provider.add_message(
        make_email_with("msg-si", "acc-si", 5000, "x@y.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync must succeed");

    let status = db.get_sync_status("acc-si").unwrap();
    assert_eq!(status.status, "idle", "sync status must be idle after successful sync");
    assert!(
        status.last_sync_at.is_some(),
        "last_sync_at must be set after successful sync"
    );
}

#[tokio::test]
async fn sync_sets_status_idle_on_no_new_emails() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-si2", "si2@example.com")).unwrap();
    let account = db.get_account("acc-si2").unwrap().unwrap();

    // Provider returns nothing new
    let provider = FakeEmailProvider::new("si2@example.com", "Si2");

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync must succeed even with no new emails");

    let status = db.get_sync_status("acc-si2").unwrap();
    assert_eq!(status.status, "idle", "sync status must be idle when nothing new");
    assert!(status.last_sync_at.is_some(), "last_sync_at must be recorded");
}

// ── P1: FTS keyword search ─────────────────────────────────────────────────

#[test]
fn search_emails_fts_keyword_finds_matching_email() {
    let db = test_db();
    db.insert_account(&make_account("acc-fts", "fts@example.com")).unwrap();

    // Use insert_emails_batch so the FTS index is populated
    let mut distinctive = make_email("e-distinctive", "acc-fts", 1000);
    distinctive.subject = "Zetamorphic invoice discussion".to_string();
    distinctive.snippet = "zetamorphic content here".to_string();
    distinctive.body = "This email contains zetamorphic subject matter for testing purposes".to_string();

    let mut other = make_email("e-other", "acc-fts", 2000);
    other.subject = "Ordinary email subject".to_string();
    other.body = "Nothing distinctive in this one".to_string();

    db.insert_emails_batch(&[distinctive, other]).unwrap();

    let results = db
        .search_emails("acc-fts", "zetamorphic", None, None, None, None, None, None, None, 10)
        .unwrap();
    let ids: Vec<&str> = results.iter().map(|e| e.id.as_str()).collect();
    assert!(
        ids.contains(&"e-distinctive"),
        "FTS must find email with matching keyword"
    );
    assert!(!ids.contains(&"e-other"), "FTS must not return unrelated email");
}

#[test]
fn search_emails_fts_is_account_scoped() {
    let db = test_db();
    db.insert_account(&make_account("acc-a", "a@example.com")).unwrap();
    db.insert_account(&make_account("acc-b", "b@example.com")).unwrap();

    let mut email_a = make_email("e-acc-a", "acc-a", 1000);
    email_a.subject = "Zytoplankton discovery report".to_string();
    email_a.body = "zytoplankton".to_string();

    let mut email_b = make_email("e-acc-b", "acc-b", 1000);
    email_b.subject = "Zytoplankton discovery report".to_string();
    email_b.body = "zytoplankton".to_string();

    db.insert_emails_batch(&[email_a, email_b]).unwrap();

    let results_a = db
        .search_emails("acc-a", "zytoplankton", None, None, None, None, None, None, None, 10)
        .unwrap();
    let results_b = db
        .search_emails("acc-b", "zytoplankton", None, None, None, None, None, None, None, 10)
        .unwrap();

    let ids_a: Vec<&str> = results_a.iter().map(|e| e.id.as_str()).collect();
    let ids_b: Vec<&str> = results_b.iter().map(|e| e.id.as_str()).collect();

    assert!(ids_a.contains(&"e-acc-a"), "acc-a search must return acc-a's email");
    assert!(
        !ids_a.contains(&"e-acc-b"),
        "acc-a search must not return acc-b's email"
    );
    assert!(ids_b.contains(&"e-acc-b"), "acc-b search must return acc-b's email");
    assert!(
        !ids_b.contains(&"e-acc-a"),
        "acc-b search must not return acc-a's email"
    );
}

// ── P0: send service — provider failure path ──────────────────────────────

#[tokio::test]
async fn send_reply_failing_provider_returns_error() {
    let db = test_db();
    db.insert_account(&make_account("acc-fp", "fp@example.com")).unwrap();
    let email = make_email_with("orig-fp", "acc-fp", 1000, "sender@other.com", "inbox");
    db.insert_email(&email).unwrap();

    let result = emailops_lib::services::emails::send_reply_with_provider(
        &db,
        "orig-fp",
        &emailops_lib::sync::provider::EmailBody::plain("reply body"),
        None,
        None,
        None,
        Vec::new(),
        None,
        vec![],
        &FailingEmailProvider,
    )
    .await;

    assert!(result.is_err(), "must return error when provider send fails");
}

#[tokio::test]
async fn send_new_email_failing_provider_returns_error() {
    let db = test_db();
    db.insert_account(&make_account("acc-fp2", "fp2@example.com")).unwrap();

    let result = emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-fp2",
        vec!["to@dest.com".to_string()],
        vec![],
        Vec::new(),
        "Subject",
        &emailops_lib::sync::provider::EmailBody::plain("Body"),
        vec![],
        &FailingEmailProvider,
    )
    .await;

    assert!(result.is_err(), "must return error when provider send fails");
}

// ── P1: sync — list_messages error propagation ────────────────────────────
//
// A provider whose list_messages always fails. Used to verify that sync
// propagates network/API errors rather than silently swallowing them.

struct ListFailingEmailProvider;

#[async_trait::async_trait]
impl EmailProvider for ListFailingEmailProvider {
    async fn get_profile(&self) -> emailops_lib::models::error::Result<(String, String)> {
        Ok(("listfail@example.com".to_string(), "List Fail".to_string()))
    }

    async fn list_messages(
        &self,
        _max_results: u32,
        _page_token: Option<&str>,
        _after_timestamp: Option<i64>,
        _before_timestamp: Option<i64>,
        _label_filter: Option<&str>,
    ) -> emailops_lib::models::error::Result<(Vec<MessageRef>, Option<String>)> {
        Err(AppError::SyncError("deliberate list_messages failure".to_string()))
    }

    async fn get_message(
        &self,
        _message_id: &str,
    ) -> emailops_lib::models::error::Result<(emailops_lib::models::Email, EmailCategory, Vec<AttachmentInfo>)> {
        unimplemented!()
    }

    async fn send_reply(
        &self,
        _from_email: &str,
        _from_name: Option<&str>,
        _to_emails: &[String],
        _cc_emails: &[String],
        _bcc_emails: &[String],
        _target: &emailops_lib::sync::provider::ReplyTarget<'_>,
        _subject: &str,
        _body: &emailops_lib::sync::provider::EmailBody,
        _attachments: &[EmailAttachment],
    ) -> emailops_lib::models::error::Result<emailops_lib::sync::provider::SentMessageMeta> {
        unimplemented!()
    }

    async fn send_new_email(
        &self,
        _from_email: &str,
        _from_name: Option<&str>,
        _to_emails: &[String],
        _cc_emails: &[String],
        _bcc_emails: &[String],
        _subject: &str,
        _body: &emailops_lib::sync::provider::EmailBody,
        _attachments: &[EmailAttachment],
    ) -> emailops_lib::models::error::Result<emailops_lib::sync::provider::SentMessageMeta> {
        unimplemented!()
    }

    async fn fetch_attachment_bytes(
        &self,
        _message_id: &str,
        _attachment_id: &str,
    ) -> emailops_lib::models::error::Result<Vec<u8>> {
        unimplemented!()
    }

    async fn list_mailbox_messages(
        &self,
        _mailbox: ExtraMailbox,
        _max_results: u32,
        _after_timestamp: Option<i64>,
        _before_timestamp: Option<i64>,
    ) -> emailops_lib::models::error::Result<Vec<MessageRef>> {
        unimplemented!()
    }
}

#[tokio::test]
async fn sync_list_error_propagates() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-lf", "lf@example.com")).unwrap();
    let account = db.get_account("acc-lf").unwrap().unwrap();

    let (abort_flags, ai_queue) = test_sync_state();
    let result = emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(ListFailingEmailProvider),
    )
    .await;

    assert!(result.is_err(), "sync must propagate list_messages failure");
}

// ── Lenses: runner integration ─────────────────────────────────────────────

/// Backfill is idempotent: running it twice on the same email produces exactly
/// one lens_rows entry. The second run skips already-completed rows without
/// calling the AI provider.
#[tokio::test]
async fn lens_backfill_idempotent() {
    let db = test_db();
    db.insert_account(&make_account("acc-li", "li@example.com")).unwrap();
    db.insert_email(&make_email("e-li-1", "acc-li", 1000)).unwrap();

    let lens = db.create_lens(&make_lens_input("Idempotent lens")).unwrap();

    let fake = Arc::new(FakeAiProvider::new());
    // One canned response: consumed by the first backfill. Second backfill
    // must skip the completed row without calling the AI.
    fake.push_chat_response(r#"{"amount": 42.0}"#);

    emailops_lib::services::lenses::runner::backfill_lens(db.clone(), fake.clone(), lens.id.clone(), None, None)
        .await
        .expect("first backfill");

    emailops_lib::services::lenses::runner::backfill_lens(db.clone(), fake.clone(), lens.id.clone(), None, None)
        .await
        .expect("second backfill");

    let page = db.get_lens_rows(&lens.id, None, 50, 0).unwrap();
    assert_eq!(page.rows.len(), 1, "idempotent backfill must not duplicate rows");
    assert_eq!(page.rows[0].email_id, "e-li-1");
    assert_eq!(page.rows[0].status, "ok");
}

/// on_emails_synced processes newly synced email IDs against enabled lenses
/// and creates lens_rows for matching emails.
#[tokio::test]
async fn lens_on_emails_synced_extracts_matching() {
    let db = test_db();
    db.insert_account(&make_account("acc-los", "los@example.com")).unwrap();
    db.insert_email(&make_email("e-los-1", "acc-los", 1000)).unwrap();

    let lens = db.create_lens(&make_lens_input("Sync hook lens")).unwrap();

    let fake = Arc::new(FakeAiProvider::new());
    fake.push_chat_response(r#"{"amount": 99.0}"#);

    let n = emailops_lib::services::lenses::runner::on_emails_synced(
        db.clone(),
        fake.clone(),
        &["e-los-1".to_string()],
        None,
    )
    .await
    .expect("on_emails_synced");

    assert_eq!(n, 1, "one extraction must be performed");
    assert!(
        db.lens_row_exists(&lens.id, "e-los-1").unwrap(),
        "lens row must be persisted after sync hook"
    );
}

/// Deleting a lens must also remove its rows, runs, and exclusions. The explicit
/// transaction in delete_lens replaces the missing ON DELETE CASCADE.
#[tokio::test]
async fn lens_delete_cascades_rows() {
    let db = test_db();
    db.insert_account(&make_account("acc-ldc", "ldc@example.com")).unwrap();
    db.insert_email(&make_email("e-ldc-1", "acc-ldc", 1000)).unwrap();

    let lens = db.create_lens(&make_lens_input("Delete cascade lens")).unwrap();
    let lens_id = lens.id.clone();

    let fake = Arc::new(FakeAiProvider::new());
    fake.push_chat_response(r#"{"amount": 7.0}"#);

    emailops_lib::services::lenses::runner::backfill_lens(db.clone(), fake.clone(), lens_id.clone(), None, None)
        .await
        .expect("backfill");

    // Confirm row was created before deletion.
    assert!(
        db.lens_row_exists(&lens_id, "e-ldc-1").unwrap(),
        "row must exist before delete"
    );

    db.delete_lens(&lens_id).expect("delete_lens");

    // The lens itself must be gone.
    assert!(
        db.list_lenses().unwrap().is_empty(),
        "lens must be removed from lenses table"
    );
    // The rows must be cleaned up by the explicit DELETE in delete_lens.
    let page = db.get_lens_rows(&lens_id, None, 50, 0).unwrap();
    assert!(page.rows.is_empty(), "lens_rows must be removed when lens is deleted");
}

// ── Lenses: regression — category case-insensitivity in on_emails_synced ──
//
// Sync writes email.category lowercase ("primary", "updates"). The Lens scope
// editor sends capitalized names ("Primary", "Updates"). email_matches_scope
// (used by on_emails_synced) was doing a case-sensitive contains() check,
// so inbox emails were silently skipped on every sync hook call.
// scope::evaluate (used by backfill) was already correct because it uses
// LOWER(e.category). This regression test pins the fix.

/// on_emails_synced must process an email whose DB-stored category is lowercase
/// ("primary") when the Lens scope uses the UI-capitalized form ("Primary").
#[tokio::test]
async fn on_emails_synced_category_case_insensitive() {
    use emailops_lib::models::lens::Direction;

    let db = test_db();
    db.insert_account(&make_account("acc-cat", "cat@example.com")).unwrap();

    // Sync writes category as lowercase — this is the real production state.
    // Use a timestamp close to "now" so the test isn't sensitive to the wall clock.
    let recent_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        - 86_400; // yesterday
    let mut email = make_email("e-cat-1", "acc-cat", recent_ts);
    email.category = "primary".to_string();
    email.mailbox = "inbox".to_string();
    db.insert_email(&email).unwrap();

    // Scope uses the UI-capitalized form sent from the frontend.
    // No date_range so the test only exercises category case-sensitivity.
    let input = CreateLensInput {
        name: "Category case test".to_string(),
        icon: None,
        template_key: None,
        account_id: None,
        scope: LensScope {
            categories: Some(vec!["Primary".to_string()]),
            mailboxes: Some(vec!["inbox".to_string()]),
            direction: Some(Direction::Inbound),
            ..Default::default()
        },
        schema: emailops_lib::models::lens::LensSchema {
            columns: vec![LensColumn {
                key: "amount".to_string(),
                label: "Amount".to_string(),
                column_type: LensColumnType::Number,
                description: "Amount".to_string(),
                enum_values: None,
                required: false,
                is_unique_key: false,
            }],
        },
        prompt_text: "Extract amount.".to_string(),
        model_provider: None,
        model_name: None,
    };
    let lens = db.create_lens(&input).unwrap();

    let fake = Arc::new(FakeAiProvider::new());
    fake.push_chat_response(r#"{"amount": 5.0}"#);

    let n = emailops_lib::services::lenses::runner::on_emails_synced(db.clone(), fake, &["e-cat-1".to_string()], None)
        .await
        .expect("on_emails_synced");

    assert_eq!(
        n, 1,
        "on_emails_synced must process the email even though scope uses 'Primary' \
         and DB stores 'primary'"
    );
    assert!(
        db.lens_row_exists(&lens.id, "e-cat-1").unwrap(),
        "lens row must be created for the email"
    );
}

// ── P1: tag filter ─────────────────────────────────────────────────────────

/// get_filtered_emails with tag_type+tag_value returns only emails carrying
/// that tag. Untagged emails in the same account must not appear.
#[test]
fn get_filtered_emails_by_tag_returns_only_tagged() {
    let db = test_db();
    db.insert_account(&make_account("acc-tag", "tag@example.com")).unwrap();
    let tagged = make_email_with("e-tagged", "acc-tag", 2000, "a@x.com", "inbox");
    let untagged = make_email_with("e-untagged", "acc-tag", 1000, "b@y.com", "inbox");
    db.insert_email(&tagged).unwrap();
    db.insert_email(&untagged).unwrap();

    db.upsert_email_tag("e-tagged", "priority", "urgent", None).unwrap();

    let result = db
        .get_filtered_emails(
            emailops_lib::db::AccountScope::Account("acc-tag"),
            "priority",
            "urgent",
            &emailops_lib::models::EmailWindow::default(),
            50,
            0,
        )
        .unwrap();

    let ids: Vec<&str> = result.emails.iter().map(|e| e.id.as_str()).collect();
    assert!(
        ids.contains(&"e-tagged"),
        "tagged email must appear in filtered results"
    );
    assert!(
        !ids.contains(&"e-untagged"),
        "untagged email must not appear in filtered results"
    );
}

// ── P1: send validation ────────────────────────────────────────────────────

/// `send_new_email_with_provider` must return an error immediately when the
/// recipient list is empty — before the provider is contacted. This prevents
/// sending a blank-recipient email to the SMTP/Gmail API which would either
/// silently drop it or return an ambiguous error.
#[tokio::test]
async fn send_new_email_empty_to_returns_validation_error() {
    let db = test_db();
    db.insert_account(&make_account("acc-val", "val@example.com")).unwrap();
    let provider = FakeEmailProvider::new("val@example.com", "Val");

    let result = emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-val",
        vec![], // ← empty To
        vec![],
        Vec::new(),
        "Hello",
        &emailops_lib::sync::provider::EmailBody::plain("body"),
        vec![],
        &provider,
    )
    .await;

    assert!(result.is_err(), "empty To must return an error");
    // Provider must NOT have been called — validation fires before any I/O.
    assert!(
        provider.sent().is_empty(),
        "provider must not be called when To is empty"
    );
}

/// A Subject with an embedded newline must be rejected to prevent SMTP header
/// injection. The check fires before the provider is contacted.
#[tokio::test]
async fn send_new_email_newline_in_subject_returns_validation_error() {
    let db = test_db();
    db.insert_account(&make_account("acc-inj", "inj@example.com")).unwrap();
    let provider = FakeEmailProvider::new("inj@example.com", "Inj");

    let injected_subject = "Legitimate subject\r\nBcc: attacker@evil.com";
    let result = emailops_lib::services::emails::send_new_email_with_provider(
        &db,
        "acc-inj",
        vec!["to@dest.com".to_string()],
        vec![],
        Vec::new(),
        injected_subject,
        &emailops_lib::sync::provider::EmailBody::plain("body"),
        vec![],
        &provider,
    )
    .await;

    assert!(result.is_err(), "subject with newline must be rejected");
    assert!(
        provider.sent().is_empty(),
        "provider must not be called when subject contains newline"
    );
}

// ── P1: filter — no-filter (AllInbox) baseline ────────────────────────────

/// `get_filtered_emails` with no domain/sender/tag filter returns all inbox
/// emails for the account. This is the "AllInbox" baseline: every filter field
/// is None so no WHERE condition restricts the result set beyond account scope
/// and `is_deleted = 0`.
#[test]
fn get_filtered_emails_no_filter_returns_all_inbox_emails() {
    let db = test_db();
    db.insert_account(&make_account("acc-all", "all@example.com")).unwrap();

    db.insert_email(&make_email_with("e1", "acc-all", 3000, "a@x.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e2", "acc-all", 2000, "b@y.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e3", "acc-all", 1000, "c@z.com", "inbox"))
        .unwrap();
    // A different account's email must NOT appear.
    db.insert_account(&make_account("acc-other", "other@example.com"))
        .unwrap();
    db.insert_email(&make_email_with("e-other", "acc-other", 4000, "x@w.com", "inbox"))
        .unwrap();

    let result = db
        .list_threads(
            &ListPlan::default(),
            emailops_lib::db::AccountScope::Account("acc-all"),
            None,
            50,
        )
        .unwrap();

    let ids: Vec<&str> = result.emails.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"e1"), "e1 must be in all-inbox result");
    assert!(ids.contains(&"e2"), "e2 must be in all-inbox result");
    assert!(ids.contains(&"e3"), "e3 must be in all-inbox result");
    assert!(!ids.contains(&"e-other"), "other-account email must not appear");
}

/// `get_filtered_emails` must not return soft-deleted emails even without a
/// filter. Deleted rows stay in the DB (for dedup) but must be hidden from every
/// query path.
#[test]
fn get_filtered_emails_no_filter_excludes_soft_deleted() {
    let db = test_db();
    db.insert_account(&make_account("acc-del", "del@example.com")).unwrap();
    db.insert_email(&make_email_with("e-live", "acc-del", 2000, "a@x.com", "inbox"))
        .unwrap();
    db.insert_email(&make_email_with("e-gone", "acc-del", 1000, "b@y.com", "inbox"))
        .unwrap();
    db.delete_email("e-gone").unwrap();

    let result = db
        .list_threads(
            &ListPlan::default(),
            emailops_lib::db::AccountScope::Account("acc-del"),
            None,
            50,
        )
        .unwrap();

    let ids: Vec<&str> = result.emails.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"e-live"), "live email must appear");
    assert!(!ids.contains(&"e-gone"), "soft-deleted email must NOT appear");
}

// ── P1: contact name canonicalization ──────────────────────────────────────

/// When the same sender address appears with different display names across
/// multiple emails, `get_contacts` must surface exactly one contact entry for
/// that address. SQLite's `MAX(sender)` picks the alphabetically last name —
/// this test pins that behaviour so a future refactor (e.g. most-frequent name)
/// is an intentional change, not an accidental regression.
#[test]
fn get_contacts_deduplicates_same_email_different_display_names() {
    let db = test_db();
    db.insert_account(&make_account("acc-ct", "ct@example.com")).unwrap();

    // Same sender_email, three different display names.
    let mut e1 = make_email_with("e-ct1", "acc-ct", 1000, "alice@corp.com", "inbox");
    e1.sender = "Alice A".to_string();
    let mut e2 = make_email_with("e-ct2", "acc-ct", 2000, "alice@corp.com", "inbox");
    e2.sender = "Alice B".to_string();
    let mut e3 = make_email_with("e-ct3", "acc-ct", 3000, "alice@corp.com", "inbox");
    e3.sender = "Alice Z".to_string();
    db.insert_email(&e1).unwrap();
    db.insert_email(&e2).unwrap();
    db.insert_email(&e3).unwrap();

    let contacts = db.get_contacts("acc-ct").unwrap();

    // Only one entry for alice@corp.com.
    let alice_entries: Vec<_> = contacts.iter().filter(|c| c.email == "alice@corp.com").collect();
    assert_eq!(
        alice_entries.len(),
        1,
        "same sender_email must appear only once in contacts"
    );
    assert_eq!(alice_entries[0].email_count, 3, "email_count must reflect all 3 emails");
    // MAX(sender) = "Alice Z" (alphabetically last). Pin the canonical name.
    assert_eq!(
        alice_entries[0].name, "Alice Z",
        "canonical name must be the MAX(sender) across all emails for this address"
    );
}

// ── Lenses: failure-mode regression tests ─────────────────────────────────
//
// These tests pin the exact conditions that produce "last run failed" in the UI
// vs. "complete with zero rows" vs. "complete with some failed rows". They were
// written to reproduce the user's issue: the sidebar showing a permanent "failed"
// badge with no logs explaining why.
//
// Key invariants:
//   - Run status = "failed"   → only when there is a DB error or an orphan reset
//   - Run status = "complete" → scope matches nothing (0 rows) OR AI fails per-row
//   - Row status  = "failed"  → AI returned an unusable response for that email
//
// The most common cause of a "failed" run badge with no log: the app was quit
// while a run was in progress. reset_orphan_lens_runs() marks it "failed" at
// next startup (now logged as a visible warning in the output panel).

/// Scope that finds no matching emails produces a clean run: status="complete",
/// 0 rows, 0 succeeded, 0 failed. The run must NOT show status="failed".
#[tokio::test]
async fn backfill_scope_no_matches_completes_with_zero_rows() {
    let db = test_db();
    // Account and email exist but scope filters to a different account.
    db.insert_account(&make_account("acc-real", "real@example.com"))
        .unwrap();
    db.insert_email(&make_email("e-real", "acc-real", 1000)).unwrap();

    let mut input = make_lens_input("No-match lens");
    input.scope.account_ids = Some(vec!["nonexistent-account-id".to_string()]);
    let lens = db.create_lens(&input).unwrap();

    let fake = Arc::new(FakeAiProvider::new()); // no responses queued — should not be called

    emailops_lib::services::lenses::runner::backfill_lens(db.clone(), fake.clone(), lens.id.clone(), None, None)
        .await
        .expect("backfill must succeed even with zero scope matches");

    // Run must be "complete", not "failed".
    let runs = db.list_lens_runs(&lens.id, 5).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].status, "complete",
        "run status must be 'complete' when scope matches nothing — not 'failed'"
    );
    assert_eq!(runs[0].processed, 0);
    assert_eq!(runs[0].succeeded, 0);
    assert_eq!(runs[0].failed, 0);

    let page = db.get_lens_rows(&lens.id, None, 50, 0).unwrap();
    assert!(
        page.rows.is_empty(),
        "no rows must be created when scope matches nothing"
    );

    // AI must not have been called at all.
    assert!(
        fake.chat_calls().is_empty(),
        "AI must not be called when scope is empty"
    );
}

/// When the AI returns an empty/invalid response for every email, each row gets
/// status="failed" but the run itself finishes as "complete" (not "failed").
/// This is intentional: per-email AI failures are soft — we log them and move on
/// so one bad email doesn't abort the whole backfill.
#[tokio::test]
async fn backfill_ai_failure_per_row_run_still_completes() {
    let db = test_db();
    db.insert_account(&make_account("acc-ai-fail", "ai@example.com"))
        .unwrap();
    db.insert_email(&make_email("e-ai-fail", "acc-ai-fail", 1000)).unwrap();

    let lens = db.create_lens(&make_lens_input("AI-failure lens")).unwrap();

    // FakeAiProvider with NO queued responses: chat_with_tools returns empty
    // content + no tool_calls → extractor returns ExtractionStatus::Failed.
    let fake = Arc::new(FakeAiProvider::new());

    emailops_lib::services::lenses::runner::backfill_lens(db.clone(), fake.clone(), lens.id.clone(), None, None)
        .await
        .expect("backfill must succeed even when AI fails on every row");

    // Run must be "complete" — AI failures are per-row, not fatal to the run.
    let runs = db.list_lens_runs(&lens.id, 5).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].status, "complete",
        "run status must be 'complete' even when AI fails on all rows — \
         per-row AI failures must NOT flip the run to 'failed'"
    );
    assert_eq!(runs[0].processed, 1, "one email was attempted");
    assert_eq!(runs[0].succeeded, 0);
    assert_eq!(runs[0].failed, 1, "the one attempted row must be counted as failed");

    // The row must exist in lens_rows with status="failed" so it is retried on
    // the next backfill run. `get_lens_rows` intentionally filters to status='ok'
    // (the spreadsheet view only shows successfully-extracted rows), so we use
    // `lens_row_exists` to confirm the DB row was actually written.
    assert!(
        db.lens_row_exists(&lens.id, "e-ai-fail").unwrap(),
        "a lens_row must be created even on AI failure so the email is retried on next backfill"
    );
    // Failed rows must remain eligible for retry (lens_row_completed_or_excluded
    // returns false for them), which is what makes the next backfill pick them back up.
    assert!(
        !db.lens_row_completed_or_excluded(&lens.id, "e-ai-fail").unwrap(),
        "failed rows must not be considered 'completed' — they must be retried next run"
    );
    // The spreadsheet view (get_lens_rows) hides failed rows — only 'ok' rows appear.
    let page = db.get_lens_rows(&lens.id, None, 50, 0).unwrap();
    assert_eq!(
        page.rows.len(),
        0,
        "failed rows must not appear in the spreadsheet view"
    );
}

/// When a scope includes an FTS keyword query, emails whose body/subject does
/// not contain the terms are filtered out at the scope-evaluation stage. The
/// run must complete with "complete" and 0 rows — NOT "failed".
///
/// This is the shape of the user's Lens (scope had
/// `query = "invoice OR receipt OR factura"` but some emails don't match).
#[tokio::test]
async fn backfill_fts_scope_skips_non_matching_emails() {
    use emailops_lib::models::lens::LensScope;

    let db = test_db();
    db.insert_account(&make_account("acc-fts-lens", "fts@example.com"))
        .unwrap();

    // Insert two emails using batch so FTS index is populated.
    let mut matching = make_email("e-fts-match", "acc-fts-lens", 2000);
    matching.subject = "Invoice from Acme".to_string();
    matching.body = "Please find attached invoice INV-001.".to_string();

    let mut non_matching = make_email("e-fts-skip", "acc-fts-lens", 1000);
    non_matching.subject = "Meeting tomorrow".to_string();
    non_matching.body = "Let us sync at 3pm.".to_string();

    db.insert_emails_batch(&[matching, non_matching]).unwrap();

    let mut input = make_lens_input("FTS scope lens");
    input.scope = LensScope {
        query: Some("invoice OR receipt OR factura".to_string()),
        ..Default::default()
    };
    let lens = db.create_lens(&input).unwrap();

    let fake = Arc::new(FakeAiProvider::new());
    // One response for the one email that matches the FTS query.
    fake.push_chat_response(r#"{"amount": 100.0}"#);

    emailops_lib::services::lenses::runner::backfill_lens(db.clone(), fake.clone(), lens.id.clone(), None, None)
        .await
        .expect("backfill");

    let runs = db.list_lens_runs(&lens.id, 5).unwrap();
    assert_eq!(runs[0].status, "complete");
    assert_eq!(runs[0].processed, 1, "only the FTS-matching email should be processed");
    assert_eq!(runs[0].succeeded, 1);

    let page = db.get_lens_rows(&lens.id, None, 50, 0).unwrap();
    assert_eq!(page.rows.len(), 1, "only the invoice email must produce a row");
    assert_eq!(page.rows[0].email_id, "e-fts-match");

    // AI must NOT have been called for the non-matching email.
    assert_eq!(
        fake.chat_calls().len(),
        1,
        "AI must be called exactly once (for the FTS-matching email only)"
    );
}

/// Cancelling a run mid-flight sets status="cancelled", not "failed".
/// The cancel flag is checked between emails. With a single email the run
/// finishes that email then exits cleanly with "cancelled".
#[tokio::test]
async fn backfill_cancelled_sets_status_cancelled_not_failed() {
    use std::sync::atomic::AtomicBool;

    let db = test_db();
    db.insert_account(&make_account("acc-cancel", "cancel@example.com"))
        .unwrap();
    db.insert_email(&make_email("e-cancel", "acc-cancel", 1000)).unwrap();

    let lens = db.create_lens(&make_lens_input("Cancel test lens")).unwrap();

    let fake = Arc::new(FakeAiProvider::new());
    fake.push_chat_response(r#"{"amount": 1.0}"#);

    // Set cancel flag before the run starts — the run checks it between emails.
    // With a single email the run processes it first, then checks the flag and exits.
    let cancel = Arc::new(AtomicBool::new(true));

    emailops_lib::services::lenses::runner::backfill_lens(
        db.clone(),
        fake.clone(),
        lens.id.clone(),
        None,
        Some(cancel),
    )
    .await
    .expect("backfill");

    let runs = db.list_lens_runs(&lens.id, 5).unwrap();
    assert_eq!(
        runs[0].status, "cancelled",
        "cancelled run must show 'cancelled', not 'failed'"
    );
}

// ── Extra mailbox sync (Sent / Spam / Trash) ───────────────────────────────
//
// Regression coverage for the production bug where Sent emails between
// 2024-10 and 2025-12 silently never landed in the DB because:
//   1. `ExtraMailbox::all()` did not include `Sent`, so it had no dedicated
//      pass — sent mail relied entirely on the 500-cap inbox query.
//   2. When inbox had no new emails, `sync_account_with_provider`
//      early-returned before reaching `sync_extra_mailboxes`, so even with
//      the new Sent pass enabled a steady-state account would never run it.
//   3. The backfill cursor anchored at the oldest stored timestamp, which
//      skipped gaps inside `[oldest, latest]` — a real-user mailbox with
//      2018 + 2026 sent emails would NEVER reach the missing 2025 ones.
//
// These tests pin those three behaviors down.

/// Build a Sent-mailbox test email. The sender MUST match the account's own
/// email — `get_emails(mailbox="sent")` matches on
/// `sender_email = accounts.email`, so anything else is invisible to that
/// query even though the row is in `emails` with `mailbox='sent'`.
fn sent_email(id: &str, account_id: &str, account_email: &str, timestamp: i64) -> Email {
    make_email_with(id, account_id, timestamp, account_email, "sent")
}

fn spam_email(id: &str, account_id: &str, timestamp: i64) -> Email {
    make_email_with(id, account_id, timestamp, "junk@spam.com", "spam")
}

fn trash_email(id: &str, account_id: &str, timestamp: i64) -> Email {
    make_email_with(id, account_id, timestamp, "deleted@x.com", "trash")
}

/// IDs of rows for an account in the given mailbox, queried directly via the
/// `mailbox` column. Tests use this instead of `db.get_emails(.., Some("sent"))`
/// because the "sent view" filters by `sender_email = accounts.email`, which
/// projects out rows whose sender doesn't match. We're verifying the sync
/// layer's storage, not the view layer's projection.
fn ids_in_mailbox(db: &Database, account_id: &str, mailbox: &str) -> std::collections::HashSet<String> {
    use rusqlite::params;
    let conn = db.reader();
    let mut stmt = conn
        .prepare(
            "SELECT id FROM emails
             WHERE account_id = ?1 AND mailbox = ?2 AND is_deleted = 0",
        )
        .expect("prepare ids_in_mailbox");
    stmt.query_map(params![account_id, mailbox], |row| row.get::<_, String>(0))
        .expect("query ids_in_mailbox")
        .filter_map(|r| r.ok())
        .collect()
}

#[test]
fn extra_mailbox_all_includes_sent_spam_trash() {
    let all = ExtraMailbox::all();
    assert!(
        all.contains(&ExtraMailbox::Sent),
        "Sent MUST be in ExtraMailbox::all — without it, sent mail relies on the capped inbox pass"
    );
    assert!(all.contains(&ExtraMailbox::Spam));
    assert!(all.contains(&ExtraMailbox::Trash));
}

#[tokio::test]
async fn sync_ingests_sent_via_dedicated_pass() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-sent", "sent@example.com"))
        .unwrap();
    let account = db.get_account("acc-sent").unwrap().unwrap();

    let provider = FakeEmailProvider::new("sent@example.com", "Sent");
    // No inbox messages — the main pass is a no-op.
    provider.add_message(
        sent_email("s-1", "acc-sent", "sent@example.com", 1000),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        sent_email("s-2", "acc-sent", "sent@example.com", 2000),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    // Both sent emails must be stored with mailbox = "sent".
    let ids = ids_in_mailbox(&db, "acc-sent", "sent");
    assert!(ids.contains("s-1"), "s-1 must be stored: {:?}", ids);
    assert!(ids.contains("s-2"), "s-2 must be stored: {:?}", ids);
}

#[tokio::test]
async fn sync_extra_mailboxes_runs_when_inbox_has_no_new_emails() {
    // Regression: when inbox is "up to date" (no new emails), the early
    // return must NOT skip the Sent / Spam / Trash pass — that was the
    // production bug where a steady-state account never recovered missing
    // sent mail.
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-idle", "idle@example.com"))
        .unwrap();
    let account = db.get_account("acc-idle").unwrap().unwrap();

    let provider = FakeEmailProvider::new("idle@example.com", "Idle");
    // Zero inbox messages, but the user has a sent email that needs syncing.
    provider.add_message(
        sent_email("s-only", "acc-idle", "idle@example.com", 5000),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let ids = ids_in_mailbox(&db, "acc-idle", "sent");
    assert!(
        ids.contains("s-only"),
        "extra mailbox sync MUST run even when inbox has zero new emails — got {:?}",
        ids
    );
}

#[tokio::test]
async fn sync_with_no_new_emails_emits_no_up_to_date_log() {
    // When nothing new is downloaded, the output panel should stay quiet —
    // no "All messages already synced" / "nothing new" line. Those lines were
    // pure noise on idle syncs.
    let logger = emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-quiet", "quiet@example.com"))
        .unwrap();
    let account = db.get_account("acc-quiet").unwrap().unwrap();

    // Provider with no messages at all → new_count == 0.
    let provider = FakeEmailProvider::new("quiet@example.com", "Quiet");

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let noisy: Vec<_> = logger
        .events()
        .into_iter()
        .filter(|e| {
            e.source == "sync"
                && (e.message.contains("already synced")
                    || e.message.contains("nothing new")
                    || e.message.contains("up to date"))
        })
        .collect();
    assert!(
        noisy.is_empty(),
        "idle sync must not emit up-to-date / nothing-new log lines, got: {:?}",
        noisy
    );
    emailops_lib::services::logger::install(std::sync::Arc::new(emailops_lib::services::logger::NoopLogger));
}

#[tokio::test]
async fn sync_ingests_spam_and_trash_into_correct_mailboxes() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-st", "st@example.com")).unwrap();
    let account = db.get_account("acc-st").unwrap().unwrap();

    let provider = FakeEmailProvider::new("st@example.com", "St");
    provider.add_message(spam_email("sp-1", "acc-st", 1000), EmailCategory::Primary, vec![]);
    provider.add_message(trash_email("tr-1", "acc-st", 2000), EmailCategory::Primary, vec![]);

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");

    let spam_ids = ids_in_mailbox(&db, "acc-st", "spam");
    let trash_ids = ids_in_mailbox(&db, "acc-st", "trash");
    assert!(spam_ids.contains("sp-1"), "spam mailbox must contain sp-1");
    assert!(trash_ids.contains("tr-1"), "trash mailbox must contain tr-1");
}

#[tokio::test]
async fn extra_mailbox_forward_watermark_advances_and_filters_next_sync() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-wm", "wm@example.com")).unwrap();
    let account = db.get_account("acc-wm").unwrap().unwrap();

    // First sync: provider has one sent email at ts=1000.
    {
        let provider = FakeEmailProvider::new("wm@example.com", "Wm");
        provider.add_message(
            sent_email("s-old", "acc-wm", "wm@example.com", 1000),
            EmailCategory::Primary,
            vec![],
        );
        let (abort_flags, ai_queue) = test_sync_state();
        emailops_lib::services::emails::sync_account_with_provider(
            &db,
            &account,
            std::path::Path::new("/tmp"),
            None,
            ai_queue,
            abort_flags,
            Box::new(provider),
        )
        .await
        .expect("first sync");
    }

    // Watermark for Sent must now be at 1000 (newest ingested ts).
    let watermark = db
        .get_preference("extra_mailbox_sync:acc-wm:sent")
        .unwrap()
        .and_then(|s| s.parse::<i64>().ok());
    assert_eq!(
        watermark,
        Some(1000),
        "forward watermark for Sent must equal newest ingested timestamp"
    );

    // Second sync: provider returns the same old + one new at ts=5000.
    // The forward pass uses `after_timestamp > watermark`, so the old one
    // must NOT be returned again, and only s-new is freshly inserted.
    {
        let provider = FakeEmailProvider::new("wm@example.com", "Wm");
        provider.add_message(
            sent_email("s-old", "acc-wm", "wm@example.com", 1000),
            EmailCategory::Primary,
            vec![],
        );
        provider.add_message(
            sent_email("s-new", "acc-wm", "wm@example.com", 5000),
            EmailCategory::Primary,
            vec![],
        );
        let (abort_flags, ai_queue) = test_sync_state();
        emailops_lib::services::emails::sync_account_with_provider(
            &db,
            &account,
            std::path::Path::new("/tmp"),
            None,
            ai_queue,
            abort_flags,
            Box::new(provider),
        )
        .await
        .expect("second sync");
    }

    let ids = ids_in_mailbox(&db, "acc-wm", "sent");
    assert!(ids.contains("s-old"), "s-old must be present: {:?}", ids);
    assert!(ids.contains("s-new"), "s-new must be present: {:?}", ids);

    let watermark2 = db
        .get_preference("extra_mailbox_sync:acc-wm:sent")
        .unwrap()
        .and_then(|s| s.parse::<i64>().ok());
    assert_eq!(
        watermark2,
        Some(5000),
        "forward watermark must advance to newest ingested timestamp on each sync"
    );
}

#[tokio::test]
async fn extra_mailbox_backfill_fills_interior_gap() {
    // The actual production-impacting bug shape:
    // DB already has Sent emails at ts=1 (very old) and ts=NOW.
    // Provider has a middle Sent email at ts=500_000 that's missing from DB.
    // Forward incremental cannot fix this (watermark is already at NOW), so
    // backfill MUST find the interior-gap message by walking from NOW down.
    //
    // The cursor design is the load-bearing piece: anchoring backfill at the
    // oldest stored ts would IMMEDIATELY skip below ts=1, miss the entire
    // interior, and mark done.
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-gap", "gap@example.com")).unwrap();
    let account = db.get_account("acc-gap").unwrap().unwrap();

    // Pre-populate DB with the boundary sent emails (old + recent).
    let recent_ts: i64 = chrono::Utc::now().timestamp();
    db.insert_email(&sent_email("s-2018", "acc-gap", "gap@example.com", 1))
        .unwrap();
    db.insert_email(&sent_email("s-2026", "acc-gap", "gap@example.com", recent_ts))
        .unwrap();

    // Set the forward watermark to the recent ts so forward incremental
    // returns nothing — backfill must be the path that finds the gap.
    db.set_preference("extra_mailbox_sync:acc-gap:sent", &recent_ts.to_string())
        .unwrap();

    // Provider has all three — the missing 2025-shaped one in the middle.
    let provider = FakeEmailProvider::new("gap@example.com", "Gap");
    provider.add_message(
        sent_email("s-2018", "acc-gap", "gap@example.com", 1),
        EmailCategory::Primary,
        vec![],
    );
    let gap_ts = 500_000_i64;
    provider.add_message(
        sent_email("s-gap", "acc-gap", "gap@example.com", gap_ts),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        sent_email("s-2026", "acc-gap", "gap@example.com", recent_ts),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    let ids = ids_in_mailbox(&db, "acc-gap", "sent");
    assert!(
        ids.contains("s-gap"),
        "backfill MUST pick up the interior-gap email — got {:?}",
        ids
    );
    assert!(ids.contains("s-2018"));
    assert!(ids.contains("s-2026"));
}

#[tokio::test]
async fn extra_mailbox_backfill_done_flag_skips_repeat_scans() {
    // Once the backfill has reached the start of mailbox history (empty
    // page from provider), the done flag is set to "1" and subsequent
    // syncs must NOT walk the history again — that would waste API quota.
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-done", "done@example.com"))
        .unwrap();
    let account = db.get_account("acc-done").unwrap().unwrap();

    // Provider has one sent email.
    let provider = FakeEmailProvider::new("done@example.com", "Done");
    provider.add_message(
        sent_email("s-only", "acc-done", "done@example.com", 1000),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("first sync");

    // After one sync that ingested everything available, the backfill
    // should have reached an empty page and marked done.
    let done = db.get_preference("extra_mailbox_backfill:acc-done:sent").unwrap();
    assert_eq!(
        done.as_deref(),
        Some("1"),
        "backfill done flag must be set once provider returns empty page"
    );
}

#[tokio::test]
async fn extra_mailbox_backfill_respects_sync_from_floor() {
    // If the account configures `sync_from_timestamp = T_floor`, the
    // backfill must stop at T_floor and not walk older history. This is the
    // user's "don't bother fetching pre-2020 mail" knob.
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-floor", "floor@example.com"))
        .unwrap();

    // Set sync_from_timestamp = 1_000_000.
    db.update_account_sync_from("acc-floor", Some(1_000_000)).unwrap();
    let account = db.get_account("acc-floor").unwrap().unwrap();

    let provider = FakeEmailProvider::new("floor@example.com", "Floor");
    // Pre-floor sent email — the forward pass on first sync still pulls it
    // (the floor only constrains backfill walking). The point of this test
    // is the BACKFILL stops walking once the cursor crosses the floor.
    provider.add_message(
        sent_email("s-old", "acc-floor", "floor@example.com", 100),
        EmailCategory::Primary,
        vec![],
    );
    // Above the floor — must be ingested.
    provider.add_message(
        sent_email("s-above", "acc-floor", "floor@example.com", 2_000_000),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    // Forward pass also uses no-watermark on first run, so both refs would
    // be returned by `list_mailbox_messages(after=None)`. The forward pass
    // ingests them all without filtering by floor — but the backfill done
    // flag and the floor check together must STILL prevent infinite loops
    // and pre-floor walks. Verify the floor is honored at the done-flag
    // level: once the cursor crosses below the floor, backfill must mark
    // done. We assert s-above is present (forward) and that done is "1".
    let ids = ids_in_mailbox(&db, "acc-floor", "sent");
    assert!(ids.contains("s-above"), "above-floor email must be ingested");

    let done = db.get_preference("extra_mailbox_backfill:acc-floor:sent").unwrap();
    assert_eq!(
        done.as_deref(),
        Some("1"),
        "backfill must mark done so we don't keep walking below the floor"
    );
}

#[tokio::test]
async fn extra_mailbox_backfill_cursor_persists_between_calls() {
    // The backfill cursor pref must be persisted each iteration so that
    // partial progress survives across sync calls. We can't easily force
    // a multi-page descent without raising MAX_BACKFILL_PAGES_PER_SYNC, but
    // we CAN verify the cursor pref exists after a sync that ingested
    // anything via backfill.
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-cur", "cur@example.com")).unwrap();
    let account = db.get_account("acc-cur").unwrap().unwrap();

    let provider = FakeEmailProvider::new("cur@example.com", "Cur");
    provider.add_message(
        sent_email("s-1", "acc-cur", "cur@example.com", 1000),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        sent_email("s-2", "acc-cur", "cur@example.com", 2000),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    let cursor = db.get_preference("extra_mailbox_backfill_cursor:acc-cur:sent").unwrap();
    // The cursor will have advanced to the min timestamp of returned refs
    // (1000) on the first iteration, then the second iteration's empty
    // page set the done flag — so cursor must exist and be <= 1000.
    let cursor_val = cursor.and_then(|s| s.parse::<i64>().ok());
    assert!(
        matches!(cursor_val, Some(ts) if ts <= 1000),
        "backfill cursor must be persisted at or below oldest provider timestamp (got {:?})",
        cursor_val
    );
}

#[tokio::test]
async fn resync_mailbox_full_recovers_gap_and_returns_delta() {
    // The manual recovery path used by the `start_resync_mailbox` Tauri
    // command. It must:
    //   - Reset the per-mailbox backfill done flag and cursor.
    //   - Walk the full history (no `max_pages` cap).
    //   - Return the count of newly inserted emails.
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rec", "rec@example.com")).unwrap();
    let account = db.get_account("acc-rec").unwrap().unwrap();

    // Pre-state: backfill was previously marked done (simulating the old
    // forward-only sync that never picked up Sent).
    db.set_preference("extra_mailbox_backfill:acc-rec:sent", "1").unwrap();
    // One sent email already present (the user's 2026 emails).
    db.insert_email(&sent_email("s-existing", "acc-rec", "rec@example.com", 9999))
        .unwrap();

    // Provider has the existing one PLUS three new ones to recover.
    let provider = FakeEmailProvider::new("rec@example.com", "Rec");
    provider.add_message(
        sent_email("s-existing", "acc-rec", "rec@example.com", 9999),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        sent_email("s-rec-1", "acc-rec", "rec@example.com", 100),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        sent_email("s-rec-2", "acc-rec", "rec@example.com", 200),
        EmailCategory::Primary,
        vec![],
    );
    provider.add_message(
        sent_email("s-rec-3", "acc-rec", "rec@example.com", 300),
        EmailCategory::Primary,
        vec![],
    );

    let inserted = emailops_lib::services::emails::resync_mailbox_full(
        &db,
        &account,
        ExtraMailbox::Sent,
        &provider,
        None,
        Default::default(),
    )
    .await
    .expect("resync_mailbox_full");

    assert_eq!(
        inserted, 3,
        "resync_mailbox_full must report the 3 newly inserted sent emails"
    );

    let ids = ids_in_mailbox(&db, "acc-rec", "sent");
    assert_eq!(
        ids.len(),
        4,
        "DB must now have existing + 3 recovered sent emails: {:?}",
        ids
    );
    for id in &["s-existing", "s-rec-1", "s-rec-2", "s-rec-3"] {
        assert!(ids.contains(*id), "{} must be present after recovery", id);
    }
}

#[tokio::test]
async fn resync_mailbox_full_resets_done_flag_and_cursor() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-reset", "reset@example.com"))
        .unwrap();
    let account = db.get_account("acc-reset").unwrap().unwrap();

    // Pre-state: backfill marked done AND cursor stuck at a high value
    // (simulating prior incomplete progress).
    db.set_preference("extra_mailbox_backfill:acc-reset:sent", "1").unwrap();
    db.set_preference("extra_mailbox_backfill_cursor:acc-reset:sent", "1")
        .unwrap();

    // Provider has no messages, so resync just resets state and produces 0 inserts.
    let provider = FakeEmailProvider::new("reset@example.com", "Reset");

    let inserted = emailops_lib::services::emails::resync_mailbox_full(
        &db,
        &account,
        ExtraMailbox::Sent,
        &provider,
        None,
        Default::default(),
    )
    .await
    .expect("resync_mailbox_full");

    assert_eq!(inserted, 0, "no provider messages → 0 inserted");

    // Cursor must have been reset to a fresh "now" value, much larger than 1.
    let cursor = db
        .get_preference("extra_mailbox_backfill_cursor:acc-reset:sent")
        .unwrap()
        .and_then(|s| s.parse::<i64>().ok())
        .expect("cursor pref must exist after reset");
    assert!(
        cursor > 1_000_000,
        "resync_mailbox_full must reset cursor to ~now() (got {})",
        cursor
    );

    // After running, the backfill must be marked done again (empty
    // provider → reached end of history immediately), but that's OK
    // because we already walked it fresh.
    let done = db.get_preference("extra_mailbox_backfill:acc-reset:sent").unwrap();
    assert_eq!(done.as_deref(), Some("1"));
}

// ── Provider HTTP cassette replay ─────────────────────────────────────────────
//
// These tests boot a wiremock server from a hand-crafted cassette JSON file,
// point a real OutlookClient / GmailClient at it via `with_base_url`, and
// assert the production HTTP-parsing layer reads the recorded shapes
// correctly. The cassette format mirrors what the `record_provider_cassette`
// example produces against live APIs, so the same tests can later run
// against real (sanitised) recordings without code changes.
//
// See `tests/common/mock_server.rs` for the wiremock wiring.

#[tokio::test]
async fn outlook_client_list_messages_against_cassette_mock() {
    use emailops_lib::sync::outlook::OutlookClient;
    use emailops_lib::sync::provider::EmailProvider;
    use std::path::Path;

    let mock = common::mock_server::MockProviderServer::from_cassette_path(Path::new(
        "tests/fixtures/cassettes/outlook/list_inbox_two_messages.json",
    ))
    .await;
    assert_eq!(mock.cassette().provider, "outlook");

    // base_url() ends at the host:port — the OutlookClient appends `/me/...`
    // exactly as it would against the real Graph API. The cassette's
    // `urlPath` includes `/me/...` only (no `/v1.0` prefix on the mock
    // server side), so we point the client at `<mock_base_url>` rather than
    // `<mock_base_url>/v1.0`. This keeps the cassette agnostic to whether
    // the real-world prefix changes in future Graph versions.
    let client = OutlookClient::new("dummy-token".into(), None, None, None).with_base_url(mock.base_url());

    let (refs, next_page) = client
        .list_messages(100, None, None, None, None)
        .await
        .expect("list_messages against cassette");

    assert_eq!(refs.len(), 2, "cassette has 2 message refs");
    assert_eq!(refs[0].id, "AAMkAD-msg-001");
    assert_eq!(refs[0].thread_id, "AAQkAD-thread-001");
    assert_eq!(refs[1].id, "AAMkAD-msg-002");
    assert!(next_page.is_none(), "cassette response had no @odata.nextLink");
}

// ── Attachment metadata: retry path + one-time backfill ─────────────────────

fn pdf_attachment(id: &str, filename: &str) -> AttachmentInfo {
    AttachmentInfo {
        attachment_id: id.to_string(),
        filename: filename.to_string(),
        mime_type: "application/pdf".to_string(),
        size: 1_000,
        inline_data: None,
    }
}

const ATTACHMENT_BACKFILL_DONE: &str = "attachment_meta_backfill_done:";

/// Regression: a download that failed and was retried on the next sync stored
/// the email but never its attachment metadata, so the attachment was invisible
/// to the UI, to rules and to rule suggestions.
#[tokio::test]
async fn a_retried_download_records_the_emails_attachments() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rt", "rt@example.com")).unwrap();
    // Below the floor, so only the retry pass (which fetches by id) reaches it.
    let floor = 1_700_000_000;
    db.update_account_sync_from("acc-rt", Some(floor)).unwrap();
    db.add_failed_email("acc-rt", "retried", "HTTP 500").unwrap();
    // Keep the one-time backfill out of it: this test is about the retry path.
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-rt"), "1")
        .unwrap();
    let account = db.get_account("acc-rt").unwrap().unwrap();

    let provider = FakeEmailProvider::new("rt@example.com", "Rt");
    provider.add_message(
        make_email_with("retried", "acc-rt", floor - 86_400, "billing@x.com", "inbox"),
        EmailCategory::Primary,
        vec![pdf_attachment("att-1", "Invoice_0001.pdf")],
    );
    // Retries only run on a sync that brought new mail.
    provider.add_message(
        make_email_with("new", "acc-rt", floor + 86_400, "someone@x.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    assert!(
        db.get_email("retried").unwrap().is_some(),
        "the retry pass stores the email"
    );
    let metas = db.get_email_attachment_metas("retried").unwrap();
    assert_eq!(metas.len(), 1, "the retried email's attachment must be recorded");
    assert_eq!(metas[0].filename, "Invoice_0001.pdf");
}

/// Mail stored before attachment metadata was reliably recorded (a failed
/// batch insert used to be discarded silently) has none, and incremental sync
/// never revisits stored mail. The first sync after upgrading fills the gap.
#[tokio::test]
async fn the_first_sync_backfills_attachment_metadata_missing_from_stored_mail() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-bf", "bf@example.com")).unwrap();
    let stored = make_email_with("stored-without-meta", "acc-bf", 1_750_000_000, "billing@x.com", "inbox");
    db.insert_email(&stored).unwrap();
    let account = db.get_account("acc-bf").unwrap().unwrap();

    let provider = FakeEmailProvider::new("bf@example.com", "Bf");
    provider.add_message(
        stored,
        EmailCategory::Primary,
        vec![pdf_attachment("att-1", "Invoice_0001.pdf")],
    );

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    assert_eq!(db.get_email_attachment_metas("stored-without-meta").unwrap().len(), 1);
    assert!(
        db.get_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-bf"))
            .unwrap()
            .is_some(),
        "a completed backfill is remembered"
    );
}

#[tokio::test]
async fn the_attachment_backfill_runs_once_per_account() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-once", "once@example.com"))
        .unwrap();
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-once"), "1")
        .unwrap();
    let stored = make_email_with(
        "stored-without-meta",
        "acc-once",
        1_750_000_000,
        "billing@x.com",
        "inbox",
    );
    db.insert_email(&stored).unwrap();
    let account = db.get_account("acc-once").unwrap().unwrap();

    let provider = FakeEmailProvider::new("once@example.com", "Once");
    provider.add_message(
        stored,
        EmailCategory::Primary,
        vec![pdf_attachment("att-1", "Invoice_0001.pdf")],
    );
    let calls = provider.call_log();

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    let calls = calls.read().unwrap().clone();
    assert!(
        !calls.iter().any(|c| c == "list_message_ids_with_attachments"),
        "a finished backfill must not query the provider again, got {calls:?}"
    );
    assert!(db.get_email_attachment_metas("stored-without-meta").unwrap().is_empty());
}

/// A sync that brings new mail re-mines the rule suggestions, so a sender that
/// just crossed the "recurring" threshold shows up without opening the modal.
#[tokio::test]
async fn a_sync_with_new_recurring_documents_proposes_a_rule() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-sg", "sg@example.com")).unwrap();
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-sg"), "1")
        .unwrap();
    let account = db.get_account("acc-sg").unwrap().unwrap();

    let now = chrono::Utc::now().timestamp();
    let provider = FakeEmailProvider::new("sg@example.com", "Sg");
    for (i, days_ago) in [95_i64, 64, 33].into_iter().enumerate() {
        provider.add_message(
            make_email_with(
                &format!("inv-{i}"),
                "acc-sg",
                now - days_ago * 86_400,
                "billing@acme.example",
                "inbox",
            ),
            EmailCategory::Primary,
            vec![pdf_attachment(&format!("att-{i}"), &format!("Invoice_000{i}.pdf"))],
        );
    }

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    let pending = emailops_lib::services::attachment_suggestions::list_suggestions(&db, "acc-sg").unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0].filename_pattern.as_deref(), Some("Invoice_*.pdf"));
}

/// Attachment rules apply to new mail on every sync — also a headless one
/// (the CLI, a server), which has no Tauri `AppHandle`.
#[tokio::test]
async fn a_headless_sync_applies_attachment_rules_to_new_mail() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-hr", "hr@example.com")).unwrap();
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-hr"), "1")
        .unwrap();
    let account = db.get_account("acc-hr").unwrap().unwrap();
    let rule = emailops_lib::services::attachments::create_rule(
        &db,
        "acc-hr",
        "Acme",
        Some("billing@acme.example"),
        None,
        Some("*.pdf"),
        vec!["acme".into()],
        false,
    )
    .unwrap();

    let provider = FakeEmailProvider::new("hr@example.com", "Hr");
    provider.add_message(
        make_email_with(
            "inv",
            "acc-hr",
            chrono::Utc::now().timestamp() - 86_400,
            "billing@acme.example",
            "inbox",
        ),
        EmailCategory::Primary,
        vec![pdf_attachment("att-inv", "Invoice_0042.pdf")],
    );
    provider.set_attachment_bytes("inv", "att-inv", b"%PDF-1.4".to_vec());
    let data_dir = tempfile::tempdir().unwrap();

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        data_dir.path(),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    let collected = db.get_attachments_for_rule(&rule.id).unwrap();
    assert_eq!(collected.len(), 1, "the rule must collect the new invoice");
    assert!(data_dir.path().join(&collected[0].file_path).is_file());
}

/// A download that failed and is retried on the next sync goes through the
/// attachment rules too — the retry path must not skip them.
#[tokio::test]
async fn a_retried_download_is_collected_by_attachment_rules() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rr", "rr@example.com")).unwrap();
    let floor = 1_700_000_000;
    db.update_account_sync_from("acc-rr", Some(floor)).unwrap();
    db.add_failed_email("acc-rr", "retried", "HTTP 500").unwrap();
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-rr"), "1")
        .unwrap();
    let account = db.get_account("acc-rr").unwrap().unwrap();
    let rule = emailops_lib::services::attachments::create_rule(
        &db,
        "acc-rr",
        "Billing",
        Some("billing@x-synthetic.com"),
        None,
        None,
        vec![],
        false,
    )
    .unwrap();

    let provider = FakeEmailProvider::new("rr@example.com", "Rr");
    provider.add_message(
        make_email_with("retried", "acc-rr", floor - 86_400, "billing@x-synthetic.com", "inbox"),
        EmailCategory::Primary,
        vec![pdf_attachment("att-r", "Invoice_0001.pdf")],
    );
    provider.set_attachment_bytes("retried", "att-r", b"%PDF".to_vec());
    // Retries only run on a sync that brought new mail.
    provider.add_message(
        make_email_with("new", "acc-rr", floor + 86_400, "someone@x-synthetic.com", "inbox"),
        EmailCategory::Primary,
        vec![],
    );
    let data_dir = tempfile::tempdir().unwrap();

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        data_dir.path(),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    assert_eq!(db.get_attachments_for_rule(&rule.id).unwrap().len(), 1);
}

/// Rules collect new mail wherever the user keeps it — inbox, Sent and
/// filed folders (an IMAP server filter moving invoices into a folder) —
/// but not what sits in Spam or Trash.
#[tokio::test]
async fn a_sync_applies_attachment_rules_in_filed_folders_and_sent_not_spam_or_trash() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-fr", "fr@example.com")).unwrap();
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-fr"), "1")
        .unwrap();
    let account = db.get_account("acc-fr").unwrap().unwrap();
    let rule = emailops_lib::services::attachments::create_rule(
        &db,
        "acc-fr",
        "Vendor",
        Some("billing@vendor-synthetic.com"),
        None,
        None,
        vec![],
        false,
    )
    .unwrap();

    let provider = FakeEmailProvider::new("fr@example.com", "Fr");
    provider.set_folders(vec![
        listed_folder("INBOX", &["\\HasChildren"]),
        listed_folder("INBOX.Facturas", &[]),
    ]);
    let now = chrono::Utc::now().timestamp();
    for (id, mailbox) in [
        ("in-folder", "folder:INBOX.Facturas"),
        ("in-sent", "sent"),
        ("in-spam", "spam"),
        ("in-trash", "trash"),
    ] {
        provider.add_message(
            make_email_with(id, "acc-fr", now - 86_400, "billing@vendor-synthetic.com", mailbox),
            EmailCategory::Primary,
            vec![pdf_attachment(&format!("att-{id}"), &format!("{id}.pdf"))],
        );
        provider.set_attachment_bytes(id, format!("att-{id}"), b"%PDF".to_vec());
    }
    let data_dir = tempfile::tempdir().unwrap();

    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        data_dir.path(),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    let mut collected: Vec<String> = db
        .get_attachments_for_rule(&rule.id)
        .unwrap()
        .into_iter()
        .map(|a| a.email_id)
        .collect();
    collected.sort();
    assert_eq!(collected, vec!["in-folder".to_string(), "in-sent".to_string()]);
}

/// Recovering a mailbox's history by hand (Settings → resync Sent) runs the
/// attachment rules on what it brings back, like a regular sync does.
#[tokio::test]
async fn a_manual_sent_resync_applies_attachment_rules() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-rs", "rs@example.com")).unwrap();
    let account = db.get_account("acc-rs").unwrap().unwrap();
    let rule = emailops_lib::services::attachments::create_rule(
        &db,
        "acc-rs",
        "Issued invoices",
        Some("rs@example.com"),
        None,
        Some("*.pdf"),
        vec![],
        false,
    )
    .unwrap();

    let provider = FakeEmailProvider::new("rs@example.com", "Rs");
    provider.add_message(
        make_email_with("sent-1", "acc-rs", 1_750_000_000, "rs@example.com", "sent"),
        EmailCategory::Primary,
        vec![pdf_attachment("att-s1", "fact_0001.pdf")],
    );
    provider.set_attachment_bytes("sent-1", "att-s1", b"%PDF".to_vec());
    let data_dir = tempfile::tempdir().unwrap();
    let rules = db.get_attachment_rules("acc-rs").unwrap();
    let ctx = emailops_lib::services::attachments::RuleSyncCtx {
        rules: &rules,
        app_data_dir: data_dir.path(),
        app: None,
    };

    emailops_lib::services::emails::resync_mailbox_full(
        &db,
        &account,
        emailops_lib::sync::provider::ExtraMailbox::Sent,
        &provider,
        Some(&ctx),
        Default::default(),
    )
    .await
    .expect("resync");

    assert_eq!(db.get_attachments_for_rule(&rule.id).unwrap().len(), 1);
}

// ── Skills ───────────────────────────────────────────────────────────────

/// The whole life of a skill through the service the Skills view calls, on a
/// real data dir: create → switch off → save under another name (the file wins)
/// → an edit made elsewhere blocks a stale save → delete. The chat's catalog
/// follows every step.
#[test]
fn skill_lifecycle_through_the_service() {
    use emailops_lib::services::skills;
    let tmp = tempfile::tempdir().expect("tmp");
    let db = Database::new(tmp.path().to_path_buf()).expect("db");
    db.set_preference(skills::SKILLS_ENABLED_PREF, "true").expect("pref");

    skills::create_skill(&db, "weekly-report").expect("create");
    assert_eq!(skills::catalog_for(&db).names(), vec!["weekly-report"]);

    skills::set_skill_enabled(&db, "weekly-report", false).expect("off");
    assert!(
        skills::catalog_for(&db).skills.is_empty(),
        "a switched-off skill leaves the prompt"
    );

    let base = skills::read_skill_source(&db, "weekly-report").expect("read");
    let pasted = "---\nname: weekly-email-summary\ndescription: Weekly recap of the mail.\n---\n1. Group by topic.\n";
    let name = skills::save_skill_source(&db, "weekly-report", pasted, &base).expect("save");
    assert_eq!(name, "weekly-email-summary");
    let listed: Vec<(String, bool)> = skills::overview(&db)
        .skills
        .into_iter()
        .map(|s| (s.name, s.enabled))
        .collect();
    assert_eq!(
        listed,
        vec![("weekly-email-summary".to_string(), false)],
        "renamed, still off"
    );

    skills::set_skill_enabled(&db, "weekly-email-summary", true).expect("on");
    let opened = skills::read_skill_source(&db, "weekly-email-summary").expect("read");
    let file = tmp
        .path()
        .join(skills::SKILLS_DIR)
        .join("weekly-email-summary")
        .join(skills::SKILL_FILE);
    std::fs::write(
        &file,
        "---\nname: weekly-email-summary\ndescription: Edited elsewhere.\n---\nTheirs.\n",
    )
    .expect("write");
    let err = skills::save_skill_source(&db, "weekly-email-summary", pasted, &opened).expect_err("stale save");
    assert!(matches!(err, AppError::Skill(_)), "{err}");
    assert!(std::fs::read_to_string(&file)
        .expect("read")
        .contains("Edited elsewhere."));

    skills::delete_skill(&db, "weekly-email-summary").expect("delete");
    assert!(skills::overview(&db).skills.is_empty());
    assert!(tmp
        .path()
        .join(skills::SKILLS_DIR)
        .join(skills::DELETED_DIR)
        .join("weekly-email-summary")
        .is_dir());
}

// ── redownload keeps local state ────────────────────────────────────────────

/// Re-downloading a message replaces its content, not what the app knows about
/// it: the provider's parse carries a default mailbox ("inbox" for Outlook),
/// no sent flag, no triage and an unread state, and upserting it verbatim moved
/// a Sent message into the inbox and wiped the user's triage.
#[tokio::test]
async fn redownload_keeps_mailbox_sent_read_and_triage_state() {
    let db = test_db();
    db.insert_account(&make_account("acc-rd", "me@example.com")).unwrap();

    let mut stored = make_email("msg-rd", "acc-rd", 1_700_000_000);
    stored.mailbox = "sent".to_string();
    stored.is_sent = true;
    stored.is_read = true;
    stored.body = String::new();
    db.insert_email(&stored).unwrap();
    db.update_triage_status("msg-rd", "done").unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    let mut fresh = make_email("msg-rd", "", 1_700_000_000);
    fresh.body = "Recovered body".to_string();
    provider.add_message(fresh, EmailCategory::Primary, vec![]);

    emailops_lib::services::emails::redownload_email_with_provider(&db, "msg-rd", &provider)
        .await
        .expect("redownload");

    let after = db.get_email("msg-rd").unwrap().expect("row kept");
    assert_eq!(after.mailbox, "sent");
    assert!(after.is_sent, "sent flag must survive");
    assert!(after.is_read, "read state must survive");
    assert_eq!(after.triage_status.as_deref(), Some("done"));
    assert_eq!(db.get_email_body("msg-rd").unwrap(), "Recovered body");
}

// ── pending sent rows: stale sweep ordering and the retry path ──────────────

async fn run_fake_sync(db: &Arc<Database>, account: &Account, provider: FakeEmailProvider) {
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        db,
        account,
        std::path::Path::new("/tmp"),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync_account_with_provider");
}

/// A pending row inserted more than a day before the next sync (the app sat
/// offline) used to be swept to a permanent row at sync *start*, before the
/// ingest that brings the provider's copy could reconcile it — leaving the
/// reply twice in the thread for good.
#[tokio::test]
async fn a_day_old_pending_sent_row_is_still_reconciled_by_the_sync() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-stale", "me@example.com")).unwrap();
    let account = db.get_account("acc-stale").unwrap().unwrap();
    let sent_at = chrono::Utc::now().timestamp() - 2 * 86_400;

    let mut pending = make_email_with("local-sent-old", "acc-stale", sent_at, "me@example.com", "sent");
    pending.thread_id = "t-conv".to_string();
    pending.message_id = Some("<old@local>".to_string());
    db.insert_sent_email_local(&pending, true).unwrap();

    let mut sent_copy = make_email_with("imap-sent-old", "acc-stale", sent_at + 5, "me@example.com", "sent");
    sent_copy.thread_id = "t-conv".to_string();
    sent_copy.message_id = Some("<old@local>".to_string());
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.add_message(sent_copy, EmailCategory::Primary, vec![]);

    run_fake_sync(&db, &account, provider).await;

    assert!(
        db.get_email("local-sent-old").unwrap().is_none(),
        "the synthetic row must be reconciled away, not kept as a duplicate"
    );
    assert_eq!(db.get_thread("acc-stale", "t-conv").unwrap().len(), 1);
}

/// The provider's Sent copy can first fail to download and arrive through the
/// failed-download retry instead; that path must reconcile too.
#[tokio::test]
async fn a_sent_copy_recovered_by_the_retry_path_reconciles_its_pending_row() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-retry", "me@example.com")).unwrap();
    let account = db.get_account("acc-retry").unwrap().unwrap();
    let now = chrono::Utc::now().timestamp();

    let mut pending = make_email_with("local-sent-r", "acc-retry", now, "me@example.com", "sent");
    pending.thread_id = "t-r".to_string();
    pending.message_id = Some("<r@local>".to_string());
    db.insert_sent_email_local(&pending, true).unwrap();

    // Only reachable by id (no listing serves it): the retry path is the one
    // bringing it in.
    let mut sent_copy = make_email_with("srv-sent-r", "acc-retry", now + 5, "me@example.com", "unlisted");
    sent_copy.thread_id = "t-r".to_string();
    sent_copy.message_id = Some("<r@local>".to_string());
    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.add_message(sent_copy, EmailCategory::Primary, vec![]);
    // New inbox mail, so this case does not depend on the retry also running
    // on a sync that found nothing new.
    provider.add_message(
        make_email("inbox-new", "acc-retry", now),
        EmailCategory::Primary,
        vec![],
    );
    db.add_failed_email("acc-retry", "srv-sent-r", "earlier failure")
        .unwrap();

    run_fake_sync(&db, &account, provider).await;

    assert!(db.get_email("srv-sent-r").unwrap().is_some(), "retried copy stored");
    assert!(
        db.get_email("local-sent-r").unwrap().is_none(),
        "the retry path must reconcile the pending row it matches"
    );
}

/// Failed downloads are retried even when the sync finds nothing new — an
/// idle account used to keep its failures forever.
#[tokio::test]
async fn failed_downloads_are_retried_when_nothing_new_arrived() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-idle", "me@example.com")).unwrap();
    let account = db.get_account("acc-idle").unwrap().unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.add_message(
        make_email_with("lost-1", "acc-idle", 1_700_000_000, "x@example.com", "unlisted"),
        EmailCategory::Primary,
        vec![],
    );
    db.add_failed_email("acc-idle", "lost-1", "earlier failure").unwrap();

    run_fake_sync(&db, &account, provider).await;

    assert!(db.get_email("lost-1").unwrap().is_some(), "failed download retried");
    assert!(db.get_failed_emails("acc-idle").unwrap().is_empty());
}

/// The `complete` event's `total` is how many emails the sync stored — the
/// frontend skips its sidebar-stats refresh when it is 0. A sync with nothing
/// new on the server that still stored a retried download must not read as
/// idle.
#[tokio::test]
async fn a_sync_that_only_stored_retried_downloads_reports_them_on_complete() {
    emailops_lib::services::logger::install_for_testing();
    let sink = emailops_lib::services::events::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-recover", "me@example.com"))
        .unwrap();
    let account = db.get_account("acc-recover").unwrap().unwrap();

    let provider = FakeEmailProvider::new("me@example.com", "Me");
    provider.add_message(
        make_email_with("lost-2", "acc-recover", 1_700_000_000, "x@example.com", "unlisted"),
        EmailCategory::Primary,
        vec![],
    );
    db.add_failed_email("acc-recover", "lost-2", "earlier failure").unwrap();

    run_fake_sync(&db, &account, provider).await;

    // Scoped to this account: the sink is process-global.
    let totals: Vec<u64> = sink
        .payloads_for("sync-progress")
        .into_iter()
        .filter(|p| p.get("accountId").and_then(|v| v.as_str()) == Some("acc-recover"))
        .filter(|p| p.get("status").and_then(|v| v.as_str()) == Some("complete"))
        .filter_map(|p| p.get("total")?.as_u64())
        .collect();
    assert_eq!(totals, vec![1], "complete must report the stored email");
}

/// A burst bigger than the per-sync incremental cap: the listing is
/// newest-first and capped, and the next sync's floor used to be the newest
/// stored message — so the older part of the burst was never fetched.
#[tokio::test]
async fn an_inbox_burst_larger_than_the_incremental_cap_is_completed_by_later_syncs() {
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    let mut account = make_account("acc-burst", "me@example.com");
    account.provider = "imap".to_string();
    db.insert_account(&account).unwrap();
    let account = db.get_account("acc-burst").unwrap().unwrap();
    let base = 1_700_000_000;
    db.insert_email(&make_email("already-here", "acc-burst", base)).unwrap();

    let burst = || {
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(
            make_email("already-here", "acc-burst", base),
            EmailCategory::Primary,
            vec![],
        );
        for i in 1..=800 {
            provider.add_message(
                make_email(&format!("burst-{i}"), "acc-burst", base + i),
                EmailCategory::Primary,
                vec![],
            );
        }
        provider
    };

    run_fake_sync(&db, &account, burst()).await;
    run_fake_sync(&db, &account, burst()).await;

    let missing: Vec<String> = (1..=800)
        .map(|i| format!("burst-{i}"))
        .filter(|id| db.get_email(id).unwrap().is_none())
        .collect();
    assert!(missing.is_empty(), "{} burst messages never fetched", missing.len());
}

// ── Retrieval: trashed and junk mail stays out of what the chat can cite ────

/// Ids a query retrieves for `acc-ret` through both candidate fetches the
/// chat, search and agent search share: `(keyword, vector)`.
fn retrieved_ids(db: &Database) -> (Vec<String>, Vec<String>) {
    use emailops_lib::services::retrieval::{fetch_fts, fetch_vector, FtsRequest, VectorRequest};
    let mut keyword: Vec<String> = fetch_fts(
        db,
        FtsRequest {
            account_id: "acc-ret",
            query: "forecast",
            categories: None,
            sender_email_eq: None,
            limit: 10,
        },
    )
    .expect("fts")
    .into_iter()
    .map(|(id, _)| id)
    .collect();
    let mut vector: Vec<String> = fetch_vector(
        db,
        VectorRequest {
            account_id: "acc-ret",
            embedding: &[0.1_f32; 768],
            categories: None,
            limit: 10,
        },
    )
    .expect("vector")
    .into_iter()
    .map(|(id, _)| id)
    .collect();
    keyword.sort();
    vector.sort();
    (keyword, vector)
}

/// A message the user trashed, or marked as junk, must not come back as a
/// retrieval candidate by keyword or by meaning; taking the junk mark back
/// makes it retrievable again, a trashed one stays out.
#[tokio::test]
async fn retrieval_leaves_out_trashed_and_junk_marked_messages() {
    let db = test_db();
    db.insert_account(&make_account("acc-ret", "ret@example.com")).unwrap();
    for (id, timestamp) in [("r-junk", 1000), ("r-live", 3000), ("r-trashed", 2000)] {
        let mut message = make_email(id, "acc-ret", timestamp);
        message.subject = format!("Quarterly forecast {id}");
        db.insert_email(&message).unwrap();
        db.store_embedding_chunks(id, "acc-ret", &[vec![0.1_f32; 768]], "test-model", id)
            .unwrap();
    }
    let all = vec!["r-junk".to_string(), "r-live".to_string(), "r-trashed".to_string()];
    assert_eq!(
        retrieved_ids(&db),
        (all.clone(), all),
        "all three are candidates at first"
    );

    db.delete_email("r-trashed").unwrap();
    emailops_lib::services::junk::set_feedback(&db, "acc-ret", "r-junk", true)
        .await
        .unwrap();
    let live = vec!["r-live".to_string()];
    assert_eq!(retrieved_ids(&db), (live.clone(), live));

    emailops_lib::services::junk::set_feedback(&db, "acc-ret", "r-junk", false)
        .await
        .unwrap();
    let restored = vec!["r-junk".to_string(), "r-live".to_string()];
    assert_eq!(retrieved_ids(&db), (restored.clone(), restored));
}

// ── Junk feedback: the chip and the company views ───────────────────────────

/// A search or filter does not hide what the detector flagged, whatever the
/// query looks like: the warning on the row is what protects the reader.
#[tokio::test]
async fn list_threads_shows_flagged_mail() {
    let db = Arc::new(test_db());
    db.insert_account(&make_account("acc-lf", "lf@example.com")).unwrap();
    for (id, timestamp) in [("l-kept", 2000), ("l-marked", 1000)] {
        db.insert_email(&make_email(id, "acc-lf", timestamp)).unwrap();
        db.upsert_email_tag(id, "company", "acme", None).unwrap();
    }
    emailops_lib::services::junk::set_feedback(&db, "acc-lf", "l-marked", true)
        .await
        .unwrap();

    let page = emailops_lib::services::list::list_threads(
        &db,
        emailops_lib::services::list::ListRequest {
            account_id: Some("acc-lf"),
            query: "tag:company=acme",
            view: emailops_lib::db::emails::list::ListView::Inbox,
            unread_only: false,
            cursor: None,
            limit: 50,
        },
    )
    .unwrap();

    let ids: Vec<&str> = page.emails.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["l-kept", "l-marked"]);
    assert!(page.next_cursor.is_none());
}

/// Marking a message as junk shows its chip at once and takes it out of the
/// company view and the sidebar count; "not junk" undoes both.
#[tokio::test]
async fn junk_feedback_shows_the_chip_and_hides_the_message_from_company_views() {
    let db = test_db();
    db.insert_account(&make_account("acc-jf", "jf@example.com")).unwrap();
    for (id, timestamp) in [("j-kept", 2000), ("j-marked", 1000)] {
        db.insert_email(&make_email(id, "acc-jf", timestamp)).unwrap();
        db.upsert_email_tag(id, "company", "acme", None).unwrap();
    }
    let scope = || emailops_lib::db::AccountScope::Account("acc-jf");
    let listed = |db: &Database| -> Vec<String> {
        let window = emailops_lib::models::EmailWindow::default();
        let mut ids: Vec<String> = db
            .get_filtered_emails(scope(), "company", "acme", &window, 50, 0)
            .expect("filtered")
            .emails
            .into_iter()
            .map(|e| e.id)
            .collect();
        ids.sort();
        ids
    };
    let counted = |db: &Database| db.get_tag_stats(scope(), "company", 10).expect("stats");
    let chip = |db: &Database| -> Option<String> {
        db.get_email_tags("j-marked")
            .expect("tags")
            .into_iter()
            .find(|t| t.tag_type == "junk")
            .map(|t| t.tag_value)
    };
    assert_eq!(listed(&db), ["j-kept", "j-marked"]);
    assert_eq!(counted(&db), [("acme".to_string(), 2)]);
    assert_eq!(chip(&db), None);

    emailops_lib::services::junk::set_feedback(&db, "acc-jf", "j-marked", true)
        .await
        .unwrap();
    assert_eq!(
        chip(&db).as_deref(),
        Some("spam"),
        "an unscored message is shown as spam"
    );
    assert_eq!(listed(&db), ["j-kept"]);
    assert_eq!(counted(&db), [("acme".to_string(), 1)]);

    emailops_lib::services::junk::set_feedback(&db, "acc-jf", "j-marked", false)
        .await
        .unwrap();
    assert_eq!(chip(&db), None);
    assert_eq!(listed(&db), ["j-kept", "j-marked"]);
    assert_eq!(counted(&db), [("acme".to_string(), 2)]);
}

// ── Attachments: a collected file of a dangerous type ───────────────────────

/// A web page collected by an attachment rule is stored like any other file,
/// but opening it is refused until the user confirmed, and nothing is
/// launched before that.
#[tokio::test]
async fn a_dangerous_attachment_collected_by_a_rule_is_refused_until_confirmed() {
    use emailops_lib::services::attachment_safety::open_attachment_file;
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-dg", "dg@example.com")).unwrap();
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-dg"), "1")
        .unwrap();
    let account = db.get_account("acc-dg").unwrap().unwrap();
    let rule = emailops_lib::services::attachments::create_rule(
        &db,
        "acc-dg",
        "Statements",
        Some("billing@acme.example"),
        None,
        Some("*.html"),
        vec!["statements".into()],
        false,
    )
    .unwrap();
    let provider = FakeEmailProvider::new("dg@example.com", "Dg");
    provider.add_message(
        make_email_with(
            "stmt",
            "acc-dg",
            chrono::Utc::now().timestamp() - 86_400,
            "billing@acme.example",
            "inbox",
        ),
        EmailCategory::Primary,
        vec![AttachmentInfo {
            attachment_id: "att-stmt".to_string(),
            filename: "statement.html".to_string(),
            mime_type: "text/html".to_string(),
            size: 13,
            inline_data: None,
        }],
    );
    provider.set_attachment_bytes("stmt", "att-stmt", b"<html></html>".to_vec());
    let data_dir = tempfile::tempdir().unwrap();
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        data_dir.path(),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");
    let collected = db.get_attachments_for_rule(&rule.id).unwrap();
    assert_eq!(collected.len(), 1, "the rule collects the statement");
    let stored = &collected[0];
    let path = emailops_lib::services::attachments::safe_attachment_path(data_dir.path(), &stored.file_path).unwrap();

    let launched = std::cell::RefCell::new(Vec::new());
    let launch = |p: &std::path::Path| {
        launched.borrow_mut().push(p.to_path_buf());
        Ok(())
    };
    let refused = open_attachment_file(&path, &stored.filename, Some(&stored.mime_type), false, &launch);
    assert!(
        matches!(
            &refused,
            Err(AppError::AttachmentConfirmationRequired { filename, kind })
                if filename == "statement.html" && *kind == "web_page"
        ),
        "got {refused:?}"
    );
    assert!(
        launched.borrow().is_empty(),
        "nothing is opened before the user confirms"
    );

    open_attachment_file(&path, &stored.filename, Some(&stored.mime_type), true, &launch).expect("confirmed open");
    assert_eq!(*launched.borrow(), vec![path]);
}

// ── Calendar: the invite card of a stored message ───────────────────────────

const INGESTED_INVITE: &str = "BEGIN:VCALENDAR\r\nPRODID:-//Test//EN\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nDTSTART:20260728T073000Z\r\nDTEND:20260728T083000Z\r\nORGANIZER;CN=Organizer:mailto:organizer@example.com\r\nUID:ingested-invite@example.com\r\nSUMMARY:Sprint planning\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// The invite card is built from the `.ics` part kept when the message was
/// ingested — no second trip to the provider — and a message that only links
/// to a meeting has no card.
#[tokio::test]
async fn calendar_invite_card_comes_from_the_ics_part_kept_at_ingest() {
    use base64::Engine;
    let db = test_db();
    db.insert_account(&make_account("acc-cal", "cal@example.com")).unwrap();
    db.set_preference(&format!("{ATTACHMENT_BACKFILL_DONE}acc-cal"), "1")
        .unwrap();
    let account = db.get_account("acc-cal").unwrap().unwrap();
    let now = chrono::Utc::now().timestamp();
    let provider = FakeEmailProvider::new("cal@example.com", "Cal");
    provider.add_message(
        make_email_with("with-ics", "acc-cal", now - 3_600, "organizer@example.com", "inbox"),
        EmailCategory::Primary,
        vec![AttachmentInfo {
            attachment_id: "att-ics".to_string(),
            filename: "invite.ics".to_string(),
            mime_type: "text/calendar".to_string(),
            size: INGESTED_INVITE.len() as i64,
            inline_data: Some(base64::engine::general_purpose::STANDARD.encode(INGESTED_INVITE)),
        }],
    );
    let mut link_only = make_email_with("link-only", "acc-cal", now - 7_200, "organizer@example.com", "inbox");
    link_only.body = "Join at https://meet.example.com/abc-defg-hij".to_string();
    provider.add_message(link_only, EmailCategory::Primary, vec![]);
    let data_dir = tempfile::tempdir().unwrap();
    let (abort_flags, ai_queue) = test_sync_state();
    emailops_lib::services::emails::sync_account_with_provider(
        &db,
        &account,
        data_dir.path(),
        None,
        ai_queue,
        abort_flags,
        Box::new(provider),
    )
    .await
    .expect("sync");

    // The account has no credentials: a fall-through to the provider fails.
    let invite = emailops_lib::services::calendar::invite::get_calendar_invite(&db, data_dir.path(), "with-ics")
        .await
        .expect("read from what was stored")
        .expect("an invite");
    assert_eq!(invite.uid, "ingested-invite@example.com");
    assert_eq!(invite.summary, "Sprint planning");
    assert_eq!(invite.organizer, "organizer@example.com");
    assert_eq!(invite.method, "REQUEST");

    let none = emailops_lib::services::calendar::invite::get_calendar_invite(&db, data_dir.path(), "link-only")
        .await
        .expect("no invite is not an error");
    assert_eq!(none, None);
}

// ── Gmail/Outlook parity: archive, snooze, outbox, signatures ──────────────

fn local_only_account(id: &str) -> Account {
    Account {
        provider: "local".to_string(),
        ..make_account(id, &format!("{id}@example.com"))
    }
}

/// Archive and Move to Inbox through the command entry point: the thread
/// leaves the inbox list for Archive and comes back, with no provider to call
/// on an account that has no mailbox writes.
#[tokio::test]
async fn thread_action_archive_and_move_to_inbox_round_trip() {
    use emailops_lib::services::emails::{apply_thread_action, ThreadAction, ThreadRef};
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&local_only_account("acc-ta")).unwrap();
    db.insert_email(&make_email("ta-1", "acc-ta", 1000)).unwrap();
    db.insert_email(&make_email("ta-2", "acc-ta", 900)).unwrap();
    let thread = ThreadRef {
        account_id: "acc-ta".to_string(),
        thread_id: "thread-ta-1".to_string(),
    };
    let inbox = |db: &Arc<Database>| {
        db.get_emails(
            emailops_lib::db::AccountScope::Account("acc-ta"),
            50,
            0,
            None,
            Some("inbox"),
            None,
            false,
        )
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect::<Vec<_>>()
    };

    let report = apply_thread_action(&db, std::slice::from_ref(&thread), ThreadAction::Archive, None).await;
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(db.get_email("ta-1").unwrap().unwrap().mailbox, "archive");
    assert_eq!(inbox(&db), vec!["ta-2"]);

    let report = apply_thread_action(&db, std::slice::from_ref(&thread), ThreadAction::MoveToInbox, None).await;
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(inbox(&db), vec!["ta-1", "ta-2"]);
}

/// Snooze takes a thread out of the inbox list until it is due; the wake pass
/// brings it back and reports it.
#[tokio::test]
async fn snooze_hides_a_thread_until_the_wake_pass_brings_it_back() {
    use emailops_lib::services::emails::{snooze_threads, wake_due_snoozes, ThreadRef};
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&local_only_account("acc-sn")).unwrap();
    db.insert_email(&make_email("sn-1", "acc-sn", 1000)).unwrap();
    db.insert_email(&make_email("sn-2", "acc-sn", 900)).unwrap();
    let thread = ThreadRef {
        account_id: "acc-sn".to_string(),
        thread_id: "thread-sn-1".to_string(),
    };
    let inbox = |db: &Arc<Database>| {
        db.get_emails(
            emailops_lib::db::AccountScope::Account("acc-sn"),
            50,
            0,
            None,
            Some("inbox"),
            None,
            false,
        )
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect::<Vec<_>>()
    };
    let now = 2_000_000;

    let report = snooze_threads(&db, std::slice::from_ref(&thread), now + 3600, now).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(inbox(&db), vec!["sn-2"]);

    assert!(
        wake_due_snoozes(&db, now + 60, None).await.unwrap().is_empty(),
        "not due yet"
    );
    let woken = wake_due_snoozes(&db, now + 3600, None).await.unwrap();
    assert_eq!(woken, vec![thread]);
    assert_eq!(inbox(&db), vec!["sn-1", "sn-2"]);
}

struct FreshFakeProviders;

#[async_trait::async_trait]
impl emailops_lib::services::outbox::OutboxProviders for FreshFakeProviders {
    async fn provider_for(&self, account: &Account) -> emailops_lib::models::error::Result<Box<dyn EmailProvider>> {
        Ok(Box::new(FakeEmailProvider::new(&account.email, "Sender")))
    }
}

/// Undo send: a queued message waits for its window, Undo takes it back, and
/// one left alone is sent by the dispatcher once due.
#[tokio::test]
async fn outbox_undo_send_cancels_or_sends_once_the_window_closes() {
    use emailops_lib::models::outbox::{OutboxSchedule, OutboxStatus, OutgoingMessage};
    use emailops_lib::services::outbox::{cancel_outbox_message, dispatch_due_outbox, queue_outgoing};
    emailops_lib::services::logger::install_for_testing();
    let db = test_db();
    db.insert_account(&make_account("acc-ob", "ob@example.com")).unwrap();
    let message = OutgoingMessage {
        account_id: "acc-ob".to_string(),
        reply_to_email_id: None,
        to: vec!["ben@example.com".to_string()],
        cc: vec![],
        bcc: vec![],
        subject: "Lunch".to_string(),
        body: "Friday?".to_string(),
        body_html: None,
        inline_images: vec![],
        attachments: vec![],
    };
    let now = 2_000_000;
    let undo = OutboxSchedule::Undo { delay_secs: 10 };

    let taken_back = queue_outgoing(&db, message.clone(), undo, None, None, now)
        .await
        .unwrap();
    let restored = cancel_outbox_message(&db, "acc-ob", &taken_back.id, now + 2).unwrap();
    assert_eq!(restored.subject, "Lunch");

    let left = queue_outgoing(&db, message, undo, None, None, now).await.unwrap();
    let early = dispatch_due_outbox(&db, now + 5, &FreshFakeProviders).await.unwrap();
    assert!(early.sent.is_empty(), "nothing goes out inside the undo window");
    let due = dispatch_due_outbox(&db, now + 10, &FreshFakeProviders).await.unwrap();
    assert_eq!(
        due.sent.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec![left.id.as_str()]
    );
    assert_eq!(
        db.get_outbox_entry(&left.id).unwrap().unwrap().status,
        OutboxStatus::Sent
    );
    assert_eq!(
        db.get_outbox_entry(&taken_back.id).unwrap().unwrap().status,
        OutboxStatus::Cancelled
    );
}

/// A signature saved for an account is read back cleaned of active content,
/// with its insertion choices.
#[test]
fn signature_saved_for_an_account_is_read_back_without_scripts() {
    use emailops_lib::models::SignatureInput;
    use emailops_lib::services::signatures::{get_signature, save_signature};
    let db = test_db();
    db.insert_account(&make_account("acc-sig", "sig@example.com")).unwrap();
    save_signature(
        &db,
        "acc-sig",
        SignatureInput {
            html: "<p>Ana Demo</p><script>alert(1)</script>".to_string(),
            use_for_new: true,
            use_for_replies: false,
        },
        1_000,
    )
    .unwrap();

    let read = get_signature(&db, "acc-sig").unwrap();
    assert!(read.html.contains("Ana Demo"));
    assert!(!read.html.contains("script"));
    assert!(read.use_for_new);
    assert!(!read.use_for_replies);
}

// ── bundle config ──────────────────────────────────────────────────────────

/// `codesign` parses the entitlements with AMFI's strict XML reader, which
/// rejects `--` inside a comment (`plutil -lint` accepts it): one in a comment
/// failed the signed macOS build at the codesign step.
#[test]
fn entitlements_comments_contain_no_double_hyphen() {
    let plist = include_str!("../entitlements.plist");
    for (i, comment) in plist.split("<!--").skip(1).enumerate() {
        let body = comment.split("-->").next().unwrap_or_default();
        assert!(
            !body.contains("--"),
            "comment {} of entitlements.plist contains `--`",
            i + 1
        );
    }
}

// ── audit waves 1–3: security, reliability & 47k+ performance ───────────────

/// SEC-01: Removing an unknown or path-traversal account ID must fail without
/// touching sibling directories, whereas removing a real account deletes only
/// its own `attachments/<account_id>/` directory.
#[test]
fn account_remove_rejects_traversal_and_unknown_account_without_touching_disk() {
    let db = test_db();
    let dir = tempfile::tempdir().expect("tempdir");
    let victim_dir = dir.path().join("victim");
    std::fs::create_dir_all(&victim_dir).unwrap();
    std::fs::write(victim_dir.join("keep.txt"), "do not delete").unwrap();

    // Unknown account ID and path traversal attempts must all fail cleanly.
    for bad_id in ["nonexistent", "../victim", "/tmp/definitely-not-an-account"] {
        let err = emailops_lib::services::accounts::remove_account(&db, bad_id, dir.path()).unwrap_err();
        assert!(
            matches!(err, AppError::NotFound(_) | AppError::InvalidInput(_)),
            "expected NotFound/InvalidInput for {bad_id:?}, got {err:?}"
        );
        assert!(
            victim_dir.join("keep.txt").exists(),
            "victim file must survive rejected remove_account({bad_id:?})"
        );
    }

    // Real account removes only its own attachments folder and leaves others untouched.
    db.insert_account(&make_account("acc-real", "real@example.com"))
        .unwrap();
    db.insert_account(&make_account("acc-other", "other@example.com"))
        .unwrap();
    let real_att = dir.path().join("attachments").join("acc-real");
    let other_att = dir.path().join("attachments").join("acc-other");
    std::fs::create_dir_all(&real_att).unwrap();
    std::fs::create_dir_all(&other_att).unwrap();
    std::fs::write(real_att.join("doc.pdf"), "x").unwrap();
    std::fs::write(other_att.join("keep.pdf"), "y").unwrap();

    emailops_lib::services::accounts::remove_account(&db, "acc-real", dir.path()).unwrap();
    assert!(!real_att.exists(), "removed account attachments should be deleted");
    assert!(
        other_att.join("keep.pdf").exists(),
        "sibling account attachments must stay intact"
    );
    assert!(victim_dir.join("keep.txt").exists());
}

/// SEC-06: Global Lenses (`account_id = None`) must still isolate row counts
/// and row data to the active chat account in `ListLensesTool` and
/// `GetLensDataTool`.
#[tokio::test]
async fn lens_chat_tools_isolate_rows_across_accounts_with_global_lens() {
    use emailops_lib::services::chat::tools::get_lens_data::GetLensDataTool;
    use emailops_lib::services::chat::tools::list_lenses::ListLensesTool;
    use emailops_lib::services::chat::tools::{Tool, ToolCtx};

    let db = test_db();
    db.set_preference("lenses_enabled", "true").unwrap();
    db.insert_account(&make_account("acc-a", "a@example.com")).unwrap();
    db.insert_account(&make_account("acc-b", "b@example.com")).unwrap();

    let mut email_a = make_email("e-a", "acc-a", 1_000);
    email_a.subject = "Invoice Alpha".to_string();
    let mut email_b = make_email("e-b", "acc-b", 2_000);
    email_b.subject = "Confidential Beta".to_string();
    db.insert_emails_batch(&[email_a, email_b]).unwrap();

    let global_lens = db.create_lens(&make_lens_input("Global Invoices")).unwrap();
    db.upsert_lens_row(
        &global_lens.id,
        "e-a",
        "acc-a",
        r#"{"amount":100}"#,
        1,
        1_000,
        "ok",
        None,
    )
    .unwrap();
    db.upsert_lens_row(
        &global_lens.id,
        "e-b",
        "acc-b",
        r#"{"amount":99999}"#,
        1,
        2_000,
        "ok",
        None,
    )
    .unwrap();

    let ctx_a = ToolCtx {
        db: &db,
        account_id: "acc-a",
        categories: &[],
        page: None,
    };
    let listed = ListLensesTool.execute(&ctx_a, serde_json::json!({})).await.unwrap();
    assert!(
        listed.text.contains("rows=1"),
        "acc-a must see only its own row count, got: {}",
        listed.text
    );

    let data = GetLensDataTool
        .execute(&ctx_a, serde_json::json!({ "lens_id": global_lens.id }))
        .await
        .unwrap();
    assert!(data.text.contains("100"), "acc-a should see its own extracted row");
    assert!(
        !data.text.contains("99999") && !data.text.contains("Confidential Beta"),
        "acc-a must never see acc-b rows in a global Lens: {}",
        data.text
    );
}

/// SEC-05: Draft attachment checks must refuse pulled files belonging to
/// another account as well as backslash traversal segments.
#[test]
fn draft_attachments_reject_cross_account_and_windows_backslash_traversal() {
    use emailops_lib::models::DraftAttachmentInput;
    use emailops_lib::services::emails::check_webview_draft_attachments;

    let cross_acct = vec![DraftAttachmentInput {
        file_path: "attachments/acc-b/drafts/secret.pdf".to_string(),
        filename: Some("secret.pdf".to_string()),
        mime_type: Some("application/pdf".to_string()),
    }];
    assert!(
        check_webview_draft_attachments("acc-a", &cross_acct, &[]).is_err(),
        "acc-a must not attach a pulled draft file belonging to acc-b"
    );

    let backslash_traversal = vec![DraftAttachmentInput {
        file_path: "attachments/acc-a/drafts/..\\..\\..\\emailops.db".to_string(),
        filename: Some("emailops.db".to_string()),
        mime_type: Some("application/octet-stream".to_string()),
    }];
    assert!(
        check_webview_draft_attachments("acc-a", &backslash_traversal, &[]).is_err(),
        "backslash traversal out of drafts directory must be rejected"
    );
}

/// PERF-01 + BUG-06: Bulk deleting 2,000 emails clears `emails_fts` in O(N log N)
/// within the latency budget via the synced `rowid` trigger, and IMAP UID rekeying
/// keeps `outbox.reply_to_email_id` and `payload.replyToEmailId` in sync.
#[test]
fn fts_rowid_bulk_delete_performance_and_outbox_rekey_consistency() {
    let db = test_db();
    db.insert_account(&make_account("acc-bulk", "bulk@example.com"))
        .unwrap();
    db.insert_account(&make_account("acc-rekey", "rekey@example.com"))
        .unwrap();

    // 1. Bulk insert + bulk delete 2,000 emails (O(N^2) would stall for seconds).
    let batch: Vec<Email> = (0..2_000)
        .map(|i| {
            let mut e = make_email(&format!("bulk-{i}"), "acc-bulk", 1_700_000_000 + i);
            e.subject = format!("Invoice batch item {i}");
            e.body = format!("<p>Bulk searchable token_{i}</p>");
            e
        })
        .collect();

    // Best of three: the other tests run in parallel and can slow one attempt
    // down, while a quadratic delete blows the budget on every attempt.
    let elapsed = (0..3)
        .map(|_| {
            db.insert_emails_batch(&batch).unwrap();
            let started = std::time::Instant::now();
            db.connection()
                .execute("DELETE FROM emails WHERE account_id = 'acc-bulk'", [])
                .unwrap();
            started.elapsed()
        })
        .min()
        .unwrap();
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "bulk deleting 2,000 emails with rowid FTS trigger took {elapsed:?} at best (budget 500ms)"
    );
    let remaining_fts: i64 = db
        .reader()
        .query_row(
            "SELECT COUNT(*) FROM emails_fts WHERE emails_fts MATCH 'searchable'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining_fts, 0, "all deleted emails must be cleared from emails_fts");

    // 2. IMAP UID rekeying rewrites outbox.reply_to_email_id and JSON payload.
    let mut parent = make_email("acc-rekey::10", "acc-rekey", 1_700_100_000);
    parent.message_id = Some("<parent-10@example.com>".to_string());
    db.insert_emails_batch(&[parent]).unwrap();
    db.connection()
        .execute(
            "INSERT INTO outbox (id, account_id, kind, reply_to_email_id, origin, payload, send_at, status, created_at, updated_at)
             VALUES ('ob-1', 'acc-rekey', 'reply', 'acc-rekey::10', 'scheduled',
                     '{\"replyToEmailId\":\"acc-rekey::10\",\"body\":\"ok\"}',
                     9999999999, 'scheduled', 1700100000, 1700100000)",
            [],
        )
        .unwrap();

    db.apply_uid_rekey(
        "acc-rekey",
        "acc-rekey::",
        &[("acc-rekey::10".to_string(), "acc-rekey::99".to_string())],
        &[],
    )
    .unwrap();

    let (reply_to, payload): (String, String) = db
        .reader()
        .query_row(
            "SELECT reply_to_email_id, payload FROM outbox WHERE id = 'ob-1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(reply_to, "acc-rekey::99");
    let parsed: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(parsed["replyToEmailId"], "acc-rekey::99");
}

/// REL-01 + PERF-01: Local backup restore rebuilds `memory_facts_fts` with
/// `rowid = memory_facts.rowid` so subsequent deletes clean up FTS, and
/// `backup::pause_and_wait()` blocks any further scheduled backup runs.
#[test]
fn backup_pause_and_wait_and_local_restore_keeps_memory_fts_rowid() {
    use emailops_lib::models::MemoryFact;
    use emailops_lib::services::backup;

    let dir = tempfile::tempdir().expect("tempdir");
    let db = Arc::new(Database::new(dir.path().to_path_buf()).expect("disk db"));
    db.insert_account(&make_account("acc-bk", "bk@example.com")).unwrap();

    let fact = MemoryFact {
        id: "fact-bk-1".to_string(),
        account_id: "acc-bk".to_string(),
        subject_kind: "user".to_string(),
        subject_key: "ulises".to_string(),
        fact: "Prefers weekly status updates on Thursdays".to_string(),
        source: "user".to_string(),
        source_email_id: None,
        confidence: 1.0,
        score: 1.0,
        status: "promoted".to_string(),
        last_used_at: None,
        domain: Some("professional".to_string()),
        vigency: Some("atemporal".to_string()),
        company: None,
        created_at: 1_000,
        updated_at: 1_000,
    };
    db.insert_memory_fact(&fact).unwrap();

    let backup_dir = dir.path().join("local-backups");
    let copy_path = backup::local::write_copy(&db, &backup_dir, chrono::Utc::now()).unwrap();

    // Delete the fact from the live DB, then restore from the local backup.
    db.connection()
        .execute("DELETE FROM memory_facts WHERE id = 'fact-bk-1'", [])
        .unwrap();
    let restored = backup::local::restore(&db, &copy_path).unwrap();
    assert!(restored >= 1);

    let (fact_rid, fts_rid): (i64, i64) = db
        .reader()
        .query_row(
            "SELECT m.rowid, f.rowid FROM memory_facts m JOIN memory_facts_fts f ON f.fact_id = m.id WHERE m.id = 'fact-bk-1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(fact_rid, fts_rid, "restore must keep memory_facts_fts.rowid aligned");

    // Deleting the restored fact must clear memory_facts_fts via the rowid trigger.
    db.connection()
        .execute("DELETE FROM memory_facts WHERE id = 'fact-bk-1'", [])
        .unwrap();
    let fts_left: i64 = db
        .reader()
        .query_row(
            "SELECT COUNT(*) FROM memory_facts_fts WHERE memory_facts_fts MATCH 'Thursdays'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_left, 0);

    // Pausing backups drains in-flight work and skips subsequent runs.
    backup::pause_and_wait();
    let checked = backup::run_due(&db, dir.path(), &chrono::Local::now()).unwrap();
    assert_eq!(checked.local.unwrap(), backup::Ran::NotDue);
    assert_eq!(checked.full.unwrap(), backup::Ran::NotDue);
}

/// PERF-04: Direct `get_contact_detail` and cached `autocomplete_recipients` /
/// `autocomplete_senders` stay fast across repeated queries and invalidate
/// immediately when a message is moved to spam or soft-deleted.
#[test]
fn contacts_detail_and_autocomplete_cache_stay_consistent_under_load() {
    let db = test_db();
    db.insert_account(&make_account("acc-perf", "me@company.test")).unwrap();

    let batch: Vec<Email> = (0..1_000)
        .map(|i| {
            let mut e = make_email(&format!("c-{i}"), "acc-perf", 1_700_000_000 + i);
            e.sender = format!("Contact {i}");
            e.sender_email = format!("contact{i}@partner{}.test", i % 25);
            e.recipients = vec![format!("Teammate {} <team{}@company.test>", i % 40, i % 40)];
            e.mailbox = if i % 4 == 0 { "sent" } else { "inbox" }.to_string();
            e.is_sent = i % 4 == 0;
            e
        })
        .collect();
    db.insert_emails_batch(&batch).unwrap();

    // Warm the autocomplete cache, then assert cached repeat lookup < 5ms.
    let warm = db.autocomplete_recipients("acc-perf", "contact999", None, 10).unwrap();
    assert_eq!(warm.len(), 1);
    assert_eq!(warm[0].0, "contact999@partner24.test");

    let t0 = std::time::Instant::now();
    let cached = db
        .autocomplete_recipients("acc-perf", "team1", Some("company.test"), 10)
        .unwrap();
    let cached_elapsed = t0.elapsed();
    assert!(!cached.is_empty());
    assert!(
        cached_elapsed < std::time::Duration::from_millis(5),
        "cached autocomplete_recipients took {cached_elapsed:?} (budget 5ms)"
    );

    // Direct contact detail matches without scanning/truncating the full book.
    let detail = db
        .get_contact_detail("acc-perf", "contact999@partner24.test")
        .unwrap()
        .expect("contact999 detail");
    assert_eq!(detail.contact.received_count, 1);

    // Moving c-999 to spam must invalidate the cache immediately on next query.
    db.connection()
        .execute("UPDATE emails SET mailbox = 'spam' WHERE id = 'c-999'", [])
        .unwrap();
    let after_spam = db.autocomplete_recipients("acc-perf", "contact999", None, 10).unwrap();
    assert!(
        after_spam.is_empty(),
        "spam-moved sender must disappear immediately after write_epoch bump"
    );
}
