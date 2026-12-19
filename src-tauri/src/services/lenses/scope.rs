//! Evaluate a `LensScope` to the list of matching `email_id`s.
//!
//! The evaluator is deliberately conservative for v1: it composes SQL from
//! verified-safe primitives (no user-supplied identifiers reach the SQL —
//! only values, always via parameter binding) and never uses leading wildcards
//! on indexed columns. FTS5 queries are pre-sanitised with `escape_fts_query`
//! to neutralise user-supplied operator syntax.

use std::collections::{HashMap, HashSet};

use rusqlite::params_from_iter;

use crate::db::Database;
use crate::models::error::Result;
use crate::models::lens::{Direction, LensScope, ScopeSample, ScopeSampleEmail};

/// Maximum email_ids a single scope evaluation will return. v1 caps at 5 000
/// so a runaway scope can't materialise the entire mailbox into memory. PRD
/// §7.4 calls out 32 766 as SQLite's parameter limit; we leave headroom.
pub const MAX_SCOPE_RESULTS: i64 = 5_000;

/// Return `email_id`s that match the scope, ordered by `timestamp DESC`.
pub fn evaluate(db: &Database, scope: &LensScope) -> Result<Vec<String>> {
    evaluate_with_limit(db, scope, MAX_SCOPE_RESULTS)
}

/// Same as [`evaluate`] but with an explicit cap (useful for previews).
pub fn evaluate_with_limit(db: &Database, scope: &LensScope, limit: i64) -> Result<Vec<String>> {
    run_scope_query(db, scope, None, limit)
}

/// Whether one email falls inside the scope. Shares the SQL definition with
/// [`evaluate`] (plus an `e.id IN (...)` predicate), so the sync hook and the
/// backfill can never disagree about which emails a Lens covers.
pub fn email_matches(db: &Database, scope: &LensScope, email_id: &str) -> Result<bool> {
    Ok(!run_scope_query(db, scope, Some(&[email_id]), 1)?.is_empty())
}

/// Batch version of [`email_matches`]: returns the subset of `email_ids` that
/// fall inside `scope`, chunked so large sync batches stay well under SQLite's
/// parameter limit without N+1 queries per lens.
pub fn matching_emails(db: &Database, scope: &LensScope, email_ids: &[String]) -> Result<HashSet<String>> {
    let mut matched = HashSet::new();
    if email_ids.is_empty() {
        return Ok(matched);
    }
    for chunk in email_ids.chunks(500) {
        let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
        for id in run_scope_query(db, scope, Some(&refs), chunk.len() as i64)? {
            matched.insert(id);
        }
    }
    Ok(matched)
}

/// Count what `scope` matches and return its `recent` most recent emails.
pub fn sample(db: &Database, scope: &LensScope, recent: usize) -> Result<ScopeSample> {
    let ids = evaluate(db, scope)?;
    let recent_ids: Vec<String> = ids.iter().take(recent).cloned().collect();
    let by_id: HashMap<String, _> = db
        .get_emails_by_ids(&recent_ids)?
        .into_iter()
        .map(|e| (e.id.clone(), e))
        .collect();
    let mut emails = Vec::with_capacity(recent_ids.len());
    for id in &recent_ids {
        if let Some(e) = by_id.get(id) {
            emails.push(ScopeSampleEmail {
                email_id: e.id.clone(),
                subject: e.subject.clone(),
                sender: e.sender.clone(),
                timestamp: e.timestamp,
            });
        }
    }
    Ok(ScopeSample {
        total: ids.len() as i64,
        capped: ids.len() as i64 >= MAX_SCOPE_RESULTS,
        recent: emails,
    })
}

