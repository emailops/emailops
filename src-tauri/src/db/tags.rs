use crate::db::Database;
use crate::models::error::Result;
use crate::models::{ClassificationRule, EmailTag};
use rusqlite::params;

/// Missing labels clear the corresponding tag on reclassification.
pub(crate) struct ClassificationWrite {
    pub email_id: String,
    pub priority: String,
    pub intent: Option<String>,
    pub topic: Option<String>,
    pub confidence: Option<f64>,
}

// Explicit reclassification bypasses the queue and can restore eligibility.
const MAX_INTENT_MISSES: i32 = 3;

/// Days after which a single message's contribution to the engagement shares
/// halves. Longer than the block-level recency half-life: this re-balances a
/// tag's own history, it doesn't decide whether the tag is still live.
pub const INTERACTION_HALF_LIFE_DAYS: f64 = 180.0;

/// One (account, tag value) row of the tag board's stats query, with the two
/// engagement signals aggregated over the same scan as the thread count.
#[derive(Debug, Clone)]
pub struct TagBoardRow {
    pub account_id: String,
    pub tag_value: String,
    pub count: i32,
    pub sent_share: f64,
    pub read_share: f64,
    /// Newest message carrying this tag — drives the recency decay.
    pub last_activity_at: Option<i64>,
}

