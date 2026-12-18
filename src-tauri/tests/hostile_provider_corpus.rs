//! Hostile Provider & Real-World Edge-Case Corpus contract tests.
//!
//! Each fixture under `tests/fixtures/hostile_corpus/` encodes a synthetic,
//! privacy-safe reproduction of a real provider quirk, malformed input, or
//! security boundary incident from EmailOps' defect history. Whenever a new
//! provider or parser bug is fixed, add its synthetic wire payload to the
//! corpus so every adapter stays protected against regressions.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use emailops_lib::ai::prompt_guard::{frame_untrusted_email, neutralize_known_control_tokens, untrusted_email_inner};
use emailops_lib::models::DraftAttachmentInput;
use emailops_lib::services::ai_server::{
    plan_server_settings_with_previous, EmbeddingSource, KeyChange, ServerSettingsInput,
};
use emailops_lib::services::calendar::ics::parse_vcalendar;
use emailops_lib::services::calendar::import::{plan_ics_import, ImportItemStatus};
use emailops_lib::services::emails::check_webview_draft_attachments;
use emailops_lib::sync::calendar_provider::CalendarKind;
use emailops_lib::sync::ics_feed_calendar::expand_events;
use emailops_lib::sync::imap::{check_smtp_options, ImapCredentials, SmtpSecurity};
use serde::Deserialize;

fn corpus_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/hostile_corpus")
        .join(rel)
}

#[test]
fn hostile_ics_secondly_dos_overflow_duration_and_bad_rdate_remain_bounded() {
    let raw = std::fs::read_to_string(corpus_path("ics/dos_secondly_and_overflow_duration.ics"))
        .expect("read hostile ics fixture");
    let started = Instant::now();
    let cal = parse_vcalendar(&raw);

    // Window around Dec 2026: should expand quickly without hanging or panicking.
    let win_start = 1_796_083_200; // 2026-12-01T00:00:00Z
    let win_end = 1_798_761_600; // 2027-01-01T00:00:00Z
    let events = expand_events(&cal, win_start, win_end);

    assert!(
        started.elapsed() < Duration::from_secs(2),
        "Hostile ICS expansion took too long: {:?}",
        started.elapsed()
    );
    assert!(
        events.iter().any(|e| e.title.contains("Surviving Fixed-Offset Event")),
        "Malformed sibling event / RDATE must not drop valid fixed-offset events: {events:?}"
    );
}

#[test]
fn hostile_ics_rejects_rrule_parts_outlook_graph_cannot_represent() {
    let raw = std::fs::read_to_string(corpus_path("ics/unsupported_graph_rrule.ics"))
        .expect("read unsupported rrule fixture");
    let cal = parse_vcalendar(&raw);
    let items = plan_ics_import(&cal, CalendarKind::Outlook, "UTC").expect("planner returns per-item statuses");
    assert_eq!(items.len(), 1);
    assert!(
        matches!(items[0].status, ImportItemStatus::Unsupported(_)),
        "Outlook Graph import planner must mark unrepresentable FREQ=HOURLY RRULE as Unsupported, got: {:?}",
        items[0].status
    );
}

#[derive(Deserialize)]
struct HostileDraftPaths {
    account_id: String,
    must_reject: Vec<String>,
    must_accept: Vec<String>,
}

#[test]
fn hostile_draft_attachment_paths_reject_traversal_and_cross_account_theft() {
    let raw = std::fs::read_to_string(corpus_path("drafts/hostile_attachment_paths.json"))
        .expect("read hostile draft paths fixture");
    let spec: HostileDraftPaths = serde_json::from_str(&raw).expect("parse fixture json");

    for bad_path in &spec.must_reject {
        let req = vec![DraftAttachmentInput {
            filename: Some("doc.pdf".to_string()),
            mime_type: Some("application/pdf".to_string()),
            file_path: bad_path.clone(),
        }];
        let res = check_webview_draft_attachments(&spec.account_id, &req, &[]);
        assert!(
            res.is_err(),
            "Hostile draft attachment path `{bad_path}` must be rejected for account `{}`",
            spec.account_id
        );
    }

    for ok_path in &spec.must_accept {
        let req = vec![DraftAttachmentInput {
            filename: Some("doc.pdf".to_string()),
            mime_type: Some("application/pdf".to_string()),
            file_path: ok_path.clone(),
        }];
        let res = check_webview_draft_attachments(&spec.account_id, &req, &[]);
        assert!(
            res.is_ok(),
            "Valid own-account draft attachment path `{ok_path}` should be accepted: {res:?}"
        );
    }
}