fn run_scope_query(db: &Database, scope: &LensScope, email_ids: Option<&[&str]>, limit: i64) -> Result<Vec<String>> {
    let Some((sql, binds)) = build_scope_query(scope, email_ids, limit) else {
        return Ok(Vec::new());
    };
    let conn = db.reader();
    let mut stmt = conn.prepare(&sql)?;
    let ids = stmt
        .query_map(params_from_iter(binds.iter()), |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(ids)
}

fn build_scope_query(
    scope: &LensScope,
    email_ids: Option<&[&str]>,
    limit: i64,
) -> Option<(String, Vec<rusqlite::types::Value>)> {
    // SAFETY: every fragment below either uses a literal SQL constant or a
    // parameter binding. We never interpolate user-supplied strings into SQL.
    let mut where_parts: Vec<String> = vec!["e.is_deleted = 0".to_string()];
    let mut binds: Vec<rusqlite::types::Value> = Vec::new();

    if let Some(ids) = email_ids {
        if ids.is_empty() {
            return None;
        }
        if ids.len() == 1 {
            where_parts.push(format!("e.id = ?{}", binds.len() + 1));
            binds.push(ids[0].to_string().into());
        } else {
            let placeholders = (1..=ids.len())
                .map(|i| format!("?{}", binds.len() + i))
                .collect::<Vec<_>>()
                .join(",");
            where_parts.push(format!("e.id IN ({placeholders})"));
            for id in ids {
                binds.push((*id).to_string().into());
            }
        }
    }

    // Accounts.
    if let Some(account_ids) = scope.account_ids.as_ref() {
        if account_ids.is_empty() {
            return None;
        }
        let placeholders = (1..=account_ids.len())
            .map(|i| format!("?{}", binds.len() + i))
            .collect::<Vec<_>>()
            .join(",");
        where_parts.push(format!("e.account_id IN ({placeholders})"));
        for id in account_ids {
            binds.push(id.clone().into());
        }
    } else {
        // When unscoped across accounts, skip disabled accounts.
        where_parts.push("e.account_id IN (SELECT id FROM accounts WHERE enabled = 1)".to_string());
    }

    // Mailboxes.
    if let Some(boxes) = scope.mailboxes.as_ref() {
        if boxes.is_empty() {
            return None;
        }
        let placeholders = (1..=boxes.len())
            .map(|i| format!("?{}", binds.len() + i))
            .collect::<Vec<_>>()
            .join(",");
        where_parts.push(format!("e.mailbox IN ({placeholders})"));
        for b in boxes {
            binds.push(b.clone().into());
        }
    }

    // Categories. The UI presents capitalized Gmail names ("Primary", "Updates")
    // but sync stores `emails.category` lowercased, so we normalize both sides.
    if let Some(cats) = scope.categories.as_ref() {
        if cats.is_empty() {
            return None;
        }
        let placeholders = (1..=cats.len())
            .map(|i| format!("?{}", binds.len() + i))
            .collect::<Vec<_>>()
            .join(",");
        where_parts.push(format!("e.category COLLATE NOCASE IN ({placeholders})"));
        for c in cats {
            binds.push(c.to_lowercase().into());
        }
    }

    // Sender domains.
    if let Some(domains) = scope.sender_domains.as_ref() {
        if domains.is_empty() {
            return None;
        }
        let placeholders = (1..=domains.len())
            .map(|i| format!("?{}", binds.len() + i))
            .collect::<Vec<_>>()
            .join(",");
        where_parts.push(format!("e.sender_domain IN ({placeholders})"));
        for d in domains {
            binds.push(d.to_lowercase().into());
        }
    }

    // Sender emails.
    if let Some(emails) = scope.sender_emails.as_ref() {
        if emails.is_empty() {
            return None;
        }
        let placeholders = (1..=emails.len())
            .map(|i| format!("?{}", binds.len() + i))
            .collect::<Vec<_>>()
            .join(",");
        where_parts.push(format!("e.sender_email COLLATE NOCASE IN ({placeholders})"));
        for em in emails {
            binds.push(em.to_lowercase().into());
        }
    }

    // Direction. Inbound = mailbox != 'sent'; Outbound = mailbox = 'sent'.
    if let Some(dir) = scope.direction {
        match dir {
            Direction::Inbound => where_parts.push("e.mailbox != 'sent'".to_string()),
            Direction::Outbound => where_parts.push("e.mailbox = 'sent'".to_string()),
            Direction::Either => {}
        }
    }

    // Date range.
    if let Some(range) = scope.date_range.as_ref() {
        if let Some(days) = range.last_days {
            let cutoff = now_secs().saturating_sub(days.saturating_mul(86_400));
            where_parts.push(format!("e.timestamp >= ?{}", binds.len() + 1));
            binds.push(cutoff.into());
        } else {
            if let Some(from) = range.from {
                where_parts.push(format!("e.timestamp >= ?{}", binds.len() + 1));
                binds.push(from.into());
            }
            if let Some(to) = range.to {
                where_parts.push(format!("e.timestamp <= ?{}", binds.len() + 1));
                binds.push(to.into());
            }
        }
    }

    // FTS5 keyword query.
    // `query_search_body` defaults to true (search subject + sender + body).
    // When false, restrict the MATCH to the subject column only.
    // A query with no searchable word left after escaping (e.g. only
    // punctuation or a lone operator) constrains nothing, like a blank one.
    let safe_query = scope.query.as_deref().map(escape_fts_query).filter(|q| !q.is_empty());
    let fts_join = if let Some(safe) = safe_query {
        let fts_target = if scope.query_search_body {
            "emails_fts MATCH"
        } else {
            "subject MATCH"
        };
        where_parts.push(format!(
            "e.id IN (SELECT email_id FROM emails_fts WHERE {fts_target} ?{})",
            binds.len() + 1
        ));
        binds.push(safe.into());
        true
    } else {
        false
    };

    // Tag filters (one AND'd EXISTS clause per tag).
    if let Some(tags) = scope.tags.as_ref() {
        for tag in tags {
            where_parts.push(format!(
                "EXISTS (SELECT 1 FROM email_tags et WHERE et.email_id = e.id \
                 AND et.tag_type = ?{} AND et.tag_value = ?{})",
                binds.len() + 1,
                binds.len() + 2
            ));
            binds.push(tag.tag_type.clone().into());
            binds.push(tag.tag_value.clone().into());
        }
    }

    let where_sql = where_parts.join(" AND ");
    where_parts.clear(); // not used after this point
                         // _fts_join not actually used — the IN-subquery handles it cleanly.
    let _ = fts_join;

    let limit_bind = binds.len() + 1;
    let sql = format!(
        "SELECT e.id FROM emails e \
         WHERE {where_sql} \
         ORDER BY e.timestamp DESC, e.id DESC \
         LIMIT ?{limit_bind}"
    );
    binds.push(limit.into());

    Some((sql, binds))
}

/// FTS5 has its own micro-syntax (`AND`, `OR`, `NEAR`, quoted phrases, etc.).
/// To keep user-supplied queries safe and predictable in v1, quotes, parens,
/// asterisks and other operator punctuation become separators, and every
/// remaining word is emitted as a quoted FTS5 string — so `.`, `@` and `-`
/// inside a word (`acme.com`, `billing@example.com`, `follow-up`) are handed
/// to the tokenizer as a phrase instead of reaching the query parser as a
/// syntax error. Upper-case `AND` / `OR` / `NOT` between two words stay
/// operators; a dangling one is dropped because it is not a valid expression.
fn escape_fts_query(q: &str) -> String {
    let words: Vec<&str> = q
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '@' || c == '.'))
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .collect();
    let is_operator = |w: &str| matches!(w, "AND" | "OR" | "NOT");

    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut prev_is_term = false;
    for (i, word) in words.iter().enumerate() {
        if is_operator(word) {
            let next_is_term = words.get(i + 1).is_some_and(|w| !is_operator(w));
            if prev_is_term && next_is_term {
                out.push((*word).to_string());
                prev_is_term = false;
            }
        } else {
            out.push(format!("\"{word}\""));
            prev_is_term = true;
        }
    }
    out.join(" ")
}

