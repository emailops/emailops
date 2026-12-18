use crate::db::Database;
use crate::models::error::Result;
use crate::models::{Account, AccountColor, AccountSentCount, SyncStatus};
use crate::sync::imap::SmtpSecurity;
use rusqlite::{params, OptionalExtension};

const ACCOUNT_COLUMNS: &str = "id, provider, email, name, created_at, sort_order, enabled, sync_from_timestamp, color";

/// The non-secret IMAP/SMTP settings mirrored in `imap_account_settings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapSettingsRow {
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_username: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: SmtpSecurity,
    pub smtp_auth: bool,
}

fn row_to_account(row: &rusqlite::Row) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get(0)?,
        provider: row.get(1)?,
        email: row.get(2)?,
        name: row.get(3)?,
        created_at: row.get(4)?,
        sort_order: row.get(5)?,
        enabled: row.get::<_, i32>(6)? != 0,
        sync_from_timestamp: row.get(7)?,
        color: parse_account_color(row, 8)?,
    })
}

/// `accounts.color` is CHECK-constrained to the palette, so an unknown value
/// means a newer build wrote it; fail the read rather than guess a colour.
fn parse_account_color(row: &rusqlite::Row, idx: usize) -> rusqlite::Result<AccountColor> {
    let raw: String = row.get(idx)?;
    AccountColor::parse(&raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            idx,
            rusqlite::types::Type::Text,
            format!("unknown account colour '{raw}'").into(),
        )
    })
}

/// `smtp_security` is CHECK-constrained, so an unknown value means a newer
/// build wrote it; fail the read rather than guess how to connect.
fn parse_smtp_security(row: &rusqlite::Row, idx: usize) -> rusqlite::Result<SmtpSecurity> {
    let raw: String = row.get(idx)?;
    SmtpSecurity::parse(&raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            idx,
            rusqlite::types::Type::Text,
            format!("unknown SMTP security '{raw}'").into(),
        )
    })
}

