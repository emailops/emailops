//! Hostile Provider & Real-World Edge-Case Corpus contract tests.
//!
//! Each fixture under `tests/fixtures/hostile_corpus/` encodes a synthetic,
//! privacy-safe reproduction of a real provider quirk, malformed wire payload,
//! or security boundary incident across IMAP, Gmail, Calendar/ICS, Drafts,
//! Prompt Guard, and OpenAI-compatible servers.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use emailops_lib::ai::openrouter::OpenRouterClient;
use emailops_lib::ai::prompt_guard::{frame_untrusted_email, neutralize_known_control_tokens, untrusted_email_inner};
use emailops_lib::ai::provider::{AIProvider, AiMessage};
use emailops_lib::models::DraftAttachmentInput;
use emailops_lib::services::ai_server::{
    plan_server_settings_with_previous, EmbeddingSource, KeyChange, ServerSettingsInput,
};
use emailops_lib::services::calendar::ics::parse_vcalendar;
use emailops_lib::services::calendar::import::{plan_ics_import, ImportItemStatus};
use emailops_lib::services::emails::check_webview_draft_attachments;
use emailops_lib::sync::calendar_provider::CalendarKind;
use emailops_lib::sync::gmail::{decode_base64_url_bytes, GmailClient};
use emailops_lib::sync::ics_feed_calendar::expand_events;
use emailops_lib::sync::imap::{check_smtp_options, ImapCredentials, SmtpSecurity};
use emailops_lib::sync::imap_search::{message_id_search_key, parse_flags_response, parse_uid_validity};
use emailops_lib::sync::provider::{EmailBody, EmailProvider};
use serde::Deserialize;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
    // Verify ChatML, Llama 3, and Gemma 4 turn/channel markers are all neutralized.
    for token in ["<|im_start|>", "<|eot_id|>", "<|turn>", "<|channel>"] {
        assert!(
            !cleaned.contains(token),
            "Known LLM control token `{token}` survived neutralization: {cleaned}"
        );
    }
}

#[test]
fn hostile_openai_compatible_server_origin_switch_never_leaks_previous_api_key() {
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
    assert_eq!(plan.key, KeyChange::Clear);

    let undisclosed = ServerSettingsInput {
        disclosure_accepted_host: None,
        ..input.clone()
    };
    assert!(plan_server_settings_with_previous(&undisclosed, Some("old-host.example"), None, true).is_err());

    let cleartext_remote = ServerSettingsInput {
        base_url: "http://remote.example/v1".to_string(),
        disclosure_accepted_host: Some("remote.example".to_string()),
        ..input
    };
    assert!(plan_server_settings_with_previous(&cleartext_remote, Some("remote.example"), None, true).is_err());
}

#[derive(Deserialize)]
struct HostileImapWireCases {
    hostile_message_ids_must_reject: Vec<String>,
    valid_message_ids_must_quote: Vec<String>,
    flags_wire_response: String,
    uidvalidity_wire_response: String,
}

#[test]
fn hostile_imap_wire_message_ids_flags_and_smtp_auth() {
    let raw = std::fs::read_to_string(corpus_path("imap/hostile_wire_cases.json")).expect("read hostile imap fixture");
    let cases: HostileImapWireCases = serde_json::from_str(&raw).expect("parse imap fixture");

    for bad_mid in &cases.hostile_message_ids_must_reject {
        assert!(
            message_id_search_key(bad_mid).is_none(),
            "Hostile Message-ID `{bad_mid:?}` must be rejected before IMAP SEARCH"
        );
    }
    for ok_mid in &cases.valid_message_ids_must_quote {
        let quoted = message_id_search_key(ok_mid)
            .unwrap_or_else(|| panic!("Valid Message-ID `{ok_mid}` should produce a quoted IMAP SEARCH key"));
        assert!(
            quoted.contains("HEADER Message-ID \""),
            "Expected quoted SEARCH key, got: {quoted}"
        );
    }

    let parsed_flags = parse_flags_response(cases.flags_wire_response.as_bytes());
    assert_eq!(
        parsed_flags.len(),
        2,
        "Malformed wire line must not abort valid FETCH flag rows"
    );
    assert!(
        parsed_flags[0].1.seen,
        "UID 101 must parse \\Seen despite unknown flags and trailing garbage"
    );
    assert!(parsed_flags[1].1.flagged, "UID 102 must parse \\Flagged");

    assert_eq!(
        parse_uid_validity(cases.uidvalidity_wire_response.as_bytes()),
        Some(429_496_729)
    );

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
    assert!(check_smtp_options(&creds).is_err());

    creds.smtp_auth = false;
    assert!(check_smtp_options(&creds).is_ok());

    creds.smtp_security = SmtpSecurity::StartTls;
    creds.smtp_port = 587;
    creds.smtp_auth = true;
    assert!(check_smtp_options(&creds).is_ok());
}

