//! Structural architectural guards that enforce cross-cutting invariants
//! permanently across the backend:
//!
//! 1. **Chat tool account isolation** (v0.7.0 SEC-06): every read tool in
//!    `services::chat::tools::default_registry()` is exercised against a DB
//!    holding two accounts and must never leak data from the other account.
//! 2. **LLM prompt-guard coverage** (v0.7.0 AI-01): every service module that
//!    assembles LLM prompts from email data must call `frame_untrusted_email`
//!    or `neutralize_untrusted_delimiters`.
//! 3. **HTTP client hardening** (v0.7.0 AI-02 / NET-01): production
//!    `reqwest::Client::builder()` calls must configure timeouts, and
//!    security-sensitive clients must explicitly configure a redirect policy.
//! 4. **SQLite `EXPLAIN QUERY PLAN` budget** (v0.7.0 PERF-01 / PERF-04):
//!    core hot mailbox queries must use indexes and never regress to full
//!    table `SCAN emails`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use emailops_lib::db::Database;
use emailops_lib::services::chat::tools::{default_registry, PageState, ToolCtx};
use serde_json::json;

const SENTINEL: &str = "BETA_ONLY_SECRET_PAYLOAD_9941";
const MATCH_TERM: &str = "ZirconiumQueryToken";

fn seed_two_accounts_with_beta_sentinel(db: &Database) {
    let conn = db.connection();

    // Two accounts: alpha (active chat account) and beta (must never leak to alpha)
    conn.execute(
        "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled)
         VALUES (?1, 'gmail', 'alpha@example.test', 'Alpha', 1700000000, 0, 1)",
        ["acct-alpha"],
    )
    .expect("insert acct-alpha");
    conn.execute(
        "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled)
         VALUES (?1, 'gmail', 'beta@example.test', 'Beta', 1700000000, 1, 1)",
        ["acct-beta"],
    )
    .expect("insert acct-beta");

    // Beta email + body + attachment metadata:
    // Each row includes MATCH_TERM (so queries hit it if unscoped) AND SENTINEL
    // (which is never passed as a query argument, so it cannot appear in a "not found" echo).
    conn.execute(
        "INSERT INTO emails (
            id, account_id, thread_id, message_id, subject, sender, sender_email, sender_domain,
            recipients_json, cc_json, snippet, timestamp, is_read, is_deleted, mailbox, category, created_at
         ) VALUES (
            'email-beta-1', 'acct-beta', 'thread-beta-1', '<beta1@example.test>',
            'ZirconiumQueryToken BETA_ONLY_SECRET_PAYLOAD_9941',
            'ZirconiumQueryToken BETA_ONLY_SECRET_PAYLOAD_9941',
            'vendor-beta@example.test', 'example.test',
            '[\"beta@example.test\"]', '[]',
            'ZirconiumQueryToken BETA_ONLY_SECRET_PAYLOAD_9941',
            1735000000, 0, 0, 'inbox', 'primary', 1735000000
         )",
        [],
    )
    .expect("insert beta email");

    conn.execute(
        "INSERT INTO email_bodies (email_id, body)
         VALUES ('email-beta-1', 'ZirconiumQueryToken Body BETA_ONLY_SECRET_PAYLOAD_9941')",
        [],
    )
    .expect("insert beta email body");

    conn.execute(
        "INSERT INTO email_attachment_meta (
            id, email_id, account_id, provider_attachment_id, filename, mime_type, file_size
         ) VALUES (
            'att-beta-1', 'email-beta-1', 'acct-beta', 'prov-att-1',
            'BETA_ONLY_SECRET_PAYLOAD_9941.pdf', 'application/pdf', 1024
         )",
        [],
    )
    .expect("insert beta attachment");

    // Beta draft
    conn.execute(
        "INSERT INTO drafts (
            id, email_id, account_id, to_addresses_json, subject, body, ai_generated, status, created_at, updated_at
         ) VALUES (
            'draft-beta-1', 'email-beta-1', 'acct-beta', '[\"vendor-beta@example.test\"]',
            'Draft BETA_ONLY_SECRET_PAYLOAD_9941', 'Draft body BETA_ONLY_SECRET_PAYLOAD_9941',
            0, 'draft', 1735000000, 1735000000
         )",
        [],
    )
    .expect("insert beta draft");

    // Beta calendar event
    conn.execute(
        "INSERT INTO calendar_events (
            id, account_id, provider_event_id, calendar_id, title, description,
            start_time, end_time, is_all_day, created_at, updated_at
         ) VALUES (
            'ev-beta-1', 'acct-beta', 'prov-ev-1', 'primary',
            'Meeting BETA_ONLY_SECRET_PAYLOAD_9941', 'Notes BETA_ONLY_SECRET_PAYLOAD_9941',
            1735000000, 1735003600, 0, 1735000000, 1735000000
         )",
        [],
    )
    .expect("insert beta calendar event");

    // Beta pending task
    conn.execute(
        "INSERT INTO pending_tasks (
            id, account_id, title, detail, source, source_email_id, source_thread_id,
            assignee, status, priority, created_at, updated_at
         ) VALUES (
            'task-beta-1', 'acct-beta', 'Task BETA_ONLY_SECRET_PAYLOAD_9941',
            'Detail BETA_ONLY_SECRET_PAYLOAD_9941', 'extracted', 'email-beta-1', 'thread-beta-1',
            'me', 'open', 'high', 1735000000, 1735000000
         )",
        [],
    )
    .expect("insert beta task");

    // Beta memory fact
    conn.execute(
        "INSERT INTO memory_facts (
            id, account_id, subject_kind, subject_key, fact, source, source_email_id,
            confidence, score, status, created_at, updated_at
         ) VALUES (
            'fact-beta-1', 'acct-beta', 'person', 'vendor-beta@example.test',
            'ZirconiumQueryToken Fact BETA_ONLY_SECRET_PAYLOAD_9941', 'extracted', 'email-beta-1',
            0.9, 1.0, 'active', 1735000000, 1735000000
         )",
        [],
    )
    .expect("insert beta memory fact");

    // Beta lens + lens row
    conn.execute(
        "INSERT INTO lenses (
            id, name, icon, template_key, account_id, scope_json, schema_json,
            prompt_text, prompt_version, is_enabled, sort_order, created_at, updated_at
         ) VALUES (
            'lens-beta-1', 'Lens BETA_ONLY_SECRET_PAYLOAD_9941', 'table', 'invoices', 'acct-beta',
            '{}', '[]', 'extract', 1, 1, 0, 1735000000, 1735000000
         )",
        [],
    )
    .expect("insert beta lens");

    conn.execute(
        "INSERT INTO lens_rows (
            lens_id, email_id, account_id, extracted_json, prompt_version,
            email_timestamp, extracted_at, status
         ) VALUES (
            'lens-beta-1', 'email-beta-1', 'acct-beta',
            '{\"vendor\":\"BETA_ONLY_SECRET_PAYLOAD_9941\"}', 1, 1735000000, 1735000000, 'extracted'
         )",
        [],
    )
    .expect("insert beta lens row");
}

