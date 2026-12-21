use super::list_sort::ListSort;
use super::*;
use rusqlite::OptionalExtension;

/// How a mailbox view scopes a query, shared by the list and the count so the
/// two can never describe different sets (the pagination `hasMore` comparison
/// depends on that identity).
pub(super) struct MailboxScopeSql {
    /// WHERE fragments, already qualified with the caller's column prefix.
    pub conditions: Vec<String>,
    /// Value to bind to the folder placeholder, for custom-folder views.
    pub folder_value: Option<String>,
    /// How the view's rows are shaped and ordered.
    pub shape: ListShape,
}

/// How a mailbox view lists its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListShape {
    /// One row per message, newest first.
    Flat,
    /// The inbox: one row per conversation (its latest inbox message), newest
    /// first, snoozed conversations left out and woken ones placed by their
    /// wake time.
    InboxThreads,
    /// The Snoozed view: one row per snoozed conversation (its latest
    /// message), soonest wake first. Driven from `thread_snoozes`.
    SnoozedThreads,
}

/// Build the scope for `view`. `prefix` qualifies every column (`"e."` for the
/// aliased list query, `"emails."` for the count); `folder_placeholder` is the
/// `?N` token the caller will bind `folder_value` to.
///
/// The "deleted" view is a union of provider Trash and app-side soft-deletes;
/// all other views exclude soft-deleted rows.
///
/// `unread_only` keeps the unread rows: in a flat view the message itself is
/// unread; in a thread view any live message of the conversation is, so an
/// older unread message under a newer read one still lists the thread.
pub(super) fn mailbox_scope_sql(
    view: &str,
    prefix: &str,
    folder_placeholder: &str,
    unread_only: bool,
) -> MailboxScopeSql {
    let mut conditions: Vec<String> = Vec::new();
    let mut folder_value = None;
    let mut shape = ListShape::Flat;

    match view {
        "deleted" => {
            // Flat list — no thread dedup (trash items show individually, like Gmail).
            conditions.push(format!("({prefix}mailbox = 'trash' OR {prefix}is_deleted = 1)"));
        }
        "sent" => {
            // Three ways an email qualifies as "sent":
            //   1. The provider marked it sent (`is_sent`) — the authoritative
            //      signal, and the only one that catches mail sent to yourself
            //      through a send-as alias (Gmail labels it INBOX *and* SENT,
            //      so `mailbox` says 'inbox' and the sender is the alias).
            //   2. It is filed under Sent (`mailbox='sent'`) — covers rows
            //      written before `is_sent` existed.
            //   3. Its sender matches the OWNING account's own address
            //      (correlated on account_id, so under AllEnabled mail between
            //      the user's own accounts is never misclassified as "sent" in
            //      the receiving account).
            // Excludes spam/trash copies.
            conditions.push(format!("{prefix}is_deleted = 0"));
            conditions.push(format!("{prefix}mailbox NOT IN ('spam', 'trash')"));
            conditions.push(format!(
                "({prefix}is_sent = 1 \
                 OR {prefix}mailbox = 'sent' \
                 OR EXISTS (SELECT 1 FROM accounts a WHERE a.id = {prefix}account_id \
                 AND LOWER(a.email) = LOWER({prefix}sender_email)))"
            ));
        }
        "spam" | "archive" => {
            // Flat per-email list scoped to the mailbox, ordered by timestamp.
            // `archive` is mail taken out of the inbox (Gmail without the
            // INBOX label, Outlook's Archive folder); IMAP archive folders are
            // resolved per-account in `resolve_archive_targets` before building
            // the SQL so every query stays on `idx_emails_account_mailbox`.
            conditions.push(format!("{prefix}is_deleted = 0"));
            conditions.push(format!("{prefix}mailbox = '{view}'"));
        }
        "starred" => {
            // Flat per-email list of starred mail wherever it is filed, except
            // Spam and Trash. Served by idx_emails_starred.
            conditions.push(format!("{prefix}is_deleted = 0"));
            conditions.push(format!("{prefix}is_starred = 1"));
            conditions.push(format!("{prefix}mailbox NOT IN ('spam', 'trash')"));
        }
        v if v.starts_with("folder:") => {
            // Custom IMAP folder view: flat per-email list (no thread dedup,
            // like spam), scoped to the exact folder mailbox value.
            // Served by idx_emails_account_mailbox.
            conditions.push(format!("{prefix}is_deleted = 0"));
            conditions.push(format!("{prefix}mailbox = {folder_placeholder}"));
            folder_value = Some(v.to_string());
        }
        "snoozed" => {
            // Snoozed conversations wherever their messages are filed; the
            // list and count drive from the (small) snooze table.
            conditions.push(format!("{prefix}is_deleted = 0"));
            shape = ListShape::SnoozedThreads;
        }
        _ => {
            conditions.push(format!("{prefix}is_deleted = 0"));
            conditions.push(format!("{prefix}mailbox = 'inbox'"));
            // A snoozed conversation is out of the inbox until it wakes.
            conditions.push(super::snoozes::not_snoozed_predicate(prefix));
            shape = ListShape::InboxThreads;
        }
    }

    // The thread check runs once per row walked. Without the index hint the
    // planner probes `idx_emails_account_read` and walks the account's unread
    // mail per row instead of seeking the row's thread.
    if unread_only {
        conditions.push(match shape {
            ListShape::Flat => format!("{prefix}is_read = 0"),
            ListShape::InboxThreads | ListShape::SnoozedThreads => format!(
                "EXISTS (SELECT 1 FROM emails u INDEXED BY idx_emails_thread_latest \
                 WHERE u.account_id = {prefix}account_id AND u.thread_id = {prefix}thread_id \
                 AND u.is_read = 0 AND u.is_deleted = 0)"
            ),
        });
    }

    MailboxScopeSql {
        conditions,
        folder_value,
        shape,
    }
}

impl Database {
    /// Store one email, creating or refreshing its row.
    ///
    /// Delegates to [`Database::insert_emails_batch`] rather than writing its
    /// own INSERT. It used to have one, and it wrote only `emails` +
    /// `email_bodies` -- no FTS row and no `email_headers`. The failed-download
    /// retry path (`sync_failed_emails`) ingests through here, and for a
    /// retried message that is the *first* insert, so the mail was never
    /// indexed: invisible to keyword search and to the chat's `search_emails`
    /// tool, permanently, because `populate_fts_if_empty` only runs when the
    /// whole index is empty. It also never got its captured headers, so the
    /// junk detector scored it `Unknown` forever.
    ///
    /// One insert path means one set of invariants, so the two cannot drift
    /// apart again.
    pub fn insert_email(&self, email: &Email) -> Result<()> {
        self.insert_emails_batch(std::slice::from_ref(email))
    }

    /// Insert a locally constructed Sent copy at send time (optimistic insert).
    /// Mirrors `insert_emails_batch` — emails row + email_bodies + manual FTS
    /// row, all in one transaction — and additionally sets `pending_sync`.
    /// `pending_sync = true` marks a synthetic row (no provider id yet) that
    /// the sync reconciler will replace when the real Sent copy is ingested.
    pub fn insert_sent_email_local(&self, email: &Email, pending_sync: bool) -> Result<()> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        let recipients_json = serde_json::to_string(&email.recipients)?;
        let cc_json = serde_json::to_string(&email.cc)?;
        let sender_domain = extract_sender_domain(&email.sender_email);
        let mailbox = normalize_mailbox(&email.mailbox);
        let now = chrono::Utc::now().timestamp();

