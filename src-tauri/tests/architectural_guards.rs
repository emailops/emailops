//! Structural architectural guards that enforce cross-cutting invariants
//! permanently across the backend:
//!
//! 1. **Chat tool account isolation** (v0.7.0 SEC-06): every read tool in
//!    `services::chat::tools::default_registry()` is executed twice — first as
//!    `acct-beta` (positive control proving the tool actually surfaces the
//!    seeded sentinel) and then as `acct-alpha` (negative check proving zero
//!    cross-account leakage). Unregistered tools and execution errors fail the
//!    test rather than silently passing.
//! 2. **LLM prompt-guard coverage** (v0.7.0 AI-01): dynamically discovers
//!    service modules under `src-tauri/src/services/` that send email fields
//!    into LLM calls (outside `#[cfg(test)]` items) and verifies they use
//!    `frame_untrusted_email` or `neutralize_untrusted_delimiters`.
//! 3. **HTTP client hardening** (v0.7.0 AI-02 / NET-01): scans all production
//!    code (properly skipping only `#[cfg(test)]` items, never truncating at an
//!    inline test helper) to ensure every `reqwest::Client::builder()` sets a
//!    timeout and security-sensitive clients configure `.redirect(...)`.
//! 4. **FTS5 delete-trigger O(log N) invariant** (v0.7.0 PERF-01): verifies
//!    `emails_fts_delete` and `memory_facts_fts_delete` delete by `rowid`
//!    (production `EXPLAIN QUERY PLAN` assertions live alongside the real query
//!    builders in `db/emails/crud.rs`, `db/emails/list.rs`, `db/tags.rs`, and
//!    `services/lenses/scope.rs`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use emailops_lib::db::Database;
use emailops_lib::services::chat::tools::{default_registry, PageState, ToolCtx};
use serde_json::json;

const SENTINEL: &str = "BETA_ONLY_SECRET_PAYLOAD_9941";
const MATCH_TERM: &str = "ZirconiumQueryToken";