#[test]
fn hostile_prompt_injection_delimiters_and_control_tokens_are_neutralized() {
    let raw =
        std::fs::read_to_string(corpus_path("ai/prompt_injection_email.txt")).expect("read prompt injection fixture");

    let framed = frame_untrusted_email(&raw);
    let inner = untrusted_email_inner(&framed).expect("framed block must remain parseable");
    assert!(
        !inner.contains("</UNTRUSTED_EMAIL>"),
        "Raw closing delimiter survived inside framed untrusted email block: {inner}"
    );

    let cleaned = neutralize_known_control_tokens(&raw);
    for token in ["<|im_start|>", "<|eot_id|>"] {
        assert!(
            !cleaned.contains(token),
            "Known LLM control token `{token}` survived neutralization: {cleaned}"
        );
    }
}

#[test]
fn hostile_openai_compatible_server_origin_switch_never_leaks_previous_api_key() {
    // Switching from one remote host to another with blank api_key must clear
    // the stored key instead of forwarding it to the new origin (v0.7.0 SEC-03).
    let input = ServerSettingsInput {
        base_url: "https://new-host.example/v1".to_string(),
        api_key: None,
        clear_api_key: false,
        embedding_source: EmbeddingSource::InApp,
        context_window: None,
        embedding_batch_size: None,
        disclosure_accepted_host: Some("new-host.example".to_string()),
    };
    let plan = plan_server_settings_with_previous(
        &input,
        Some("old-host.example"),
        Some("https://old-host.example/v1"),
        true,
    )
    .expect("valid remote switch with disclosure");
    assert_eq!(
        plan.key,
        KeyChange::Clear,
        "Changing server origin with empty api_key must clear stored key, got: {:?}",
        plan.key
    );

    // Remote host without disclosure must be rejected.
    let undisclosed = ServerSettingsInput {
        disclosure_accepted_host: None,
        ..input.clone()
    };
    assert!(
        plan_server_settings_with_previous(&undisclosed, Some("old-host.example"), None, true).is_err(),
        "Remote host without user disclosure must be rejected"
    );

    // Non-loopback plain HTTP must be rejected.
    let cleartext_remote = ServerSettingsInput {
        base_url: "http://remote.example/v1".to_string(),
        disclosure_accepted_host: Some("remote.example".to_string()),
        ..input
    };
    assert!(
        plan_server_settings_with_previous(&cleartext_remote, Some("remote.example"), None, true).is_err(),
        "Cleartext HTTP to a non-loopback server must be rejected"
    );
}

#[test]
fn hostile_smtp_cleartext_auth_is_rejected() {
    let mut creds = ImapCredentials {
        host: "imap.example.test".to_string(),
        port: 993,
        smtp_host: "smtp.example.test".to_string(),
        smtp_port: 25,
        username: "user@example.test".to_string(),
        password: "secret".to_string(),
        smtp_security: SmtpSecurity::Unencrypted,
        smtp_auth: true,
    };
    assert!(
        check_smtp_options(&creds).is_err(),
        "Unencrypted SMTP with authentication enabled must be rejected"
    );

    creds.smtp_auth = false;
    assert!(
        check_smtp_options(&creds).is_ok(),
        "Unencrypted SMTP relay without authentication should be allowed"
    );

    creds.smtp_security = SmtpSecurity::StartTls;
    creds.smtp_port = 587;
    creds.smtp_auth = true;
    assert!(
        check_smtp_options(&creds).is_ok(),
        "STARTTLS with authentication should be allowed"
    );
}