        // The FTS table is not a child of `emails` (no FK), so its stale row is
        // cleared by hand using its synced rowid (O(log N) instead of a full
        // FTS scan). A new email has nothing to clear and skips it.
        let existing_rowid: Option<i64> = tx
            .query_row("SELECT rowid FROM emails WHERE id = ?1", params![email.id], |row| {
                row.get(0)
            })
            .optional()?;
        if let Some(rid) = existing_rowid {
            tx.execute("DELETE FROM emails_fts WHERE rowid = ?1", params![rid])?;
        }
        // UPSERT, not `INSERT OR REPLACE` — see the statement in
        // `batch.rs::insert_emails_batch` for why. Reachable here because the
        // optimistic Sent row can carry an id the provider has already given a
        // synced copy, and a REPLACE would then cascade that message's tags,
        // junk verdict and citations away. `is_deleted` stays out of both lists
        // so a re-inserted row cannot un-delete itself.
        tx.execute(
            r#"INSERT INTO emails
               (id, account_id, thread_id, message_id, subject, sender, sender_email,
                sender_domain, recipients_json, cc_json, snippet, timestamp, is_read,
                triage_status, category, mailbox, is_sent, pending_sync, created_at,
                references_header)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)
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
                 pending_sync = excluded.pending_sync,
                 references_header = excluded.references_header"#,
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
                pending_sync as i32,
                now,
                email.references,
            ],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO email_bodies (email_id, body) VALUES (?1, ?2)",
            params![email.id, email.body],
        )?;
        let email_rowid = match existing_rowid {
            Some(rid) => rid,
            None => tx.query_row("SELECT rowid FROM emails WHERE id = ?1", params![email.id], |row| {
                row.get(0)
            })?,
        };
        let body_text = crate::util::html::strip_html_for_fts(&email.body);
        tx.execute(
            "INSERT INTO emails_fts(rowid, email_id, subject, sender, body) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![email_rowid, email.id, email.subject, email.sender, body_text],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// All `pending_sync = 1` rows for an account (uses idx_emails_pending_sync).
    /// These are optimistic sent copies awaiting reconciliation with the
    /// provider's real Sent message.
    pub fn get_pending_sent_emails(&self, account_id: &str) -> Result<Vec<Email>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM emails WHERE account_id = ?1 AND pending_sync = 1",
            EMAIL_COLUMNS
        ))?;
        let emails = stmt.query_map(params![account_id], row_to_email)?;
        let mut result = Vec::new();
        for email in emails {
            result.push(email?);
        }
        Ok(result)
    }

    /// Hard-delete reconciled optimistic sent rows. Only rows still flagged
    /// `pending_sync = 1` are deleted — a stale or buggy reconciliation plan
    /// can never remove a real synced email. FK cascades drop the body /
    /// tags / attachment metas and the `emails_fts_delete` trigger removes
    /// the FTS row. `drafts.email_id` has no cascade, so drafts pointing at a
    /// deleted row are detached first (as `hard_delete_email` does).
    pub fn delete_pending_sent_emails(&self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        for id in ids {
            tx.execute(
                "UPDATE drafts SET email_id = NULL
                 WHERE email_id = ?1 AND EXISTS (SELECT 1 FROM emails WHERE id = ?1 AND pending_sync = 1)",
                params![id],
            )?;
            tx.execute("DELETE FROM emails WHERE id = ?1 AND pending_sync = 1", params![id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Move an email to another thread. Used when a provider's Sent copy
    /// lands under a different thread_id than the local conversation (IMAP
    /// References-hash divergence, Outlook new-mail conversationId) — the
    /// incoming row adopts the local thread so the reply stays in the open
    /// thread view.
    pub fn update_email_thread_id(&self, email_id: &str, thread_id: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE emails SET thread_id = ?1 WHERE id = ?2",
            params![thread_id, email_id],
        )?;
        Ok(())
    }

    /// Un-flag pending optimistic rows older than `cutoff_ts` (seconds since
    /// epoch) so a row the reconciler never matched (e.g. an Outlook
    /// heuristic miss) eventually becomes a normal permanent email instead
    /// of lingering in reconciliation limbo. Returns the number of rows
    /// cleared.
    pub fn clear_stale_pending_sent(&self, account_id: &str, cutoff_ts: i64) -> Result<u32> {
        let conn = self.connection();
        let cleared = conn.execute(
            "UPDATE emails SET pending_sync = 0
             WHERE account_id = ?1 AND pending_sync = 1 AND timestamp < ?2",
            params![account_id, cutoff_ts],
        )?;
        Ok(cleared as u32)
    }

    /// Get emails with keyset pagination.
    /// `cursor` is (timestamp, id) of the last email from the previous page.
    /// Pass None for the first page.
    ///
    /// `scope` selects one account or all enabled accounts (unified inbox).
    /// Under [`AccountScope::AllEnabled`], thread dedup keys on
    /// `(account_id, thread_id)` — same-thread rows from different accounts
    /// each keep their own latest email.
    ///
    /// `mailbox` selects which server-side mailbox to list:
    /// - `None` or `Some("inbox")` → `mailbox='inbox' AND is_deleted=0` (default)
    /// - `Some("sent")` → `mailbox='sent'` (what the provider filed under Sent,
    ///   including send-as alias mail) OR `sender_email` matches the owning
    ///   account's own address (self-sent copies that Gmail also labels INBOX,
    ///   which the mailbox column files as `inbox`)
    /// - `Some("spam")` → `mailbox='spam' AND is_deleted=0`
    /// - `Some("deleted")` → `mailbox='trash' OR is_deleted=1`
    ///   (union: provider Trash + in-app soft-deletes)
    ///
    /// `category`, when set, additionally restricts the result to that Gmail
    /// category (`primary`/`social`/`promotions`/`updates`/`forums`).
    ///
    /// `unread_only` keeps the unread rows (see [`mailbox_scope_sql`]); pass
    /// the same value to [`Database::count_emails`].
    /// Resolve the concrete `(account_id, mailbox)` pairs for the `archive`
    /// view across `scope`. Returns `Ok(None)` when every in-scope account uses
    /// the canonical `'archive'` mailbox (Gmail/Outlook), keeping the untouched
    /// single-table indexed query with zero overhead.
    pub(super) fn resolve_archive_targets(
        &self,
        scope: crate::db::AccountScope<'_>,
    ) -> Result<Option<Vec<(String, String)>>> {
        let conn = self.reader();
        let account_ids: Vec<String> = match scope {
            crate::db::AccountScope::Account(id) => vec![id.to_string()],
            crate::db::AccountScope::AllEnabled => {
                let mut stmt = conn.prepare("SELECT id FROM accounts WHERE enabled = 1")?;
                let ids = stmt
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                ids
            }
        };
        let mut targets: Vec<(String, String)> = Vec::with_capacity(account_ids.len());
        let mut has_imap_folder = false;
        for account_id in account_ids {
            let pref_key = format!("imap_archive_folder:{account_id}");
            let mapped: Option<String> = conn
                .query_row(
                    "SELECT value FROM user_preferences WHERE key = ?1",
                    params![pref_key],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .filter(|v| !v.is_empty());
            if let Some(path) = mapped {
                has_imap_folder = true;
                targets.push((account_id, format!("folder:{path}")));
                continue;
            }
            // No explicit mapping yet: first check the small `folders` table
            // case-insensitively (handles lowercase `archive`/`archiv` on IMAP
            // servers before the first sync after upgrade), then fall back to
            // an indexed exact-name seek on `emails`.
            let folder_match: Option<String> = conn
                .query_row(
                    "SELECT server_path FROM folders
                     WHERE account_id = ?1
                       AND LOWER(server_path) IN (
                         'archive', 'archives', 'inbox.archive', 'inbox/archive',
                         'archiv', 'inbox.archiv', 'inbox/archiv', 'archivo'
                       )
                     LIMIT 1",
                    params![account_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(path) = folder_match {
                has_imap_folder = true;
                targets.push((account_id, format!("folder:{path}")));
                continue;
            }
            let fallback: Option<String> = conn
                .query_row(
                    "SELECT mailbox FROM emails
                     WHERE account_id = ?1 AND is_deleted = 0
                       AND mailbox IN (
                         'folder:Archive', 'folder:Archives', 'folder:INBOX.Archive',
                         'folder:INBOX/Archive', 'folder:Archiv', 'folder:INBOX.Archiv',
                         'folder:INBOX/Archiv', 'folder:Archivo'
                       )
                     LIMIT 1",
                    params![account_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(mbox) = fallback {
                has_imap_folder = true;
                targets.push((account_id, mbox));
            } else {
                targets.push((account_id, "archive".to_string()));
            }
        }
        if !has_imap_folder {
            return Ok(None);
        }
        Ok(Some(targets))
    }

    /// Build a `UNION ALL` query over per-account `(account_id, mailbox)` pairs
    /// so every branch does a direct index seek on `idx_emails_account_mailbox`
    /// without `OR` or correlated subqueries.
    #[allow(clippy::too_many_arguments)]
    fn archive_union_query(
        targets: &[(String, String)],
        limit: i32,
        offset: i32,
        cursor: Option<(i64, &str)>,
        category: Option<&str>,
        unread_only: bool,
        sort: ListSort,
    ) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let mut params_vec: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let mut param_idx = 1usize;

        let cat_clause = if let Some(cat) = category {
            let p = param_idx;
            params_vec.push(Box::new(cat.to_string()));
            param_idx += 1;
            format!(" AND e.category = ?{p}")
        } else {
            String::new()
        };
        let unread_clause = if unread_only { " AND e.is_read = 0" } else { "" };
        let cursor_clause = if let Some((ts, id)) = cursor {
            let p_ts = param_idx;
            let p_id = param_idx + 1;
            params_vec.push(Box::new(ts));
            params_vec.push(Box::new(id.to_string()));
            param_idx += 2;
            format!(" AND (e.timestamp < ?{p_ts} OR (e.timestamp = ?{p_ts} AND e.id < ?{p_id}))")
        } else {
            String::new()
        };

        let use_offset = cursor.is_none() && offset > 0;
        let arm_limit = if use_offset { limit + offset } else { limit };
        let arm_limit_idx = param_idx;
        params_vec.push(Box::new(arm_limit));
        param_idx += 1;

        let cols = qualified_email_columns("e");
        let arm_order = sort.order_by("e.", "e.timestamp");
        let mut arms = Vec::with_capacity(targets.len());
        for (acct_id, mbox) in targets {
            let p_acct = param_idx;
            let p_mbox = param_idx + 1;
            params_vec.push(Box::new(acct_id.clone()));
            params_vec.push(Box::new(mbox.clone()));
            param_idx += 2;
            arms.push(format!(
                "SELECT * FROM (SELECT {cols} FROM emails e \
                 WHERE e.account_id = ?{p_acct} AND e.is_deleted = 0 AND e.mailbox = ?{p_mbox}\
                 {cat_clause}{unread_clause}{cursor_clause} \
                 ORDER BY {arm_order} LIMIT ?{arm_limit_idx})"
            ));
        }

        let limit_idx = param_idx;
        let paging = if use_offset {
            params_vec.push(Box::new(limit));
            params_vec.push(Box::new(offset));
            format!("LIMIT ?{limit_idx} OFFSET ?{}", limit_idx + 1)
        } else {
            params_vec.push(Box::new(limit));
            format!("LIMIT ?{limit_idx}")
        };

        let sql = format!(
            "SELECT {EMAIL_COLUMNS} FROM ({}) ORDER BY {} {paging}",
            arms.join(" UNION ALL "),
            sort.order_by("", "timestamp"),
        );
        (sql, params_vec)
    }

    pub fn get_emails(
        &self,
        scope: crate::db::AccountScope<'_>,
        limit: i32,
        offset: i32,
        cursor: Option<(i64, &str)>,
        mailbox: Option<&str>,
        category: Option<&str>,
        unread_only: bool,
    ) -> Result<Vec<Email>> {
        if mailbox == Some("archive") {
            if let Some(targets) = self.resolve_archive_targets(scope)? {
                let (sql, params_vec) = if targets.len() == 1 {
                    Self::email_list_query(
                        crate::db::AccountScope::Account(&targets[0].0),
                        limit,
                        offset,
                        cursor,
                        Some(&targets[0].1),
                        category,
                        None,
                        unread_only,
                        ListSort::default(),
                    )
                } else {
                    Self::archive_union_query(
                        &targets,
                        limit,
                        offset,
                        cursor,
                        category,
                        unread_only,
                        ListSort::default(),
                    )
                };
                return self.read_email_list(&sql, params_vec);
            }
        }
        let (sql, params_vec) = Self::email_list_query(
            scope,
            limit,
            offset,
            cursor,
            mailbox,
            category,
            None,
            unread_only,
            ListSort::default(),
        );
        self.read_email_list(&sql, params_vec)
    }

    /// [`Database::get_emails`] in the order the list's column headers picked,
    /// paged by OFFSET. The order is in the query, so it holds across pages.
    /// The Snoozed view keeps its wake order whatever `sort` says.
    #[allow(clippy::too_many_arguments)]
    pub fn get_emails_sorted(
        &self,
        scope: crate::db::AccountScope<'_>,
        limit: i32,
        offset: i32,
        mailbox: Option<&str>,
        category: Option<&str>,
        unread_only: bool,
        sort: ListSort,
    ) -> Result<Vec<Email>> {
        self.get_emails_filtered(scope, limit, offset, mailbox, category, None, unread_only, sort)
    }

    /// [`Database::get_emails_sorted`] with an optional thread-level
    /// [`crate::models::InboxTagFilter`] for virtual categories and secondary
    /// inbox tag chips.
    #[allow(clippy::too_many_arguments)]
    pub fn get_emails_filtered(
        &self,
        scope: crate::db::AccountScope<'_>,
        limit: i32,
        offset: i32,
        mailbox: Option<&str>,
        category: Option<&str>,
        tag_filter: Option<&crate::models::InboxTagFilter>,
        unread_only: bool,
        sort: ListSort,
    ) -> Result<Vec<Email>> {
        let active_tag_filter = tag_filter.filter(|f| !f.is_empty());
        if mailbox == Some("archive") && active_tag_filter.is_none() {
            if let Some(targets) = self.resolve_archive_targets(scope)? {
                let (sql, params_vec) = if targets.len() == 1 {
                    Self::email_list_query(
                        crate::db::AccountScope::Account(&targets[0].0),
                        limit,
                        offset,
                        None,
                        Some(&targets[0].1),
                        category,
                        None,
                        unread_only,
                        sort,
                    )
                } else {
                    Self::archive_union_query(&targets, limit, offset, None, category, unread_only, sort)
                };
                return self.read_email_list(&sql, params_vec);
            }
        }
        let (sql, params_vec) = Self::email_list_query(
            scope,
            limit,
            offset,
            None,
            mailbox,
            category,
            active_tag_filter,
            unread_only,
            sort,
        );
        self.read_email_list(&sql, params_vec)
    }

    fn read_email_list(&self, sql: &str, params_vec: Vec<Box<dyn rusqlite::ToSql>>) -> Result<Vec<Email>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(sql)?;
        let params_refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
        let emails = stmt.query_map(params_refs.as_slice(), row_to_email)?;
        let mut result = Vec::new();
        for email in emails {
            result.push(email?);
        }
        Ok(result)
    }

    /// `EXPLAIN QUERY PLAN` rows for the inbox list query, so a test can pin
    /// how the planner drives it.
    #[cfg(test)]
    pub(crate) fn explain_get_emails(
        &self,
        scope: crate::db::AccountScope<'_>,
        limit: i32,
        offset: i32,
        mailbox: Option<&str>,
        unread_only: bool,
    ) -> Vec<String> {
        self.explain_get_emails_filtered(scope, limit, offset, mailbox, None, None, unread_only)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn explain_get_emails_filtered(
        &self,
        scope: crate::db::AccountScope<'_>,
        limit: i32,
        offset: i32,
        mailbox: Option<&str>,
        category: Option<&str>,
        tag_filter: Option<&crate::models::InboxTagFilter>,
        unread_only: bool,
    ) -> Vec<String> {
        let active_tag_filter = tag_filter.filter(|f| !f.is_empty());
        let (sql, binds) = if mailbox == Some("archive") && active_tag_filter.is_none() {
            match self.resolve_archive_targets(scope).unwrap() {
                Some(targets) if targets.len() == 1 => Self::email_list_query(
                    crate::db::AccountScope::Account(&targets[0].0),
                    limit,
                    offset,
                    None,
                    Some(&targets[0].1),
                    category,
                    None,
                    unread_only,
                    ListSort::default(),
                ),
                Some(targets) => Self::archive_union_query(
                    &targets,
                    limit,
                    offset,
                    None,
                    category,
                    unread_only,
                    ListSort::default(),
                ),
                None => Self::email_list_query(
                    scope,
                    limit,
                    offset,
                    None,
                    mailbox,
                    category,
                    None,
                    unread_only,
                    ListSort::default(),
                ),
            }
        } else {
            Self::email_list_query(
                scope,
                limit,
                offset,
                None,
                mailbox,
                category,
                active_tag_filter,
                unread_only,
                ListSort::default(),
            )
        };
        let conn = self.reader();
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
        let mut rows = stmt.query(refs.as_slice()).unwrap();
        let mut plan = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            plan.push(row.get::<_, String>(3).unwrap());
        }
        plan
    }

    /// Thread-scoped subquery matching when ANY live non-spam/trash message in
    /// `(e.account_id, e.thread_id)` carries at least one tag in `tags`.
    fn thread_tags_match_sql(
        tags: &[crate::models::TagCriterion],
        params_vec: &mut Vec<Box<dyn rusqlite::ToSql>>,
        param_idx: &mut usize,
    ) -> String {
        let mut clauses = Vec::with_capacity(tags.len());
        for tag in tags {
            let p_type = *param_idx;
            let p_val = *param_idx + 1;
            params_vec.push(Box::new(tag.tag_type.clone()));
            params_vec.push(Box::new(tag.tag_value.clone()));
            *param_idx += 2;
            clauses.push(format!(
                "(et.tag_type = ?{p_type} AND et.tag_value = ?{p_val} COLLATE NOCASE)"
            ));
        }
        format!(
            "SELECT 1 FROM emails te INDEXED BY idx_emails_thread_latest \
             JOIN email_tags et ON et.email_id = te.id \
             WHERE te.account_id = e.account_id \
               AND te.thread_id = e.thread_id \
               AND te.is_deleted = 0 \
               AND te.mailbox NOT IN ('spam', 'trash') \
               AND ({})",
            clauses.join(" OR ")
        )
    }

    /// SQL + binds behind [`Database::get_emails`], shared with the plan test.
    /// The `cursor` pages the default order only; sorted lists page by OFFSET.
    #[allow(clippy::too_many_arguments)]
    fn email_list_query(
        scope: crate::db::AccountScope<'_>,
        limit: i32,
        offset: i32,
        cursor: Option<(i64, &str)>,
        mailbox: Option<&str>,
        category: Option<&str>,
        tag_filter: Option<&crate::models::InboxTagFilter>,
        unread_only: bool,
        sort: ListSort,
    ) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let mut conditions: Vec<String> = Vec::new();
        let mut params_vec: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let mut param_idx = 1;
        let e_tag_account_cond = match scope {
            crate::db::AccountScope::Account(account_id) => {
                conditions.push(format!("e.account_id = ?{param_idx}"));
                params_vec.push(Box::new(account_id.to_string()));
                param_idx += 1;
                "e_tag.account_id = ?1"
            }
            crate::db::AccountScope::AllEnabled => {
                conditions.push("e.account_id IN (SELECT id FROM accounts WHERE enabled = 1)".to_string());
                "e_tag.account_id IN (SELECT id FROM accounts WHERE enabled = 1)"
            }
        };

        // Mailbox scope, shared with `count_emails` so the list and the count
        // always describe the same set.
        let view = mailbox.unwrap_or("inbox");
        let scope_sql = mailbox_scope_sql(view, "e.", &format!("?{param_idx}"), unread_only);
        conditions.extend(scope_sql.conditions);
        if let Some(folder) = scope_sql.folder_value {
            params_vec.push(Box::new(folder));
            param_idx += 1;
        }
        match scope_sql.shape {
            // Inbox view: dedup by thread, picking the latest *inbox* email
            // per thread. Using the cross-mailbox predicate here causes
            // threads where the user replied to disappear (the Sent reply
            // wins the "latest" race but is then excluded by mailbox='inbox').
            ListShape::InboxThreads => conditions.push(format!("({})", latest_inbox_email_predicate("e"))),
            ListShape::SnoozedThreads => conditions.push(format!("({})", latest_thread_email_predicate("e"))),
            ListShape::Flat => {}
        }

        // Optional Gmail/Outlook category filter, applied on top of the mailbox scope.
        if let Some(cat) = category {
            conditions.push(format!("e.category = ?{}", param_idx));
            params_vec.push(Box::new(cat.to_string()));
            param_idx += 1;
        }

        // Optional thread-level tag filter (virtual categories + secondary tag chips).
        // When `include_groups` has at least one non-empty group, the first group
        // drives from `email_tags` via a `MATERIALIZED` CTE (`SELECT DISTINCT` so
        // single-tag groups also deduplicate multi-message threads, and `UNION`
        // across OR branches) using `idx_email_tags_type_value` with `COLLATE NOCASE`.
        // The outer `CROSS JOIN emails e INDEXED BY idx_emails_thread_latest` pins
        // the per-thread seek so SQLite never falls back to scanning the full
        // `idx_emails_account_mailbox` once per matched tag row.
        let mut cte_prefix = String::new();
        let mut has_driver_cte = false;
        if let Some(tf) = tag_filter {
            let e_tag_account_allowlist = if !tf.account_ids.is_empty() {
                let mut placeholders = Vec::with_capacity(tf.account_ids.len());
                for acc_id in &tf.account_ids {
                    placeholders.push(format!("?{param_idx}"));
                    params_vec.push(Box::new(acc_id.clone()));
                    param_idx += 1;
                }
                let in_list = placeholders.join(", ");
                conditions.push(format!("e.account_id IN ({in_list})"));
                format!(" AND e_tag.account_id IN ({in_list})")
            } else {
                String::new()
            };

            let mut non_empty_groups = tf.include_groups.iter().filter(|g| !g.is_empty());
            if let Some(driver_group) = non_empty_groups.next() {
                let mut branches = Vec::with_capacity(driver_group.len());
                for tag in driver_group {
                    let p_type = param_idx;
                    let p_val = param_idx + 1;
                    params_vec.push(Box::new(tag.tag_type.clone()));
                    params_vec.push(Box::new(tag.tag_value.clone()));
                    param_idx += 2;
                    branches.push(format!(
                        "SELECT DISTINCT e_tag.account_id, e_tag.thread_id \
                         FROM email_tags et INDEXED BY idx_email_tags_type_value \
                         CROSS JOIN emails e_tag ON e_tag.id = et.email_id \
                         WHERE et.tag_type = ?{p_type} AND et.tag_value = ?{p_val} COLLATE NOCASE \
                           AND e_tag.is_deleted = 0 \
                           AND e_tag.mailbox NOT IN ('spam', 'trash') \
                           AND {e_tag_account_cond}{e_tag_account_allowlist}"
                    ));
                }
                cte_prefix = format!(
                    "WITH tag_matched_threads AS MATERIALIZED ({}) ",
                    branches.join(" UNION ")
                );
                has_driver_cte = true;
            }
            for extra_group in non_empty_groups {
                let sub = Self::thread_tags_match_sql(extra_group, &mut params_vec, &mut param_idx);
                conditions.push(format!("EXISTS ({sub})"));
            }
            if !tf.exclude_tags.is_empty() {
                let sub = Self::thread_tags_match_sql(&tf.exclude_tags, &mut params_vec, &mut param_idx);
                conditions.push(format!("NOT EXISTS ({sub})"));
            }
            for scoped in &tf.scoped_excludes {
                if !scoped.account_ids.is_empty() && !scoped.tags.is_empty() {
                    let mut placeholders = Vec::with_capacity(scoped.account_ids.len());
                    for acc_id in &scoped.account_ids {
                        placeholders.push(format!("?{param_idx}"));
                        params_vec.push(Box::new(acc_id.clone()));
                        param_idx += 1;
                    }
                    let sub = Self::thread_tags_match_sql(&scoped.tags, &mut params_vec, &mut param_idx);
                    conditions.push(format!(
                        "NOT (e.account_id IN ({}) AND EXISTS ({sub}))",
                        placeholders.join(", ")
                    ));
                }
            }
        }

        // The Snoozed view is not date-ordered: a date cursor does not apply.
        let cursor = cursor.filter(|_| scope_sql.shape != ListShape::SnoozedThreads);
        // Keyset pagination over `sort_key`: skip past the cursor point.
        let cursor_cond = |sort_key: &str| -> String {
            format!(
                "({sort_key} < ?{p} OR ({sort_key} = ?{p} AND e.id < ?{q}))",
                p = param_idx,
                q = param_idx + 1
            )
        };
        let (cursor_on_date, cursor_on_wake) = match cursor {
            Some((ts, id)) => {
                let on_date = format!(" AND {}", cursor_cond("e.timestamp"));
                let on_wake = format!(" AND {}", cursor_cond("snz.woke_at"));
                params_vec.push(Box::new(ts));
                params_vec.push(Box::new(id.to_string()));
                param_idx += 2;
                (on_date, on_wake)
            }
            None => (String::new(), String::new()),
        };
        // The cursor replaces the OFFSET (kept for backward compatibility).
        let use_offset = cursor.is_none() && offset > 0;
        let limit_idx = param_idx;
        let paging = if use_offset {
            format!("LIMIT ?{limit_idx} OFFSET ?{}", limit_idx + 1)
        } else {
            format!("LIMIT ?{limit_idx}")
        };
        params_vec.push(Box::new(limit));
        if use_offset {
            params_vec.push(Box::new(offset));
        }

        let where_clause = conditions.join(" AND ");
        let driver_source = if has_driver_cte {
            "tag_matched_threads tmt CROSS JOIN emails e INDEXED BY idx_emails_thread_latest ON e.account_id = tmt.account_id AND e.thread_id = tmt.thread_id"
        } else {
            "emails e"
        };
        let driver_exists = if has_driver_cte {
            " AND EXISTS (SELECT 1 FROM tag_matched_threads tmt WHERE tmt.account_id = e.account_id AND tmt.thread_id = e.thread_id)"
        } else {
            ""
        };
        let cols = qualified_email_columns("e");
        let sql = match scope_sql.shape {
            ListShape::Flat => format!(
                "{cte_prefix}SELECT {cols} FROM {driver_source} WHERE {where_clause}{cursor_on_date} ORDER BY {} {paging}",
                sort.order_by("e.", "e.timestamp"),
            ),
            // Two arms merged on a sort key: the woken conversations (a
            // handful, driven from `thread_snoozes`) by their wake time, and
            // every other conversation by date, read through the index in
            // date order and cut at the page's end. The real message date is
            // never rewritten. The date arm stops at `offset + limit` rows, so
            // the merge never costs more than the plain OFFSET query did.
            ListShape::InboxThreads => {
                let window_idx = if use_offset { limit_idx + 2 } else { limit_idx + 1 };
                params_vec.push(Box::new(if use_offset { limit + offset } else { limit }));
                format!(
                    "{cte_prefix}SELECT {EMAIL_COLUMNS} FROM (
                       SELECT {cols}, snz.woke_at AS sort_ts
                       FROM thread_snoozes snz CROSS JOIN emails e INDEXED BY idx_emails_thread_latest
                       WHERE snz.woke_at IS NOT NULL
                         AND e.account_id = snz.account_id AND e.thread_id = snz.thread_id
                         AND {where_clause}{driver_exists}{cursor_on_wake}
                       UNION ALL
                       SELECT * FROM (
                         SELECT {cols}, e.timestamp AS sort_ts
                         FROM {driver_source}
                         WHERE {where_clause} AND {no_record}{cursor_on_date}
                         ORDER BY {order} LIMIT ?{window_idx}
                       )
                     ) ORDER BY {merged_order} {paging}",
                    no_record = super::snoozes::no_snooze_record_predicate("e."),
                    order = sort.order_by("e.", "e.timestamp"),
                    merged_order = sort.order_by("", "sort_ts"),
                )
            }
            // Drives from the snooze table; pages by offset only (it is not
            // date-ordered, so a date cursor does not apply).
            ListShape::SnoozedThreads => format!(
                "{cte_prefix}SELECT {cols}
                 FROM thread_snoozes snz CROSS JOIN emails e
                 WHERE snz.woke_at IS NULL
                   AND e.account_id = snz.account_id AND e.thread_id = snz.thread_id
                   AND {where_clause}{driver_exists}
                 ORDER BY snz.snoozed_until ASC, e.id ASC {paging}",
            ),
        };
        (sql, params_vec)
    }

    /// Count unread inbox threads for a single inbox tab (`All`, provider
    /// category, or virtual category), capped at `cap + 1` (e.g. `100` when
    /// `cap == 99`, rendered as `99+`).
    ///
    /// Mirrors `get_emails_filtered(..., unread_only = true)` semantics:
    /// - Only non-deleted, non-snoozed inbox threads (latest inbox message decides
    ///   provider category).
    /// - A thread counts as unread when ANY live message in the thread is unread.
    /// - Supports `include_groups`, `exclude_tags`, `account_ids`, and
    ///   `scoped_excludes` from `InboxTagFilter`.
    ///
    /// Picks the narrowest indexed driver per tab shape so counting every tab
    /// across a 100k+ mailbox finishes in tens of milliseconds.
    pub fn count_unread_inbox_threads_capped(
        &self,
        scope: crate::db::AccountScope<'_>,
        category: Option<&str>,
        tag_filter: Option<&crate::models::InboxTagFilter>,
        cap: i32,
    ) -> Result<i32> {
        let active_tag_filter = tag_filter.filter(|f| !f.is_empty());
        let limit = cap.saturating_add(1).max(1);
        let mut params_vec: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let mut param_idx = 1usize;

        let (e_scope, u_scope, e_tag_scope) = match scope {
            crate::db::AccountScope::Account(account_id) => {
                params_vec.push(Box::new(account_id.to_string()));
                param_idx += 1;
                ("e.account_id = ?1", "u.account_id = ?1", "e_tag.account_id = ?1")
            }
            crate::db::AccountScope::AllEnabled => (
                "e.account_id IN (SELECT id FROM accounts WHERE enabled = 1)",
                "u.account_id IN (SELECT id FROM accounts WHERE enabled = 1)",
                "e_tag.account_id IN (SELECT id FROM accounts WHERE enabled = 1)",
            ),
        };

        let mut conditions: Vec<String> = vec![
            "e.is_deleted = 0".to_string(),
            "e.mailbox = 'inbox'".to_string(),
            format!("({})", latest_inbox_email_predicate("e")),
            super::snoozes::not_snoozed_predicate("e."),
        ];

        let mut cte_prefix = String::new();
        let mut has_driver_cte = false;
        if let Some(tf) = active_tag_filter {
            let e_tag_allowlist = if !tf.account_ids.is_empty() {
                let mut placeholders = Vec::with_capacity(tf.account_ids.len());
                for acc_id in &tf.account_ids {
                    placeholders.push(format!("?{param_idx}"));
                    params_vec.push(Box::new(acc_id.clone()));
                    param_idx += 1;
                }
                let in_list = placeholders.join(", ");
                conditions.push(format!("e.account_id IN ({in_list})"));
                format!(" AND e_tag.account_id IN ({in_list})")
            } else {
                String::new()
            };

            let mut non_empty_groups = tf.include_groups.iter().filter(|g| !g.is_empty());
            if let Some(driver_group) = non_empty_groups.next() {
                let mut branches = Vec::with_capacity(driver_group.len());
                for tag in driver_group {
                    let p_type = param_idx;
                    let p_val = param_idx + 1;
                    params_vec.push(Box::new(tag.tag_type.clone()));
                    params_vec.push(Box::new(tag.tag_value.clone()));
                    param_idx += 2;
                    branches.push(format!(
                        "SELECT DISTINCT e_tag.account_id, e_tag.thread_id \
                         FROM email_tags et INDEXED BY idx_email_tags_type_value \
                         CROSS JOIN emails e_tag ON e_tag.id = et.email_id \
                         WHERE et.tag_type = ?{p_type} AND et.tag_value = ?{p_val} COLLATE NOCASE \
                           AND e_tag.is_deleted = 0 \
                           AND e_tag.mailbox NOT IN ('spam', 'trash') \
                           AND {e_tag_scope}{e_tag_allowlist}"
                    ));
                }
                cte_prefix = format!(
                    "WITH tag_matched_threads AS MATERIALIZED ({}) ",
                    branches.join(" UNION ")
                );
                has_driver_cte = true;
            }
            for extra_group in non_empty_groups {
                let sub = Self::thread_tags_match_sql(extra_group, &mut params_vec, &mut param_idx);
                conditions.push(format!("EXISTS ({sub})"));
            }
            if !tf.exclude_tags.is_empty() {
                let sub = Self::thread_tags_match_sql(&tf.exclude_tags, &mut params_vec, &mut param_idx);
                conditions.push(format!("NOT EXISTS ({sub})"));
            }
            for scoped in &tf.scoped_excludes {
                if !scoped.account_ids.is_empty() && !scoped.tags.is_empty() {
                    let mut placeholders = Vec::with_capacity(scoped.account_ids.len());
                    for acc_id in &scoped.account_ids {
                        placeholders.push(format!("?{param_idx}"));
                        params_vec.push(Box::new(acc_id.clone()));
                        param_idx += 1;
                    }
                    let sub = Self::thread_tags_match_sql(&scoped.tags, &mut params_vec, &mut param_idx);
                    conditions.push(format!(
                        "NOT (e.account_id IN ({}) AND EXISTS ({sub}))",
                        placeholders.join(", ")
                    ));
                }
            }
        }

        let thread_has_unread = "EXISTS (SELECT 1 FROM emails u INDEXED BY idx_emails_thread_latest \
            WHERE u.account_id = e.account_id AND u.thread_id = e.thread_id \
              AND u.is_read = 0 AND u.is_deleted = 0)";

        let sql = if has_driver_cte {
            if let Some(cat) = category {
                conditions.push(format!("e.category = ?{param_idx}"));
                params_vec.push(Box::new(cat.to_string()));
                param_idx += 1;
            }
            conditions.push(e_scope.to_string());
            conditions.push(thread_has_unread.to_string());
            let p_lim = param_idx;
            params_vec.push(Box::new(limit));
            let where_clause = conditions.join(" AND ");
            format!(
                "{cte_prefix}SELECT COUNT(*) FROM (
                   SELECT 1
                   FROM tag_matched_threads tmt
                   CROSS JOIN emails e INDEXED BY idx_emails_thread_latest
                     ON e.account_id = tmt.account_id AND e.thread_id = tmt.thread_id
                   WHERE {where_clause}
                   LIMIT ?{p_lim}
                 )"
            )
        } else if let Some(cat) = category.filter(|c| *c != "primary") {
            let p_cat = param_idx;
            params_vec.push(Box::new(cat.to_string()));
            param_idx += 1;
            let from_clause = match scope {
                crate::db::AccountScope::Account(_) => {
                    conditions.push(e_scope.to_string());
                    conditions.push(format!("e.category = ?{p_cat} COLLATE NOCASE"));
                    "emails e INDEXED BY idx_emails_account_category_nocase"
                }
                crate::db::AccountScope::AllEnabled => {
                    conditions.push(format!("e.category = ?{p_cat}"));
                    conditions.push(e_scope.to_string());
                    "emails e INDEXED BY idx_emails_category"
                }
            };
            conditions.push(thread_has_unread.to_string());
            let p_lim = param_idx;
            params_vec.push(Box::new(limit));
            let where_clause = conditions.join(" AND ");
            format!(
                "SELECT COUNT(*) FROM (
                   SELECT 1
                   FROM {from_clause}
                   WHERE {where_clause}
                   LIMIT ?{p_lim}
                 )"
            )
        } else {
            if let Some(cat) = category {
                conditions.push(format!("e.category = ?{param_idx}"));
                params_vec.push(Box::new(cat.to_string()));
                param_idx += 1;
            }
            let p_lim = param_idx;
            params_vec.push(Box::new(limit));
            let where_clause = conditions.join(" AND ");
            format!(
                "SELECT COUNT(*) FROM (
                   SELECT DISTINCT e.account_id, e.thread_id
                   FROM emails u INDEXED BY idx_emails_account_read
                   CROSS JOIN emails e INDEXED BY idx_emails_thread_latest
                     ON e.account_id = u.account_id AND e.thread_id = u.thread_id
                   WHERE {u_scope}
                     AND u.is_read = 0
                     AND u.is_deleted = 0
                     AND {where_clause}
                   LIMIT ?{p_lim}
                 )"
            )
        };

        let conn = self.reader();
        let refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
        let count: i32 = conn.query_row(&sql, refs.as_slice(), |row| row.get(0))?;
        Ok(count)
    }

    pub fn get_thread(&self, account_id: &str, thread_id: &str) -> Result<Vec<Email>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM emails WHERE account_id = ?1 AND thread_id = ?2 AND is_deleted = 0 ORDER BY timestamp ASC",
            EMAIL_COLUMNS
        ))?;

        let emails = stmt.query_map(params![account_id, thread_id], row_to_email)?;

        let mut result = Vec::new();
        for email in emails {
            result.push(email?);
        }

        Ok(result)
    }

    /// Message count per `(account_id, thread_id)` for the given threads —
    /// thread ids are only unique per account. Counts the rows `get_thread`
    /// returns (not deleted), so a caller quoting the count never promises
    /// messages that call leaves out.
    pub fn thread_sizes(&self, threads: &[(&str, &str)]) -> Result<std::collections::HashMap<(String, String), i64>> {
        if threads.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let mut by_account: std::collections::BTreeMap<&str, std::collections::BTreeSet<&str>> =
            std::collections::BTreeMap::new();
        for &(account_id, thread_id) in threads {
            by_account.entry(account_id).or_default().insert(thread_id);
        }
        let conn = self.reader();
        let mut sizes = std::collections::HashMap::new();
        for (account_id, tids) in by_account {
            let tid_vec: Vec<&str> = tids.into_iter().collect();
            for chunk in tid_vec.chunks(500) {
                let placeholders: Vec<String> = (2..=chunk.len() + 1).map(|i| format!("?{i}")).collect();
                let sql = format!(
                    "SELECT account_id, thread_id, COUNT(*) FROM emails
                     WHERE account_id = ?1 AND thread_id IN ({}) AND is_deleted = 0
                     GROUP BY account_id, thread_id",
                    placeholders.join(", ")
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut bound: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
                bound.push(&account_id);
                for tid in chunk {
                    bound.push(tid);
                }
                let rows = stmt.query_map(bound.as_slice(), |row| {
                    Ok((
                        (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                        row.get::<_, i64>(2)?,
                    ))
                })?;
                for row in rows {
                    let (key, n) = row?;
                    sizes.insert(key, n);
                }
            }
        }
        Ok(sizes)
    }

    /// Fetch the body for a single email from the email_bodies table.
    /// Returns empty string if no row exists (email awaiting re-download).
    pub fn get_email_body(&self, email_id: &str) -> Result<String> {
        let conn = self.reader();
        match conn.query_row(
            "SELECT body FROM email_bodies WHERE email_id = ?1",
            params![email_id],
            |row| row.get::<_, String>(0),
        ) {
            Ok(body) => Ok(body),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(String::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// Replace a stored body. The search index keeps its row, so this is for
    /// a body whose text did not change.
    pub fn set_email_body(&self, email_id: &str, body: &str) -> Result<()> {
        self.connection().execute(
            "UPDATE email_bodies SET body = ?2 WHERE email_id = ?1",
            params![email_id, body],
        )?;
        Ok(())
    }

    /// The user's own messages in past threads where `correspondent_email`
    /// also wrote — how the user usually writes to that person. Newest first,
    /// strictly before `before_ts`, excluding `exclude_thread_id` (the thread
    /// being answered). Driven by the sender index, then `thread_id`.
    pub fn get_user_replies_to_correspondent(
        &self,
        account_id: &str,
        correspondent_email: &str,
        exclude_thread_id: &str,
        before_ts: i64,
        limit: usize,
    ) -> Result<Vec<Email>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM emails
             WHERE account_id = ?1 AND is_deleted = 0
               AND (is_sent = 1 OR mailbox = 'sent')
               AND thread_id != ?3 AND timestamp < ?4
               AND thread_id IN (
                   SELECT thread_id FROM emails
                   WHERE account_id = ?1 AND sender_email = ?2 COLLATE NOCASE AND is_deleted = 0)
             ORDER BY timestamp DESC
             LIMIT ?5",
            EMAIL_COLUMNS
        ))?;
        let rows = stmt.query_map(
            params![
                account_id,
                correspondent_email,
                exclude_thread_id,
                before_ts,
                limit as i64
            ],
            row_to_email,
        )?;
        let mut result = Vec::new();
        for email in rows {
            result.push(email?);
        }
        Ok(result)
    }

    pub fn get_email_by_id(&self, email_id: &str) -> Result<Option<Email>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM emails WHERE id = ?1 AND is_deleted = 0",
            EMAIL_COLUMNS
        ))?;
        let mut rows = stmt.query_map(params![email_id], row_to_email)?;
        match rows.next() {
            Some(Ok(email)) => Ok(Some(email)),
            Some(Err(e)) => Err(e.into()),
            None => Ok(None),
        }
    }

    /// Soft-delete an email. The row is retained so `email_exists()` still
    /// returns true and the sync layer will never re-download it.
    pub fn delete_email(&self, email_id: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("UPDATE emails SET is_deleted = 1 WHERE id = ?1", params![email_id])?;
        Ok(())
    }

    pub fn mark_as_read(&self, email_id: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("UPDATE emails SET is_read = 1 WHERE id = ?1", params![email_id])?;
        Ok(())
    }

    pub fn update_triage_status(&self, email_id: &str, status: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE emails SET triage_status = ?1 WHERE id = ?2",
            params![status, email_id],
        )?;
        Ok(())
    }

    pub fn email_exists(&self, email_id: &str) -> Result<bool> {
        let conn = self.reader();
        let count: i32 = conn.query_row("SELECT COUNT(*) FROM emails WHERE id = ?1", params![email_id], |row| {
            row.get(0)
        })?;
        Ok(count > 0)
    }

    /// Check which of the given IDs already exist in the database — one query instead of N.
    /// Returns a HashSet of the IDs that are present (including soft-deleted rows, so the
    /// sync layer never re-downloads an email that was already processed).
    pub fn emails_exist_batch(&self, ids: &[String]) -> Result<std::collections::HashSet<String>> {
        if ids.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let conn = self.reader();
        // SQLite's default SQLITE_MAX_VARIABLE_NUMBER is 999; chunk to stay safe.
        let mut existing = std::collections::HashSet::with_capacity(ids.len());
        for chunk in ids.chunks(900) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|i| format!("?{}", i)).collect();
            let sql = format!("SELECT id FROM emails WHERE id IN ({})", placeholders.join(", "));
            let mut stmt = conn.prepare(&sql)?;
            let params_vec: Vec<Box<dyn rusqlite::ToSql>> = chunk
                .iter()
                .map(|id| Box::new(id.clone()) as Box<dyn rusqlite::ToSql>)
                .collect();
            let params_refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
            let rows = stmt.query_map(params_refs.as_slice(), |row| row.get::<_, String>(0))?;
            for row in rows {
                existing.insert(row?);
            }
        }
        Ok(existing)
    }

    /// Flag rows the provider reports as sent, leaving every other column —
    /// `mailbox` above all — untouched. Returns how many rows changed.
    ///
    /// The sync skips messages it has already stored, so without this a row the
    /// inbox pass filed as 'inbox' (Gmail labels self-sent mail INBOX *and*
    /// SENT) could never learn it was sent. Only ever sets the flag: a row the
    /// provider once called sent does not stop being sent mail.
    pub fn mark_emails_sent(&self, ids: &[String]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        let mut updated = 0usize;
        // SQLite's default SQLITE_MAX_VARIABLE_NUMBER is 999; chunk to stay safe.
        for chunk in ids.chunks(900) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|i| format!("?{}", i)).collect();
            let sql = format!(
                "UPDATE emails SET is_sent = 1 WHERE is_sent = 0 AND id IN ({})",
                placeholders.join(", ")
            );
            let params_vec: Vec<Box<dyn rusqlite::ToSql>> = chunk
                .iter()
                .map(|id| Box::new(id.clone()) as Box<dyn rusqlite::ToSql>)
                .collect();
            let params_refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
            updated += tx.execute(&sql, params_refs.as_slice())?;
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn get_email(&self, email_id: &str) -> Result<Option<Email>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(&format!("SELECT {} FROM emails WHERE id = ?1", EMAIL_COLUMNS))?;
        let email = stmt.query_row(params![email_id], row_to_email);

        match email {
            Ok(email) => Ok(Some(email)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The account and thread of an email that is not deleted, or `None`.
    /// `get_email` returns deleted rows too; the chat must not read the
    /// thread of an email the user deleted.
    pub fn get_live_email_thread(&self, email_id: &str) -> Result<Option<(String, String)>> {
        let conn = self.reader();
        let found = conn.query_row(
            "SELECT account_id, thread_id FROM emails WHERE id = ?1 AND is_deleted = 0",
            params![email_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        match found {
            Ok(pair) => Ok(Some(pair)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Count total visible threads in the inbox for the given scope.
    ///
    /// MUST mirror the WHERE clause used by `get_emails` for the default ("inbox")
    /// view (`mailbox = 'inbox' AND is_deleted = 0`). Frontend infinite-scroll
    /// derives `hasMore = emails.length < totalCount`; if this count includes
    /// Sent/Spam/Trash threads while `get_emails` returns only inbox rows,
    /// `hasMore` stays true forever and the inbox loops loadMore endlessly,
    /// appearing "stuck" with the spinner showing.
    ///
    /// The `AllEnabled` variant counts distinct `(account_id, thread_id)` pairs —
    /// a plain `COUNT(DISTINCT thread_id)` would under-count when two accounts
    /// share a thread_id string (both CC'd on one provider thread), which would
    /// desync this count from `get_emails`' per-account thread dedup.
    /// Number of rows the `mailbox` view lists for `scope`. `None` means the
    /// inbox, which counts distinct threads because that view collapses each
    /// thread to one row; every other view is a flat per-email list.
    ///
    /// Must stay in lockstep with [`Database::get_emails`] — both derive their
    /// scope from [`mailbox_scope_sql`] — because the UI compares the length of
    /// the listed page against this count to decide whether to keep paging.
    pub fn count_emails(
        &self,
        scope: crate::db::AccountScope<'_>,
        mailbox: Option<&str>,
        unread_only: bool,
    ) -> Result<i32> {
        if mailbox == Some("archive") {
            if let Some(targets) = self.resolve_archive_targets(scope)? {
                let conn = self.reader();
                let sql = if unread_only {
                    "SELECT COUNT(*) FROM emails WHERE account_id = ?1 AND is_deleted = 0 AND mailbox = ?2 AND is_read = 0"
                } else {
                    "SELECT COUNT(*) FROM emails WHERE account_id = ?1 AND is_deleted = 0 AND mailbox = ?2"
                };
                let mut total = 0i32;
                for (acct_id, mbox) in targets {
                    let n: i32 = conn.query_row(sql, params![acct_id, mbox], |row| row.get(0))?;
                    total += n;
                }
                return Ok(total);
            }
        }
        let conn = self.reader();

        let mut conditions: Vec<String> = Vec::new();
        let mut params_vec: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
        let mut param_idx = 1;
        match scope {
            crate::db::AccountScope::Account(account_id) => {
                conditions.push(format!("emails.account_id = ?{param_idx}"));
                params_vec.push(Box::new(account_id.to_string()));
                param_idx += 1;
            }
            crate::db::AccountScope::AllEnabled => {
                conditions.push("emails.account_id IN (SELECT id FROM accounts WHERE enabled = 1)".to_string());
            }
        }

        let scope_sql = mailbox_scope_sql(
            mailbox.unwrap_or("inbox"),
            "emails.",
            &format!("?{param_idx}"),
            unread_only,
        );
        conditions.extend(scope_sql.conditions);
        if let Some(folder) = scope_sql.folder_value {
            params_vec.push(Box::new(folder));
        }
        let where_clause = conditions.join(" AND ");

        let sql = match (scope_sql.shape, scope) {
            (ListShape::InboxThreads, crate::db::AccountScope::Account(_)) => {
                format!("SELECT COUNT(DISTINCT emails.thread_id) FROM emails WHERE {where_clause}")
            }
            // Thread ids are only unique per account, so dedup on the pair.
            (ListShape::InboxThreads, crate::db::AccountScope::AllEnabled) => format!(
                "SELECT COUNT(*) FROM (SELECT DISTINCT emails.account_id, emails.thread_id \
                 FROM emails WHERE {where_clause})"
            ),
            // One per snoozed conversation that still has a live message.
            (ListShape::SnoozedThreads, _) => format!(
                "SELECT COUNT(*) FROM thread_snoozes snz \
                 WHERE snz.woke_at IS NULL AND EXISTS (SELECT 1 FROM emails \
                 WHERE emails.account_id = snz.account_id AND emails.thread_id = snz.thread_id \
                 AND {where_clause})"
            ),
            (ListShape::Flat, _) => format!("SELECT COUNT(*) FROM emails WHERE {where_clause}"),
        };

        let params_refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
        let count: i32 = conn.query_row(&sql, params_refs.as_slice(), |row| row.get(0))?;
        Ok(count)
    }

    /// Return IDs of emails that have no body content (NULL or empty string).
    /// Used to find emails that need to be re-downloaded.
    pub fn get_emails_with_empty_body(&self, account_id: &str) -> Result<Vec<String>> {
        let conn = self.reader();
        // An email is missing its body if there is no row in email_bodies or the body is empty.
        let mut stmt = conn.prepare(
            "SELECT e.id FROM emails e
             LEFT JOIN email_bodies eb ON eb.email_id = e.id
             WHERE e.account_id = ?1 AND e.is_deleted = 0
               AND (eb.email_id IS NULL OR eb.body = '')",
        )?;
        let ids = stmt.query_map(params![account_id], |row| row.get::<_, String>(0))?;
        Ok(ids.filter_map(|r| r.ok()).collect())
    }

    /// Get emails by a list of IDs, preserving the order of IDs. Soft-deleted
    /// rows are skipped: every caller feeds retrieval, citations or embedding,
    /// none of which may surface a deleted email.
    pub fn get_emails_by_ids(&self, email_ids: &[String]) -> Result<Vec<Email>> {
        if email_ids.is_empty() {
            return Ok(Vec::new());
        }

        let conn = self.reader();
        let mut email_map: std::collections::HashMap<String, Email> = std::collections::HashMap::new();

        for chunk in email_ids.chunks(500) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|i| format!("?{}", i)).collect();
            let sql = format!(
                "SELECT {}
                 FROM emails WHERE id IN ({}) AND is_deleted = 0",
                EMAIL_COLUMNS,
                placeholders.join(", ")
            );
            let mut stmt = conn.prepare(&sql)?;
            let params_refs: Vec<&dyn rusqlite::ToSql> = chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let emails = stmt.query_map(params_refs.as_slice(), row_to_email)?;
            for email in emails {
                let e = email?;
                email_map.insert(e.id.clone(), e);
            }
        }

        // Return in the order of the input IDs
        let result: Vec<Email> = email_ids.iter().filter_map(|id| email_map.remove(id)).collect();

        Ok(result)
    }

    /// The `id:` search operator: the requested emails that belong to
    /// `account_id` and would be visible in search (not deleted, not in
    /// spam/trash, in one of `categories` when given), newest first. No thread
    /// dedup — the caller asked for these exact emails.
    pub fn get_account_emails_by_ids(
        &self,
        account_id: &str,
        email_ids: &[String],
        categories: Option<&[String]>,
    ) -> Result<Vec<Email>> {
        if email_ids.is_empty() {
            return Ok(Vec::new());
        }
        let categories = categories.filter(|c| !c.is_empty()).unwrap_or(&[]);

        let id_placeholders = vec!["?"; email_ids.len()].join(", ");
        let category_clause = if categories.is_empty() {
            String::new()
        } else {
            format!(" AND category IN ({})", vec!["?"; categories.len()].join(", "))
        };
        let sql = format!(
            "SELECT {EMAIL_COLUMNS}
             FROM emails
             WHERE account_id = ? AND is_deleted = 0 AND mailbox NOT IN ('spam', 'trash')
               AND id IN ({id_placeholders}){category_clause}
             ORDER BY timestamp DESC, id DESC"
        );

        let conn = self.reader();
        let mut stmt = conn.prepare(&sql)?;
        let params = std::iter::once(account_id)
            .chain(email_ids.iter().map(String::as_str))
            .chain(categories.iter().map(String::as_str));
        let emails = stmt.query_map(rusqlite::params_from_iter(params), row_to_email)?;
        Ok(emails.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Get the most recent email timestamp for an account (seconds since epoch)
    pub fn get_latest_email_timestamp(&self, account_id: &str) -> Result<Option<i64>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT MAX(timestamp) FROM emails WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        );
        match result {
            Ok(ts) => Ok(ts),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Get the most recent email timestamp for one mailbox of an account
    /// (seconds since epoch). Used as the incremental watermark for that
    /// mailbox's sync — scoping by mailbox prevents a locally stored sent
    /// email from poisoning the inbox watermark and causing recently
    /// received emails to be silently filtered out at the provider.
    pub fn get_latest_email_timestamp_for_mailbox(&self, account_id: &str, mailbox: &str) -> Result<Option<i64>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT MAX(timestamp) FROM emails
             WHERE account_id = ?1 AND mailbox = ?2 AND is_deleted = 0",
            params![account_id, mailbox],
            |row| row.get(0),
        );
        match result {
            Ok(ts) => Ok(ts),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Get the oldest email timestamp for an account (seconds since epoch)
    pub fn get_oldest_email_timestamp(&self, account_id: &str) -> Result<Option<i64>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT MIN(timestamp) FROM emails WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        );
        match result {
            Ok(ts) => Ok(ts),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Get the oldest email timestamp for one mailbox of an account.
    /// Used by the extra-mailbox backfill to set the `before_timestamp`
    /// window when walking backward through a mailbox's history.
    /// Excludes soft-deleted rows so they don't extend the backfill window
    /// past actual mailbox content.
    pub fn get_oldest_email_timestamp_for_mailbox(&self, account_id: &str, mailbox: &str) -> Result<Option<i64>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT MIN(timestamp) FROM emails
             WHERE account_id = ?1 AND mailbox = ?2 AND is_deleted = 0",
            params![account_id, mailbox],
            |row| row.get(0),
        );
        match result {
            Ok(ts) => Ok(ts),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Count emails stored in one mailbox for an account (excluding
    /// soft-deleted rows). Used to report the delta inserted by
    /// `resync_mailbox_full` to the user.
    pub fn count_emails_in_mailbox(&self, account_id: &str, mailbox: &str) -> Result<i64> {
        let conn = self.reader();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM emails
             WHERE account_id = ?1 AND mailbox = ?2 AND is_deleted = 0",
            params![account_id, mailbox],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// File already-stored emails under `mailbox`, skipping rows that are
    /// already there. Returns how many moved. Used when the provider lists a
    /// message the app already holds under a different mailbox — on Gmail the
    /// id survives the move, so the listing is the only signal.
    pub fn file_emails_in_mailbox(&self, ids: &[String], mailbox: &str) -> Result<u32> {
        if ids.is_empty() {
            return Ok(0);
        }
        let conn = self.connection();
        let tx = conn.unchecked_transaction()?;
        let mut moved = 0_u32;
        // SQLite's default SQLITE_MAX_VARIABLE_NUMBER is 999; chunk to stay safe.
        for chunk in ids.chunks(500) {
            let placeholders: Vec<String> = (2..=chunk.len() + 1).map(|i| format!("?{}", i)).collect();
            let sql = format!(
                "UPDATE emails SET mailbox = ?1 WHERE mailbox != ?1 AND id IN ({})",
                placeholders.join(",")
            );
            let mut bound: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
            bound.push(&mailbox);
            for id in chunk {
                bound.push(id);
            }
            moved += tx.execute(&sql, bound.as_slice())? as u32;
        }
        tx.commit()?;
        Ok(moved)
    }

    /// Soft-delete this account's other copies of the same message that are not
    /// in `mailbox`. A provider that re-keys a move (IMAP, Graph) delivers the
    /// moved message as a new row, and the copy it was moved away from would
    /// otherwise stay listed beside it. Returns how many were hidden.
    pub fn hide_other_copies_of_message(
        &self,
        account_id: &str,
        message_id: &str,
        keep_id: &str,
        mailbox: &str,
    ) -> Result<u32> {
        let conn = self.connection();
        let hidden = conn.execute(
            "UPDATE emails SET is_deleted = 1
             WHERE account_id = ?1 AND message_id = ?2 AND id != ?3 AND mailbox != ?4 AND is_deleted = 0",
            params![account_id, message_id, keep_id, mailbox],
        )?;
        Ok(hidden as u32)
    }

    /// `(id, message_id)` of one mailbox's emails timestamped at or after
    /// `since` (seconds), excluding soft-deleted rows. The spam reconciliation
    /// diffs these against the provider's Spam listing; the Message-ID header
    /// is what finds a message again on providers that re-key a move.
    pub fn emails_in_mailbox_since(
        &self,
        account_id: &str,
        mailbox: &str,
        since: i64,
    ) -> Result<Vec<(String, Option<String>)>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT id, message_id FROM emails
             WHERE account_id = ?1 AND mailbox = ?2 AND timestamp >= ?3 AND is_deleted = 0",
        )?;
        let rows = stmt
            .query_map(params![account_id, mailbox, since], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Minimum timestamp across a set of email IDs.
    ///
    /// The extra-mailbox backfill uses this to advance its cursor backward
    /// when an entire fetched batch turned out to be duplicates already
    /// stored in the DB — we still know how far back the provider's window
    /// reached, just not via the freshly inserted rows. Returns `Ok(None)`
    /// when none of the IDs exist (e.g. all of the provider's refs were
    /// inserted in this same pass with `Err` results from `get_message` so
    /// none made it to the DB, in which case the caller should treat the
    /// page as fruitless and stop).
    pub fn get_min_timestamp_for_ids(&self, ids: &[String]) -> Result<Option<i64>> {
        if ids.is_empty() {
            return Ok(None);
        }
        let conn = self.reader();
        // Chunk the IN-list to stay well under SQLite's 32k parameter limit.
        const CHUNK: usize = 500;
        let mut overall_min: Option<i64> = None;
        for chunk in ids.chunks(CHUNK) {
            let placeholders = chunk
                .iter()
                .enumerate()
                .map(|(i, _)| format!("?{}", i + 1))
                .collect::<Vec<_>>()
                .join(",");
            // `timestamp > 0` excludes undated messages. A message whose date
            // never parsed is not the oldest mail in a window, it is mail with
            // no date — and the extra-mailbox backfill walks backwards by
            // setting its cursor to this value, so letting the epoch through
            // moved the cursor to 1970 and the next iteration latched the whole
            // mailbox as swept back to the account floor.
            let sql = format!(
                "SELECT MIN(timestamp) FROM emails WHERE timestamp > 0 AND id IN ({})",
                placeholders
            );
            let mut stmt = conn.prepare(&sql)?;
            let params_dyn: Vec<&dyn rusqlite::ToSql> = chunk.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            let chunk_min: Option<i64> = stmt.query_row(params_dyn.as_slice(), |row| row.get(0))?;
            if let Some(ts) = chunk_min {
                overall_min = Some(overall_min.map_or(ts, |m| m.min(ts)));
            }
        }
        Ok(overall_min)
    }
}

#[cfg(test)]
mod tests {
    use super::super::list_sort::{ListSort, ListSortKey};
    use super::super::test_helpers::*;
    use crate::db::{AccountScope, Database};

    fn set_size(db: &Database, id: &str, size: Option<i64>) {
        db.connection()
            .execute(
                "UPDATE emails SET size_bytes = ?2 WHERE id = ?1",
                rusqlite::params![id, size],
            )
            .unwrap();
    }

    fn sorted_ids(db: &Database, view: Option<&str>, limit: i32, offset: i32, sort: ListSort) -> Vec<String> {
        db.get_emails_sorted(AccountScope::Account("acc1"), limit, offset, view, None, false, sort)
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect()
    }

    #[test]
    fn the_size_is_read_back_with_the_row_and_unknown_until_known() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "sized", "acc1", "t1", 100);
        insert_email(&db, "unsized", "acc1", "t2", 200);
        set_size(&db, "sized", Some(52_000));

        assert_eq!(db.get_email_by_id("sized").unwrap().unwrap().size_bytes, Some(52_000));
        assert_eq!(db.get_email_by_id("unsized").unwrap().unwrap().size_bytes, None);
    }

    #[test]
    fn a_size_sort_orders_every_page_largest_first_with_unknown_sizes_last() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "small", "acc1", "t1", 400);
        insert_email(&db, "big", "acc1", "t2", 100);
        insert_email(&db, "unknown", "acc1", "t3", 500);
        insert_email(&db, "mid", "acc1", "t4", 300);
        set_size(&db, "small", Some(10));
        set_size(&db, "big", Some(9_000));
        set_size(&db, "mid", Some(500));
        let largest_first = ListSort {
            key: ListSortKey::Size,
            ascending: false,
        };

        assert_eq!(sorted_ids(&db, None, 2, 0, largest_first), ["big", "mid"]);
        assert_eq!(sorted_ids(&db, None, 2, 2, largest_first), ["small", "unknown"]);
    }

    #[test]
    fn an_ascending_date_sort_lists_the_oldest_first() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "new", "acc1", "t1", 300);
        insert_email(&db, "old", "acc1", "t2", 100);
        insert_email(&db, "mid", "acc1", "t3", 200);
        let oldest_first = ListSort {
            key: ListSortKey::Date,
            ascending: true,
        };

        assert_eq!(sorted_ids(&db, None, 50, 0, oldest_first), ["old", "mid", "new"]);
    }

    #[test]
    fn a_sender_sort_ignores_case_and_keeps_a_senders_mail_newest_first() {
        let db = Database::new_for_testing().unwrap();
        insert_search_email(&db, "b", "acc1", "t1", "beta", "b@x.example", "s", "x", 500);
        insert_search_email(&db, "a_old", "acc1", "t2", "alpha", "a@x.example", "s", "x", 100);
        insert_search_email(&db, "a_new", "acc1", "t3", "Alpha", "a@x.example", "s", "x", 300);
        let a_to_z = ListSort {
            key: ListSortKey::Sender,
            ascending: true,
        };
        let z_to_a = ListSort {
            key: ListSortKey::Sender,
            ascending: false,
        };

        assert_eq!(sorted_ids(&db, None, 50, 0, a_to_z), ["a_new", "a_old", "b"]);
        assert_eq!(sorted_ids(&db, None, 50, 0, z_to_a), ["b", "a_new", "a_old"]);
    }

    #[test]
    fn a_subject_sort_orders_a_flat_view_too() {
        let db = Database::new_for_testing().unwrap();
        for (id, subject, ts) in [("c", "Cobalt", 300), ("a", "anchor", 100), ("b", "Basalt", 200)] {
            insert_search_email_in_mailbox(&db, id, "acc1", id, "s", "s@x.example", subject, "x", ts, "spam");
        }
        let a_to_z = ListSort {
            key: ListSortKey::Subject,
            ascending: true,
        };

        assert_eq!(sorted_ids(&db, Some("spam"), 50, 0, a_to_z), ["a", "b", "c"]);
    }

    fn insert_from(db: &Database, id: &str, thread_id: &str, sender_email: &str, is_sent: bool, timestamp: i64) {
        insert_email(db, id, "acc1", thread_id, timestamp);
        db.connection()
            .execute(
                "UPDATE emails SET sender_email = ?2, is_sent = ?3, mailbox = ?4 WHERE id = ?1",
                rusqlite::params![id, sender_email, is_sent, if is_sent { "sent" } else { "inbox" }],
            )
            .unwrap();
    }

    /// Each inbox row checks it is its thread's latest inbox message. That
    /// check runs once per row walked, so it must seek the thread: probing
    /// `idx_emails_account_mailbox` instead walked the account's inbox per row,
    /// and a page 15k rows deep took ~13s on a 100k-email mailbox.
    #[test]
    fn the_inbox_latest_in_thread_check_seeks_the_thread() {
        let db = Database::new_for_testing().unwrap();
        for scope in [AccountScope::Account("acc1"), AccountScope::AllEnabled] {
            let plan = db.explain_get_emails(scope, 50, 0, None, false);
            let sub: Vec<&String> = plan.iter().filter(|step| step.starts_with("SEARCH sub ")).collect();
            assert!(!sub.is_empty(), "{plan:?}");
            assert!(
                sub.iter()
                    .all(|step| step.contains("idx_emails_thread_latest (account_id=? AND thread_id=?)")),
                "{plan:?}"
            );
        }
    }

    #[test]
    fn user_replies_to_correspondent_are_the_users_past_messages_in_their_threads() {
        let db = Database::new_for_testing().unwrap();
        // Threads with the correspondent: t1 (old), t2 (newer), t3 (current).
        insert_from(&db, "c1", "t1", "Ana@Client.com", false, 100);
        insert_from(&db, "r1", "t1", "me@me.com", true, 110);
        insert_from(&db, "c2", "t2", "ana@client.com", false, 200);
        insert_from(&db, "r2", "t2", "me@me.com", true, 210);
        insert_from(&db, "c3", "t3", "ana@client.com", false, 300);
        insert_from(&db, "r3", "t3", "me@me.com", true, 310);
        // A thread without the correspondent.
        insert_from(&db, "x1", "t9", "bob@other.com", false, 150);
        insert_from(&db, "rx", "t9", "me@me.com", true, 160);
        // A reply written after the message being answered (the future).
        insert_from(&db, "c4", "t4", "ana@client.com", false, 400);
        insert_from(&db, "r4", "t4", "me@me.com", true, 410);

        let got = db
            .get_user_replies_to_correspondent("acc1", "ana@client.com", "t3", 350, 5)
            .unwrap();
        let ids: Vec<&str> = got.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["r2", "r1"],
            "newest first, current thread and future excluded"
        );

        let one = db
            .get_user_replies_to_correspondent("acc1", "ana@client.com", "t3", 350, 1)
            .unwrap();
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn account_emails_by_ids_returns_only_live_visible_rows_of_that_account_newest_first() {
        let db = Database::new_for_testing().unwrap();
        insert_email_with_category(&db, "old", "acc1", "t1", 100, "primary");
        insert_email_with_category(&db, "new", "acc1", "t1", 200, "updates");
        insert_email_with_category(&db, "other-account", "acc2", "t2", 300, "primary");
        insert_email_with_category(&db, "deleted", "acc1", "t3", 300, "primary");
        insert_email_with_category(&db, "spam", "acc1", "t4", 300, "primary");
        insert_email_with_category(&db, "trash", "acc1", "t5", 300, "primary");
        insert_email_with_category(&db, "not-asked", "acc1", "t6", 300, "primary");
        db.delete_email("deleted").unwrap();
        db.connection()
            .execute("UPDATE emails SET mailbox = id WHERE id IN ('spam', 'trash')", [])
            .unwrap();
        let ids: Vec<String> = ["old", "new", "other-account", "deleted", "spam", "trash", "missing"]
            .map(String::from)
            .to_vec();

        let found: Vec<String> = db
            .get_account_emails_by_ids("acc1", &ids, None)
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();

        assert_eq!(found, vec!["new", "old"]);
    }

    #[test]
    fn account_emails_by_ids_honours_categories() {
        let db = Database::new_for_testing().unwrap();
        insert_email_with_category(&db, "p", "acc1", "t1", 100, "primary");
        insert_email_with_category(&db, "u", "acc1", "t2", 200, "updates");
        let ids = vec!["p".to_string(), "u".to_string()];
        let categories = vec!["primary".to_string()];

        let found: Vec<String> = db
            .get_account_emails_by_ids("acc1", &ids, Some(&categories))
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();

        assert_eq!(found, vec!["p"]);
    }

    #[test]
    fn emails_in_mailbox_since_is_scoped_to_account_mailbox_window_and_live_rows() {
        let db = Database::new_for_testing().unwrap();
        for (id, account, ts) in [
            ("recent", "acc1", 2_000),
            ("old", "acc1", 999),
            ("deleted", "acc1", 2_000),
            ("other-account", "acc2", 2_000),
            ("inbox-row", "acc1", 2_000),
        ] {
            insert_email(&db, id, account, &format!("t-{id}"), ts);
            if id != "inbox-row" {
                db.migrate_email_id(id, id, "spam").unwrap();
            }
        }
        db.delete_email("deleted").unwrap();

        let rows = db.emails_in_mailbox_since("acc1", "spam", 1_000).unwrap();

        assert_eq!(rows, vec![("recent".to_string(), None)]);
    }

    #[test]
    fn min_timestamp_ignores_undated_messages() {
        // An undated message (Gmail reports internalDate 0 for the occasional
        // spam) is not "the oldest mail in this window" — it has no date at
        // all. The extra-mailbox backfill walks backwards by setting its cursor
        // to this value, so returning 0 moved the cursor to the epoch, and the
        // next iteration read that as "older than the account floor" and marked
        // the whole mailbox swept. One undated message truncated the backfill.
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "undated", "acc1", "thread-a", 0);
        insert_email(&db, "dated", "acc1", "thread-b", 1_700_000_000);

        let min = db
            .get_min_timestamp_for_ids(&["undated".to_string(), "dated".to_string()])
            .unwrap();

        assert_eq!(min, Some(1_700_000_000), "the undated row must not set the floor");
    }

    // A read error (here a corrupt, non-integer timestamp) must surface, not
    // read as "no dated messages": the backfill treats None as no progress.
    #[test]
    fn min_timestamp_propagates_read_errors() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "corrupt", "acc1", "thread-a", 1);
        db.connection()
            .execute("UPDATE emails SET timestamp = 'not-a-number' WHERE id = 'corrupt'", [])
            .unwrap();

        assert!(db.get_min_timestamp_for_ids(&["corrupt".to_string()]).is_err());
    }

    #[test]
    fn min_timestamp_is_none_when_every_message_is_undated() {
        // Nothing usable to walk back to — the caller must treat this as "no
        // progress" rather than as a date at the epoch.
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "undated", "acc1", "thread-a", 0);

        assert_eq!(db.get_min_timestamp_for_ids(&["undated".to_string()]).unwrap(), None);
    }

    #[test]
    fn deleted_email_excluded_from_get_emails() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        insert_email(&db, "e1", account, "thread-a", 100);
        insert_email(&db, "e2", account, "thread-b", 200);

        // Soft-delete e1
        db.delete_email("e1").unwrap();

        let emails = db
            .get_emails(AccountScope::Account(account), 50, 0, None, None, None, false)
            .unwrap();
        let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();

        assert!(
            !ids.contains(&"e1"),
            "deleted email must not appear in get_emails, got: {:?}",
            ids
        );
        assert!(ids.contains(&"e2"), "non-deleted email must appear, got: {:?}", ids);
    }

    #[test]
    fn get_emails_filters_by_category() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        insert_email_with_category(&db, "p1", account, "thread-a", 300, "primary");
        insert_email_with_category(&db, "promo1", account, "thread-b", 200, "promotions");
        insert_email_with_category(&db, "promo2", account, "thread-c", 100, "promotions");

        let promos = db
            .get_emails(
                AccountScope::Account(account),
                50,
                0,
                None,
                None,
                Some("promotions"),
                false,
            )
            .unwrap();
        let ids: Vec<&str> = promos.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["promo1", "promo2"], "only promotions, newest first");

        let all = db
            .get_emails(AccountScope::Account(account), 50, 0, None, None, None, false)
            .unwrap();
        assert_eq!(all.len(), 3, "no category filter returns every inbox email");
    }

    #[test]
    fn deleted_email_excluded_from_get_thread() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        insert_email(&db, "e1", account, "thread-a", 100);
        insert_email(&db, "e2", account, "thread-a", 200);

        // Soft-delete e1
        db.delete_email("e1").unwrap();

        let thread = db.get_thread(account, "thread-a").unwrap();
        let ids: Vec<&str> = thread.iter().map(|e| e.id.as_str()).collect();

        assert!(
            !ids.contains(&"e1"),
            "deleted email must not appear in get_thread, got: {:?}",
            ids
        );
        assert!(
            ids.contains(&"e2"),
            "non-deleted email must appear in thread, got: {:?}",
            ids
        );
    }

    #[test]
    fn get_emails_all_enabled_merges_accounts_sorted_by_timestamp() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");

        insert_email(&db, "e1", "acc1", "t1", 100);
        insert_email(&db, "e2", "acc2", "t2", 300);
        insert_email(&db, "e3", "acc1", "t3", 200);

        let emails = db
            .get_emails(AccountScope::AllEnabled, 50, 0, None, None, None, false)
            .unwrap();
        let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["e2", "e3", "e1"], "merged across accounts, newest first");
    }

    #[test]
    fn get_emails_all_enabled_excludes_disabled_accounts() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");
        insert_email(&db, "e1", "acc1", "t1", 100);
        insert_email(&db, "e2", "acc2", "t2", 200);
        set_account_enabled(&db, "acc2", false);

        let emails = db
            .get_emails(AccountScope::AllEnabled, 50, 0, None, None, None, false)
            .unwrap();
        let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["e1"], "disabled account's emails must be excluded");
    }

    #[test]
    fn get_emails_all_enabled_sent_view_matches_each_accounts_own_address() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");

        // acc1's own sent mail — must appear.
        insert_contact_email(&db, "s1", "acc1", "t1", "Me", "a1@example.com", "[]", "sent", 300);
        // Mail in acc1's mailbox FROM acc2's address (the user's other account
        // wrote to this one) — received mail, must NOT appear as "sent".
        insert_contact_email(
            &db,
            "r1",
            "acc1",
            "t2",
            "Other Me",
            "a2@example.com",
            "[]",
            "inbox",
            200,
        );
        // acc2's own sent mail — must appear.
        insert_contact_email(&db, "s2", "acc2", "t3", "Me2", "a2@example.com", "[]", "sent", 100);

        let emails = db
            .get_emails(AccountScope::AllEnabled, 50, 0, None, Some("sent"), None, false)
            .unwrap();
        let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["s1", "s2"],
            "sent view must match each account's OWN address only"
        );
    }

    #[test]
    fn get_emails_sent_view_includes_send_as_alias_mail() {
        // Regression: mail the user sent through a Gmail "send-as" alias
        // carries the alias in sender_email, not the account address, so the
        // sender-match predicate alone dropped it from the Sent view even
        // though the provider filed it under Sent (mailbox='sent').
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");

        // Sent from the account's own address — always matched.
        insert_contact_email(&db, "own", "acc1", "t1", "Me", "a1@example.com", "[]", "sent", 300);
        // Sent through a configured alias — provider filed it under Sent.
        insert_contact_email(&db, "alias", "acc1", "t2", "Me", "me@alias.example", "[]", "sent", 200);

        let emails = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("sent"), None, false)
            .unwrap();
        let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["own", "alias"],
            "provider-filed sent mail must appear regardless of the from address"
        );
    }

    #[test]
    fn get_emails_sent_view_excludes_received_mail_in_sent_labelled_thread() {
        // The mailbox column must not become a blanket "show everything"
        // escape hatch: received mail stays out of the Sent view.
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_contact_email(
            &db,
            "received",
            "acc1",
            "t1",
            "Someone",
            "someone@example.com",
            "[]",
            "inbox",
            100,
        );

        let emails = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("sent"), None, false)
            .unwrap();
        assert!(emails.is_empty(), "inbox mail from a third party is not sent mail");
    }

    #[test]
    fn get_emails_all_enabled_thread_id_collision_keeps_both_accounts_rows() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");

        // Same thread_id string in two accounts (both CC'd on one provider
        // thread). The inbox latest-per-thread dedup must key per account and
        // keep one row from EACH account.
        insert_email(&db, "e1a", "acc1", "shared-thread", 100);
        insert_email(&db, "e1b", "acc1", "shared-thread", 150);
        insert_email(&db, "e2a", "acc2", "shared-thread", 120);

        let emails = db
            .get_emails(AccountScope::AllEnabled, 50, 0, None, None, None, false)
            .unwrap();
        let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["e1b", "e2a"],
            "one latest-inbox row per (account, thread), not per thread"
        );
    }

    #[test]
    fn count_emails_all_enabled_counts_account_thread_pairs() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");
        insert_account(&db, "acc3", "a3@example.com");

        // acc1: two emails in one thread → 1; acc2: same thread_id string → 1 more.
        insert_email(&db, "e1", "acc1", "shared-thread", 100);
        insert_email(&db, "e2", "acc1", "shared-thread", 200);
        insert_email(&db, "e3", "acc2", "shared-thread", 150);
        // acc3 disabled — its thread must not count.
        insert_email(&db, "e4", "acc3", "t4", 300);
        set_account_enabled(&db, "acc3", false);

        assert_eq!(
            db.count_emails(AccountScope::AllEnabled, None, false).unwrap(),
            2,
            "counts distinct (account_id, thread_id) pairs across enabled accounts"
        );
        assert_eq!(
            db.count_emails(AccountScope::Account("acc1"), None, false).unwrap(),
            1,
            "single-account count unchanged"
        );
    }

    #[test]
    fn count_emails_counts_the_requested_mailbox_view() {
        // Regression: the count always counted inbox threads while the list was
        // scoped to a mailbox. In the Sent view the two disagreed, so the UI
        // either re-requested empty pages forever (few sent, many inbox) or
        // stopped paging early (many sent, few inbox).
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");

        insert_email(&db, "i1", "acc1", "t1", 100);
        insert_email(&db, "i2", "acc1", "t2", 200);
        insert_contact_email(&db, "s1", "acc1", "t3", "Me", "a1@example.com", "[]", "sent", 300);
        insert_contact_email(&db, "s2", "acc1", "t4", "Me", "me@alias.example", "[]", "sent", 400);

        assert_eq!(
            db.count_emails(AccountScope::Account("acc1"), Some("sent"), false)
                .unwrap(),
            2,
            "sent view counts sent mail, not inbox threads"
        );
        assert_eq!(
            db.count_emails(AccountScope::Account("acc1"), Some("inbox"), false)
                .unwrap(),
            2,
            "inbox view still counts inbox threads"
        );
        assert_eq!(
            db.count_emails(AccountScope::Account("acc1"), None, false).unwrap(),
            2,
            "no mailbox argument keeps the historic inbox behaviour"
        );
    }

    fn set_mailbox(db: &Database, id: &str, mailbox: &str) {
        db.connection()
            .execute(
                "UPDATE emails SET mailbox = ?2 WHERE id = ?1",
                rusqlite::params![id, mailbox],
            )
            .unwrap();
    }

    fn listed_ids(db: &Database, view: &str) -> Vec<String> {
        db.get_emails(AccountScope::Account("acc1"), 50, 0, None, Some(view), None, false)
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect()
    }

    #[test]
    fn archived_mail_leaves_the_inbox_and_has_its_own_view() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_email(&db, "kept", "acc1", "t1", 100);
        insert_email(&db, "archived", "acc1", "t2", 200);
        insert_email(&db, "archived-deleted", "acc1", "t3", 300);
        set_mailbox(&db, "archived", "archive");
        set_mailbox(&db, "archived-deleted", "archive");
        db.delete_email("archived-deleted").unwrap();

        assert_eq!(listed_ids(&db, "inbox"), vec!["kept".to_string()]);
        assert_eq!(listed_ids(&db, "archive"), vec!["archived".to_string()]);
        assert_eq!(
            db.count_emails(AccountScope::Account("acc1"), Some("archive"), false)
                .unwrap(),
            1
        );
    }

    #[test]
    fn unified_archive_includes_imap_archive_folders_by_mapping_and_fallback_name() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "gmail", "g@example.com");
        insert_account(&db, "imap-default", "p@example.com");
        insert_account(&db, "imap-mapped", "m@example.com");

        insert_email(&db, "g-arch", "gmail", "t1", 100);
        set_mailbox(&db, "g-arch", "archive");

        insert_email(&db, "p-archiv", "imap-default", "t2", 200);
        set_mailbox(&db, "p-archiv", "folder:Archiv");

        insert_email(&db, "p-other", "imap-default", "t3", 250);
        set_mailbox(&db, "p-other", "folder:Work");

        // Account with an RFC 6154 \Archive folder carrying a custom name.
        db.set_preference("imap_archive_folder:imap-mapped", "Ablage").unwrap();
        insert_email(&db, "m-ablage", "imap-mapped", "t4", 300);
        set_mailbox(&db, "m-ablage", "folder:Ablage");
        // A separate folder named "Archive" must not match once \Archive is mapped.
        insert_email(&db, "m-stray", "imap-mapped", "t5", 350);
        set_mailbox(&db, "m-stray", "folder:Archive");

        let emails = db
            .get_emails(AccountScope::AllEnabled, 50, 0, None, Some("archive"), None, false)
            .unwrap();
        let ids: Vec<&str> = emails.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["m-ablage", "p-archiv", "g-arch"]);
        assert_eq!(
            db.count_emails(AccountScope::AllEnabled, Some("archive"), false)
                .unwrap(),
            3
        );
        // Verify page 2 offset pagination over the UNION ALL query.
        let page2 = db
            .get_emails(AccountScope::AllEnabled, 2, 1, None, Some("archive"), None, false)
            .unwrap();
        let page2_ids: Vec<&str> = page2.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(page2_ids, vec!["p-archiv", "g-arch"]);

        // Verify query plans stay indexed: no full-table scan and no correlated
        // subqueries on either single-account Gmail or mixed Gmail+IMAP archive.
        let single_plan = db
            .explain_get_emails(AccountScope::Account("gmail"), 50, 0, Some("archive"), false)
            .join("\n");
        assert!(
            !single_plan.contains("SCAN emails"),
            "single Gmail archive scanned:\n{single_plan}"
        );
        assert!(
            !single_plan.contains("CORRELATED"),
            "single Gmail archive had correlated subquery:\n{single_plan}"
        );
        assert!(
            !single_plan.contains("TEMP B-TREE"),
            "single Gmail archive sorted with temp B-tree:\n{single_plan}"
        );

        let unified_plan = db
            .explain_get_emails(AccountScope::AllEnabled, 50, 0, Some("archive"), false)
            .join("\n");
        assert!(
            !unified_plan.contains("SCAN emails"),
            "unified archive scanned:\n{unified_plan}"
        );
        assert!(
            !unified_plan.contains("CORRELATED"),
            "unified archive had correlated subquery:\n{unified_plan}"
        );
        assert!(
            unified_plan.contains("idx_emails_account_mailbox"),
            "unified archive should seek idx_emails_account_mailbox:\n{unified_plan}"
        );
    }

    #[test]
    fn the_starred_view_lists_live_starred_mail_outside_spam_and_trash() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        for (id, ts) in [
            ("plain", 100),
            ("starred", 200),
            ("archived", 300),
            ("spam", 400),
            ("gone", 500),
        ] {
            insert_email(&db, id, "acc1", &format!("t-{id}"), ts);
        }
        db.connection()
            .execute(
                "UPDATE emails SET is_starred = 1 WHERE id IN ('starred', 'archived', 'spam', 'gone')",
                [],
            )
            .unwrap();
        set_mailbox(&db, "archived", "archive");
        set_mailbox(&db, "spam", "spam");
        db.delete_email("gone").unwrap();

        assert_eq!(
            listed_ids(&db, "starred"),
            vec!["archived".to_string(), "starred".to_string()]
        );
        assert_eq!(
            db.count_emails(AccountScope::Account("acc1"), Some("starred"), false)
                .unwrap(),
            2
        );
        let listed = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("starred"), None, false)
            .unwrap();
        assert!(listed.iter().all(|e| e.is_starred), "rows carry their star");
    }

    #[test]
    fn count_emails_matches_the_number_of_rows_the_sent_view_lists() {
        // The count and the list must describe the same set — that identity is
        // what the pagination "hasMore" comparison relies on.
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_contact_email(&db, "s1", "acc1", "t1", "Me", "a1@example.com", "[]", "sent", 300);
        insert_contact_email(&db, "s2", "acc1", "t2", "Me", "me@alias.example", "[]", "sent", 200);
        insert_contact_email(&db, "spam1", "acc1", "t3", "X", "x@example.com", "[]", "spam", 150);
        insert_email(&db, "i1", "acc1", "t4", 100);

        let listed = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("sent"), None, false)
            .unwrap();
        let counted = db
            .count_emails(AccountScope::Account("acc1"), Some("sent"), false)
            .unwrap();
        assert_eq!(counted as usize, listed.len());
    }

    #[test]
    fn get_emails_sent_view_includes_self_sent_alias_mail_labelled_inbox() {
        // Regression: Gmail labels mail you send to yourself INBOX *and* SENT.
        // The mailbox column records 'inbox' to keep the thread in the inbox
        // view, and when the message went out through a send-as alias the
        // sender is not the account address either — so it matched neither
        // branch of the Sent predicate and vanished from the Sent view.
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");

        let mut self_sent = local_sent_email("self-alias", "acc1", "t1", 300);
        self_sent.sender_email = "me@alias.example".to_string();
        self_sent.recipients = vec!["a1@example.com".to_string()];
        self_sent.mailbox = "inbox".to_string();
        self_sent.is_sent = true;
        db.insert_email(&self_sent).unwrap();

        // A plain received email must still stay out of the Sent view.
        insert_contact_email(
            &db,
            "received",
            "acc1",
            "t2",
            "Someone",
            "someone@example.com",
            "[]",
            "inbox",
            200,
        );

        let ids: Vec<String> = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("sent"), None, false)
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, vec!["self-alias".to_string()]);
    }

    #[test]
    fn sent_view_and_count_agree_on_self_sent_alias_mail() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");

        let mut self_sent = local_sent_email("self-alias", "acc1", "t1", 300);
        self_sent.sender_email = "me@alias.example".to_string();
        self_sent.mailbox = "inbox".to_string();
        self_sent.is_sent = true;
        db.insert_email(&self_sent).unwrap();

        let listed = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("sent"), None, false)
            .unwrap();
        let counted = db
            .count_emails(AccountScope::Account("acc1"), Some("sent"), false)
            .unwrap();
        assert_eq!(counted as usize, listed.len(), "count must track the widened predicate");
    }

    #[test]
    fn mark_emails_sent_sets_the_flag_without_moving_the_message() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_contact_email(
            &db,
            "self-alias",
            "acc1",
            "t1",
            "Me",
            "me@alias.example",
            "[]",
            "inbox",
            300,
        );

        let updated = db.mark_emails_sent(&["self-alias".to_string()]).unwrap();
        assert_eq!(updated, 1);

        let row = db.get_email_by_id("self-alias").unwrap().expect("row");
        assert!(row.is_sent);
        assert_eq!(row.mailbox, "inbox", "flagging must not relocate the message");

        // Already flagged → nothing left to update, so a repeat pass is a no-op.
        assert_eq!(db.mark_emails_sent(&["self-alias".to_string()]).unwrap(), 0);
        assert_eq!(db.mark_emails_sent(&[]).unwrap(), 0);
    }

    #[test]
    fn insert_email_flags_sent_mailbox_rows_even_without_the_provider_signal() {
        // Providers that only know the folder (IMAP, Outlook) leave is_sent
        // false and rely on the mailbox value; the column must still be right.
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");

        let mut email = local_sent_email("folder-sent", "acc1", "t1", 100);
        email.is_sent = false;
        email.mailbox = "sent".to_string();
        db.insert_email(&email).unwrap();

        let stored = db.get_email_by_id("folder-sent").unwrap().expect("row");
        assert!(stored.is_sent, "a row filed under Sent is sent mail");
    }

    fn local_sent_email(id: &str, account_id: &str, thread_id: &str, timestamp: i64) -> crate::models::Email {
        crate::models::Email {
            id: id.to_string(),
            account_id: account_id.to_string(),
            thread_id: thread_id.to_string(),
            message_id: Some(format!("<{}@local>", id)),
            references: None,
            subject: "Quarterly report".to_string(),
            sender: "Me".to_string(),
            sender_email: "me@example.com".to_string(),
            recipients: vec!["them@example.com".to_string()],
            cc: vec![],
            body: "Here is the <b>report</b> you asked for".to_string(),
            snippet: "Here is the report you asked for".to_string(),
            timestamp,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: "sent".to_string(),
            is_sent: true,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    /// Same cascade hazard as the main ingest path: `INSERT OR REPLACE` deletes
    /// the conflicting row first, taking every `ON DELETE CASCADE` child with
    /// it. Reachable here because the optimistic Sent row can carry an id the
    /// provider has already given a synced copy.
    #[test]
    fn re_inserting_a_sent_copy_keeps_its_tags() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.com");
        db.insert_sent_email_local(&local_sent_email("sent-1", "acc1", "t1", 100), true)
            .unwrap();
        db.upsert_email_tag("sent-1", "intent", "quote", Some(0.8)).unwrap();

        db.insert_sent_email_local(&local_sent_email("sent-1", "acc1", "t1", 100), false)
            .unwrap();

        let tags = db.get_email_tags("sent-1").unwrap();
        assert_eq!(
            tags.iter().map(|t| t.tag_value.as_str()).collect::<Vec<_>>(),
            vec!["quote"],
            "re-inserting the optimistic Sent row must not cascade-delete its tags"
        );
    }

    #[test]
    fn insert_sent_email_local_writes_row_body_and_fts() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.com");

        let email = local_sent_email("local-sent-1", "acc1", "t1", 100);
        db.insert_sent_email_local(&email, false).unwrap();

        let stored = db.get_email("local-sent-1").unwrap().expect("row must exist");
        assert_eq!(stored.mailbox, "sent");
        assert_eq!(stored.recipients, vec!["them@example.com"]);
        assert_eq!(
            db.get_email_body("local-sent-1").unwrap(),
            "Here is the <b>report</b> you asked for"
        );

        // FTS row must exist (searchable body, HTML stripped).
        let fts_count: i32 = db
            .reader()
            .query_row(
                "SELECT COUNT(*) FROM emails_fts WHERE emails_fts MATCH 'report' AND email_id = 'local-sent-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(fts_count, 1, "optimistic sent row must be FTS-indexed");
    }

    #[test]
    fn insert_sent_email_local_pending_flag_round_trips() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.com");

        db.insert_sent_email_local(&local_sent_email("pending-1", "acc1", "t1", 100), true)
            .unwrap();
        db.insert_sent_email_local(&local_sent_email("permanent-1", "acc1", "t2", 200), false)
            .unwrap();

        let pending = db.get_pending_sent_emails("acc1").unwrap();
        let ids: Vec<&str> = pending.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["pending-1"], "only pending_sync=1 rows are returned");
    }

    #[test]
    fn delete_pending_sent_emails_removes_row_body_and_fts() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.com");

        db.insert_sent_email_local(&local_sent_email("pending-1", "acc1", "t1", 100), true)
            .unwrap();
        db.delete_pending_sent_emails(&["pending-1".to_string()]).unwrap();

        assert!(db.get_email("pending-1").unwrap().is_none(), "row must be hard-deleted");
        assert_eq!(db.get_email_body("pending-1").unwrap(), "", "body row must cascade");
        let fts_count: i32 = db
            .reader()
            .query_row(
                "SELECT COUNT(*) FROM emails_fts WHERE email_id = 'pending-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(fts_count, 0, "FTS row must be removed by the delete trigger");
    }

    // Regression: a draft pointing at the optimistic row made the hard delete
    // violate drafts.email_id's FK, rolling back the whole reconciliation batch.
    #[test]
    fn delete_pending_sent_emails_detaches_drafts_that_reference_the_row() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.com");
        db.insert_sent_email_local(&local_sent_email("pending-1", "acc1", "t1", 100), true)
            .unwrap();
        db.connection()
            .execute(
                "INSERT INTO drafts (id, email_id, account_id, to_addresses_json, subject, body, created_at, updated_at)
                 VALUES ('d1', 'pending-1', 'acc1', '[]', 's', 'b', 0, 0)",
                [],
            )
            .unwrap();

        db.delete_pending_sent_emails(&["pending-1".to_string()]).unwrap();

        assert!(db.get_email("pending-1").unwrap().is_none(), "row must be hard-deleted");
        let draft_email_id: Option<String> = db
            .reader()
            .query_row("SELECT email_id FROM drafts WHERE id = 'd1'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(draft_email_id, None, "the draft survives, detached from the row");
    }

    #[test]
    fn delete_pending_sent_emails_never_deletes_non_pending_rows() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.com");

        db.insert_sent_email_local(&local_sent_email("permanent-1", "acc1", "t1", 100), false)
            .unwrap();
        db.delete_pending_sent_emails(&["permanent-1".to_string()]).unwrap();

        assert!(
            db.get_email("permanent-1").unwrap().is_some(),
            "non-pending rows are protected from reconciliation deletes"
        );
    }

    #[test]
    fn update_email_thread_id_moves_email_between_threads() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";
        insert_email(&db, "e1", account, "thread-a", 100);

        db.update_email_thread_id("e1", "thread-b").unwrap();

        assert!(db.get_thread(account, "thread-a").unwrap().is_empty());
        let thread_b: Vec<String> = db
            .get_thread(account, "thread-b")
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(thread_b, vec!["e1"]);
    }

    #[test]
    fn clear_stale_pending_sent_unflags_only_rows_older_than_cutoff() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "me@example.com");

        db.insert_sent_email_local(&local_sent_email("old-pending", "acc1", "t1", 100), true)
            .unwrap();
        db.insert_sent_email_local(&local_sent_email("fresh-pending", "acc1", "t2", 500), true)
            .unwrap();

        let cleared = db.clear_stale_pending_sent("acc1", 300).unwrap();
        assert_eq!(cleared, 1, "only the row older than the cutoff is unflagged");

        let pending: Vec<String> = db
            .get_pending_sent_emails("acc1")
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(pending, vec!["fresh-pending"]);
    }

    #[test]
    fn email_exists_still_returns_true_for_deleted_email() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        insert_email(&db, "e1", account, "thread-a", 100);
        db.delete_email("e1").unwrap();

        // email_exists must return true for deleted emails to prevent re-sync
        assert!(
            db.email_exists("e1").unwrap(),
            "email_exists must return true for deleted emails to prevent re-downloading"
        );
    }

    // Regression: retrieval (chat RAG, research, semantic search) loads its
    // candidates through get_emails_by_ids, which returned soft-deleted rows.
    #[test]
    fn get_emails_by_ids_skips_soft_deleted_emails() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "e1", "acc1", "t1", 100);
        insert_email(&db, "e2", "acc1", "t2", 200);
        db.delete_email("e2").unwrap();

        let got = db.get_emails_by_ids(&["e1".to_string(), "e2".to_string()]).unwrap();
        let ids: Vec<&str> = got.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["e1"]);
    }

    /// Four inbox threads, newest first: t4, t3, t2, t1 (across two accounts,
    /// so the unified inbox binds no account id and the placeholders start at 1).
    fn four_threads_in_two_accounts(db: &Database) {
        insert_account(db, "acc1", "a1@example.com");
        insert_account(db, "acc2", "a2@example.com");
        insert_email(db, "e1", "acc1", "t1", 100);
        insert_email(db, "e2", "acc2", "t2", 200);
        insert_email(db, "e3", "acc1", "t3", 300);
        insert_email(db, "e4", "acc2", "t4", 400);
    }

    fn ids_of(emails: Vec<crate::models::Email>) -> Vec<String> {
        emails.into_iter().map(|e| e.id).collect()
    }

    #[test]
    fn the_inbox_pages_by_keyset_cursor() {
        let db = Database::new_for_testing().unwrap();
        four_threads_in_two_accounts(&db);
        let page2 = db
            .get_emails(AccountScope::AllEnabled, 2, 0, Some((300, "e3")), None, None, false)
            .unwrap();
        assert_eq!(ids_of(page2), vec!["e2", "e1"], "the page after the cursor point");
    }

    #[test]
    fn a_cursor_replaces_the_offset() {
        let db = Database::new_for_testing().unwrap();
        four_threads_in_two_accounts(&db);
        let page = db
            .get_emails(AccountScope::AllEnabled, 2, 1, Some((300, "e3")), None, None, false)
            .unwrap();
        assert_eq!(
            ids_of(page),
            vec!["e2", "e1"],
            "the offset is ignored once a cursor is given"
        );
    }

    #[test]
    fn the_unified_inbox_pages_by_offset() {
        let db = Database::new_for_testing().unwrap();
        four_threads_in_two_accounts(&db);
        let third = db
            .get_emails(AccountScope::AllEnabled, 1, 2, None, None, None, false)
            .unwrap();
        assert_eq!(ids_of(third), vec!["e2"]);
    }

    // ── Unread filter ────────────────────────────────────────────────────

    fn read(db: &Database, ids: &[&str]) {
        for id in ids {
            db.set_read_local(id, true).unwrap();
        }
    }

    fn file_in(db: &Database, id: &str, mailbox: &str) {
        db.connection()
            .execute(
                "UPDATE emails SET mailbox = ?2 WHERE id = ?1",
                rusqlite::params![id, mailbox],
            )
            .unwrap();
    }

    #[test]
    fn the_unread_inbox_lists_threads_with_any_unread_message() {
        let db = Database::new_for_testing().unwrap();
        // t-old-unread: an older unread message under a newer read one.
        insert_email(&db, "a1", "acc1", "t-old-unread", 100);
        insert_email(&db, "a2", "acc1", "t-old-unread", 200);
        // t-read: everything read.
        insert_email(&db, "b1", "acc1", "t-read", 300);
        // t-deleted-unread: the only unread message is deleted.
        insert_email(&db, "c1", "acc1", "t-deleted-unread", 400);
        insert_email(&db, "c2", "acc1", "t-deleted-unread", 50);
        read(&db, &["a2", "b1", "c1"]);
        db.delete_email("c2").unwrap();

        let listed = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, None, None, true)
            .unwrap();

        assert_eq!(
            ids_of(listed),
            vec!["a2"],
            "the thread's row is still its latest message"
        );
    }

    #[test]
    fn the_unread_inbox_count_matches_the_unread_list() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");
        // The same thread id in two accounts: unread in one, read in the other.
        insert_email(&db, "x1", "acc1", "shared", 100);
        insert_email(&db, "y1", "acc2", "shared", 200);
        insert_email(&db, "z1", "acc2", "other", 300);
        read(&db, &["y1"]);

        let listed = db
            .get_emails(AccountScope::AllEnabled, 50, 0, None, None, None, true)
            .unwrap();
        let counted = db.count_emails(AccountScope::AllEnabled, None, true).unwrap();

        assert_eq!(ids_of(listed), vec!["z1", "x1"]);
        assert_eq!(counted, 2);
    }

    #[test]
    fn a_flat_view_lists_only_its_own_unread_messages() {
        let db = Database::new_for_testing().unwrap();
        // An archived thread: one read message, one unread.
        insert_email(&db, "r1", "acc1", "t1", 100);
        insert_email(&db, "u1", "acc1", "t1", 200);
        file_in(&db, "r1", "archive");
        file_in(&db, "u1", "archive");
        read(&db, &["r1"]);

        let listed = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("archive"), None, true)
            .unwrap();
        let counted = db
            .count_emails(AccountScope::Account("acc1"), Some("archive"), true)
            .unwrap();

        assert_eq!(ids_of(listed), vec!["u1"]);
        assert_eq!(counted, 1);
    }

    #[test]
    fn the_unread_snoozed_view_counts_what_it_lists() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "s1", "acc1", "t-unread", 100);
        insert_email(&db, "s2", "acc1", "t-read", 200);
        read(&db, &["s2"]);
        for thread in ["t-unread", "t-read"] {
            db.connection()
                .execute(
                    "INSERT INTO thread_snoozes (account_id, thread_id, snoozed_until, created_at) \
                     VALUES ('acc1', ?1, 9999999999, 0)",
                    rusqlite::params![thread],
                )
                .unwrap();
        }

        let listed = db
            .get_emails(AccountScope::Account("acc1"), 50, 0, None, Some("snoozed"), None, true)
            .unwrap();
        let counted = db
            .count_emails(AccountScope::Account("acc1"), Some("snoozed"), true)
            .unwrap();

        assert_eq!(ids_of(listed), vec!["s1"]);
        assert_eq!(counted, 1);
    }

    /// The unread check runs once per inbox row walked, so it must seek the
    /// row's thread rather than walk the account.
    #[test]
    fn the_unread_check_seeks_the_thread() {
        let db = Database::new_for_testing().unwrap();
        for scope in [AccountScope::Account("acc1"), AccountScope::AllEnabled] {
            let plan = db.explain_get_emails(scope, 50, 0, None, true);
            let unread: Vec<&String> = plan.iter().filter(|step| step.starts_with("SEARCH u ")).collect();
            assert!(!unread.is_empty(), "{plan:?}");
            assert!(
                unread
                    .iter()
                    .all(|step| step.contains("idx_emails_thread_latest (account_id=? AND thread_id=?)")),
                "{plan:?}"
            );
        }
    }

    fn tag_crit(tag_type: &str, tag_value: &str) -> crate::models::TagCriterion {
        crate::models::TagCriterion {
            tag_type: tag_type.to_string(),
            tag_value: tag_value.to_string(),
        }
    }

    #[test]
    fn inbox_tag_filter_supports_virtual_category_or_and_thread_level_matching() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");

        // Thread 1: older message tagged `feedback`, latest message untagged (different category too).
        insert_email_with_category(&db, "t1-old", "acc1", "t1", 100, "primary");
        insert_email_with_category(&db, "t1-new", "acc1", "t1", 200, "updates");
        db.upsert_email_tag("t1-old", "intent", "feedback", None).unwrap();

        // Thread 2: stored mixed-case `"Bug"`, queried with lowercase `"bug"` (N1 regression).
        insert_email_with_category(&db, "t2-1", "acc1", "t2", 300, "primary");
        db.upsert_email_tag("t2-1", "intent", "Bug", None).unwrap();

        // Thread 3: two messages BOTH tagged `"Newsletter"` — must appear ONCE in
        // Newsletters tab (even for a single-tag group without UNION) AND be excluded from Primary.
        insert_email_with_category(&db, "t3-0", "acc1", "t3", 350, "primary");
        insert_email_with_category(&db, "t3-1", "acc1", "t3", 400, "primary");
        db.upsert_email_tag("t3-0", "intent", "Newsletter", None).unwrap();
        db.upsert_email_tag("t3-1", "intent", "Newsletter", None).unwrap();

        let filter = crate::models::InboxTagFilter {
            include_groups: vec![vec![
                tag_crit("intent", "feedback"),
                tag_crit("intent", "bug"),
                tag_crit("intent", "question"),
            ]],
            ..Default::default()
        };

        let listed = db
            .get_emails_filtered(
                AccountScope::Account("acc1"),
                50,
                0,
                Some("inbox"),
                None,
                Some(&filter),
                false,
                ListSort::default(),
            )
            .unwrap();

        // Newest representative of matching threads: t2-1 (300), then t1-new (200).
        assert_eq!(ids_of(listed), vec!["t2-1", "t1-new"]);

        // Partition invariant for mixed-case stored `"Newsletter"` vs lowercase `"newsletter"`:
        let newsletters_tab = crate::models::InboxTagFilter {
            include_groups: vec![vec![tag_crit("intent", "newsletter")]],
            ..Default::default()
        };
        let in_newsletters = db
            .get_emails_filtered(
                AccountScope::Account("acc1"),
                50,
                0,
                Some("inbox"),
                None,
                Some(&newsletters_tab),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert_eq!(ids_of(in_newsletters), vec!["t3-1"]);

        let primary_minus_newsletters = crate::models::InboxTagFilter {
            exclude_tags: vec![tag_crit("intent", "newsletter")],
            ..Default::default()
        };
        let in_primary = db
            .get_emails_filtered(
                AccountScope::Account("acc1"),
                50,
                0,
                Some("inbox"),
                Some("primary"),
                Some(&primary_minus_newsletters),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert!(!ids_of(in_primary).iter().any(|id| id == "t3-1"));
    }

    #[test]
    fn inbox_tag_filter_excludes_hide_from_primary_tags_and_combines_secondary_chips() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");

        insert_email_with_category(&db, "p-regular", "acc1", "t1", 100, "primary");
        db.upsert_email_tag("p-regular", "topic", "billing", None).unwrap();

        insert_email_with_category(&db, "p-news", "acc1", "t2", 200, "primary");
        db.upsert_email_tag("p-news", "intent", "newsletter", None).unwrap();
        db.upsert_email_tag("p-news", "topic", "billing", None).unwrap();

        insert_email_with_category(&db, "u-billing", "acc1", "t3", 300, "updates");
        db.upsert_email_tag("u-billing", "topic", "billing", None).unwrap();

        // Primary with Newsletters hidden: excludes p-news and u-billing.
        let hide_news = crate::models::InboxTagFilter {
            exclude_tags: vec![tag_crit("intent", "newsletter")],
            ..Default::default()
        };
        let primary_rows = db
            .get_emails_filtered(
                AccountScope::Account("acc1"),
                50,
                0,
                Some("inbox"),
                Some("primary"),
                Some(&hide_news),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert_eq!(ids_of(primary_rows), vec!["p-regular"]);

        // Virtual category Newsletters AND secondary chip topic=billing -> only p-news.
        let combined = crate::models::InboxTagFilter {
            include_groups: vec![
                vec![tag_crit("intent", "newsletter")],
                vec![tag_crit("topic", "billing")],
            ],
            ..Default::default()
        };
        let combined_rows = db
            .get_emails_filtered(
                AccountScope::Account("acc1"),
                50,
                0,
                Some("inbox"),
                None,
                Some(&combined),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert_eq!(ids_of(combined_rows), vec!["p-news"]);

        // Updates category + secondary chip topic=billing -> only u-billing.
        let updates_billing = crate::models::InboxTagFilter {
            include_groups: vec![vec![tag_crit("topic", "billing")]],
            ..Default::default()
        };
        let updates_rows = db
            .get_emails_filtered(
                AccountScope::Account("acc1"),
                50,
                0,
                Some("inbox"),
                Some("updates"),
                Some(&updates_billing),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert_eq!(ids_of(updates_rows), vec!["u-billing"]);
    }

    #[test]
    fn inbox_tag_filter_all_enabled_isolates_colliding_thread_ids_and_respects_woken_snoozes() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");

        // Same thread_id "shared" in both accounts; only acc1 carries `intent=newsletter`.
        insert_email_with_category(&db, "a1-msg", "acc1", "shared", 100, "primary");
        db.upsert_email_tag("a1-msg", "intent", "newsletter", None).unwrap();

        insert_email_with_category(&db, "a2-msg", "acc2", "shared", 200, "primary");

        // A woken snooze in acc1 carrying `intent=newsletter` should appear at its wake time.
        insert_email_with_category(&db, "a1-woken", "acc1", "t-woken", 50, "primary");
        db.upsert_email_tag("a1-woken", "intent", "newsletter", None).unwrap();
        db.connection()
            .execute(
                "INSERT INTO thread_snoozes (account_id, thread_id, snoozed_until, created_at, woke_at) \
                 VALUES ('acc1', 't-woken', 500, 0, 500)",
                [],
            )
            .unwrap();

        // A still-snoozed thread in acc1 carrying `intent=newsletter` must stay hidden from Inbox.
        insert_email_with_category(&db, "a1-snoozed", "acc1", "t-snoozed", 600, "primary");
        db.upsert_email_tag("a1-snoozed", "intent", "newsletter", None).unwrap();
        db.connection()
            .execute(
                "INSERT INTO thread_snoozes (account_id, thread_id, snoozed_until, created_at, woke_at) \
                 VALUES ('acc1', 't-snoozed', 9999999999, 0, NULL)",
                [],
            )
            .unwrap();

        let news_filter = crate::models::InboxTagFilter {
            include_groups: vec![vec![tag_crit("intent", "newsletter")]],
            ..Default::default()
        };
        let rows = db
            .get_emails_filtered(
                AccountScope::AllEnabled,
                50,
                0,
                Some("inbox"),
                None,
                Some(&news_filter),
                false,
                ListSort::default(),
            )
            .unwrap();
        // a1-woken (sort_ts=500) first, then a1-msg (sort_ts=100); a2-msg and a1-snoozed excluded.
        assert_eq!(ids_of(rows), vec!["a1-woken", "a1-msg"]);

        // Primary with exclude newsletter across AllEnabled: keeps a2-msg, excludes a1-msg and a1-woken.
        let hide_news = crate::models::InboxTagFilter {
            exclude_tags: vec![tag_crit("intent", "newsletter")],
            ..Default::default()
        };
        let primary_rows = db
            .get_emails_filtered(
                AccountScope::AllEnabled,
                50,
                0,
                Some("inbox"),
                Some("primary"),
                Some(&hide_news),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert_eq!(ids_of(primary_rows), vec!["a2-msg"]);
    }

    #[test]
    fn inbox_tag_filter_drives_from_email_tags_index() {
        let db = Database::new_for_testing().unwrap();
        let multi = crate::models::InboxTagFilter {
            include_groups: vec![vec![tag_crit("intent", "feedback"), tag_crit("intent", "bug")]],
            ..Default::default()
        };
        let single = crate::models::InboxTagFilter {
            include_groups: vec![vec![tag_crit("intent", "newsletter")]],
            ..Default::default()
        };
        for scope in [AccountScope::Account("acc1"), AccountScope::AllEnabled] {
            for (filter, expected_branches) in [(&multi, 2), (&single, 1)] {
                let plan = db.explain_get_emails_filtered(scope, 50, 0, Some("inbox"), None, Some(filter), false);
                let tag_seeks: Vec<&String> = plan
                    .iter()
                    .filter(|step| step.contains("idx_email_tags_type_value"))
                    .collect();
                assert_eq!(
                    tag_seeks.len(),
                    expected_branches,
                    "expected one tag-index branch per OR tag: {plan:?}"
                );
                assert!(
                    tag_seeks
                        .iter()
                        .all(|step| step.contains("idx_email_tags_type_value (tag_type=?)")),
                    "expected each branch to use idx_email_tags_type_value on tag_type: {plan:?}"
                );
                // Critical regression guard: joining `tmt` to `emails e` MUST seek
                // `idx_emails_thread_latest (account_id=? AND thread_id=?)`, never
                // `idx_emails_account_mailbox` (which caused an O(N*M) nested-loop scan).
                assert!(
                    plan.iter().any(|step| step
                        .contains("SEARCH e USING INDEX idx_emails_thread_latest (account_id=? AND thread_id=?)")),
                    "expected thread-latest seek when joining tag_matched_threads to emails: {plan:?}"
                );
                assert!(
                    !plan
                        .iter()
                        .any(|step| step.contains("SEARCH e USING INDEX idx_emails_account_mailbox")),
                    "must not scan idx_emails_account_mailbox per matched tag row: {plan:?}"
                );
            }
        }
    }

    #[test]
    fn inbox_tag_filter_account_ids_and_scoped_excludes_isolate_accounts_in_all_enabled() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");
        insert_account(&db, "acc3", "a3@example.com");
        // Disable acc3 to ensure account_ids allowlist still intersects with enabled accounts.
        db.connection()
            .execute("UPDATE accounts SET enabled = 0 WHERE id = 'acc3'", [])
            .unwrap();

        insert_email_with_category(&db, "a1-news", "acc1", "t1", 100, "primary");
        db.upsert_email_tag("a1-news", "intent", "newsletter", None).unwrap();
        insert_email_with_category(&db, "a1-plain", "acc1", "t2", 150, "primary");

        insert_email_with_category(&db, "a2-news", "acc2", "t3", 200, "primary");
        db.upsert_email_tag("a2-news", "intent", "newsletter", None).unwrap();
        insert_email_with_category(&db, "a2-plain", "acc2", "t4", 250, "primary");

        insert_email_with_category(&db, "a3-news", "acc3", "t5", 300, "primary");
        db.upsert_email_tag("a3-news", "intent", "newsletter", None).unwrap();

        // Account-scoped virtual tab in unified "All accounts" (acc1 + disabled acc3):
        // returns ONLY acc1's newsletters — never acc2 and never disabled acc3.
        let scoped_tab = crate::models::InboxTagFilter {
            include_groups: vec![vec![tag_crit("intent", "newsletter")]],
            account_ids: vec!["acc1".to_string(), "acc3".to_string()],
            ..Default::default()
        };
        let tab_rows = db
            .get_emails_filtered(
                AccountScope::AllEnabled,
                50,
                0,
                Some("inbox"),
                None,
                Some(&scoped_tab),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert_eq!(ids_of(tab_rows), vec!["a1-news"]);

        // Unified Primary with scoped_excludes for acc1 only:
        // hides a1-news while keeping a1-plain, a2-news, and a2-plain visible.
        let unified_primary = crate::models::InboxTagFilter {
            scoped_excludes: vec![crate::models::ScopedTagExclude {
                account_ids: vec!["acc1".to_string()],
                tags: vec![tag_crit("intent", "newsletter")],
            }],
            ..Default::default()
        };
        let primary_rows = db
            .get_emails_filtered(
                AccountScope::AllEnabled,
                50,
                0,
                Some("inbox"),
                Some("primary"),
                Some(&unified_primary),
                false,
                ListSort::default(),
            )
            .unwrap();
        assert_eq!(ids_of(primary_rows), vec!["a2-plain", "a2-news", "a1-plain"]);
    }

    #[test]
    fn inbox_tag_filter_unread_counts_respect_categories_virtual_tabs_scoping_snoozes_and_cap() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@example.com");
        insert_account(&db, "acc2", "a2@example.com");

        // acc1 t1: older unread + newer read -> counts as 1 unread primary thread.
        insert_email_with_category(&db, "a1-t1-old", "acc1", "t1", 100, "primary");
        insert_email_with_category(&db, "a1-t1-new", "acc1", "t1", 200, "primary");
        db.mark_as_read("a1-t1-new").unwrap();

        // acc1 t2: unread newsletter in primary.
        insert_email_with_category(&db, "a1-t2-news", "acc1", "t2", 300, "primary");
        db.upsert_email_tag("a1-t2-news", "intent", "newsletter", None).unwrap();

        // acc1 t3: read newsletter -> must not count as unread.
        insert_email_with_category(&db, "a1-t3-read", "acc1", "t3", 350, "primary");
        db.upsert_email_tag("a1-t3-read", "intent", "newsletter", None).unwrap();
        db.mark_as_read("a1-t3-read").unwrap();

        // acc1 t4: unread in updates.
        insert_email_with_category(&db, "a1-t4-upd", "acc1", "t4", 400, "updates");

        // acc1 t5: snoozed unread -> must not count.
        insert_email_with_category(&db, "a1-t5-snz", "acc1", "t5", 500, "primary");
        db.connection()
            .execute(
                "INSERT INTO thread_snoozes (account_id, thread_id, snoozed_until, created_at, woke_at) \
                 VALUES ('acc1', 't5', 9999999999, 0, NULL)",
                [],
            )
            .unwrap();

        // acc2 t6: unread newsletter in primary.
        insert_email_with_category(&db, "a2-t6-news", "acc2", "t6", 600, "primary");
        db.upsert_email_tag("a2-t6-news", "intent", "newsletter", None).unwrap();

        // AllEnabled All tab: t1, t2, t4, t6 = 4.
        assert_eq!(
            db.count_unread_inbox_threads_capped(AccountScope::AllEnabled, None, None, 99)
                .unwrap(),
            4
        );
        // Updates tab (sparse provider category driver): t4 = 1 in both scopes.
        assert_eq!(
            db.count_unread_inbox_threads_capped(AccountScope::AllEnabled, Some("updates"), None, 99)
                .unwrap(),
            1
        );
        assert_eq!(
            db.count_unread_inbox_threads_capped(AccountScope::Account("acc1"), Some("updates"), None, 99)
                .unwrap(),
            1
        );
        // Primary with scoped_excludes for acc1 newsletters only: hides t2, keeps t1 and acc2's t6 = 2.
        let scoped_primary = crate::models::InboxTagFilter {
            scoped_excludes: vec![crate::models::ScopedTagExclude {
                account_ids: vec!["acc1".to_string()],
                tags: vec![tag_crit("intent", "newsletter")],
            }],
            ..Default::default()
        };
        assert_eq!(
            db.count_unread_inbox_threads_capped(AccountScope::AllEnabled, Some("primary"), Some(&scoped_primary), 99)
                .unwrap(),
            2
        );
        // Account-scoped virtual tab (newsletters for acc1 only): t2 = 1.
        let scoped_news = crate::models::InboxTagFilter {
            include_groups: vec![vec![tag_crit("intent", "newsletter")]],
            account_ids: vec!["acc1".to_string()],
            ..Default::default()
        };
        assert_eq!(
            db.count_unread_inbox_threads_capped(AccountScope::AllEnabled, None, Some(&scoped_news), 99)
                .unwrap(),
            1
        );
        // Cap enforcement: cap=2 on 4 unread threads returns cap+1 = 3 ("2+").
        assert_eq!(
            db.count_unread_inbox_threads_capped(AccountScope::AllEnabled, None, None, 2)
                .unwrap(),
            3
        );
    }
}