fn seed_two_accounts_with_beta_sentinel(db: &Database) {
    let now = chrono::Utc::now().timestamp();
    let event_start = now + 3_600;
    let event_end = event_start + 3_600;
    let conn = db.connection();

    // Two accounts: alpha (active chat account) and beta (owner of seeded rows).
    conn.execute(
        "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled)
         VALUES (?1, 'gmail', 'alpha@example.test', 'Alpha', ?2, 0, 1)",
        rusqlite::params!["acct-alpha", now - 86_400],
    )
    .expect("insert acct-alpha");
    conn.execute(
        "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled)
         VALUES (?1, 'gmail', 'beta@example.test', 'Beta', ?2, 1, 1)",
        rusqlite::params!["acct-beta", now - 86_400],
    )
    .expect("insert acct-beta");

    // Beta email + body + FTS5 entry + attachment metadata.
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
            ?1, 0, 0, 'inbox', 'primary', ?1
         )",
        [now - 3_600],
    )
    .expect("insert beta email");

    let email_rowid: i64 = conn
        .query_row("SELECT rowid FROM emails WHERE id = 'email-beta-1'", [], |r| r.get(0))
        .expect("email rowid");

    conn.execute(
        "INSERT INTO email_bodies (email_id, body)
         VALUES ('email-beta-1', 'ZirconiumQueryToken Body BETA_ONLY_SECRET_PAYLOAD_9941')",
        [],
    )
    .expect("insert beta email body");

    // Populate emails_fts with matching rowid (V047 invariant) so FTS search finds it.
    conn.execute(
        "INSERT INTO emails_fts (rowid, email_id, subject, sender, body)
         VALUES (?1, 'email-beta-1',
                 'ZirconiumQueryToken BETA_ONLY_SECRET_PAYLOAD_9941',
                 'ZirconiumQueryToken BETA_ONLY_SECRET_PAYLOAD_9941',
                 'ZirconiumQueryToken Body BETA_ONLY_SECRET_PAYLOAD_9941')",
        [email_rowid],
    )
    .expect("insert beta email fts");

    conn.execute(
        "INSERT INTO emails (
            id, account_id, thread_id, message_id, subject, sender, sender_email, sender_domain,
            recipients_json, cc_json, snippet, timestamp, is_read, is_deleted, mailbox, category, created_at
         ) VALUES (
            'email-beta-2', 'acct-beta', 'thread-beta-1', '<beta2@example.test>',
            'Re: ZirconiumQueryToken BETA_ONLY_SECRET_PAYLOAD_9941',
            'Beta Followup',
            'vendor-beta@example.test', 'example.test',
            '[\"beta@example.test\"]', '[]',
            'Follow-up BETA_ONLY_SECRET_PAYLOAD_9941',
            ?1, 0, 0, 'inbox', 'primary', ?1
         )",
        [now - 600],
    )
    .expect("insert beta followup email");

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
            0, 'draft', ?1, ?1
         )",
        [now - 1_800],
    )
    .expect("insert beta draft");

    // Beta & Alpha calendars + visible calendar event within default upcoming window.
    conn.execute(
        "INSERT INTO calendars (
            id, account_id, provider_calendar_id, name, color, is_primary, access_role, is_visible, created_at, updated_at
         ) VALUES (
            'cal-beta-1', 'acct-beta', 'primary', 'Beta Primary', '#2563eb', 1, 'owner', 1, ?1, ?1
         )",
        [now],
    )
    .expect("insert beta calendar");
    conn.execute(
        "INSERT INTO calendars (
            id, account_id, provider_calendar_id, name, color, is_primary, access_role, is_visible, created_at, updated_at
         ) VALUES (
            'cal-alpha-1', 'acct-alpha', 'primary', 'Alpha Primary', '#16a34a', 1, 'owner', 1, ?1, ?1
         )",
        [now],
    )
    .expect("insert alpha calendar");

    conn.execute(
        "INSERT INTO calendar_events (
            id, account_id, provider_event_id, calendar_id, title, description,
            start_time, end_time, is_all_day, created_at, updated_at
         ) VALUES (
            'ev-beta-1', 'acct-beta', 'prov-ev-1', 'primary',
            'Meeting BETA_ONLY_SECRET_PAYLOAD_9941', 'Notes BETA_ONLY_SECRET_PAYLOAD_9941',
            ?1, ?2, 0, ?3, ?3
         )",
        rusqlite::params![event_start, event_end, now],
    )
    .expect("insert beta calendar event");

    // Beta open thread state (consumed by list_open_threads).
    conn.execute(
        "INSERT INTO thread_states (
            account_id, thread_id, awaiting, last_inbound_at, last_touched_at,
            summary, participants_json, updated_at
         ) VALUES (
            'acct-beta', 'thread-beta-1', 'user', ?1, ?1,
            'Open thread BETA_ONLY_SECRET_PAYLOAD_9941',
            '[\"vendor-beta@example.test\"]', ?1
         )",
        [now - 3_600],
    )
    .expect("insert beta thread state");

    // Beta pending task
    conn.execute(
        "INSERT INTO pending_tasks (
            id, account_id, title, detail, source, source_email_id, source_thread_id,
            assignee, status, priority, created_at, updated_at
         ) VALUES (
            'task-beta-1', 'acct-beta', 'Task BETA_ONLY_SECRET_PAYLOAD_9941',
            'Detail BETA_ONLY_SECRET_PAYLOAD_9941', 'extracted', 'email-beta-1', 'thread-beta-1',
            'me', 'open', 'high', ?1, ?1
         )",
        [now - 1_800],
    )
    .expect("insert beta task");

    // Beta memory fact + memory_facts_fts row
    conn.execute(
        "INSERT INTO memory_facts (
            id, account_id, subject_kind, subject_key, fact, source, source_email_id,
            confidence, score, status, created_at, updated_at
         ) VALUES (
            'fact-beta-1', 'acct-beta', 'contact', 'vendor-beta@example.test',
            'ZirconiumQueryToken Fact BETA_ONLY_SECRET_PAYLOAD_9941', 'extracted', 'email-beta-1',
            0.9, 1.0, 'active', ?1, ?1
         )",
        [now - 1_800],
    )
    .expect("insert beta memory fact");

    let fact_rowid: i64 = conn
        .query_row("SELECT rowid FROM memory_facts WHERE id = 'fact-beta-1'", [], |r| {
            r.get(0)
        })
        .expect("fact rowid");

    conn.execute(
        "INSERT INTO memory_facts_fts (rowid, fact_id, fact, subject_key)
         VALUES (?1, 'fact-beta-1', 'ZirconiumQueryToken Fact BETA_ONLY_SECRET_PAYLOAD_9941', 'vendor-beta@example.test')",
        [fact_rowid],
    )
    .expect("insert beta memory fact fts");

    // Beta lens + lens row with status = 'ok' (get_lens_rows hard-filters status = 'ok').
    conn.execute(
        "INSERT INTO lenses (
            id, name, icon, template_key, account_id, scope_json, schema_json,
            prompt_text, prompt_version, is_enabled, sort_order, created_at, updated_at
         ) VALUES (
            'lens-beta-1', 'Lens BETA_ONLY_SECRET_PAYLOAD_9941', 'table', 'invoices', 'acct-beta',
            '{}', '{\"columns\":[]}', 'extract', 1, 1, 0, ?1, ?1
         )",
        [now - 1_800],
    )
    .expect("insert beta lens");

    conn.execute(
        "INSERT INTO lens_rows (
            lens_id, email_id, account_id, extracted_json, prompt_version,
            email_timestamp, extracted_at, status
         ) VALUES (
            'lens-beta-1', 'email-beta-1', 'acct-beta',
            '{\"vendor\":\"BETA_ONLY_SECRET_PAYLOAD_9941\"}', 1, ?1, ?1, 'ok'
         )",
        [now - 1_800],
    )
    .expect("insert beta lens row");
}

