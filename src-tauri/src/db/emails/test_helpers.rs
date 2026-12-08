use super::strip_html_for_fts;
use crate::db::Database;

/// Ensures the account FK target exists without disturbing existing rows.
/// Tests share the production schema (which enforces FKs), so any helper
/// that inserts a row referencing accounts(id) must call this first.
pub(super) fn ensure_account(conn: &rusqlite::Connection, account_id: &str) {
    conn.execute(
        "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES (?1, 'gmail', ?1, 'Test', 0)",
        rusqlite::params![account_id],
    )
    .unwrap();
}

/// Insert a minimal email row for testing (no FTS-searchable fields needed).
pub(super) fn insert_email(db: &Database, id: &str, account_id: &str, thread_id: &str, timestamp: i64) {
    let conn = db.connection();
    ensure_account(&conn, account_id);
    conn.execute(
        "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
                 VALUES (?1,?2,?3,'subj','sender','s@s.com','s.com','[]','[]','snip',?4,0,'primary',0)",
        rusqlite::params![id, account_id, thread_id, timestamp],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO email_bodies (email_id, body) VALUES (?1, 'body')",
        rusqlite::params![id],
    )
    .unwrap();
}

/// Insert a minimal email row with a specific Gmail category.
pub(super) fn insert_email_with_category(
    db: &Database,
    id: &str,
    account_id: &str,
    thread_id: &str,
    timestamp: i64,
    category: &str,
) {
    let conn = db.connection();
    ensure_account(&conn, account_id);
    conn.execute(
        "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, mailbox, created_at)
                 VALUES (?1,?2,?3,'subj','sender','s@s.com','s.com','[]','[]','snip',?4,0,?5,'inbox',0)",
        rusqlite::params![id, account_id, thread_id, timestamp, category],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO email_bodies (email_id, body) VALUES (?1, 'body')",
        rusqlite::params![id],
    )
    .unwrap();
}

/// Insert an email with full sender/subject/body fields for search tests.
/// Manually inserts into FTS with HTML-stripped body (triggers removed).
pub(super) fn insert_search_email(
    db: &Database,
    id: &str,
    account_id: &str,
    thread_id: &str,
    sender: &str,
    sender_email: &str,
    subject: &str,
    body: &str,
    timestamp: i64,
) {
    let sender_domain = sender_email
        .rsplit_once('@')
        .map(|(_, d)| d.to_lowercase())
        .unwrap_or_default();
    let body_text = strip_html_for_fts(body);
    let conn = db.connection();
    ensure_account(&conn, account_id);
    conn.execute(
        "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,'[]','[]','snip',?8,0,'primary',0)",
        rusqlite::params![
            id,
            account_id,
            thread_id,
            subject,
            sender,
            sender_email,
            sender_domain,
            timestamp,
        ],
    )
    .unwrap();
    let email_rowid = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO email_bodies (email_id, body) VALUES (?1, ?2)",
        rusqlite::params![id, body],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO emails_fts(rowid, email_id, subject, sender, body) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![email_rowid, id, subject, sender, body_text],
    )
    .unwrap();
}

/// Same as [`insert_search_email`] but with an explicit mailbox — used to
/// verify that search excludes spam/trash copies.
#[allow(clippy::too_many_arguments)]
pub(super) fn insert_search_email_in_mailbox(
    db: &Database,
    id: &str,
    account_id: &str,
    thread_id: &str,
    sender: &str,
    sender_email: &str,
    subject: &str,
    body: &str,
    timestamp: i64,
    mailbox: &str,
) {
    let sender_domain = sender_email
        .rsplit_once('@')
        .map(|(_, d)| d.to_lowercase())
        .unwrap_or_default();
    let body_text = strip_html_for_fts(body);
    let conn = db.connection();
    ensure_account(&conn, account_id);
    conn.execute(
        "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, mailbox, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,'[]','[]','snip',?8,0,'primary',?9,0)",
        rusqlite::params![
            id,
            account_id,
            thread_id,
            subject,
            sender,
            sender_email,
            sender_domain,
            timestamp,
            mailbox,
        ],
    )
    .unwrap();
    let email_rowid = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO email_bodies (email_id, body) VALUES (?1, ?2)",
        rusqlite::params![id, body],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO emails_fts(rowid, email_id, subject, sender, body) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![email_rowid, id, subject, sender, body_text],
    )
    .unwrap();
}

pub(super) fn tag_email(db: &Database, email_id: &str, tag_type: &str, tag_value: &str) {
    db.connection()
        .execute(
            "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at)
                 VALUES (?1, ?2, ?3, NULL, 0)",
            rusqlite::params![email_id, tag_type, tag_value],
        )
        .unwrap();
}

/// Insert an email with bespoke sender + recipients_json + mailbox so we
/// can exercise the bidirectional aggregation.
pub(super) fn insert_contact_email(
    db: &Database,
    id: &str,
    account_id: &str,
    thread_id: &str,
    sender: &str,
    sender_email: &str,
    recipients_json: &str,
    mailbox: &str,
    timestamp: i64,
) {
    let sender_domain = sender_email
        .rsplit_once('@')
        .map(|(_, d)| d.to_lowercase())
        .unwrap_or_default();
    let conn = db.connection();
    ensure_account(&conn, account_id);
    conn.execute(
        "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, mailbox, created_at)
                 VALUES (?1,?2,?3,'subj',?4,?5,?6,?7,'[]','snip',?8,0,'primary',?9,0)",
        rusqlite::params![
            id,
            account_id,
            thread_id,
            sender,
            sender_email,
            sender_domain,
            recipients_json,
            timestamp,
            mailbox,
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO email_bodies (email_id, body) VALUES (?1, 'body')",
        rusqlite::params![id],
    )
    .unwrap();
}

/// Soft-delete an email (`is_deleted = 1`) without removing the row — used to
/// verify that read paths skip trashed mail.
pub(super) fn set_email_deleted(db: &Database, email_id: &str) {
    db.connection()
        .execute(
            "UPDATE emails SET is_deleted = 1 WHERE id = ?1",
            rusqlite::params![email_id],
        )
        .unwrap();
}

/// Toggle an account's `enabled` flag — used by AccountScope::AllEnabled tests.
pub(super) fn set_account_enabled(db: &Database, account_id: &str, enabled: bool) {
    db.connection()
        .execute(
            "UPDATE accounts SET enabled = ?2 WHERE id = ?1",
            rusqlite::params![account_id, enabled as i32],
        )
        .unwrap();
}

pub(super) fn insert_account(db: &Database, id: &str, email: &str) {
    db.connection()
        .execute(
            "INSERT OR REPLACE INTO accounts (id, provider, email, name, created_at)
                 VALUES (?1, 'gmail', ?2, 'Test', 0)",
            rusqlite::params![id, email],
        )
        .unwrap();
}

/// A fully-populated `Email` for the ingest paths (`insert_email`,
/// `insert_emails_batch`) that take the struct rather than raw SQL.
pub(super) fn email_fixture(id: &str, account_id: &str, body: &str) -> crate::models::Email {
    crate::models::Email {
        id: id.to_string(),
        account_id: account_id.to_string(),
        thread_id: format!("thread-{id}"),
        message_id: Some(format!("<{id}@example.test>")),
        references: None,
        subject: "Quarterly figures".to_string(),
        sender: "Finance Bot".to_string(),
        sender_email: "finance@example.test".to_string(),
        recipients: vec!["me@example.test".to_string()],
        cc: Vec::new(),
        body: body.to_string(),
        snippet: "Quarterly figures".to_string(),
        timestamp: 1_700_000_000,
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