fn now_secs() -> i64 {
    crate::services::clock::now_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::lens::{DateRange, Direction, LensScope, TagFilter};

    fn insert_email(db: &Database, id: &str, account: &str, mailbox: &str, ts: i64) {
        insert_email_with_category(db, id, account, mailbox, "primary", ts);
    }

    /// Insert an email with explicit sender_email and sender_domain, for
    /// tests that exercise the sender-based scope filters directly.
    #[allow(clippy::too_many_arguments)]
    fn insert_email_with_sender(
        db: &Database,
        id: &str,
        account: &str,
        sender_email: &str,
        sender_domain: &str,
        mailbox: &str,
        ts: i64,
    ) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at) \
             VALUES (?1, 'gmail', ?1, 'Test', 0)",
            rusqlite::params![account],
        )
        .expect("seed account");
        conn.execute(
            "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, \
                                 sender_domain, recipients_json, cc_json, snippet, timestamp, \
                                 mailbox, category, created_at) \
             VALUES (?1, ?2, ?3, 'Subject', 'Sender', ?4, ?5, '[]', '[]', '', ?6, ?7, 'primary', ?6)",
            rusqlite::params![id, account, format!("t-{id}"), sender_email, sender_domain, ts, mailbox],
        )
        .expect("insert email");
        conn.execute(
            "INSERT INTO email_bodies (email_id, body) VALUES (?1, '')",
            rusqlite::params![id],
        )
        .expect("insert email body");
    }

    fn insert_email_with_category(db: &Database, id: &str, account: &str, mailbox: &str, category: &str, ts: i64) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at) \
             VALUES (?1, 'gmail', ?1, 'Test', 0)",
            rusqlite::params![account],
        )
        .expect("seed account");
        conn.execute(
            "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, \
                                 sender_domain, recipients_json, cc_json, snippet, timestamp, \
                                 mailbox, category, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '[]', '[]', '', ?8, ?9, ?10, ?8)",
            rusqlite::params![
                id,
                account,
                format!("t-{id}"),
                "Subject",
                "Sender",
                format!("sender@{account}.example"),
                format!("{account}.example"),
                ts,
                mailbox,
                category,
            ],
        )
        .expect("insert email");
        conn.execute(
            "INSERT INTO email_bodies (email_id, body) VALUES (?1, '')",
            rusqlite::params![id],
        )
        .expect("insert email body");
    }

    #[test]
    fn empty_scope_returns_all_recent_emails() {
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "a", "acct1", "inbox", 100);
        insert_email(&db, "b", "acct1", "sent", 200);
        insert_email(&db, "c", "acct2", "inbox", 300);

        let ids = evaluate(&db, &LensScope::default()).unwrap();
        assert_eq!(ids, vec!["c".to_string(), "b".to_string(), "a".to_string()]);
    }

    #[test]
    fn account_filter_narrows_result() {
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "a", "acct1", "inbox", 100);
        insert_email(&db, "b", "acct2", "inbox", 200);

        let scope = LensScope {
            account_ids: Some(vec!["acct2".into()]),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert_eq!(ids, vec!["b".to_string()]);
    }

    #[test]
    fn folder_mailboxes_select_only_the_chosen_imap_folders() {
        // IMAP custom folders are stored as `folder:<serverPath>`; the Lens
        // folder picker sends exactly those values alongside the built-ins.
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "in", "acct1", "inbox", 100);
        insert_email(&db, "quotes", "acct1", "folder:INBOX.Quotes", 200);
        insert_email(&db, "other", "acct1", "folder:INBOX.Other", 300);

        let scope = LensScope {
            mailboxes: Some(vec!["inbox".into(), "folder:INBOX.Quotes".into()]),
            direction: Some(Direction::Inbound),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert_eq!(ids, vec!["quotes".to_string(), "in".to_string()]);
    }

    #[test]
    fn uppercase_or_in_the_keyword_query_matches_either_term() {
        // `escape_fts_query` keeps bare words, so FTS5's own `OR` operator
        // survives: "quote OR estimate" is a disjunction, not three ANDed words.
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "a", "acct1", "inbox", 100);
        insert_email(&db, "b", "acct1", "inbox", 200);
        insert_email(&db, "c", "acct1", "inbox", 300);
        let conn = db.connection();
        for (id, subject) in [("a", "Need a quote"), ("b", "Rough estimate please"), ("c", "Lunch")] {
            conn.execute(
                "INSERT INTO emails_fts (email_id, subject, sender, body) VALUES (?1, ?2, '', '')",
                rusqlite::params![id, subject],
            )
            .expect("index");
        }
        drop(conn);

        let scope = LensScope {
            query: Some("quote OR estimate".into()),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert_eq!(ids, vec!["b".to_string(), "a".to_string()]);
    }

    /// The config dialog's Test button: how many emails the draft scope
    /// matches, plus the most recent few to eyeball the keyword query.
    #[test]
    fn sample_counts_matches_and_returns_the_most_recent_first() {
        let db = Database::new_for_testing().expect("db");
        for (id, ts) in [("a", 100), ("b", 200), ("c", 300), ("d", 400), ("e", 500)] {
            insert_email(&db, id, "acct1", "inbox", ts);
        }
        let conn = db.connection();
        for (id, subject) in [
            ("a", "Invoice 1"),
            ("b", "Invoice 2"),
            ("c", "Lunch"),
            ("d", "Invoice 3"),
            ("e", "Invoice 4"),
        ] {
            conn.execute(
                "INSERT INTO emails_fts (email_id, subject, sender, body) VALUES (?1, ?2, '', '')",
                rusqlite::params![id, subject],
            )
            .expect("index");
        }
        drop(conn);

        let scope = LensScope {
            query: Some("invoice".into()),
            ..Default::default()
        };
        let result = sample(&db, &scope, 3).unwrap();
        assert_eq!(result.total, 4);
        assert!(!result.capped);
        let ids: Vec<&str> = result.recent.iter().map(|e| e.email_id.as_str()).collect();
        assert_eq!(ids, vec!["e", "d", "b"]);
        assert_eq!(result.recent[0].timestamp, 500);
        assert_eq!(result.recent[0].subject, "Subject");
    }

    #[test]
    fn direction_outbound_filters_to_sent_mailbox() {
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "in1", "acct1", "inbox", 100);
        insert_email(&db, "out1", "acct1", "sent", 200);

        let scope = LensScope {
            direction: Some(Direction::Outbound),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert_eq!(ids, vec!["out1".to_string()]);
    }

    #[test]
    fn empty_account_list_yields_no_results() {
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "a", "acct1", "inbox", 100);

        let scope = LensScope {
            account_ids: Some(vec![]),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert!(ids.is_empty());
    }

    #[test]
    fn date_range_last_days_filters_old_emails() {
        let db = Database::new_for_testing().expect("db");
        let now = now_secs();
        insert_email(&db, "recent", "acct1", "inbox", now - 60); // 1 minute ago
        insert_email(&db, "old", "acct1", "inbox", now - 86_400 * 90); // 90 days ago

        let scope = LensScope {
            date_range: Some(DateRange {
                last_days: Some(30),
                from: None,
                to: None,
            }),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert_eq!(ids, vec!["recent".to_string()]);
    }

    #[test]
    fn tag_filter_requires_matching_tag() {
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "tagged", "acct1", "inbox", 200);
        insert_email(&db, "untagged", "acct1", "inbox", 100);
        {
            let conn = db.connection();
            conn.execute(
                "INSERT INTO email_tags (email_id, tag_type, tag_value, created_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params!["tagged", "topic", "invoice", 0i64],
            )
            .unwrap();
        }
        let scope = LensScope {
            tags: Some(vec![TagFilter {
                tag_type: "topic".into(),
                tag_value: "invoice".into(),
            }]),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert_eq!(ids, vec!["tagged".to_string()]);
    }

    /// Integration test for the default scope shipped to new Lenses from the
    /// custom-creation form:
    ///
    ///   - mailbox: inbox
    ///   - direction: inbound only
    ///   - categories: Primary, Updates
    ///   - last 60 days
    ///
    /// Hits the real SQL evaluator end-to-end against an in-memory DB.
    #[test]
    fn default_lens_scope_selects_only_matching_emails() {
        let db = Database::new_for_testing().expect("db");
        let now = now_secs();
        let day = 86_400i64;

        // Should match — inbox, Primary, recent.
        insert_email_with_category(&db, "ok_primary", "acct1", "inbox", "Primary", now - 5 * day);
        // Should match — inbox, Updates, recent.
        insert_email_with_category(&db, "ok_updates", "acct1", "inbox", "Updates", now - 30 * day);
        // Should match — at the 60-day boundary (cutoff is inclusive >=).
        insert_email_with_category(
            &db,
            "ok_boundary",
            "acct1",
            "inbox",
            "Primary",
            now - 60 * day + 60, // 60 days minus 1 minute → still inside window
        );

        // Filtered out — Promotions category.
        insert_email_with_category(&db, "no_promo", "acct1", "inbox", "Promotions", now - day);
        // Filtered out — Social category.
        insert_email_with_category(&db, "no_social", "acct1", "inbox", "Social", now - day);
        // Filtered out — outbound (mailbox = sent → direction Inbound rejects).
        insert_email_with_category(&db, "no_sent", "acct1", "sent", "Primary", now - 2 * day);
        // Filtered out — archive mailbox.
        insert_email_with_category(&db, "no_archive", "acct1", "archive", "Primary", now - 2 * day);
        // Filtered out — older than 60 days.
        insert_email_with_category(&db, "no_old", "acct1", "inbox", "Primary", now - 120 * day);

        let scope = LensScope {
            mailboxes: Some(vec!["inbox".into()]),
            categories: Some(vec!["Primary".into(), "Updates".into()]),
            direction: Some(Direction::Inbound),
            date_range: Some(DateRange {
                last_days: Some(60),
                from: None,
                to: None,
            }),
            ..Default::default()
        };

        let mut ids = evaluate(&db, &scope).unwrap();
        ids.sort();

        let mut expected = vec![
            "ok_primary".to_string(),
            "ok_updates".to_string(),
            "ok_boundary".to_string(),
        ];
        expected.sort();
        assert_eq!(
            ids, expected,
            "default scope should return exactly the inbox/Primary|Updates/inbound/<=60d emails"
        );
    }

    /// Regression test: sync writes `emails.category` lowercased (`primary`,
    /// `updates`, …) but the Lens scope editor sends the Gmail-style
    /// capitalized names from the UI (`"Primary"`, `"Updates"`). Without
    /// case-insensitive matching, a Lens scoped to Primary+Updates would
    /// match zero rows on real data — pin the normalization here.
    #[test]
    fn category_filter_matches_case_insensitively() {
        let db = Database::new_for_testing().expect("db");
        let now = now_secs();
        let day = 86_400i64;

        // DB stores categories lowercase (this matches what real sync writes).
        insert_email_with_category(&db, "ok_primary", "acct1", "inbox", "primary", now - day);
        insert_email_with_category(&db, "ok_updates", "acct1", "inbox", "updates", now - day);
        insert_email_with_category(&db, "no_social", "acct1", "inbox", "social", now - day);

        // Scope uses the capitalized form the UI emits.
        let scope = LensScope {
            mailboxes: Some(vec!["inbox".into()]),
            categories: Some(vec!["Primary".into(), "Updates".into()]),
            direction: Some(Direction::Inbound),
            ..Default::default()
        };

        let mut ids = evaluate(&db, &scope).unwrap();
        ids.sort();
        assert_eq!(ids, vec!["ok_primary".to_string(), "ok_updates".to_string()]);
    }

    #[test]
    fn fts_special_chars_are_neutralised() {
        // Quoted phrase + operator chars must not break the query.
        let cleaned = escape_fts_query(r#"hello "world" OR foo*"#);
        assert!(!cleaned.contains('*'));
        // Whitespace-separated terms are preserved.
        assert!(cleaned.contains("hello"));
        assert!(cleaned.contains("world"));
    }

    fn index_subject(db: &Database, id: &str, subject: &str) {
        db.connection()
            .execute(
                "INSERT INTO emails_fts (email_id, subject, sender, body) VALUES (?1, ?2, '', '')",
                rusqlite::params![id, subject],
            )
            .expect("index");
    }

    /// Punctuation FTS5 rejects in a bareword (`.`, `@`, `-`) must not turn
    /// a plain domain / address / hyphenated query into a syntax error.
    #[test]
    fn keyword_query_with_domain_address_or_hyphen_matches_instead_of_erroring() {
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "dom", "acct1", "inbox", 300);
        insert_email(&db, "addr", "acct1", "inbox", 200);
        insert_email(&db, "hyph", "acct1", "inbox", 100);
        index_subject(&db, "dom", "Renewal for acme.com");
        index_subject(&db, "addr", "Mail from billing@example.com");
        index_subject(&db, "hyph", "Ticket follow-up");

        for (query, expected) in [
            ("acme.com", "dom"),
            ("billing@example.com", "addr"),
            ("follow-up", "hyph"),
        ] {
            let scope = LensScope {
                query: Some(query.into()),
                ..Default::default()
            };
            let ids = evaluate(&db, &scope).unwrap_or_else(|e| panic!("query {query:?} errored: {e}"));
            assert_eq!(ids, vec![expected.to_string()], "query {query:?}");
        }
    }

    /// A dangling operator (leading `OR`, trailing `AND`, lone `NOT`) is not a
    /// valid FTS5 expression; it must be dropped, not sent through.
    #[test]
    fn dangling_operators_do_not_break_the_keyword_query() {
        let db = Database::new_for_testing().expect("db");
        insert_email(&db, "a", "acct1", "inbox", 100);
        index_subject(&db, "a", "Need a quote");

        for query in ["OR quote", "quote AND", "NOT", "quote OR OR"] {
            let scope = LensScope {
                query: Some(query.into()),
                ..Default::default()
            };
            assert!(evaluate(&db, &scope).is_ok(), "query {query:?} errored");
        }
    }

    /// Scope with only sender_domains set — email whose domain matches must be returned.
    #[test]
    fn sender_domain_filter_alone_matches() {
        let db = Database::new_for_testing().expect("db");
        let now = now_secs();
        insert_email_with_sender(
            &db,
            "hub",
            "acc1",
            "invoice@impacthub.net",
            "impacthub.net",
            "inbox",
            now,
        );
        insert_email_with_sender(
            &db,
            "stripe",
            "acc1",
            "billing@stripe.com",
            "stripe.com",
            "inbox",
            now - 1,
        );

        let scope = LensScope {
            sender_domains: Some(vec!["impacthub.net".into()]),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert!(
            ids.contains(&"hub".to_string()),
            "domain-matched email must be returned"
        );
        assert!(
            !ids.contains(&"stripe".to_string()),
            "stripe.com email must not match impacthub.net domain filter"
        );
    }

    /// Scope with only sender_emails set — exact-address email must be returned.
    #[test]
    fn sender_email_filter_alone_matches() {
        let db = Database::new_for_testing().expect("db");
        let now = now_secs();
        insert_email_with_sender(
            &db,
            "hub",
            "acc1",
            "invoice@impacthub.net",
            "impacthub.net",
            "inbox",
            now,
        );
        insert_email_with_sender(
            &db,
            "stripe",
            "acc1",
            "billing@stripe.com",
            "stripe.com",
            "inbox",
            now - 1,
        );

        let scope = LensScope {
            sender_emails: Some(vec!["billing@stripe.com".into()]),
            ..Default::default()
        };
        let ids = evaluate(&db, &scope).unwrap();
        assert!(
            ids.contains(&"stripe".to_string()),
            "exact-email-matched email must be returned"
        );
        assert!(
            !ids.contains(&"hub".to_string()),
            "impacthub.net email must not match billing@stripe.com filter"
        );
    }

    #[test]
    fn explain_production_scope_queries_never_full_scan_emails() {
        let db = Database::new_for_testing().expect("test db");
        let conn = db.reader();
        let scopes = [
            (
                "account_and_category_nocase",
                LensScope {
                    account_ids: Some(vec!["acc1".into()]),
                    categories: Some(vec!["Primary".into()]),
                    ..Default::default()
                },
            ),
            (
                "account_and_sender_domain",
                LensScope {
                    account_ids: Some(vec!["acc1".into()]),
                    sender_domains: Some(vec!["stripe.com".into()]),
                    ..Default::default()
                },
            ),
            (
                "account_and_sender_email",
                LensScope {
                    account_ids: Some(vec!["acc1".into()]),
                    sender_emails: Some(vec!["billing@stripe.com".into()]),
                    ..Default::default()
                },
            ),
        ];

        for (name, scope) in scopes {
            let (sql, binds) = build_scope_query(&scope, None, 50).expect("query built");
            let mut stmt = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .expect("prepare explain");
            let plan: Vec<String> = stmt
                .query_map(params_from_iter(binds.iter()), |r| r.get::<_, String>(3))
                .expect("query plan")
                .map(|r| r.expect("row"))
                .collect();
            let joined = plan.join(" | ");
            let has_full_scan = plan.iter().any(|line| {
                let up = line.to_uppercase();
                up.starts_with("SCAN E") && !up.contains("USING INDEX") && !up.contains("USING COVERING INDEX")
            });
            assert!(
                !has_full_scan,
                "Production Lens scope `{name}` regressed to full table scan on `emails`: {joined}"
            );
        }
    }
}