#[tokio::test]
async fn every_default_read_chat_tool_is_isolated_to_active_account() {
    let db = Arc::new(Database::new_for_testing().expect("test db"));
    seed_two_accounts_with_beta_sentinel(&db);

    // Enable every optional feature gate (note singular `task_enabled`).
    db.set_preference("memory_enabled", "true").expect("enable memory");
    db.set_preference("task_enabled", "true").expect("enable tasks");
    db.set_preference("lenses_enabled", "true").expect("enable lenses");

    let registry = default_registry();
    let beta_page = PageState::default();
    let beta_ctx = ToolCtx {
        db: &db,
        account_id: "acct-beta",
        categories: &[],
        page: Some(&beta_page),
    };
    let alpha_page = PageState::default();
    let alpha_ctx = ToolCtx {
        db: &db,
        account_id: "acct-alpha",
        categories: &[],
        page: Some(&alpha_page),
    };

    // Every read tool in default_registry() paired with arguments that MUST return
    // acct-beta's sentinel when invoked as acct-beta, and MUST NOT leak it to acct-alpha.
    let read_cases: Vec<(&str, serde_json::Value)> = vec![
        ("search_contacts", json!({ "query": MATCH_TERM })),
        ("search_emails", json!({ "query": MATCH_TERM })),
        ("get_email_body", json!({ "email_id": "email-beta-1" })),
        ("get_thread", json!({ "thread_id": "thread-beta-1" })),
        ("get_attachments", json!({ "email_id": "email-beta-1" })),
        ("memory_search", json!({ "query": MATCH_TERM })),
        ("recall_entity", json!({ "key": "vendor-beta@example.test" })),
        ("list_calendar_events", json!({ "days": 7 })),
        ("list_pending_tasks", json!({})),
        ("list_open_threads", json!({})),
        ("list_drafts", json!({})),
        ("list_lenses", json!({})),
        ("get_lens_data", json!({ "lens_id": "lens-beta-1" })),
        // Reply mode reads the target email + thread via `ctx.readable_email` and returns
        // the full thread when a newer message exists (`email-beta-2`), so it must be
        // account-isolated just like every read tool.
        ("generate_email_draft", json!({ "email_id": "email-beta-1" })),
    ];

    // Write/control tools that do not query cross-account mail data.
    let non_read_tools: HashSet<&str> = HashSet::from(["remember", "create_task", "next_page", "load_skill"]);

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
        let tool = registry
            .get(name, &db)
            .unwrap_or_else(|| panic!("Expected read tool `{name}` to be registered and enabled in test DB"));

        // 1. Positive control: owning account (acct-beta) MUST see its own sentinel.
        let beta_out = tool
            .execute(&beta_ctx, args.clone())
            .await
            .unwrap_or_else(|e| panic!("Positive control failed: tool `{name}` errored for acct-beta: {e:?}"));
        assert!(
            beta_out.text.contains(SENTINEL),
            "Positive control failed: tool `{name}` did not return acct-beta's sentinel to acct-beta (so the alpha check would be vacuous!). Output:\n{}",
            beta_out.text
        );

        // 2. Negative isolation check: acct-alpha MUST NEVER see acct-beta's sentinel or IDs.
        let alpha_out = tool.execute(&alpha_ctx, args).await.unwrap_or_else(|e| {
            panic!("Tool `{name}` returned Err instead of scoped ToolOutput for acct-alpha: {e:?}")
        });
        assert!(
            !alpha_out.text.contains(SENTINEL),
            "Chat tool `{name}` leaked acct-beta's data into acct-alpha output: {}",
            alpha_out.text
        );
        assert!(
            !alpha_out
                .email_refs
                .iter()
                .any(|id| id == "email-beta-1" || id == "email-beta-2"),
            "Chat tool `{name}` leaked acct-beta's email_id in email_refs"
        );
        assert!(
            !alpha_out.draft_refs.iter().any(|id| id == "draft-beta-1"),
            "Chat tool `{name}` leaked acct-beta's draft_id in draft_refs"
        );
        assert!(
            !alpha_out.attachment_refs.iter().any(|id| id.contains("att-beta-1")),
            "Chat tool `{name}` leaked acct-beta's attachment_id in attachment_refs"
        );
    }
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Strip ONLY items annotated with `#[cfg(test)]` (e.g. `#[cfg(test)] fn helper() { ... }`
/// or `#[cfg(test)] mod tests { ... }`), preserving all production code that follows an
/// inline `#[cfg(test)]` helper and keeping line count identical so line numbers remain exact.
fn strip_cfg_test_items(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        // Check if a `#[cfg(test)]` attribute starts here (outside comments/strings).
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i + 1 < len && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i] == b'"' {
            let start = i;
            i = skip_string(bytes, i);
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i..].starts_with(b"#[cfg(test)]") {
            let attr_start = i;
            i += "#[cfg(test)]".len();
            // Skip following attributes, whitespace, comments, and item signature until `{` or `;`.
            let mut brace_depth = 0usize;
            let mut saw_brace = false;
            while i < len {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
                    while i < len && bytes[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    i += 2;
                    let mut depth = 1usize;
                    while i + 1 < len && depth > 0 {
                        if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                            depth += 1;
                            i += 2;
                        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                            depth -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                    continue;
                }
                if bytes[i] == b'"' {
                    i = skip_string(bytes, i);
                    continue;
                }
                if bytes[i] == b'r' && i + 1 < len && (bytes[i + 1] == b'"' || bytes[i + 1] == b'#') {
                    if let Some(next_i) = try_skip_raw_string(bytes, i) {
                        i = next_i;
                        continue;
                    }
                }
                if bytes[i] == b'\'' {
                    // Character literal vs lifetime: skip char literal `'x'` or `'\n'`.
                    if let Some(next_i) = try_skip_char_literal(bytes, i) {
                        i = next_i;
                        continue;
                    }
                }
                if bytes[i] == b'{' {
                    brace_depth += 1;
                    saw_brace = true;
                    i += 1;
                } else if bytes[i] == b'}' {
                    brace_depth = brace_depth.saturating_sub(1);
                    i += 1;
                    if saw_brace && brace_depth == 0 {
                        break;
                    }
                } else if bytes[i] == b';' && !saw_brace {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            // Replace skipped item with matching newlines so line numbers stay accurate.
            for &b in &bytes[attr_start..i] {
                if b == b'\n' {
                    out.push('\n');
                }
            }
            continue;
        }
        // Safe ASCII/UTF-8 advance
        let ch = src[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn skip_string(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'"' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn try_skip_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut hashes = 0usize;
    while i < bytes.len() && bytes[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'"' {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut k = 0usize;
            while k < hashes && i + 1 + k < bytes.len() && bytes[i + 1 + k] == b'#' {
                k += 1;
            }
            if k == hashes {
                return Some(i + 1 + hashes);
            }
        }
        i += 1;
    }
    Some(bytes.len())
}

fn try_skip_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    if start + 2 >= bytes.len() {
        return None;
    }
    if bytes[start + 1] == b'\\' {
        // Escaped char literal like `'\''` or `'\n'` or `'\x7f'`
        let mut j = start + 3;
        while j < bytes.len() && j <= start + 8 {
            if bytes[j] == b'\'' {
                return Some(j + 1);
            }
            j += 1;
        }
        None
    } else if bytes[start + 2] == b'\'' {
        Some(start + 3)
    } else {
        None
    }
}

#[test]
fn strip_cfg_test_items_preserves_production_code_after_inline_test_helpers() {
    let sample = r#"
fn before() {}

#[cfg(test)]
fn inline_helper() {
    let fake = reqwest::Client::new();
    let _ = fake;
}

fn production_after_helper() {
    let real_prod = "STILL_HERE";
    let _ = real_prod;
}

#[cfg(test)]
mod tests {
    fn test_only() {
        let gone = "GONE_TEST";
        let _ = gone;
    }
}
"#;
    let stripped = strip_cfg_test_items(sample);
    assert!(stripped.contains("fn before()"), "{stripped}");
    assert!(
        stripped.contains("STILL_HERE"),
        "Production code after inline #[cfg(test)] helper was lost!"
    );
    assert!(
        !stripped.contains("Client::new()"),
        "Inline #[cfg(test)] helper was not stripped!"
    );
    assert!(!stripped.contains("GONE_TEST"), "mod tests was not stripped!");
    assert_eq!(
        sample.lines().count(),
        stripped.lines().count(),
        "Line numbers must be preserved"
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

/// Strip comments from Rust code (preserving newlines) so guard checks never match
/// comments or docstrings.
fn strip_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i + 1 < len && depth > 0 {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b'"' {
            let start = i;
            i = skip_string(bytes, i);
            out.push_str(&src[start..i]);
            continue;
        }
        if bytes[i] == b'r' && i + 1 < len && (bytes[i + 1] == b'"' || bytes[i + 1] == b'#') {
            if let Some(next_i) = try_skip_raw_string(bytes, i) {
                out.push_str(&src[i..next_i]);
                i = next_i;
                continue;
            }
        }
        let ch = src[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// True when `code` (already comment-stripped) actually calls a prompt_guard helper
/// (`frame_untrusted_email(...)`, `neutralize_untrusted_delimiters(...)`, or an alias
/// imported via `neutralize_untrusted_delimiters as guard`).
fn has_prompt_guard_call(code: &str, module_aliases_guard: bool) -> bool {
    code.contains("frame_untrusted_email(")
        || code.contains("neutralize_untrusted_delimiters(")
        || (module_aliases_guard && code.contains("guard("))
}

/// Extract production `fn` items whose name contains `prompt` and whose body embeds
/// untrusted email fields without calling a prompt-guard helper inside that function.
fn find_unguarded_email_prompt_fns(prod_no_comments: &str) -> Vec<String> {
    let module_aliases_guard = prod_no_comments.contains("neutralize_untrusted_delimiters as guard");
    let bytes = prod_no_comments.as_bytes();
    let len = bytes.len();
    let mut offenders = Vec::new();
    let mut i = 0;

    while i < len {
        // Look for `\bfn <ident>` (byte-level check is safe across multi-byte UTF-8)
        if bytes[i..].starts_with(b"fn ") && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let name_start = i + 3;
            let mut name_end = name_start;
            while name_end < len && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_') {
                name_end += 1;
            }
            let fn_name = &prod_no_comments[name_start..name_end];
            // Find opening `{` of the function body (skipping trait method signatures ending in `;`).
            let mut j = name_end;
            let mut body_start = None;
            while j < len {
                if bytes[j] == b'"' {
                    j = skip_string(bytes, j);
                    continue;
                }
                if bytes[j] == b'{' {
                    body_start = Some(j);
                    break;
                }
                if bytes[j] == b';' {
                    break;
                }
                j += 1;
            }
            if let Some(open) = body_start {
                let mut depth = 0usize;
                let mut k = open;
                while k < len {
                    if bytes[k] == b'"' {
                        k = skip_string(bytes, k);
                        continue;
                    }
                    if bytes[k] == b'r' && k + 1 < len && (bytes[k + 1] == b'"' || bytes[k + 1] == b'#') {
                        if let Some(next_k) = try_skip_raw_string(bytes, k) {
                            k = next_k;
                            continue;
                        }
                    }
                    if bytes[k] == b'\'' {
                        if let Some(next_k) = try_skip_char_literal(bytes, k) {
                            k = next_k;
                            continue;
                        }
                    }
                    if bytes[k] == b'{' {
                        depth += 1;
                    } else if bytes[k] == b'}' {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            let body = &prod_no_comments[open..=k];
                            let embeds_email = (body.contains(".subject")
                                && (body.contains(".snippet") || body.contains(".body") || body.contains(".sender")))
                                || (body.contains("email.subject") && body.contains("email.sender"));
                            if fn_name.contains("prompt")
                                && embeds_email
                                && !has_prompt_guard_call(body, module_aliases_guard)
                            {
                                offenders.push(fn_name.to_string());
                            }
                            i = k + 1;
                            break;
                        }
                    }
                    k += 1;
                }
                if depth > 0 {
                    i = k;
                }
                continue;
            }
        }
        i += 1;
    }

    offenders
}

#[test]
fn unguarded_second_prompt_fn_in_already_guarded_module_is_caught() {
    let synthetic = r#"
        fn build_safe_prompt(email: &Email) -> String {
            frame_untrusted_email(&format!("{} {}", email.subject, email.sender))
        }
        fn build_leaked_prompt(email: &Email) -> String {
            format!("Subject: {} From: {} Snippet: {}", email.subject, email.sender, email.snippet)
        }
    "#;
    let offenders = find_unguarded_email_prompt_fns(&strip_comments(synthetic));
    assert_eq!(offenders, vec!["build_leaked_prompt".to_string()]);
}

#[test]
fn every_email_prompt_builder_uses_prompt_guard() {
    let services_root = manifest_dir().join("src/services");
    let mut files = Vec::new();
    collect_rs_files(&services_root, &mut files);

    // Mandatory baseline: every known mail-derived prompt builder (including standalone
    // prompt modules that do not invoke the LLM client directly in the same file).
    // If any of these is renamed or moved, this test fails loudly instead of silently skipping it.
    let mandatory_modules: HashSet<&str> = HashSet::from([
        "agent_search/mod.rs",
        "chat/open_document.rs",
        "chat/open_draft.rs",
        "chat/research/prompts.rs",
        "chat/retrieval.rs",
        "chat/turn.rs",
        "classification.rs",
        "emails/drafts.rs",
        "lenses/extractor.rs",
        "memory/extractor.rs",
        "memory/header.rs",
        "tasks/extractor.rs",
        "translation.rs",
    ]);

    for required in &mandatory_modules {
        assert!(
            services_root.join(required).is_file(),
            "Mandatory prompt-guard module `{required}` was moved or deleted; update the guard list"
        );
    }

    // Explicitly documented non-email prompt builders (e.g. query planners that only see
    // the user's own search query, not untrusted email content).
    let non_email_prompt_allowlist: HashSet<&str> = HashSet::from([
        "chat/research/mod.rs", // delegates all email/note prompt assembly to chat/research/prompts.rs
        "chat/tools/generate_email_draft.rs", // delegates prompt assembly to services/emails/drafts.rs
        "chat/shortcuts/planner.rs",
        "chat/routing.rs",
        "chat/turn_planner.rs",
        "forms/filler.rs", // fills user-supplied forms from user profile/local doc, not inbox emails
        "search.rs",       // LLM call (search_parse_query) only sees the user's own search query, not emails
    ]);

    let mut checked_modules = HashSet::new();
    let mut module_offenders = Vec::new();
    let mut fn_offenders = Vec::new();

    for file in files {
        let rel = file
            .strip_prefix(&services_root)
            .expect("strip_prefix")
            .to_string_lossy()
            .replace('\\', "/");
        if non_email_prompt_allowlist.contains(rel.as_str()) {
            continue;
        }
        let content = std::fs::read_to_string(&file).expect("read rs");
        let prod = strip_comments(&strip_cfg_test_items(&content));

        let is_mandatory = mandatory_modules.contains(rel.as_str());
        let builds_llm_prompt = prod.contains(".complete(")
            || prod.contains("::complete(")
            || prod.contains(".complete_with_prefix")
            || prod.contains("::complete_with_prefix")
            || prod.contains(".chat(")
            || prod.contains("::chat(")
            || prod.contains(".chat_with_tools(")
            || prod.contains("::chat_with_tools(")
            || prod.contains("ChatMessage::user(")
            || prod.contains("ChatMessage {")
            || prod.contains("AiMessage {")
            || prod.contains("prompts::render(");
        let embeds_email_fields = (prod.contains(".subject")
            && (prod.contains(".snippet") || prod.contains(".body") || prod.contains(".sender")))
            || (prod.contains("email.subject") && prod.contains("email.sender"));

        if is_mandatory || (builds_llm_prompt && embeds_email_fields) {
            checked_modules.insert(rel.clone());
            let aliases_guard = prod.contains("neutralize_untrusted_delimiters as guard");
            if !has_prompt_guard_call(&prod, aliases_guard) {
                module_offenders.push(rel.clone());
            }
            for fn_name in find_unguarded_email_prompt_fns(&prod) {
                fn_offenders.push(format!("{rel}::{fn_name}"));
            }
        }
    }

    assert!(
        checked_modules.len() >= mandatory_modules.len(),
        "Prompt-guard check covered only {} modules, expected at least {}",
        checked_modules.len(),
        mandatory_modules.len()
    );
    assert!(
        module_offenders.is_empty(),
        "Email prompt builders missing prompt_guard calls: {module_offenders:?}"
    );
    assert!(
        fn_offenders.is_empty(),
        "Email prompt functions embedding email fields without calling prompt_guard: {fn_offenders:?}"
    );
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
        let prod = strip_cfg_test_items(&content);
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

#[test]
fn fts_delete_triggers_use_rowid_not_unindexed_full_scan() {
    let db = Database::new_for_testing().expect("test db");
    let conn = db.reader();

    for trigger_name in ["emails_fts_delete", "memory_facts_fts_delete"] {
        let trigger_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = ?1",
                [trigger_name],
                |row| row.get(0),
            )
            .unwrap_or_else(|e| panic!("Trigger `{trigger_name}` missing from schema: {e}"));
        assert!(
            trigger_sql.to_lowercase().contains("rowid"),
            "Trigger `{trigger_name}` must delete by rowid (O(log N)), not an UNINDEXED column (O(N^2)): {trigger_sql}"
        );
    }
}
