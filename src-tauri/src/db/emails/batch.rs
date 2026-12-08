use super::*;
use rusqlite::OptionalExtension;

impl Database {
    /// Insert or refresh multiple emails in a single transaction.
    ///
    /// This is **the** ingest path — `insert_email` delegates here — so every
    /// stored message gets the same treatment: the row, its body, its captured
    /// headers and its FTS entry. One transaction rather than N is also
    /// markedly faster on a sync chunk.
    ///
    /// An existing id is updated in place, never replaced; see the comment on
    /// the statement for why that distinction matters.
    pub fn insert_emails_batch(&self, emails: &[Email]) -> Result<()> {
        if emails.is_empty() {
            return Ok(());
        }
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        let now = chrono::Utc::now().timestamp();
        // New mail un-snoozes its conversation. Only rows this batch stores
        // for the first time count, and the check is skipped entirely while
        // nothing is snoozed (the usual case, and every first sync).
        let track_snoozes = super::snoozes::any_snooze(&tx)?;
        let mut first_seen: Vec<&Email> = Vec::new();
        for email in emails {
            if track_snoozes {
                let stored: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM emails WHERE id = ?1)",
                    params![email.id],
                    |row| row.get(0),
                )?;
                if !stored {
                    first_seen.push(email);
                }
            }
            let recipients_json = serde_json::to_string(&email.recipients)?;
            let cc_json = serde_json::to_string(&email.cc)?;
            let sender_domain = extract_sender_domain(&email.sender_email);
            let mailbox = normalize_mailbox(&email.mailbox);
            // The FTS table is not a child of `emails` (no FK), so its stale row
            // is cleared by hand using its synced rowid (O(log N) instead of a
            // full FTS scan). A new email has nothing to clear and skips it.
            let existing_rowid: Option<i64> = tx
                .query_row("SELECT rowid FROM emails WHERE id = ?1", params![email.id], |row| {
                    row.get(0)
                })
                .optional()?;
            if let Some(rid) = existing_rowid {
                tx.execute("DELETE FROM emails_fts WHERE rowid = ?1", params![rid])?;
            }
            // UPSERT, deliberately **not** `INSERT OR REPLACE`.
            //
            // REPLACE resolves a conflict by deleting the existing row first,
            // and with `PRAGMA foreign_keys = ON` (set on every connection here)
            // that delete fires every `ON DELETE CASCADE` hanging off
            // `emails(id)`: `email_tags`, `email_junk`, `lens_rows`,
            // `lens_exclusions`, `chat_message_sources`, `embedding_chunks`,
            // `email_headers`, `attachments`, `email_attachment_meta`,
            // `email_extraction_status`. Re-downloading one message therefore
            // wiped its classification tags, its junk verdict including a
            // permanent user `not_junk` override, hand-edited lens rows, and the
            // citations tying it to past chat answers. (`AFTER DELETE` triggers
            // do *not* fire on a REPLACE conflict, which is why the FTS row
            // above always needed deleting by hand — the same asymmetry hid the
            // cascade.)
            //
            // `is_deleted` and `pending_sync` are deliberately absent from both
            // lists: REPLACE reset them to their defaults, so a re-ingested row
            // un-deleted itself. Leaving them out of the UPDATE preserves them.
            // `created_at` is likewise only set on insert — it records when this
            // mailbox first stored the message, not when it was last refreshed.
            tx.execute(
                r#"INSERT INTO emails
                   (id, account_id, thread_id, message_id, subject, sender, sender_email,
                    sender_domain, recipients_json, cc_json, snippet, timestamp, is_read, triage_status, category, mailbox, is_sent, created_at,
                    references_header, is_starred, size_bytes)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
                   ON CONFLICT(id) DO UPDATE SET
                     account_id = excluded.account_id,
                     thread_id = excluded.thread_id,
                     message_id = excluded.message_id,
                     subject = excluded.subject,
                     sender = excluded.sender,
                     sender_email = excluded.sender_email,
                     sender_domain = excluded.sender_domain,
                     recipients_json = excluded.recipients_json,
                     cc_json = excluded.cc_json,
                     snippet = excluded.snippet,
                     timestamp = excluded.timestamp,
                     is_read = excluded.is_read,
                     triage_status = excluded.triage_status,
                     category = excluded.category,
                     mailbox = excluded.mailbox,
                     is_sent = excluded.is_sent,
                     references_header = excluded.references_header,
                     -- A star change still owed to the provider wins over
                     -- the provider's older copy (V030).
                     is_starred = CASE WHEN star_push_pending_since IS NULL
                                       THEN excluded.is_starred ELSE is_starred END,
                     -- A copy without a size (Outlook, a locally rebuilt row)
                     -- never makes a known size unknown again.
                     size_bytes = COALESCE(excluded.size_bytes, size_bytes)"#,
                params![
                    email.id,
                    email.account_id,
                    email.thread_id,
                    email.message_id,
                    email.subject,
                    email.sender,
                    email.sender_email,
                    sender_domain,
                    recipients_json,
                    cc_json,
                    email.snippet,
                    email.timestamp,
                    email.is_read as i32,
                    email.triage_status,
                    email.category,
                    mailbox,
                    is_sent_flag(email, mailbox) as i32,
                    now,
                    email.references,
                    email.is_starred as i32,
                    email.size_bytes,
                ],
            )?;
            tx.execute(
                "INSERT INTO email_bodies (email_id, body) VALUES (?1, ?2)
                 ON CONFLICT(email_id) DO UPDATE SET body = excluded.body",
                params![email.id, email.body],
            )?;
            // Captured RFC 5322 headers, when the provider supplied them. No row
            // at all when it didn't: the junk detector distinguishes "no
            // evidence" from "checked and clean", so a fabricated empty row
            // would be a lie.
            if let Some(headers) = &email.headers {
                super::headers::insert_email_headers_tx(&tx, &email.id, &email.account_id, headers, now)?;
            }
            // Manual FTS insert with stripped HTML and rowid synced to emails.rowid
            // so emails_fts_delete runs in O(log N).
            let email_rowid = match existing_rowid {
                Some(rid) => rid,
                None => tx.query_row("SELECT rowid FROM emails WHERE id = ?1", params![email.id], |row| {
                    row.get(0)
                })?,
            };
            let body_text = strip_html_for_fts(&email.body);
            tx.execute(
                "INSERT INTO emails_fts(rowid, email_id, subject, sender, body) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![email_rowid, email.id, email.subject, email.sender, body_text],
            )?;
        }
        let released = super::snoozes::release_snoozes_for_new_mail(&tx, &first_seen)?;
        tx.commit()?;
        if !released.is_empty() {
            crate::services::logger::log(
                "info",
                "sync",
                format!(
                    "{} snoozed conversation(s) returned to the inbox: new mail arrived",
                    released.len()
                ),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_helpers::*;
    use crate::db::Database;

    /// `INSERT OR REPLACE` resolves a conflict by *deleting* the existing row
    /// and inserting a new one. With `PRAGMA foreign_keys = ON` — which this app
    /// sets on every connection — that delete fires every `ON DELETE CASCADE`
    /// hanging off `emails(id)`, while `AFTER DELETE` triggers do NOT fire
    /// (recursive_triggers is off). The FTS row was hand-deleted here for
    /// exactly that reason; the cascade side was never handled.
    ///
    /// Ordinary sync filters out ids it already holds, so this never bit there.
    /// The user-facing re-download hits it by construction: `redownload_email`
    /// re-inserts a row that exists.
    ///
    /// What the user loses on a re-download: classification tags, the junk
    /// verdict *including a permanent `not_junk` override*, lens rows with
    /// hand-edited values, the chat citations linking the mail to past answers,
    /// and its embeddings.
    #[test]
    fn a_synced_size_is_stored() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        let mut email = email_fixture("e1", "acc1", "<p>body</p>");
        email.size_bytes = Some(48_213);

        db.insert_emails_batch(&[email]).unwrap();

        assert_eq!(db.get_email_by_id("e1").unwrap().unwrap().size_bytes, Some(48_213));
    }

    /// Outlook reports no size; neither does a row a local path rebuilds. A
    /// known size never turns back into "unknown".
    #[test]
    fn re_ingesting_without_a_size_keeps_the_known_one() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        let mut sized = email_fixture("e1", "acc1", "<p>body</p>");
        sized.size_bytes = Some(48_213);
        db.insert_emails_batch(&[sized]).unwrap();

        db.insert_emails_batch(&[email_fixture("e1", "acc1", "<p>body</p>")])
            .unwrap();

        assert_eq!(db.get_email_by_id("e1").unwrap().unwrap().size_bytes, Some(48_213));
    }

    #[test]
    fn re_ingesting_an_email_keeps_its_tags() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        db.insert_emails_batch(&[email_fixture("e1", "acc1", "<p>original</p>")])
            .unwrap();
        db.upsert_email_tag("e1", "intent", "invoice", Some(0.9)).unwrap();

        db.insert_emails_batch(&[email_fixture("e1", "acc1", "<p>re-downloaded</p>")])
            .unwrap();

        let tags = db.get_email_tags("e1").unwrap();
        assert_eq!(
            tags.iter().map(|t| t.tag_value.as_str()).collect::<Vec<_>>(),
            vec!["invoice"],
            "re-ingesting must not cascade-delete the email's tags"
        );
    }

    /// `is_deleted` is not in the insert's column list, so a REPLACE reset it to
    /// its default of 0 — resurrecting a message the user had deleted.
    #[test]
    fn re_ingesting_a_deleted_email_leaves_it_deleted() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        db.insert_emails_batch(&[email_fixture("e1", "acc1", "<p>original</p>")])
            .unwrap();
        db.delete_email("e1").unwrap();

        db.insert_emails_batch(&[email_fixture("e1", "acc1", "<p>re-downloaded</p>")])
            .unwrap();

        // `get_email` deliberately returns soft-deleted rows, so assert on the
        // flag itself rather than on the row's absence.
        let is_deleted: i64 = db
            .reader()
            .query_row("SELECT is_deleted FROM emails WHERE id = 'e1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(is_deleted, 1, "a re-ingested row must not un-delete itself");
    }

    /// `insert_email` (the single-row path used by the failed-download retry and
    /// by `redownload_email`) wrote only `emails` + `email_bodies`. For a
    /// retried message that insert is the *first* one, so the mail never got an
    /// FTS row: invisible to keyword search and to the chat's `search_emails`
    /// tool, permanently — `populate_fts_if_empty` only runs when the whole
    /// index is empty.
    #[test]
    fn single_row_insert_makes_the_email_searchable() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");

        db.insert_email(&email_fixture("e1", "acc1", "<p>reconciliation spreadsheet</p>"))
            .unwrap();

        let hits: i64 = db
            .reader()
            .query_row(
                "SELECT COUNT(*) FROM emails_fts WHERE emails_fts MATCH 'reconciliation'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "a singly-inserted email must be findable by keyword");
    }

    /// Re-ingesting must not leave the *old* body in the index either.
    #[test]
    fn re_ingesting_replaces_the_search_index_entry() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        db.insert_email(&email_fixture("e1", "acc1", "<p>original wording</p>"))
            .unwrap();

        db.insert_email(&email_fixture("e1", "acc1", "<p>revised wording</p>"))
            .unwrap();

        let stale: i64 = db
            .reader()
            .query_row(
                "SELECT COUNT(*) FROM emails_fts WHERE emails_fts MATCH 'original'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stale, 0, "the superseded body must leave the index");
    }

    fn keyword_hits(db: &Database, term: &str) -> i64 {
        db.reader()
            .query_row(
                "SELECT COUNT(*) FROM emails_fts WHERE emails_fts MATCH ?1",
                [term],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// Mail stored by versions whose single-row insert skipped the index stays
    /// unsearchable after the fix: the repair indexes every stored email that
    /// has no FTS row, with the body stripped of HTML like any other insert.
    #[test]
    fn repair_indexes_emails_missing_from_the_search_index() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        db.insert_email(&email_fixture("e1", "acc1", "<p>reconciliation spreadsheet</p>"))
            .unwrap();
        db.connection()
            .execute("DELETE FROM emails_fts WHERE email_id = 'e1'", [])
            .unwrap();

        assert_eq!(db.index_emails_missing_from_fts().unwrap(), 1);

        assert_eq!(keyword_hits(&db, "reconciliation"), 1);
        assert_eq!(keyword_hits(&db, "p"), 0, "markup must not be indexed");
    }

    #[test]
    fn repair_leaves_already_indexed_emails_alone() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        db.insert_email(&email_fixture("e1", "acc1", "<p>reconciliation spreadsheet</p>"))
            .unwrap();

        assert_eq!(db.index_emails_missing_from_fts().unwrap(), 0);

        assert_eq!(keyword_hits(&db, "reconciliation"), 1, "no duplicate index rows");
    }

    /// The scan is not free on a large mailbox, so it runs once per database.
    #[test]
    fn repair_runs_once() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.test");
        db.index_emails_missing_from_fts().unwrap();
        db.insert_email(&email_fixture("e1", "acc1", "<p>reconciliation spreadsheet</p>"))
            .unwrap();
        db.connection()
            .execute("DELETE FROM emails_fts WHERE email_id = 'e1'", [])
            .unwrap();

        assert_eq!(db.index_emails_missing_from_fts().unwrap(), 0);
    }
}