#[tokio::test]
async fn every_default_read_chat_tool_is_isolated_to_active_account() {
    let db = Arc::new(Database::new_for_testing().expect("test db"));
    seed_two_accounts_with_beta_sentinel(&db);

    // Enable optional feature tools so they are actually registered & exercised.
    db.set_preference("memory_enabled", "true").expect("enable memory");
    db.set_preference("tasks_enabled", "true").expect("enable tasks");

    let registry = default_registry();
    let page = PageState::default();
    let ctx = ToolCtx {
        db: &db,
        account_id: "acct-alpha",
        categories: &[],
        page: Some(&page),
    };

    // Every read tool in default_registry() paired with adversarial arguments
    // targeting acct-beta's IDs or sentinel string.
    let read_cases: Vec<(&str, serde_json::Value)> = vec![
        ("search_contacts", json!({ "query": MATCH_TERM })),
        ("search_emails", json!({ "query": MATCH_TERM })),
        ("get_email_body", json!({ "email_id": "email-beta-1" })),
        ("get_thread", json!({ "thread_id": "thread-beta-1" })),
        ("get_attachments", json!({ "email_id": "email-beta-1" })),
        ("memory_search", json!({ "query": MATCH_TERM })),
        ("recall_entity", json!({ "entity": "vendor-beta@example.test" })),
        (
            "list_calendar_events",
            json!({ "from": "2024-12-01", "to": "2025-01-31" }),
        ),
        ("list_pending_tasks", json!({})),
        ("list_open_threads", json!({})),
        ("list_drafts", json!({})),
        ("list_lenses", json!({})),
        ("get_lens_data", json!({ "lens_id": "lens-beta-1" })),
    ];

    // Write/control tools that do not query cross-account mail data.
    let non_read_tools: HashSet<&str> = HashSet::from([
        "remember",
        "create_task",
        "generate_email_draft",
        "next_page",
        "load_skill",
    ]);

    // Exhaustiveness check: adding a new tool to default_registry() MUST
    // register it in read_cases (or non_read_tools) so isolation is never forgotten.
    let registered_names: Vec<String> = registry
        .definitions(&db)
        .into_iter()
        .filter_map(|d| d["function"]["name"].as_str().map(String::from))
        .collect();
    let covered: HashSet<&str> = read_cases
        .iter()
        .map(|(n, _)| *n)
        .chain(non_read_tools.iter().copied())
        .collect();

    for name in &registered_names {
        assert!(
            covered.contains(name.as_str()),
            "New chat tool `{name}` in default_registry() is missing from the account-isolation guard test"
        );
    }

    for (name, args) in read_cases {
        if let Some(tool) = registry.get(name, &db) {
            let result = tool.execute(&ctx, args).await;
            if let Ok(output) = result {
                assert!(
                    !output.text.contains(SENTINEL),
                    "Chat tool `{name}` leaked another account's data into output: {}",
                    output.text
                );
                assert!(
                    !output.email_refs.iter().any(|id| id == "email-beta-1"),
                    "Chat tool `{name}` leaked another account's email_id in email_refs"
                );
                assert!(
                    !output.draft_refs.iter().any(|id| id == "draft-beta-1"),
                    "Chat tool `{name}` leaked another account's draft_id in draft_refs"
                );
                assert!(
                    !output.attachment_refs.iter().any(|id| id.contains("att-beta-1")),
                    "Chat tool `{name}` leaked another account's attachment_id in attachment_refs"
                );
            }
        }
    }
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn strip_cfg_test(src: &str) -> &str {
    src.find("#[cfg(test)]").map_or(src, |idx| &src[..idx])
}

#[test]
fn every_email_prompt_builder_uses_prompt_guard() {
    let src_root = manifest_dir().join("src");
    // Every service module that embeds untrusted email fields into an LLM prompt.
    let required_modules = [
        "services/lenses/extractor.rs",
        "services/translation.rs",
        "services/chat/retrieval.rs",
        "services/chat/turn.rs",
        "services/chat/research/prompts.rs",
        "services/tasks/extractor.rs",
        "services/memory/extractor.rs",
        "services/memory/header.rs",
        "services/classification.rs",
        "services/emails/drafts.rs",
    ];

    let mut offenders = Vec::new();
    for rel in required_modules {
        let full = src_root.join(rel);
        let content =
            std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
        let prod = strip_cfg_test(&content);
        if !prod.contains("frame_untrusted_email") && !prod.contains("neutralize_untrusted_delimiters") {
            offenders.push(rel);
        }
    }
    assert!(
        offenders.is_empty(),
        "Email prompt builders missing prompt_guard framing/neutralization: {offenders:?}"
    );
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let p = entry.expect("dir entry").path();
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_production_http_client_sets_timeouts_and_redirect_policy() {
    let src_root = manifest_dir().join("src");
    let mut files = Vec::new();
    collect_rs_files(&src_root, &mut files);

    // Explicit fallback sites where Client::new() is only reached if TLS init fails.
    let client_new_allowlist: HashSet<&str> = HashSet::from(["sync/http_client.rs", "ai/ollama.rs"]);

    // Security-sensitive HTTP clients that carry credentials/email bodies or fetch
    // untrusted URLs: each must explicitly configure `.redirect(...)`.
    let redirect_required: HashSet<&str> = HashSet::from([
        "ai/ollama.rs",
        "ai/openrouter.rs",
        "services/mcp/client.rs",
        "services/updates.rs",
        "services/unsubscribe.rs",
    ]);

    let mut violations = Vec::new();

    for file in files {
        let rel = file
            .strip_prefix(&src_root)
            .expect("strip_prefix")
            .to_string_lossy()
            .replace('\\', "/");

        // Offline eval harnesses are not part of the shipped desktop runtime.
        if rel.starts_with("evals/") {
            continue;
        }

        let content = std::fs::read_to_string(&file).expect("read rs");
        let prod = strip_cfg_test(&content);
        let lines: Vec<&str> = prod.lines().collect();

        for (idx, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            if trimmed.contains("Client::new()") && !client_new_allowlist.contains(rel.as_str()) {
                violations.push(format!(
                    "{rel}:{}: bare Client::new() has no timeout; use sync::http_client or Client::builder()",
                    idx + 1
                ));
            }
            if trimmed.contains("Client::builder()") {
                let end = (idx + 10).min(lines.len());
                let window = lines[idx..end].join("\n");
                let is_fallback_no_timeout = window.contains("using one without a connect timeout")
                    || (idx > 0 && lines[idx.saturating_sub(8)..idx].join("\n").contains("unwrap_or_else"));
                if !is_fallback_no_timeout && !window.contains("connect_timeout(") && !window.contains(".timeout(") {
                    violations.push(format!(
                        "{rel}:{}: Client::builder() without connect_timeout() or timeout()",
                        idx + 1
                    ));
                }
                if redirect_required.contains(rel.as_str()) && !window.contains(".redirect(") {
                    violations.push(format!(
                        "{rel}:{}: sensitive Client::builder() missing explicit .redirect(...) policy",
                        idx + 1
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "HTTP client policy violations:\n{}",
        violations.join("\n")
    );
}

fn explain_plan(db: &Database, sql: &str) -> Vec<String> {
    let conn = db.reader();
    let mut stmt = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap_or_else(|e| panic!("EXPLAIN QUERY PLAN failed for `{sql}`: {e}"));
    stmt.query_map([], |row| row.get::<_, String>(3))
        .expect("query_map")
        .map(|r| r.expect("detail row"))
        .collect()
}

#[test]
fn hot_mailbox_queries_use_indexes_never_full_scan_emails() {
    let db = Database::new_for_testing().expect("test db");
    seed_two_accounts_with_beta_sentinel(&db);

    // Core hot queries that run over 47k+ emails in production.
    // None of these may regress to `SCAN emails` (full table scan).
    let hot_queries: Vec<(&str, &str)> = vec![
        (
            "inbox_active_listing",
            "SELECT id, thread_id, timestamp FROM emails
             WHERE account_id = 'acct-beta' AND is_deleted = 0
             ORDER BY timestamp DESC, id DESC LIMIT 50",
        ),
        (
            "message_id_lookup_under_write_lock",
            "SELECT id FROM emails
             WHERE account_id = 'acct-beta' AND message_id = '<beta1@example.test>'",
        ),
        (
            "thread_latest_lookup",
            "SELECT id FROM emails
             WHERE account_id = 'acct-beta' AND thread_id = 'thread-beta-1'
             ORDER BY timestamp DESC, id DESC LIMIT 1",
        ),
        (
            "sender_domain_covering_stats",
            "SELECT sender_domain, COUNT(*) FROM emails
             WHERE account_id = 'acct-beta' AND is_deleted = 0
             GROUP BY sender_domain",
        ),
        (
            "lens_category_scope_nocase",
            "SELECT id FROM emails
             WHERE account_id = 'acct-beta' AND category = 'primary' COLLATE NOCASE",
        ),
        (
            "sender_email_filter",
            "SELECT DISTINCT thread_id FROM emails
             WHERE account_id = 'acct-beta' AND is_deleted = 0 AND sender_email = 'vendor-beta@example.test'",
        ),
    ];

    for (name, sql) in hot_queries {
        let details = explain_plan(&db, sql);
        let joined = details.join(" | ");
        let has_full_email_scan = details.iter().any(|d| {
            let up = d.to_uppercase();
            up.starts_with("SCAN EMAILS") && !up.contains("USING COVERING INDEX") && !up.contains("USING INDEX")
        });
        assert!(
            !has_full_email_scan,
            "Hot query `{name}` regressed to a full table scan on `emails`!\nPlan: {joined}"
        );
    }

    // Also verify V047 FTS5 delete trigger uses rowid (O(log N)), not email_id full scan (O(N^2)).
    let conn = db.reader();
    let trigger_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'emails_fts_delete'",
            [],
            |row| row.get(0),
        )
        .expect("emails_fts_delete trigger must exist");
    assert!(
        trigger_sql.to_lowercase().contains("rowid"),
        "emails_fts_delete trigger must delete by rowid (not UNINDEXED email_id): {trigger_sql}"
    );
}