impl Database {
    /// Upsert the same `tag_type` on many emails in one transaction.
    /// Used by the company-tag backfill and sync hook; generic enough that
    /// any future single-type tagger (e.g. language detection) can reuse it.
    pub fn upsert_email_tags_batch(
        &self,
        tag_type: &str,
        pairs: &[(String, String)], // (email_id, tag_value)
    ) -> Result<()> {
        if pairs.is_empty() {
            return Ok(());
        }
        let mut conn = self.connection();
        let now = chrono::Utc::now().timestamp();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at)
                 VALUES (?1, ?2, ?3, NULL, ?4)",
            )?;
            for (email_id, tag_value) in pairs {
                stmt.execute(params![email_id, tag_type, tag_value, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Upsert a single tag for an email (one value per type).
    pub fn upsert_email_tag(
        &self,
        email_id: &str,
        tag_type: &str,
        tag_value: &str,
        confidence: Option<f64>,
    ) -> Result<()> {
        let conn = self.connection();
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![email_id, tag_type, tag_value, confidence, now],
        )?;
        Ok(())
    }

    /// Remove one tag type from an email.
    ///
    /// Needed by junk scoring: when a re-score clears a message the derived
    /// `junk` chip has to go with it, or a stale badge outlives the verdict
    /// behind it.
    pub fn delete_email_tag(&self, email_id: &str, tag_type: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "DELETE FROM email_tags WHERE email_id = ?1 AND tag_type = ?2",
            params![email_id, tag_type],
        )?;
        Ok(())
    }

    /// Set all classification tags for an email at once.
    pub fn set_email_classification(
        &self,
        email_id: &str,
        priority: &str,
        intent: &str,
        topic: &str,
        confidence: Option<f64>,
    ) -> Result<()> {
        self.set_email_classifications_batch(&[ClassificationWrite {
            email_id: email_id.into(),
            priority: priority.into(),
            intent: Some(intent.into()),
            topic: Some(topic.into()),
            confidence,
        }])
    }

    /// Batch-set classification tags for multiple emails in a single transaction.
    pub(crate) fn set_email_classifications_batch(&self, classifications: &[ClassificationWrite]) -> Result<()> {
        if classifications.is_empty() {
            return Ok(());
        }
        let mut conn = self.connection();
        let now = chrono::Utc::now().timestamp();
        let tx = conn.transaction()?;
        let mut stmt = tx.prepare(
            "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        let mut clear = tx.prepare("DELETE FROM email_tags WHERE email_id = ?1 AND tag_type = ?2")?;
        let mut misses = tx.prepare(
            "UPDATE emails SET intent_misses = CASE WHEN ?2 THEN 0 ELSE intent_misses + 1 END
             WHERE id = ?1 AND (intent_misses > 0 OR NOT ?2)",
        )?;
        for row in classifications {
            for (tag_type, tag_value) in [
                ("priority", Some(row.priority.as_str())),
                ("intent", row.intent.as_deref()),
                ("topic", row.topic.as_deref()),
            ] {
                if let Some(value) = tag_value {
                    stmt.execute(params![row.email_id, tag_type, value, row.confidence, now])?;
                } else {
                    clear.execute(params![row.email_id, tag_type])?;
                }
            }
            misses.execute(params![row.email_id, row.intent.is_some()])?;
        }
        drop(misses);
        drop(clear);
        drop(stmt);
        tx.commit()?;
        Ok(())
    }

    /// Get all tags for a single email.
    pub fn get_email_tags(&self, email_id: &str) -> Result<Vec<EmailTag>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT email_id, tag_type, tag_value, confidence, created_at
             FROM email_tags WHERE email_id = ?1",
        )?;
        let tags = stmt
            .query_map(params![email_id], |row| {
                Ok(EmailTag {
                    email_id: row.get(0)?,
                    tag_type: row.get(1)?,
                    tag_value: row.get(2)?,
                    confidence: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(tags)
    }

    /// Every distinct value ever assigned for `tag_type`, alphabetical — the
    /// vocabulary a filter can actually match, whatever Settings says today
    /// (rules and older defaults leave tags the current list may not name).
    /// One range scan of `idx_email_tags_type_value`.
    pub fn distinct_tag_values(&self, tag_type: &str) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut stmt =
            conn.prepare("SELECT DISTINCT tag_value FROM email_tags WHERE tag_type = ?1 ORDER BY tag_value")?;
        let values = stmt
            .query_map(params![tag_type], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(values)
    }

    /// Autocomplete tag values (e.g. `company`) matching `prefix` (full Unicode
    /// case-insensitive substring, prefix matches ranked ahead of mid-string
    /// matches, then by frequency and alphabetically).
    ///
    /// Scoped to enabled accounts, optionally intersected with `account_ids`,
    /// excluding deleted, spam, and trash emails.
    ///
    /// When `prefix` is non-empty, candidate values are first narrowed via the
    /// covering index `idx_email_tags_type_value` (`distinct_tag_values`) and
    /// Unicode-folded in Rust so non-ASCII letters (`Ñ`/`ñ`, `É`/`é`, …) match
    /// regardless of SQLite's ASCII-only `LOWER()`, then counted via exact
    /// indexed seeks on `idx_email_tags_type_value` + `CROSS JOIN emails`.
    pub fn autocomplete_tag_values(
        &self,
        tag_type: &str,
        prefix: &str,
        account_ids: &[String],
        limit: i32,
    ) -> Result<Vec<String>> {
        let query = prefix.trim().to_lowercase();

        // Company tags store TLD-stripped stems (`acme.vc` -> `acme`) for corporate domains and
        // full addresses for personal providers (`alice@gmail.com`). If a user types a domain or
        // address like `acme.vc` or `bob@acme.com`, also match its derived `company_label_for`
        // stem so autocomplete surfaces the exact stored tag immediately.
        let alt_stem: Option<String> = if tag_type == "company" && !query.is_empty() {
            let derived = if let Some(domain) = crate::util::email_addr::extract_domain(&query) {
                Some(crate::util::email_addr::company_label_for(&domain, Some(&query)))
            } else if query.contains('.') {
                let candidate = crate::util::email_addr::company_label_for(&query, None);
                (!candidate.is_empty()).then_some(candidate)
            } else {
                None
            };
            derived.filter(|s| !s.is_empty() && s != &query)
        } else {
            None
        };

        let mut merged: std::collections::HashMap<String, (String, i64)> = std::collections::HashMap::new();

        if query.is_empty() {
            let conn = self.reader();
            let mut params_vec: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(tag_type.to_string())];
            let account_filter = if account_ids.is_empty() {
                String::new()
            } else {
                let start = params_vec.len() + 1;
                let placeholders: Vec<String> = (start..start + account_ids.len()).map(|i| format!("?{i}")).collect();
                for id in account_ids {
                    params_vec.push(Box::new(id.clone()));
                }
                format!(" AND e.account_id IN ({})", placeholders.join(", "))
            };
            let sql = format!(
                "SELECT t.tag_value, COUNT(*) AS cnt
                 FROM email_tags t INDEXED BY idx_email_tags_type_value
                 CROSS JOIN emails e ON e.id = t.email_id
                 WHERE t.tag_type = ?1
                   AND e.is_deleted = 0
                   AND e.mailbox NOT IN ('spam', 'trash')
                   AND e.account_id IN (SELECT id FROM accounts WHERE enabled = 1){account_filter}
                 GROUP BY t.tag_value"
            );
            let mut stmt = conn.prepare(&sql)?;
            let refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
            let rows = stmt.query_map(refs.as_slice(), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (val, cnt) = row?;
                let key = val.to_lowercase();
                merged
                    .entry(key)
                    .and_modify(|(_, total)| *total += cnt)
                    .or_insert((val, cnt));
            }
        } else {
            // Query distinct values before acquiring `self.reader()` below: on an
            // in-memory SQLite DB both share the same non-reentrant connection mutex.
            let candidates: Vec<String> = self
                .distinct_tag_values(tag_type)?
                .into_iter()
                .filter(|v| {
                    let lower = v.to_lowercase();
                    lower.contains(&query) || alt_stem.as_deref().is_some_and(|s| lower.contains(s))
                })
                .collect();
            if candidates.is_empty() {
                return Ok(Vec::new());
            }

            let conn = self.reader();
            // Chunk candidate IN-lists to stay well below SQLITE_MAX_VARIABLE_NUMBER (999).
            let chunk_size = 500usize.saturating_sub(account_ids.len()).max(1);
            for chunk in candidates.chunks(chunk_size) {
                let mut params_vec: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(tag_type.to_string())];
                let val_start = params_vec.len() + 1;
                let val_placeholders: Vec<String> =
                    (val_start..val_start + chunk.len()).map(|i| format!("?{i}")).collect();
                for v in chunk {
                    params_vec.push(Box::new(v.clone()));
                }
                let account_filter = if account_ids.is_empty() {
                    String::new()
                } else {
                    let acct_start = params_vec.len() + 1;
                    let acct_placeholders: Vec<String> = (acct_start..acct_start + account_ids.len())
                        .map(|i| format!("?{i}"))
                        .collect();
                    for id in account_ids {
                        params_vec.push(Box::new(id.clone()));
                    }
                    format!(" AND e.account_id IN ({})", acct_placeholders.join(", "))
                };

                let sql = format!(
                    "SELECT t.tag_value, COUNT(*) AS cnt
                     FROM email_tags t INDEXED BY idx_email_tags_type_value
                     CROSS JOIN emails e ON e.id = t.email_id
                     WHERE t.tag_type = ?1
                       AND t.tag_value IN ({})
                       AND e.is_deleted = 0
                       AND e.mailbox NOT IN ('spam', 'trash')
                       AND e.account_id IN (SELECT id FROM accounts WHERE enabled = 1){account_filter}
                     GROUP BY t.tag_value",
                    val_placeholders.join(", ")
                );
                let mut stmt = conn.prepare(&sql)?;
                let refs: Vec<&dyn rusqlite::ToSql> = params_vec.iter().map(|p| p.as_ref()).collect();
                let rows = stmt.query_map(refs.as_slice(), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })?;
                for row in rows {
                    let (val, cnt) = row?;
                    let key = val.to_lowercase();
                    merged
                        .entry(key)
                        .and_modify(|(_, total)| *total += cnt)
                        .or_insert((val, cnt));
                }
            }
        }

        let mut ranked: Vec<(String, String, i64)> = merged
            .into_iter()
            .map(|(lower, (display, cnt))| (lower, display, cnt))
            .collect();
        ranked.sort_by(|(a_low, _, a_cnt), (b_low, _, b_cnt)| {
            let a_prefix = !query.is_empty()
                && (a_low.starts_with(&query) || alt_stem.as_deref().is_some_and(|s| a_low.starts_with(s)));
            let b_prefix = !query.is_empty()
                && (b_low.starts_with(&query) || alt_stem.as_deref().is_some_and(|s| b_low.starts_with(s)));
            b_prefix
                .cmp(&a_prefix)
                .then_with(|| b_cnt.cmp(a_cnt))
                .then_with(|| a_low.cmp(b_low))
        });

        Ok(ranked
            .into_iter()
            .take(limit.max(0) as usize)
            .map(|(_, display, _)| display)
            .collect())
    }

    /// Get tags for multiple emails as a flat list (batch load for email lists).
    pub fn get_email_tags_batch(&self, email_ids: &[String]) -> Result<Vec<EmailTag>> {
        if email_ids.is_empty() {
            return Ok(vec![]);
        }
        let conn = self.reader();
        let mut all_tags = Vec::new();
        for chunk in email_ids.chunks(500) {
            let placeholders: Vec<String> = (1..=chunk.len()).map(|i| format!("?{i}")).collect();
            let sql = format!(
                "SELECT email_id, tag_type, tag_value, confidence, created_at
                 FROM email_tags WHERE email_id IN ({})",
                placeholders.join(",")
            );
            let mut stmt = conn.prepare(&sql)?;
            let params: Vec<&dyn rusqlite::ToSql> = chunk.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
            let tags = stmt
                .query_map(params.as_slice(), |row| {
                    Ok(EmailTag {
                        email_id: row.get(0)?,
                        tag_type: row.get(1)?,
                        tag_value: row.get(2)?,
                        confidence: row.get(3)?,
                        created_at: row.get(4)?,
                    })
                })?
                .filter_map(|r| r.ok());
            all_tags.extend(tags);
        }
        Ok(all_tags)
    }

    /// Get email IDs that don't have classification tags yet.
    /// When `categories` is non-empty, only emails whose `category` is in the list are returned.
    /// When `min_timestamp` is `Some`, emails older than the cutoff are excluded
    /// (typically from `Database::ai_processing_min_timestamp`).
    pub fn get_unclassified_email_ids(
        &self,
        account_id: &str,
        limit: i32,
        categories: &[String],
        min_timestamp: Option<i64>,
    ) -> Result<Vec<String>> {
        use rusqlite::types::ToSql;
        let mut bound: Vec<Box<dyn ToSql>> = vec![Box::new(account_id.to_string()), Box::new(limit)];
        let cat_filter = if categories.is_empty() {
            String::new()
        } else {
            let start = bound.len() + 1;
            let phs: Vec<String> = (start..start + categories.len()).map(|i| format!("?{i}")).collect();
            for cat in categories {
                bound.push(Box::new(cat.clone()));
            }
            format!(" AND e.category IN ({})", phs.join(", "))
        };
        let ts_filter = if let Some(ts) = min_timestamp {
            bound.push(Box::new(ts));
            format!(" AND e.timestamp >= ?{}", bound.len())
        } else {
            String::new()
        };
        let sql = format!(
            // pending_sync = 0: optimistic sent copies awaiting reconciliation
            // are deleted when the provider's real copy arrives — classifying
            // them is wasted compute on a doomed row.
            "SELECT e.id FROM emails e
             WHERE e.account_id = ?1
               AND e.intent_misses < {MAX_INTENT_MISSES}
               AND e.is_deleted = 0
               AND e.mailbox NOT IN ('spam', 'trash')
               AND NOT EXISTS (
                   SELECT 1 FROM email_tags t WHERE t.email_id = e.id AND t.tag_type = 'intent'
               )
               AND LENGTH(e.snippet) > 20
               AND e.pending_sync = 0{cat_filter}{ts_filter}
             ORDER BY e.timestamp DESC
             LIMIT ?2"
        );
        let conn = self.reader();
        let mut stmt = conn.prepare(&sql)?;
        let refs: Vec<&dyn ToSql> = bound.iter().map(|p| p.as_ref()).collect();
        let ids = stmt
            .query_map(refs.as_slice(), |row| row.get(0))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(ids)
    }

    /// Count unclassified emails for an account.
    pub fn count_unclassified_emails(&self, account_id: &str) -> Result<i32> {
        let conn = self.reader();
        conn.query_row(
            "SELECT COUNT(*) FROM emails e
             WHERE e.account_id = ?1
               AND e.is_deleted = 0
               AND e.mailbox NOT IN ('spam', 'trash')
               AND NOT EXISTS (
                   SELECT 1 FROM email_tags t WHERE t.email_id = e.id AND t.tag_type = 'intent'
               )
               AND LENGTH(e.snippet) > 20
               AND e.pending_sync = 0",
            params![account_id],
            |row| row.get(0),
        )
        .map_err(Into::into)
    }

    /// Get tag value distribution for smart filter stats.
    ///
    /// The count must match what the filtered list view will actually show.
    /// `db::emails::search::get_filtered_emails` (tag branch) shows a thread when
    /// ANY email in the thread carries the tag, displaying the thread's latest
    /// email as the representative. We count the same set: distinct threads with
    /// at least one tagged, non-deleted email in the inbox, Sent or Archive that the junk
    /// detector did not flag (the list applies the same `exclude_junk_sql`).
    ///
    /// Under `AllEnabled`, threads dedup per `(account_id, thread_id)` — thread
    /// ids are not globally unique across accounts.
    pub fn get_tag_stats(
        &self,
        scope: crate::db::AccountScope<'_>,
        tag_type: &str,
        limit: i32,
    ) -> Result<Vec<(String, i32)>> {
        let conn = self.reader();
        let live = crate::db::live_mailboxes_sql!();
        let (scope_cond, account_param): (&str, Option<&str>) = match scope {
            crate::db::AccountScope::Account(id) => ("e.account_id = ?3", Some(id)),
            crate::db::AccountScope::AllEnabled => {
                ("e.account_id IN (SELECT id FROM accounts WHERE enabled = 1)", None)
            }
        };
        let junk_sql = crate::db::exclude_junk_sql("e", false);
        let sql = format!(
            "SELECT tag_value, COUNT(*) AS cnt FROM (
                 SELECT DISTINCT t.tag_value AS tag_value, e.account_id, e.thread_id
                 FROM email_tags t
                 INNER JOIN emails e ON e.id = t.email_id
                 WHERE {scope_cond}
                   AND t.tag_type = ?1
                   AND e.is_deleted = 0
                   AND e.mailbox IN {live}
                   {junk_sql}
             )
             GROUP BY tag_value
             ORDER BY cnt DESC
             LIMIT ?2"
        );
        let mut stmt = conn.prepare(&sql)?;
        let map_row = |row: &rusqlite::Row| Ok((row.get::<_, String>(0)?, row.get::<_, i32>(1)?));
        let stats = match account_param {
            Some(id) => stmt
                .query_map(params![tag_type, limit, id], map_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            None => stmt
                .query_map(params![tag_type, limit], map_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        Ok(stats)
    }

    /// Per-`(account, tag_value)` thread counts for the tag board, narrowed by
    /// an [`EmailWindow`]. Unlike [`Database::get_tag_stats`] — which
    /// aggregates a whole scope into one row per tag value — this keeps the
    /// account, because the board renders one block per account+tag pair.
    ///
    /// Counts distinct `(account_id, thread_id)` pairs, matching what
    /// `get_filtered_emails` will actually list for the same block.
    pub fn get_tag_board_stats(
        &self,
        scope: crate::db::AccountScope<'_>,
        tag_type: &str,
        window: &crate::models::EmailWindow,
        now_ts: i64,
        limit: i32,
    ) -> Result<Vec<TagBoardRow>> {
        let (sql, binds) = Self::tag_board_stats_query(scope, tag_type, window, now_ts, limit);
        let conn = self.reader();
        let mut stmt = conn.prepare(&sql)?;
        let refs: Vec<&dyn rusqlite::ToSql> = binds.iter().map(|b| b.as_ref()).collect();
        let mut rows = stmt.query(refs.as_slice())?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(TagBoardRow {
                account_id: row.get(0)?,
                tag_value: row.get(1)?,
                count: row.get(2)?,
                sent_share: row.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                read_share: row.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                last_activity_at: row.get::<_, Option<i64>>(5)?,
            });
        }
        Ok(out)
    }

    /// `EXPLAIN QUERY PLAN` rows for the query above, so a test can assert the
    /// planner still drives from the tag index. See the test for why that is
    /// worth pinning.
    #[cfg(test)]
    pub(crate) fn explain_tag_board_stats(
        &self,
        scope: crate::db::AccountScope<'_>,
        tag_type: &str,
        window: &crate::models::EmailWindow,
        now_ts: i64,
        limit: i32,
    ) -> Vec<String> {
        let (sql, binds) = Self::tag_board_stats_query(scope, tag_type, window, now_ts, limit);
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

    /// SQL + bind values for the tag board's stats query. Shared so the plan
    /// test explains exactly what production runs.
    fn tag_board_stats_query(
        scope: crate::db::AccountScope<'_>,
        tag_type: &str,
        window: &crate::models::EmailWindow,
        now_ts: i64,
        limit: i32,
    ) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        // The sidebar counts what a filter lists; the board keeps flagged mail
        // out of a summary of what the user deals with.
        let mailbox_sql = if window.match_list {
            Self::filterable_mailbox("e")
        } else {
            format!("e.mailbox IN {}", crate::db::live_mailboxes_sql!())
        };
        // ?1 tag_type, ?2 limit, then the scope's account id (if any), then the
        // window binds — so the fixed indices stay stable.
        let mut next_index = 3usize;
        let (scope_cond, account_param): (String, Option<&str>) = match scope {
            crate::db::AccountScope::Account(id) => {
                let cond = format!("e.account_id = ?{next_index}");
                next_index += 1;
                (cond, Some(id))
            }
            crate::db::AccountScope::AllEnabled => (
                "e.account_id IN (SELECT id FROM accounts WHERE enabled = 1)".to_string(),
                None,
            ),
        };
        // `\` escapes LIKE's own wildcards so a user searching for "%" finds a
        // percent sign rather than everything.
        let search_term = window
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
        let search_sql = if search_term.is_some() {
            let frag = format!("AND t.tag_value LIKE ?{next_index} ESCAPE '\\'");
            next_index += 1;
            frag
        } else {
            String::new()
        };
        let (window_sql, window_binds) = window.sql("e", &mut next_index);

        // Each message contributes in proportion to how recent it is, so a tag
        // answered diligently three years ago and skimmed ever since reads as
        // cooling rather than as a live correspondence. The shares are
        // normalised by the same weights, so a uniformly-aged history is
        // unaffected — this shifts the *balance* within a history, while the
        // block-level decay in `tag_recency_factor` handles a tag that has gone
        // quiet altogether.
        // Last placeholder allocated for this query, so no further increment.
        let junk_sql = if window.match_list {
            String::new()
        } else {
            crate::db::exclude_junk_sql("e", window.hide_graymail)
        };
        let latest_sql = crate::db::latest_tagged_in_thread_sql("e", 1, window.latest_tag_only);
        let now_idx = next_index;
        let w =
            format!("(1.0 / (1.0 + (MAX(0, ?{now_idx} - e.timestamp) / 86400.0) / {INTERACTION_HALF_LIFE_DAYS:.1}))");

        // Engagement is aggregated in the SAME pass as the thread count. The
        // obvious formulation — join back to every message of every matched
        // thread to ask "was this thread replied to?" — measured 202 SECONDS
        // for `company` on a 6 GB mailbox. Reading the signals off the tagged
        // messages themselves is one scan of rows already being touched: 219 ms
        // for the same query. Do not reintroduce the thread-level join.
        let sql = format!(
            "SELECT e.account_id AS aid,
                    t.tag_value AS tag_value,
                    COUNT(DISTINCT e.thread_id) AS cnt,
                    SUM({w} * CASE WHEN e.is_sent = 1 THEN 1.0 ELSE 0.0 END) / SUM({w}) AS sent_share,
                    SUM({w} * CASE WHEN e.is_read = 1 THEN 1.0 ELSE 0.0 END) / SUM({w}) AS read_share,
                    MAX(e.timestamp) AS last_ts
             FROM email_tags t INDEXED BY idx_email_tags_type_value
             -- CROSS JOIN pins the join order; SQLite never reorders one.
             -- `INDEXED BY` only fixes WHICH index is used for `t`, not that
             -- `t` drives the loop. Adding a timestamp filter was enough to
             -- flip the planner into scanning `emails` by date and probing the
             -- tag index per row: 190ms became 11s with a category+range
             -- window, and 86 SECONDS with a range alone, on a 6 GB mailbox.
             CROSS JOIN emails e ON e.id = t.email_id
             WHERE {scope_cond}
               AND t.tag_type = ?1
               AND e.is_deleted = 0
               AND {mailbox_sql}
               {junk_sql}
               {latest_sql}
               {search_sql}
               {window_sql}
             GROUP BY aid, tag_value
             ORDER BY cnt DESC, aid, tag_value
             LIMIT ?2"
        );

        let mut binds: Vec<Box<dyn rusqlite::ToSql>> = vec![Box::new(tag_type.to_string()), Box::new(limit)];
        if let Some(id) = account_param {
            binds.push(Box::new(id.to_string()));
        }
        if let Some(term) = search_term {
            binds.push(Box::new(term));
        }
        binds.extend(window_binds);
        binds.push(Box::new(now_ts));

        (sql, binds)
    }

    // -- Classification rules CRUD --

    pub fn insert_classification_rule(&self, rule: &ClassificationRule) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO classification_rules (id, account_id, name, sender_pattern, subject_pattern, priority, intent, topic, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                rule.id, rule.account_id, rule.name,
                rule.sender_pattern, rule.subject_pattern,
                rule.priority, rule.intent, rule.topic,
                rule.enabled as i32, rule.created_at, rule.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn update_classification_rule(&self, rule: &ClassificationRule) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE classification_rules SET name=?1, sender_pattern=?2, subject_pattern=?3, priority=?4, intent=?5, topic=?6, enabled=?7, updated_at=?8
             WHERE id=?9 AND account_id=?10",
            params![
                rule.name, rule.sender_pattern, rule.subject_pattern,
                rule.priority, rule.intent, rule.topic,
                rule.enabled as i32, rule.updated_at,
                rule.id, rule.account_id,
            ],
        )?;
        Ok(())
    }

    pub fn delete_classification_rule(&self, rule_id: &str, account_id: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "DELETE FROM classification_rules WHERE id=?1 AND account_id=?2",
            params![rule_id, account_id],
        )?;
        Ok(())
    }

    pub fn get_classification_rules(&self, account_id: &str) -> Result<Vec<ClassificationRule>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, name, sender_pattern, subject_pattern, priority, intent, topic, enabled, created_at, updated_at
             FROM classification_rules WHERE account_id=?1 ORDER BY created_at ASC",
        )?;
        let rules = stmt
            .query_map(params![account_id], row_to_classification_rule)?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rules)
    }

    pub fn get_enabled_classification_rules(&self, account_id: &str) -> Result<Vec<ClassificationRule>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT id, account_id, name, sender_pattern, subject_pattern, priority, intent, topic, enabled, created_at, updated_at
             FROM classification_rules WHERE account_id=?1 AND enabled=1 ORDER BY created_at ASC",
        )?;
        let rules = stmt
            .query_map(params![account_id], row_to_classification_rule)?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rules)
    }

    pub fn count_classification_rules(&self, account_id: &str) -> Result<i32> {
        let conn = self.reader();
        conn.query_row(
            "SELECT COUNT(*) FROM classification_rules WHERE account_id=?1",
            params![account_id],
            |row| row.get(0),
        )
        .map_err(Into::into)
    }
}