impl Database {
    pub fn insert_account(&self, account: &Account) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled, sync_from_timestamp, color)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                account.id,
                account.provider,
                account.email,
                account.name,
                account.created_at,
                account.sort_order,
                account.enabled as i32,
                account.sync_from_timestamp,
                account.color.as_str(),
            ],
        )?;
        Ok(())
    }

    /// The colour a newly added account should take, given the colours the
    /// existing accounts already use (see [`AccountColor::next_free`]).
    pub fn next_account_color(&self) -> Result<AccountColor> {
        let conn = self.reader();
        let mut stmt = conn.prepare("SELECT color FROM accounts")?;
        let used = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let used: Vec<AccountColor> = used.iter().filter_map(|c| AccountColor::parse(c)).collect();
        Ok(AccountColor::next_free(&used))
    }

    /// Returns false when no account has that id.
    pub fn set_account_color(&self, account_id: &str, color: AccountColor) -> Result<bool> {
        let conn = self.connection();
        let changed = conn.execute(
            "UPDATE accounts SET color = ?2 WHERE id = ?1",
            params![account_id, color.as_str()],
        )?;
        Ok(changed > 0)
    }

    pub fn get_account(&self, id: &str) -> Result<Option<Account>> {
        let conn = self.reader();
        let sql = format!("SELECT {} FROM accounts WHERE id = ?1", ACCOUNT_COLUMNS);
        let mut stmt = conn.prepare(&sql)?;

        let account = stmt.query_row(params![id], row_to_account);

        match account {
            Ok(a) => Ok(Some(a)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Every address the account's owner sends from: the account's own plus
    /// each sender of its Sent mail (a provider's Sent holds only the owner's
    /// messages, so send-as aliases show up there). Lowercased, the account's
    /// address first, then by volume.
    pub fn user_addresses(&self, account_id: &str) -> Result<Vec<String>> {
        let conn = self.reader();
        let own: Option<String> = conn
            .query_row(
                "SELECT lower(trim(email)) FROM accounts WHERE id = ?1",
                params![account_id],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        let mut stmt = conn.prepare(
            "SELECT lower(trim(sender_email)) AS addr FROM emails
             WHERE account_id = ?1 AND (mailbox = 'sent' OR is_sent = 1) AND trim(sender_email) != ''
             GROUP BY addr ORDER BY COUNT(*) DESC, addr",
        )?;
        let senders = stmt.query_map(params![account_id], |r| r.get::<_, String>(0))?;
        let mut out: Vec<String> = own.into_iter().filter(|a| !a.is_empty()).collect();
        for addr in senders {
            let addr = addr?;
            if !out.contains(&addr) {
                out.push(addr);
            }
        }
        Ok(out)
    }

    /// Stored, non-deleted sent mail per account, ordered by account id. Counts
    /// `is_sent`, which sync sets for everything the provider files under Sent
    /// (Gmail mail sent to yourself included), so the query reads only the
    /// partial `idx_emails_account_is_sent` index.
    pub fn sent_counts_by_account(&self) -> Result<Vec<AccountSentCount>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT account_id, COUNT(*) FROM emails
             WHERE is_sent = 1 AND is_deleted = 0
             GROUP BY account_id ORDER BY account_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AccountSentCount {
                account_id: r.get(0)?,
                sent_count: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        let conn = self.reader();
        let sql = format!(
            "SELECT {} FROM accounts ORDER BY sort_order ASC, created_at DESC",
            ACCOUNT_COLUMNS
        );
        let mut stmt = conn.prepare(&sql)?;

        let accounts = stmt.query_map([], row_to_account)?;

        let mut result = Vec::new();
        for account in accounts {
            result.push(account?);
        }

        Ok(result)
    }

    pub fn delete_account(&self, id: &str) -> Result<()> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;

        // vec0 virtual tables don't honor FOREIGN KEY ON DELETE CASCADE.
        // Clean their rows up *before* the parent rows go away, while
        // embedding_chunks / memory_fact_chunks still resolve.
        tx.execute(
            "DELETE FROM vec_emails WHERE rowid IN (
                 SELECT rowid FROM embedding_chunks WHERE account_id = ?1
             )",
            params![id],
        )?;
        tx.execute(
            "DELETE FROM vec_memory_facts WHERE rowid IN (
                 SELECT rowid FROM memory_fact_chunks
                 WHERE fact_id IN (SELECT id FROM memory_facts WHERE account_id = ?1)
             )",
            params![id],
        )?;

        // Tables that reference accounts(id) without ON DELETE CASCADE must be
        // cleaned up explicitly. Deleting `emails` cascades to email_bodies,
        // email_extraction_status, embedding_chunks, email_tags, attachments,
        // email_attachment_meta, chat_message_sources via FOREIGN KEYs on
        // email_id.
        // `drafts` MUST go before `emails`: a reply draft's `drafts.email_id`
        // references `emails(id)` with no ON DELETE action, so deleting the
        // emails first raises FOREIGN KEY constraint failed and rolls the whole
        // transaction back — the account becomes permanently undeletable.
        tx.execute("DELETE FROM drafts WHERE account_id = ?1", params![id])?;
        tx.execute("DELETE FROM emails WHERE account_id = ?1", params![id])?;
        tx.execute("DELETE FROM sync_state WHERE account_id = ?1", params![id])?;

        // Dev-mode credential stores and per-account preferences have no FK; delete explicitly.
        tx.execute("DELETE FROM dev_tokens WHERE account_id = ?1", params![id])?;
        tx.execute("DELETE FROM dev_imap_creds WHERE account_id = ?1", params![id])?;
        tx.execute(
            "DELETE FROM user_preferences WHERE key = ?1",
            params![format!("imap_archive_folder:{id}")],
        )?;

        // Final delete cascades the remaining account-scoped tables:
        // attachments, attachment_rules, classification_rules, smart_filter_prefs,
        // smart_filter_suggestions, sync_failed_emails, email_attachment_meta,
        // chat_conversations -> chat_messages -> chat_message_sources,
        // memory_facts -> memory_fact_chunks, thread_states, pending_tasks,
        // interaction_events, tag_priority.
        tx.execute("DELETE FROM accounts WHERE id = ?1", params![id])?;

        // The shared-document search index has no foreign key to cascade
        // through, so its rows go by hand, leftovers of earlier removals too.
        tx.execute(
            "DELETE FROM shared_docs_fts WHERE doc_id NOT IN (SELECT id FROM shared_docs)",
            [],
        )?;

        tx.commit()?;

        Ok(())
    }

    pub fn account_exists_by_email(&self, email: &str) -> Result<bool> {
        let conn = self.reader();
        let count: i32 = conn.query_row(
            "SELECT COUNT(*) FROM accounts WHERE email = ?1",
            params![email],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub fn update_account_order(&self, account_ids: &[String]) -> Result<()> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare("UPDATE accounts SET sort_order = ?1 WHERE id = ?2")?;
            for (idx, id) in account_ids.iter().enumerate() {
                stmt.execute(params![idx as i32, id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_account_enabled(&self, account_id: &str, enabled: bool) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE accounts SET enabled = ?1 WHERE id = ?2",
            params![enabled as i32, account_id],
        )?;
        Ok(())
    }

    pub fn update_account_sync_from(&self, account_id: &str, sync_from_timestamp: Option<i64>) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE accounts SET sync_from_timestamp = ?1 WHERE id = ?2",
            params![sync_from_timestamp, account_id],
        )?;
        Ok(())
    }

    pub fn update_account_name(&self, account_id: &str, name: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("UPDATE accounts SET name = ?1 WHERE id = ?2", params![name, account_id])?;
        Ok(())
    }

    /// Set the name of an account that has none: blank, or its own address as
    /// older rows store it. A name set in the meantime is never replaced.
    pub fn fill_account_name_if_missing(&self, account_id: &str, name: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE accounts SET name = ?1
             WHERE id = ?2 AND (TRIM(name) = '' OR LOWER(TRIM(name)) = LOWER(email))",
            params![name, account_id],
        )?;
        Ok(())
    }

    /// Backfill progress, kept separate from the user's `sync_from_timestamp`
    /// preference. See `V017__accounts_backfill_swept_from.sql` for semantics.
    pub fn get_account_backfill_swept_from(&self, account_id: &str) -> Result<Option<i64>> {
        let conn = self.reader();
        let swept = conn
            .query_row(
                "SELECT backfill_swept_from FROM accounts WHERE id = ?1",
                params![account_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();
        Ok(swept)
    }

    /// Record that the backfill swept from `swept_from` upward and found
    /// nothing new. Never touches `sync_from_timestamp`.
    pub fn set_account_backfill_swept_from(&self, account_id: &str, swept_from: Option<i64>) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE accounts SET backfill_swept_from = ?1 WHERE id = ?2",
            params![swept_from, account_id],
        )?;
        Ok(())
    }

    // Dev-mode token storage (SQLite instead of OS keychain)

    pub fn store_dev_tokens(&self, account_id: &str, tokens_json: &str) -> Result<()> {
        let conn = self.connection();
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT OR REPLACE INTO dev_tokens (account_id, tokens_json, updated_at)
             VALUES (?1, ?2, ?3)",
            params![account_id, tokens_json, now],
        )?;
        Ok(())
    }

    pub fn get_dev_tokens(&self, account_id: &str) -> Result<Option<String>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT tokens_json FROM dev_tokens WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        );
        match result {
            Ok(json) => Ok(Some(json)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn delete_dev_tokens(&self, account_id: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("DELETE FROM dev_tokens WHERE account_id = ?1", params![account_id])?;
        Ok(())
    }

    // Dev-mode IMAP credential storage (SQLite instead of OS keychain)

    pub fn store_dev_imap_creds(&self, account_id: &str, creds_json: &str) -> Result<()> {
        let conn = self.connection();
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT OR REPLACE INTO dev_imap_creds (account_id, creds_json, updated_at)
             VALUES (?1, ?2, ?3)",
            params![account_id, creds_json, now],
        )?;
        Ok(())
    }

    pub fn get_dev_imap_creds(&self, account_id: &str) -> Result<Option<String>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT creds_json FROM dev_imap_creds WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        );
        match result {
            Ok(json) => Ok(Some(json)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn delete_dev_imap_creds(&self, account_id: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("DELETE FROM dev_imap_creds WHERE account_id = ?1", params![account_id])?;
        Ok(())
    }

    // ── IMAP server settings (non-secret; mirrors keychain blob in the DB) ──
    //
    // The password lives only in the keychain (or dev_imap_creds in dev mode).
    // These rows let the re-auth dialog pre-fill host/port/username/smtp-host/
    // smtp-port even when the keychain entry is missing, so the user only has
    // to re-enter their password.

    pub fn upsert_imap_settings(&self, account_id: &str, settings: &ImapSettingsRow) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO imap_account_settings
                 (account_id, imap_host, imap_port, imap_username, smtp_host, smtp_port, smtp_security, smtp_auth)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(account_id) DO UPDATE SET
                 imap_host = excluded.imap_host,
                 imap_port = excluded.imap_port,
                 imap_username = excluded.imap_username,
                 smtp_host = excluded.smtp_host,
                 smtp_port = excluded.smtp_port,
                 smtp_security = excluded.smtp_security,
                 smtp_auth = excluded.smtp_auth",
            params![
                account_id,
                settings.imap_host,
                settings.imap_port as i64,
                settings.imap_username,
                settings.smtp_host,
                settings.smtp_port as i64,
                settings.smtp_security.as_str(),
                settings.smtp_auth,
            ],
        )?;
        Ok(())
    }

    pub fn get_imap_settings(&self, account_id: &str) -> Result<Option<ImapSettingsRow>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT imap_host, imap_port, imap_username, smtp_host, smtp_port, smtp_security, smtp_auth
             FROM imap_account_settings WHERE account_id = ?1",
            params![account_id],
            |row| {
                let imap_port_i64: i64 = row.get(1)?;
                let smtp_port_i64: i64 = row.get(4)?;
                Ok(ImapSettingsRow {
                    imap_host: row.get(0)?,
                    imap_port: imap_port_i64.clamp(0, u16::MAX as i64) as u16,
                    imap_username: row.get(2)?,
                    smtp_host: row.get(3)?,
                    smtp_port: smtp_port_i64.clamp(0, u16::MAX as i64) as u16,
                    smtp_security: parse_smtp_security(row, 5)?,
                    smtp_auth: row.get(6)?,
                })
            },
        );
        match result {
            Ok(t) => Ok(Some(t)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn upsert_sync_status(
        &self,
        account_id: &str,
        status: &str,
        last_sync_at: Option<i64>,
        error: Option<&str>,
    ) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO sync_state (account_id, last_sync_at, status, error)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(account_id) DO UPDATE SET
               last_sync_at = COALESCE(excluded.last_sync_at, sync_state.last_sync_at),
               status = excluded.status,
               error = excluded.error",
            params![account_id, last_sync_at, status, error],
        )?;
        Ok(())
    }

    pub fn get_sync_status(&self, account_id: &str) -> Result<SyncStatus> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT status, last_sync_at, error FROM sync_state WHERE account_id = ?1",
            params![account_id],
            |row| {
                Ok(SyncStatus {
                    account_id: account_id.to_string(),
                    status: row.get(0)?,
                    last_sync_at: row.get(1)?,
                    error: row.get(2)?,
                })
            },
        );

        match result {
            Ok(status) => Ok(status),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(SyncStatus {
                account_id: account_id.to_string(),
                status: "idle".to_string(),
                last_sync_at: None,
                error: None,
            }),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod user_address_tests {
    use crate::db::Database;
    use rusqlite::params;

    fn email(db: &Database, id: &str, account: &str, sender: &str, mailbox: &str) {
        db.connection()
            .execute(
                "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, mailbox, created_at)
                 VALUES (?1, ?2, ?1, 's', 'x', ?3, 'd', '[]', '[]', '', 0, 1, 'primary', ?4, 0)",
                params![id, account, sender, mailbox],
            )
            .unwrap();
    }

    #[test]
    fn the_users_addresses_are_the_account_and_every_sender_of_its_sent_mail() {
        let db = Database::new_for_testing().unwrap();
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at) VALUES
                 ('a', 'gmail', 'Me@Mail.example', 'Me', 0), ('other', 'gmail', 'o@x.example', 'O', 0)",
                [],
            )
            .unwrap();
        email(&db, "1", "a", "me@mail.example", "sent");
        email(&db, "2", "a", "Me@Work.example", "sent");
        email(&db, "3", "a", "me@work.example", "sent");
        email(&db, "4", "a", "client@x.example", "inbox");
        email(&db, "5", "other", "someone@else.example", "sent");
        assert_eq!(
            db.user_addresses("a").unwrap(),
            vec!["me@mail.example".to_string(), "me@work.example".to_string()]
        );
    }
}