#[derive(Deserialize)]
struct GmailHalfTypedDraft {
    from: String,
    to: Vec<String>,
    subject: String,
    body: String,
}

#[tokio::test]
async fn hostile_gmail_draft_drops_half_typed_recipient_over_wire() {
    let raw =
        std::fs::read_to_string(corpus_path("gmail/half_typed_draft_recipients.json")).expect("read gmail fixture");
    let spec: GmailHalfTypedDraft = serde_json::from_str(&raw).expect("parse gmail fixture");

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/users/me/drafts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "draft-ok-1" })))
        .mount(&server)
        .await;

    let client = GmailClient::new("test-token".into(), None, None, None).with_base_url(server.uri());
    let draft_id = client
        .create_draft(
            &spec.from,
            &spec.to,
            &[],
            &[],
            &spec.subject,
            &EmailBody::plain(spec.body.clone()),
            &[],
            None,
        )
        .await
        .expect("draft with half-typed address should still push valid recipients");
    assert_eq!(draft_id, "draft-ok-1");

    let reqs = server.received_requests().await.expect("received requests");
    assert_eq!(reqs.len(), 1);
    let body_json: serde_json::Value = serde_json::from_slice(&reqs[0].body).expect("draft json");
    let raw_b64 = body_json["message"]["raw"].as_str().expect("message.raw");
    let mime = String::from_utf8(decode_base64_url_bytes(raw_b64).expect("decode raw")).expect("utf8");
    assert!(
        mime.contains("valid@example.test"),
        "Valid recipient missing from MIME:\n{mime}"
    );
    assert!(
        !mime.contains("ana@exam"),
        "Half-typed recipient leaked into Gmail draft MIME:\n{mime}"
    );
}

#[tokio::test]
async fn hostile_openai_compatible_minimal_models_and_refused_temperature_retry() {
    let models_body =
        std::fs::read_to_string(corpus_path("ai/lm_studio_models_response.json")).expect("read models fixture");
    let server = MockServer::start().await;
    // LM Studio / vLLM `/v1/models` entries carry only `id` (no `name` or `pricing`).
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(models_body, "application/json"))
        .mount(&server)
        .await;

    // First call refuses `temperature` (HTTP 400, Anthropic-style); retry without it succeeds.
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": { "message": "Unsupported parameter: temperature is not supported for this model" }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{ "message": { "role": "assistant", "content": "ok-after-retry" } }]
        })))
        .mount(&server)
        .await;

    let base_v1 = format!("{}/v1", server.uri());
    let client =
        OpenRouterClient::openai_compatible(&base_v1, String::new(), "local-test-model-a".to_string(), String::new());
    let models = client
        .list_models()
        .await
        .expect("minimal /v1/models payload must parse");
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert!(ids.contains(&"local-test-model-a"), "Missing expected model: {ids:?}");
    assert!(ids.contains(&"local-test-model-b"), "Missing expected model: {ids:?}");

    let opts = emailops_lib::ai::provider::CompletionOptions {
        temperature: Some(0.3),
        ..Default::default()
    };
    let completion = client
        .complete("hello", opts)
        .await
        .expect("server refusing temperature must be retried without temperature");
    assert_eq!(completion.text, "ok-after-retry");
}

#[tokio::test]
async fn hostile_openai_compatible_sse_huge_tool_index_does_not_oom() {
    let sse_body =
        std::fs::read_to_string(corpus_path("ai/hostile_sse_oob_index.txt")).expect("read hostile sse fixture");
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sse_body, "text/event-stream"))
        .mount(&server)
        .await;

    let client = OpenRouterClient::openai_compatible(
        &format!("{}/v1", server.uri()),
        String::new(),
        "local-test-model-a".to_string(),
        String::new(),
    );
    let res = client
        .chat_stream_with_tools(
            vec![AiMessage {
                role: "user".to_string(),
                content: "hi".to_string(),
                tool_calls: None,
            }],
            vec![json!({"type":"function","function":{"name":"search_emails","parameters":{"type":"object"}}})],
            Box::new(|_| true),
        )
        .await;
    // Must never panic or OOM; either rejects the hostile slot cleanly or ignores it safely.
    if let Ok(stream_res) = res {
        let n_calls = stream_res.message.tool_calls.as_ref().map_or(0, Vec::len);
        assert!(n_calls <= 64, "Unbounded tool_calls allocation: {n_calls}");
    }
}