fn row_to_classification_rule(row: &rusqlite::Row) -> rusqlite::Result<ClassificationRule> {
    Ok(ClassificationRule {
        id: row.get(0)?,
        account_id: row.get(1)?,
        name: row.get(2)?,
        sender_pattern: row.get(3)?,
        subject_pattern: row.get(4)?,
        priority: row.get(5)?,
        intent: row.get(6)?,
        topic: row.get(7)?,
        enabled: row.get::<_, i32>(8)? != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    // Minimal local helpers. The richer helpers in db::emails::test_helpers are
    // pub(super) to the emails module, so we replicate the small surface needed
    // here. Keep in sync with the emails table schema.
    fn ensure_account(db: &Database, account_id: &str) {
        db.connection()
            .execute(
                "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
                 VALUES (?1, 'gmail', ?1, 'Test', 0)",
                params![account_id],
            )
            .unwrap();
    }

    #[test]
    fn distinct_tag_values_lists_each_value_once_per_type() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc1");
        insert_email(&db, "e1", "acc1", "t1", 1_000);
        insert_email(&db, "e2", "acc1", "t2", 1_000);
        insert_email(&db, "e3", "acc1", "t3", 1_000);
        tag_email(&db, "e1", "intent", "newsletter");
        tag_email(&db, "e2", "intent", "newsletter");
        tag_email(&db, "e3", "intent", "complaint");
        tag_email(&db, "e3", "topic", "billing");
        assert_eq!(db.distinct_tag_values("intent").unwrap(), ["complaint", "newsletter"]);
        assert_eq!(db.distinct_tag_values("topic").unwrap(), ["billing"]);
        assert!(db.distinct_tag_values("company").unwrap().is_empty());
    }

    /// The tag board's stats query must always drive from `email_tags`, never
    /// scan `emails` and probe the tag index per row.
    ///
    /// This is a *plan* test on purpose. The inverted plan returns identical
    /// results, so no assertion about rows can catch it — but it took the
    /// unified board from 190ms to 11s with a date range applied, and to 86
    /// seconds with a range and no category. The planner flipped on its own
    /// once a timestamp filter appeared; only `CROSS JOIN` holds the order.
    #[test]
    fn tag_board_stats_drives_from_the_tag_index() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc1");
        insert_email(&db, "e1", "acc1", "t1", 1_000);
        tag_email(&db, "e1", "company", "globex");

        // A window is what used to flip the planner, so explain the worst case.
        let window = crate::models::EmailWindow {
            categories: vec!["primary".into()],
            since: Some(0),
            until: Some(9_999_999),
            search: None,
            hide_graymail: false,
            latest_tag_only: true,
            match_list: false,
        };
        let plan = db.explain_tag_board_stats(crate::db::AccountScope::AllEnabled, "company", &window, 0, 24);

        let first = plan.first().expect("query plan should not be empty");
        assert!(
            first.contains("email_tags"),
            "the outer loop must be email_tags, got: {first}\nfull plan: {plan:#?}"
        );
        assert!(!first.contains("SCAN emails"), "must never scan emails first: {first}");
    }

    #[test]
    fn the_sidebar_count_drives_from_the_tag_index_too() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc1");
        insert_email(&db, "e1", "acc1", "t1", 1_000);
        tag_email(&db, "e1", "company", "globex");

        let window = crate::models::EmailWindow {
            match_list: true,
            ..Default::default()
        };
        let plan = db.explain_tag_board_stats(crate::db::AccountScope::AllEnabled, "company", &window, 0, 24);

        let first = plan.first().expect("query plan should not be empty");
        assert!(first.contains("email_tags"), "{plan:#?}");
    }

    fn insert_email(db: &Database, id: &str, account_id: &str, thread_id: &str, timestamp: i64) {
        ensure_account(db, account_id);
        db.connection()
            .execute(
                "INSERT INTO emails
                     (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                      recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
                     VALUES (?1,?2,?3,'subj','sender','s@s.com','s.com','[]','[]','snip',?4,0,'primary',0)",
                params![id, account_id, thread_id, timestamp],
            )
            .unwrap();
    }

    fn insert_email_with_mailbox(
        db: &Database,
        id: &str,
        account_id: &str,
        thread_id: &str,
        timestamp: i64,
        mailbox: &str,
        is_deleted: i32,
    ) {
        ensure_account(db, account_id);
        db.connection()
            .execute(
                "INSERT INTO emails
                     (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                      recipients_json, cc_json, snippet, timestamp, is_read, category, mailbox, is_deleted, created_at)
                     VALUES (?1,?2,?3,'subj','sender','s@s.com','s.com','[]','[]','snip',?4,0,'primary',?5,?6,0)",
                params![id, account_id, thread_id, timestamp, mailbox, is_deleted],
            )
            .unwrap();
    }

    fn tag_email(db: &Database, email_id: &str, tag_type: &str, tag_value: &str) {
        db.connection()
            .execute(
                "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at)
                 VALUES (?1, ?2, ?3, NULL, 0)",
                params![email_id, tag_type, tag_value],
            )
            .unwrap();
    }

    fn stat_for(stats: &[(String, i32)], value: &str) -> Option<i32> {
        stats.iter().find(|(v, _)| v == value).map(|(_, c)| *c)
    }

    fn insert_classifiable_email(db: &Database, id: &str, account_id: &str, pending_sync: i32) {
        ensure_account(db, account_id);
        db.connection()
            .execute(
                "INSERT INTO emails
                     (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                      recipients_json, cc_json, snippet, timestamp, is_read, category, pending_sync, created_at)
                     VALUES (?1,?2,?1,'subj','sender','s@s.com','s.com','[]','[]',
                             'a snippet definitely longer than twenty characters',100,0,'primary',?3,0)",
                params![id, account_id, pending_sync],
            )
            .unwrap();
    }

    #[test]
    fn missing_labels_clear_stale_tags_and_bound_queue_retries() {
        let db = Database::new_for_testing().unwrap();
        insert_classifiable_email(&db, "e1", "acc1", 0);
        let queue = || db.get_unclassified_email_ids("acc1", 1, &[], None).unwrap();
        let restore = || {
            db.set_email_classification("e1", "low", "request", "billing", None)
                .unwrap()
        };
        let miss = || {
            db.set_email_classifications_batch(&[ClassificationWrite {
                email_id: "e1".into(),
                priority: "normal".into(),
                intent: None,
                topic: None,
                confidence: None,
            }])
            .unwrap()
        };

        restore();
        miss();
        let tags = db.get_email_tags("e1").unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].tag_type, "priority");
        for _ in 1..MAX_INTENT_MISSES {
            assert_eq!(queue(), ["e1"]);
            miss();
        }
        assert!(queue().is_empty());
        assert_eq!(db.count_unclassified_emails("acc1").unwrap(), 1);
        insert_classifiable_email(&db, "e2", "acc1", 0);
        assert_eq!(queue(), ["e2"]);

        restore();
        miss();
        assert!(db
            .get_unclassified_email_ids("acc1", 2, &[], None)
            .unwrap()
            .contains(&"e1".to_string()));
    }

    // Optimistic sent copies awaiting reconciliation must not enter the
    // classification backlog — they are deleted when the provider's real
    // copy arrives, so classifying them is wasted compute on a doomed row.
    #[test]
    fn unclassified_backlog_excludes_pending_sent_rows() {
        let db = Database::new_for_testing().unwrap();
        insert_classifiable_email(&db, "e-normal", "acc1", 0);
        insert_classifiable_email(&db, "e-pending", "acc1", 1);

        let ids = db.get_unclassified_email_ids("acc1", 10, &[], None).unwrap();
        assert!(ids.contains(&"e-normal".to_string()), "got {:?}", ids);
        assert!(
            !ids.contains(&"e-pending".to_string()),
            "pending rows must be excluded, got {:?}",
            ids
        );
        assert_eq!(db.count_unclassified_emails("acc1").unwrap(), 1);
    }

    // Regression: sidebar count must match the list query semantics.
    // A thread counts once if ANY email in it has the tag — even when the user
    // replied and the thread representative is no longer the tagged inbound.
    #[test]
    fn get_tag_stats_counts_threads_not_email_rows() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        // Thread A: 3 emails from Globex (tagged) + 1 user reply (not tagged).
        // Old buggy behavior: COUNT(*) on email_tags rows → 3.
        // Correct behavior: 1 thread.
        insert_email(&db, "a1", account, "thread-a", 100);
        insert_email(&db, "a2", account, "thread-a", 200);
        insert_email(&db, "a3", account, "thread-a", 300);
        insert_email(&db, "a4-reply", account, "thread-a", 400); // user reply, latest
        tag_email(&db, "a1", "company", "globex");
        tag_email(&db, "a2", "company", "globex");
        tag_email(&db, "a3", "company", "globex");

        // Thread B: single tagged email.
        insert_email(&db, "b1", account, "thread-b", 500);
        tag_email(&db, "b1", "company", "globex");

        // Different company in another thread to make sure GROUP BY works.
        insert_email(&db, "c1", account, "thread-c", 600);
        tag_email(&db, "c1", "company", "acme");

        let stats = db
            .get_tag_stats(crate::db::AccountScope::Account(account), "company", 15)
            .unwrap();

        assert_eq!(
            stat_for(&stats, "globex"),
            Some(2),
            "globex should count 2 distinct threads, got {:?}",
            stats
        );
        assert_eq!(
            stat_for(&stats, "acme"),
            Some(1),
            "acme should count 1 thread, got {:?}",
            stats
        );
    }

    // Regression: the sidebar count included threads whose only tagged email
    // the junk detector flagged, which the filtered list hides.
    #[test]
    fn get_tag_stats_excludes_junk_like_the_filtered_list() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        insert_email_with_mailbox(&db, "live", account, "thread-live", 100, "inbox", 0);
        insert_email_with_mailbox(&db, "spam", account, "thread-spam", 200, "inbox", 0);
        tag_email(&db, "live", "company", "globex");
        tag_email(&db, "spam", "company", "globex");
        db.set_junk_override("spam", account, Some("junk"), 10).unwrap();

        let stats = db
            .get_tag_stats(crate::db::AccountScope::Account(account), "company", 15)
            .unwrap();
        let listed = db
            .get_filtered_emails(
                crate::db::AccountScope::Account(account),
                "company",
                "globex",
                &crate::models::EmailWindow::default(),
                50,
                0,
            )
            .unwrap();
        assert_eq!(listed.emails.len(), 1);
        assert_eq!(stat_for(&stats, "globex"), Some(1), "got {:?}", stats);
    }

    #[test]
    fn get_tag_stats_excludes_soft_deleted() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        insert_email_with_mailbox(&db, "live", account, "thread-live", 100, "inbox", 0);
        insert_email_with_mailbox(&db, "deleted", account, "thread-deleted", 200, "inbox", 1);
        tag_email(&db, "live", "company", "globex");
        tag_email(&db, "deleted", "company", "globex");

        let stats = db
            .get_tag_stats(crate::db::AccountScope::Account(account), "company", 15)
            .unwrap();
        assert_eq!(
            stat_for(&stats, "globex"),
            Some(1),
            "soft-deleted tagged email must not be counted, got {:?}",
            stats
        );
    }

    #[test]
    fn get_tag_stats_excludes_spam_and_trash() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        insert_email_with_mailbox(&db, "ok", account, "thread-ok", 100, "inbox", 0);
        insert_email_with_mailbox(&db, "spam", account, "thread-spam", 200, "spam", 0);
        insert_email_with_mailbox(&db, "trash", account, "thread-trash", 300, "trash", 0);
        insert_email_with_mailbox(&db, "sent", account, "thread-sent", 400, "sent", 0);
        tag_email(&db, "ok", "company", "globex");
        tag_email(&db, "spam", "company", "globex");
        tag_email(&db, "trash", "company", "globex");
        tag_email(&db, "sent", "company", "globex");

        let stats = db
            .get_tag_stats(crate::db::AccountScope::Account(account), "company", 15)
            .unwrap();
        assert_eq!(
            stat_for(&stats, "globex"),
            Some(2),
            "only inbox + sent should count, got {:?}",
            stats
        );
    }

    // Sidebar count must equal the list query result count for the same tag.
    // If these ever drift apart, users see a number in the sidebar that doesn't
    // match what shows up — exactly the original Globex bug.
    #[test]
    fn get_tag_stats_matches_get_filtered_emails_count() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";

        // Scenarios mixed: replied threads, unreplied, single-email, deleted, spam.
        insert_email(&db, "t1-a", account, "thread-1", 100);
        insert_email(&db, "t1-reply", account, "thread-1", 200);
        tag_email(&db, "t1-a", "intent", "request");

        insert_email(&db, "t2-only", account, "thread-2", 300);
        tag_email(&db, "t2-only", "intent", "request");

        insert_email(&db, "t3-old", account, "thread-3", 400);
        insert_email(&db, "t3-new", account, "thread-3", 500);
        tag_email(&db, "t3-new", "intent", "request"); // latest is the tagged one

        insert_email_with_mailbox(&db, "t4-spam", account, "thread-4", 600, "spam", 0);
        tag_email(&db, "t4-spam", "intent", "request");

        let stats = db
            .get_tag_stats(crate::db::AccountScope::Account(account), "intent", 15)
            .unwrap();
        let sidebar_count = stat_for(&stats, "request").unwrap_or(0);

        let list = db
            .get_filtered_emails(
                crate::db::AccountScope::Account(account),
                "intent",
                "request",
                &crate::models::EmailWindow::default(),
                100,
                0,
            )
            .unwrap();

        assert_eq!(
            sidebar_count as usize,
            list.emails.len(),
            "sidebar count ({}) must match list length ({}) for the same tag",
            sidebar_count,
            list.emails.len()
        );
        assert_eq!(
            sidebar_count, 3,
            "expected 3 matching threads (1,2,3 — not the spam one), got {}",
            sidebar_count
        );
    }

    #[test]
    fn get_tag_stats_counts_archived_mail() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";
        insert_email_with_mailbox(&db, "arch", account, "thread-arch", 100, "archive", 0);
        tag_email(&db, "arch", "company", "globex");

        let stats = db
            .get_tag_stats(crate::db::AccountScope::Account(account), "company", 15)
            .unwrap();
        assert_eq!(stat_for(&stats, "globex"), Some(1), "got {:?}", stats);
    }

    #[test]
    fn get_tag_board_stats_counts_archived_mail() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";
        insert_email_with_mailbox(&db, "arch", account, "thread-arch", 100, "archive", 0);
        tag_email(&db, "arch", "company", "globex");

        let rows = db
            .get_tag_board_stats(
                crate::db::AccountScope::Account(account),
                "company",
                &crate::models::EmailWindow::default(),
                1_000,
                15,
            )
            .unwrap();
        let counts: Vec<(&str, i32)> = rows.iter().map(|r| (r.tag_value.as_str(), r.count)).collect();
        assert_eq!(counts, vec![("globex", 1)]);
    }

    // "Latest tag only": a newer archived message with a different tag is what
    // the thread is about now, as a newer inbox message would be.
    #[test]
    fn latest_tag_only_treats_a_newer_archived_message_as_newer() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";
        insert_email_with_mailbox(&db, "old", account, "t1", 100, "inbox", 0);
        insert_email_with_mailbox(&db, "new", account, "t1", 200, "archive", 0);
        tag_email(&db, "old", "company", "globex");
        tag_email(&db, "new", "company", "initech");

        let window = crate::models::EmailWindow {
            latest_tag_only: true,
            ..Default::default()
        };
        let rows = db
            .get_tag_board_stats(crate::db::AccountScope::Account(account), "company", &window, 1_000, 15)
            .unwrap();
        let values: Vec<&str> = rows.iter().map(|r| r.tag_value.as_str()).collect();
        assert_eq!(values, vec!["initech"]);
    }

    #[test]
    fn unclassified_queries_exclude_spam_trash_and_deleted() {
        let db = Database::new_for_testing().unwrap();
        let account = "acc1";
        insert_email_with_mailbox(&db, "e-inbox", account, "t1", 100, "inbox", 0);
        insert_email_with_mailbox(&db, "e-archive", account, "t2", 200, "archive", 0);
        insert_email_with_mailbox(&db, "e-spam", account, "t3", 300, "spam", 0);
        insert_email_with_mailbox(&db, "e-trash", account, "t4", 400, "trash", 0);
        insert_email_with_mailbox(&db, "e-del", account, "t5", 500, "inbox", 1);
        // Ensure snippet length > 20 so only mailbox/deletion decide eligibility.
        db.connection()
            .execute(
                "UPDATE emails SET snippet = 'This snippet is comfortably longer than twenty characters.'",
                [],
            )
            .unwrap();

        let ids = db.get_unclassified_email_ids(account, 50, &[], None).unwrap();
        assert_eq!(ids, vec!["e-archive".to_string(), "e-inbox".to_string()]);
        assert_eq!(db.count_unclassified_emails(account).unwrap(), 2);
    }

    #[test]
    fn autocomplete_tag_values_ranks_prefix_then_substring_and_respects_account_scope() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "a1", "acc1", "t1", 100);
        insert_email(&db, "a2", "acc1", "t2", 200);
        insert_email(&db, "a3", "acc1", "t3", 300);
        insert_email(&db, "a4", "acc1", "t4", 400);
        insert_email(&db, "b1", "acc2", "t5", 500);
        insert_email_with_mailbox(&db, "spam1", "acc1", "t6", 600, "spam", 0);
        insert_email_with_mailbox(&db, "del1", "acc1", "t7", 700, "inbox", 1);

        // Two emails for "mygithub" (substring match for "git"), one for "github" (prefix match),
        // one for "gitlab" (prefix match), one for "stripe" in acc2 only, one spam/deleted "gitbad".
        tag_email(&db, "a1", "company", "mygithub");
        tag_email(&db, "a2", "company", "mygithub");
        tag_email(&db, "a3", "company", "github");
        tag_email(&db, "a4", "company", "gitlab");
        tag_email(&db, "b1", "company", "stripe");
        tag_email(&db, "spam1", "company", "gitbad");
        tag_email(&db, "del1", "company", "gitbad");

        // Prefix matches ("github", "gitlab") rank ahead of higher-frequency substring match ("mygithub"),
        // and spam/deleted "gitbad" is excluded.
        let hits = db.autocomplete_tag_values("company", "git", &[], 10).unwrap();
        assert_eq!(hits, vec!["github", "gitlab", "mygithub"]);

        // Account filter restricts results strictly to the requested account(s).
        let acc2_hits = db
            .autocomplete_tag_values("company", "", &["acc2".to_string()], 10)
            .unwrap();
        assert_eq!(acc2_hits, vec!["stripe"]);

        // Disabled accounts never leak even when named explicitly.
        db.connection()
            .execute("UPDATE accounts SET enabled = 0 WHERE id = 'acc2'", [])
            .unwrap();
        assert!(db
            .autocomplete_tag_values("company", "str", &["acc2".to_string()], 10)
            .unwrap()
            .is_empty());

        // LIKE wildcards (`%`, `_`) in user input are escaped literally.
        assert!(db.autocomplete_tag_values("company", "%", &[], 10).unwrap().is_empty());

        // Typing a corporate domain (`github.com`) or email (`dev@github.com`) resolves the
        // TLD-stripped company stem (`github`) so users never miss stored company tags.
        assert_eq!(
            db.autocomplete_tag_values("company", "github.com", &[], 10).unwrap(),
            vec!["github", "mygithub"]
        );
        assert_eq!(
            db.autocomplete_tag_values("company", "dev@gitlab.io", &[], 10).unwrap(),
            vec!["gitlab"]
        );

        // Full Unicode case-folding (SQLite's LOWER() is ASCII-only, so `Ñ` vs `ñ` must still match).
        insert_email(&db, "a5", "acc1", "t8", 800);
        tag_email(&db, "a5", "company", "Ñandú");
        assert_eq!(
            db.autocomplete_tag_values("company", "ñand", &[], 10).unwrap(),
            vec!["Ñandú"]
        );
        assert_eq!(
            db.autocomplete_tag_values("company", "ÑAND", &[], 10).unwrap(),
            vec!["Ñandú"]
        );
    }
}