#[cfg(test)]
mod sent_count_tests {
    use crate::db::Database;
    use crate::models::AccountSentCount;
    use rusqlite::params;

    fn email(db: &Database, id: &str, account: &str, is_sent: bool, is_deleted: bool) {
        db.connection()
            .execute(
                "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, mailbox, is_sent, is_deleted,
                  created_at)
                 VALUES (?1, ?2, ?1, 's', 'x', 'x@mail.example', 'mail.example', '[]', '[]', '', 0, 1, 'primary',
                  'inbox', ?3, ?4, 0)",
                params![id, account, is_sent, is_deleted],
            )
            .unwrap();
    }

    fn count(account_id: &str, sent_count: i64) -> AccountSentCount {
        AccountSentCount {
            account_id: account_id.to_string(),
            sent_count,
        }
    }

    #[test]
    fn sent_counts_count_each_accounts_stored_sent_mail_and_skip_deleted_rows() {
        let db = Database::new_for_testing().unwrap();
        for id in ["a", "b", "silent"] {
            db.seed_test_account(id);
        }
        email(&db, "1", "a", true, false);
        email(&db, "2", "b", true, false);
        email(&db, "3", "b", true, false);
        email(&db, "4", "b", true, true);
        email(&db, "5", "b", false, false);
        email(&db, "6", "silent", false, false);

        assert_eq!(db.sent_counts_by_account().unwrap(), vec![count("a", 1), count("b", 2)]);
    }
}

#[cfg(test)]
mod order_tests {
    use crate::db::Database;

    fn order(db: &Database) -> Vec<(String, i32)> {
        let conn = db.connection();
        let mut stmt = conn.prepare("SELECT id, sort_order FROM accounts ORDER BY id").unwrap();
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows
    }

    #[test]
    fn a_reorder_that_fails_halfway_changes_nothing() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("a");
        db.seed_test_account("b");
        db.connection()
            .execute_batch(
                "UPDATE accounts SET sort_order = 5 WHERE id = 'a';
                 CREATE TRIGGER block_b BEFORE UPDATE ON accounts WHEN NEW.id = 'b'
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
        let before = order(&db);

        let result = db.update_account_order(&["a".to_string(), "b".to_string()]);

        assert!(result.is_err());
        assert_eq!(order(&db), before);
    }
}

#[cfg(test)]
mod color_tests {
    use crate::db::Database;
    use crate::models::{Account, AccountColor};

    fn account(id: &str, color: AccountColor) -> Account {
        Account {
            id: id.to_string(),
            provider: "gmail".to_string(),
            email: format!("{id}@mail.example"),
            name: String::new(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: None,
            color,
        }
    }

    #[test]
    fn an_account_keeps_the_colour_it_was_inserted_with() {
        let db = Database::new_for_testing().unwrap();
        db.insert_account(&account("a", AccountColor::Rose)).unwrap();
        assert_eq!(db.get_account("a").unwrap().unwrap().color, AccountColor::Rose);
    }

    #[test]
    fn the_next_account_colour_skips_the_ones_in_use() {
        let db = Database::new_for_testing().unwrap();
        assert_eq!(db.next_account_color().unwrap(), AccountColor::Blue);
        db.insert_account(&account("a", AccountColor::Blue)).unwrap();
        db.insert_account(&account("b", AccountColor::Emerald)).unwrap();
        assert_eq!(db.next_account_color().unwrap(), AccountColor::Amber);
    }

    #[test]
    fn setting_an_account_colour_persists_it() {
        let db = Database::new_for_testing().unwrap();
        db.insert_account(&account("a", AccountColor::Blue)).unwrap();
        assert!(db.set_account_color("a", AccountColor::Cyan).unwrap());
        assert_eq!(db.get_account("a").unwrap().unwrap().color, AccountColor::Cyan);
    }

    #[test]
    fn setting_the_colour_of_a_missing_account_reports_it() {
        let db = Database::new_for_testing().unwrap();
        assert!(!db.set_account_color("missing", AccountColor::Cyan).unwrap());
    }
}

#[cfg(test)]
mod imap_settings_tests {
    use super::ImapSettingsRow;
    use crate::db::Database;
    use crate::sync::imap::SmtpSecurity;

    fn settings(smtp_security: SmtpSecurity, smtp_auth: bool) -> ImapSettingsRow {
        ImapSettingsRow {
            imap_host: "imap.example.com".to_string(),
            imap_port: 993,
            imap_username: "relay-user".to_string(),
            smtp_host: "smtp.example.com".to_string(),
            smtp_port: 25,
            smtp_security,
            smtp_auth,
        }
    }

    // A row mirrored before the SMTP options existed keeps today's behaviour.
    #[test]
    fn a_row_written_before_the_smtp_options_reads_as_auto_with_login() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("a");
        db.connection()
            .execute(
                "INSERT INTO imap_account_settings (account_id, imap_host, imap_port, imap_username, smtp_host, smtp_port)
                 VALUES ('a', 'imap.example.com', 993, 'relay-user', 'smtp.example.com', 587)",
                [],
            )
            .unwrap();

        let row = db.get_imap_settings("a").unwrap().unwrap();

        assert_eq!(row.smtp_security, SmtpSecurity::Auto);
        assert!(row.smtp_auth);
    }

    #[test]
    fn the_mirror_keeps_the_smtp_security_and_login_choice() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("a");

        db.upsert_imap_settings("a", &settings(SmtpSecurity::Unencrypted, false))
            .unwrap();
        assert_eq!(
            db.get_imap_settings("a").unwrap(),
            Some(settings(SmtpSecurity::Unencrypted, false))
        );

        db.upsert_imap_settings("a", &settings(SmtpSecurity::StartTls, true))
            .unwrap();
        assert_eq!(
            db.get_imap_settings("a").unwrap(),
            Some(settings(SmtpSecurity::StartTls, true))
        );
    }

    #[test]
    fn delete_account_clears_imap_archive_folder_preference() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("imap-1");
        db.set_preference("imap_archive_folder:imap-1", "Archiv").unwrap();

        db.delete_account("imap-1").unwrap();

        assert_eq!(db.get_preference("imap_archive_folder:imap-1").unwrap(), None);
    }
}
