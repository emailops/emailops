//! Pure parsing for OpenRouter's streamed chat completions: the SSE line
//! splitter, the per-line event parser, the accumulator that turns deltas
//! into one assistant message, and the wire form of a conversation. No I/O;
//! `openrouter.rs` owns the HTTP side.

use serde::{Deserialize, Serialize};

use crate::ai::openrouter::UsageInfo;
use crate::ai::provider::{AiMessage, AiToolCall, AiToolCallFunction};
use crate::models::error::{AppError, Result};

// ── Request side ─────────────────────────────────────────────────────────────

/// One message of a chat-completions request.
#[derive(Debug, Serialize, PartialEq)]
pub(super) struct WireMessage {
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<WireToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl WireMessage {
    /// Every message the client sends is built here, so this is where turn
    /// markers in the content are broken: the server renders the chat
    /// template around it.
    pub fn text(role: &str, content: &str) -> Self {
        Self {
            role: role.to_string(),
            content: crate::ai::prompt_guard::neutralize_known_control_tokens(content).into_owned(),
            tool_calls: None,
            tool_call_id: None,
        }
    }
}

#[derive(Debug, Serialize, PartialEq)]
pub(super) struct WireToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub function: WireFunction,
}

#[derive(Debug, Serialize, PartialEq)]
pub(super) struct WireFunction {
    pub name: String,
    /// JSON-encoded arguments: the chat-completions format carries them as a
    /// string, not an object.
    pub arguments: String,
}

/// Synthetic tool-call id for the `index`-th call in message `position`.
///
/// Mistral (including Scaleway and vLLM with Mistral templates) strictly
/// validates `^[a-zA-Z0-9]{9}$` — exact length 9, ASCII alphanumeric, no
/// underscores. Every other OpenAI-compatible provider accepts 9-char
/// alphanumeric ids too, so generating them in this form works everywhere
/// (including for preseeded/shortcut and salvaged tool calls that never
/// carried a server-issued id).
fn synthetic_tool_call_id(position: usize, index: usize) -> String {
    format!("c{:05x}{:03x}", position & 0xf_ffff, index & 0xfff)
}

/// The conversation in chat-completions form.
///
/// `AiMessage` carries no tool-call ids, and the format requires each `tool`
/// result to name the call it answers. Ids are therefore assigned here, by
/// position (9-char alphanumeric via [`synthetic_tool_call_id`]), and each
/// `tool` message takes the oldest unanswered one. A `tool` message with no
/// call left to answer is sent as a `user` message, which every model accepts.
pub(super) fn wire_messages(messages: &[AiMessage]) -> Vec<WireMessage> {
    let guard = crate::ai::prompt_guard::known_control_token_guard();
    // Ids of the latest assistant turn's calls that no result has answered.
    let mut unanswered: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    messages
        .iter()
        .enumerate()
        .map(|(position, message)| {
            if message.role == "tool" {
                return match unanswered.pop_front() {
                    Some(id) => WireMessage {
                        tool_call_id: Some(id),
                        ..WireMessage::text("tool", &message.content)
                    },
                    None => WireMessage::text("user", &message.content),
                };
            }
            if message.role == "assistant" {
                unanswered.clear();
            }
            let calls: Vec<WireToolCall> = message
                .tool_calls
                .iter()
                .flatten()
                .enumerate()
                .map(|(n, call)| WireToolCall {
                    id: synthetic_tool_call_id(position, n),
                    kind: "function",
                    // Rendered into the prompt like the content is.
                    function: WireFunction {
                        name: guard.neutralize(&call.function.name).into_owned(),
                        arguments: guard.neutralize_json(&call.function.arguments).to_string(),
                    },
                })
                .collect();
            unanswered.extend(calls.iter().map(|call| call.id.clone()));
            WireMessage {
                tool_calls: (!calls.is_empty()).then_some(calls),
                ..WireMessage::text(&message.role, &message.content)
            }
        })
        .collect()
}

// ── Response side ────────────────────────────────────────────────────────────

/// Splits an SSE byte stream into lines. Network chunks can end mid-line (and
/// mid-character), so bytes are only decoded once a whole line has arrived.
#[derive(Debug, Default)]
pub(super) struct SseLines {
    buf: Vec<u8>,
}

impl SseLines {
    /// Add `bytes`; return every line they complete, without its line ending.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        self.buf.extend_from_slice(bytes);
        let mut lines = Vec::new();
        while let Some(idx) = self.buf.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=idx).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            lines.push(line);
        }
        lines
    }

    /// The unterminated last line, if the stream ended in one.
    pub fn finish(&mut self) -> Option<Vec<u8>> {
        let rest = std::mem::take(&mut self.buf);
        (!rest.iter().all(u8::is_ascii_whitespace)).then_some(rest)
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<UsageInfo>,
    #[serde(default)]
    error: Option<StreamError>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: Delta,
    #[serde(default)]
    finish_reason: Option<String>,
}

/// The part of a delta EmailOps reads. Reasoning (`reasoning`,
/// `reasoning_details`) is deliberately not a field: it is never shown and
/// never added to the answer.
#[derive(Debug, Default, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct ToolCallDelta {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    function: Option<FunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct FunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamError {
    #[serde(default)]
    message: String,
    /// A number or a string, depending on the upstream provider.
    #[serde(default)]
    code: serde_json::Value,
}

#[derive(Debug)]
pub(super) enum SseEvent {
    Chunk(StreamChunk),
    /// `data: [DONE]`: the reply is complete.
    Done,
}

/// Parse one SSE line. `Ok(None)` for anything that carries no event: a blank
/// line, a `:` comment (OpenRouter's keep-alive), a non-`data` field, or a
/// malformed payload (logged, the stream goes on). `Err` for an `error` object,
/// which OpenRouter sends mid-stream with HTTP 200 already committed; `server`
/// names who sent it.
pub(super) fn parse_sse_line(line: &[u8], server: &str) -> Result<Option<SseEvent>> {
    let text = String::from_utf8_lossy(line);
    let Some(payload) = text.strip_prefix("data:").map(str::trim) else {
        return Ok(None);
    };
    if payload.is_empty() {
        return Ok(None);
    }
    if payload == "[DONE]" {
        return Ok(Some(SseEvent::Done));
    }
    let chunk: StreamChunk = match serde_json::from_str(payload) {
        Ok(chunk) => chunk,
        Err(e) => {
            // Unusual but not necessarily fatal: a stream that loses its end
            // this way is still caught as cut off. Only the error's kind and
            // position are logged: serde's message quotes the payload.
            crate::services::logger::log(
                "debug",
                "ai",
                format!(
                    "openrouter stream: skipping malformed chunk ({} bytes, {:?} error at column {})",
                    payload.len(),
                    e.classify(),
                    e.column()
                ),
            );
            return Ok(None);
        }
    };
    if let Some(error) = &chunk.error {
        return Err(stream_error(error, server));
    }
    Ok(Some(SseEvent::Chunk(chunk)))
}

/// The error for an `error` object in the stream. Its message is the server's
/// text, so it is shortened the way a failed response's body is (DASA 1.8.1).
fn stream_error(error: &StreamError, server: &str) -> AppError {
    let code = match &error.code {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(code) => format!(" ({code})"),
        other => format!(" ({other})"),
    };
    match super::openrouter::summarize_error_body(&error.message) {
        Some(message) => AppError::AiError(format!("{server} stream error{code}: {message}")),
        None => AppError::AiError(format!("{server} stream error{code}")),
    }
}

/// A tool call being assembled from its fragments.
#[derive(Debug, Default)]
struct PartialToolCall {
    name: String,
    arguments: String,
}

/// What a finished stream amounts to.
#[derive(Debug)]
pub(super) struct StreamOutcome {
    pub content: String,
    pub tool_calls: Vec<AiToolCall>,
    pub usage: Option<UsageInfo>,
    /// The reply stopped at `max_tokens`.
    pub truncated: bool,
}

/// Hard cap on distinct tool-call slots accumulated in one streamed reply.
/// Prevents a malicious/buggy SSE endpoint from forcing unbounded memory growth
/// by sending a huge `index` (e.g. `1_000_000_000`) or thousands of slots.
const MAX_STREAMED_TOOL_CALLS: usize = 64;

/// Builds one assistant message out of a stream's chunks.
#[derive(Debug, Default)]
pub(super) struct StreamAccumulator {
    content: String,
    calls: std::collections::BTreeMap<usize, PartialToolCall>,
    tool_call_limit_exceeded: bool,
    usage: Option<UsageInfo>,
    finish_reason: Option<String>,
}

impl StreamAccumulator {
    /// Take in one chunk; return the prose it added, if any, for the caller to
    /// forward to the user.
    pub fn apply(&mut self, chunk: StreamChunk) -> Option<String> {
        if chunk.usage.is_some() {
            self.usage = chunk.usage;
        }
        let mut prose = String::new();
        for choice in chunk.choices {
            if choice.finish_reason.is_some() {
                self.finish_reason = choice.finish_reason;
            }
            if let Some(content) = choice.delta.content {
                prose.push_str(&content);
            }
            for fragment in choice.delta.tool_calls.into_iter().flatten() {
                self.apply_tool_fragment(fragment);
            }
        }
        self.content.push_str(&prose);
        (!prose.is_empty()).then_some(prose)
    }

    fn apply_tool_fragment(&mut self, fragment: ToolCallDelta) {
        let function = fragment.function.unwrap_or(FunctionDelta {
            name: None,
            arguments: None,
        });
        let name = function.name.filter(|name| !name.is_empty());
        // Without an index, a fragment that names a function starts a call and
        // any other continues the latest one.
        let slot = fragment.index.unwrap_or_else(|| {
            let starts_a_call = name.is_some() || self.calls.is_empty();
            if starts_a_call {
                self.calls.keys().next_back().map_or(0, |last| last.saturating_add(1))
            } else {
                self.calls.keys().next_back().copied().unwrap_or(0)
            }
        });
        if !self.calls.contains_key(&slot) && self.calls.len() >= MAX_STREAMED_TOOL_CALLS {
            self.tool_call_limit_exceeded = true;
            return;
        }
        let call = self.calls.entry(slot).or_default();
        if let Some(name) = name {
            call.name = name;
        }
        if let Some(arguments) = function.arguments {
            call.arguments.push_str(&arguments);
        }
    }

    /// Whether the model said it had finished (a `finish_reason` arrived).
    pub fn finished(&self) -> bool {
        self.finish_reason.is_some()
    }

    /// The prose so far and nothing else: what a cancelled reply keeps.
    pub fn into_partial(self) -> StreamOutcome {
        StreamOutcome {
            content: self.content,
            tool_calls: Vec::new(),
            usage: self.usage,
            truncated: false,
        }
    }

    /// The complete reply. `Err` when a tool call's arguments are not valid
    /// JSON (typically a reply cut off at the output limit).
    pub fn finish(self) -> Result<StreamOutcome> {
        if self.tool_call_limit_exceeded {
            return Err(AppError::AiError(format!(
                "OpenRouter returned more than {MAX_STREAMED_TOOL_CALLS} tool calls in one reply"
            )));
        }
        let truncated = self.finish_reason.as_deref() == Some("length");
        let tool_calls = self
            .calls
            .into_values()
            .map(|call| {
                if call.name.is_empty() {
                    return Err(AppError::AiError(
                        "OpenRouter returned a tool call without a function name".to_string(),
                    ));
                }
                let arguments = if call.arguments.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(&call.arguments).map_err(|e| {
                        AppError::AiError(format!(
                            "OpenRouter returned malformed arguments for the {} tool call: {e}",
                            call.name
                        ))
                    })?
                };
                Ok(AiToolCall {
                    function: AiToolCallFunction {
                        name: call.name,
                        arguments,
                    },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(StreamOutcome {
            content: self.content,
            tool_calls,
            usage: self.usage,
            truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines_of(chunks: &[&[u8]]) -> Vec<String> {
        let mut lines = SseLines::default();
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend(lines.push(chunk));
        }
        out.extend(lines.finish());
        out.into_iter().map(|l| String::from_utf8(l).unwrap()).collect()
    }

    fn chunk(json: &str) -> StreamChunk {
        match parse_sse_line(format!("data: {json}").as_bytes(), "OpenRouter") {
            Ok(Some(SseEvent::Chunk(c))) => c,
            other => panic!("expected a chunk, got {other:?}"),
        }
    }

    /// Feed `chunks` to a fresh accumulator; return it with the prose deltas.
    fn accumulate(chunks: &[&str]) -> (StreamAccumulator, Vec<String>) {
        let mut acc = StreamAccumulator::default();
        let deltas = chunks.iter().filter_map(|c| acc.apply(chunk(c))).collect();
        (acc, deltas)
    }

    // ── SseLines ────────────────────────────────────────────────────────────

    #[test]
    fn a_line_split_across_chunks_is_joined() {
        assert_eq!(
            lines_of(&[b"data: {\"a\"", b":1}\n\ndata: [DONE]\n\n"]),
            vec!["data: {\"a\":1}", "", "data: [DONE]", ""]
        );
    }

    #[test]
    fn a_multibyte_character_split_across_chunks_survives() {
        let line = "data: {\"t\":\"año €\"}\n".as_bytes();
        // Cut inside the two-byte `ñ` and inside the three-byte `€`.
        let cut_a = line.iter().position(|b| *b == 0xC3).unwrap() + 1;
        let cut_b = line.iter().position(|b| *b == 0xE2).unwrap() + 2;
        assert_eq!(
            lines_of(&[&line[..cut_a], &line[cut_a..cut_b], &line[cut_b..]]),
            vec!["data: {\"t\":\"año €\"}"]
        );
    }

    #[test]
    fn crlf_line_endings_are_stripped() {
        assert_eq!(
            lines_of(&[b"data: 1\r\n\r\ndata: 2\r\n"]),
            vec!["data: 1", "", "data: 2"]
        );
    }

    #[test]
    fn a_final_line_without_a_newline_is_still_a_line() {
        assert_eq!(lines_of(&[b"data: 1\ndata: [DONE]"]), vec!["data: 1", "data: [DONE]"]);
    }

    // ── parse_sse_line ──────────────────────────────────────────────────────

    #[test]
    fn lines_without_an_event_are_skipped() {
        for line in [
            "",
            "   ",
            ": OPENROUTER PROCESSING",
            ":",
            "event: message",
            "id: 7",
            "retry: 3000",
            "data: {not json",
            "data:",
        ] {
            assert!(
                matches!(parse_sse_line(line.as_bytes(), "OpenRouter"), Ok(None)),
                "{line:?} must be skipped"
            );
        }
    }

    #[test]
    fn done_is_recognised_with_or_without_the_space() {
        assert!(matches!(
            parse_sse_line(b"data: [DONE]", "OpenRouter"),
            Ok(Some(SseEvent::Done))
        ));
        assert!(matches!(
            parse_sse_line(b"data:[DONE]", "OpenRouter"),
            Ok(Some(SseEvent::Done))
        ));
    }

    #[test]
    fn a_mid_stream_error_object_is_an_error() {
        let line = br#"data: {"id":"gen-1","error":{"code":"server_error","message":"Provider disconnected unexpectedly"},"choices":[{"index":0,"delta":{"content":""},"finish_reason":"error"}]}"#;
        let err = parse_sse_line(line, "OpenRouter").unwrap_err();
        assert!(
            matches!(&err, AppError::AiError(m) if m.contains("Provider disconnected unexpectedly") && m.contains("server_error")),
            "{err}"
        );
    }

    /// A compatible server's error must not be blamed on OpenRouter, and an
    /// error message is a server's text: at most a short one reaches the user.
    #[test]
    fn a_mid_stream_error_names_the_server_and_is_kept_short() {
        let long = "x ".repeat(2_000);
        let line = format!(r#"data: {{"error":{{"code":500,"message":"{long}"}}}}"#);
        let err = parse_sse_line(line.as_bytes(), "The OpenAI-compatible server")
            .unwrap_err()
            .to_string();
        assert!(err.contains("The OpenAI-compatible server"), "{err}");
        assert!(!err.contains("OpenRouter"), "{err}");
        assert!(err.chars().count() < 300, "{err}");
    }

    /// A server that fails inside Python sends the whole traceback: the
    /// frames push the cause, on the last line, past the length limit.
    #[test]
    fn a_mid_stream_traceback_is_reduced_to_its_exception() {
        let message = [
            "Error in generation: Exception: fatal exception in the backend thread: Traceback (most recent call last):",
            "  File \"/opt/server/lib/python3.11/site-packages/engine/model_kit.py\", line 410, in _generate_with_exception_handling",
            "    self._generate()",
            "  File \"/opt/server/lib/python3.11/site-packages/engine/batch_generator.py\", line 806, in prompt_step",
            "    mx.eval([c.state for c in self.prompt_cache])",
            "             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^",
            "RuntimeError: [METAL] Command buffer execution failed: Insufficient Memory",
        ]
        .join("\n");
        let line = format!("data: {}", serde_json::json!({ "error": { "message": message } }));
        let err = parse_sse_line(line.as_bytes(), "The OpenAI-compatible server")
            .unwrap_err()
            .to_string();
        assert!(
            err.ends_with(
                "Error in generation: Exception: fatal exception in the backend thread: \
                 RuntimeError: [METAL] Command buffer execution failed: Insufficient Memory"
            ),
            "{err}"
        );
        assert!(!err.contains("Traceback"), "{err}");
        assert!(!err.contains("/opt/server"), "{err}");
    }

    /// serde's message quotes the offending value, which can be mail text.
    #[test]
    fn a_malformed_chunk_is_logged_without_its_payload() {
        let _seam = crate::services::events::seam_test_lock();
        let logger = crate::services::logger::install_for_testing();
        let parsed = parse_sse_line(br#"data: {"choices":"private words"}"#, "OpenRouter");
        crate::services::logger::install(std::sync::Arc::new(crate::services::logger::NoopLogger));
        assert!(matches!(parsed, Ok(None)));
        let logged: Vec<String> = logger.events().into_iter().map(|e| e.message).collect();
        assert!(!logged.is_empty());
        assert!(logged.iter().all(|m| !m.contains("private words")), "{logged:?}");
    }

    #[test]
    fn a_numeric_error_code_is_reported_too() {
        let err = parse_sse_line(
            br#"data: {"error":{"code":429,"message":"Rate limited"}}"#,
            "OpenRouter",
        )
        .unwrap_err();
        assert!(
            matches!(&err, AppError::AiError(m) if m.contains("Rate limited") && m.contains("429")),
            "{err}"
        );
    }

    // ── StreamAccumulator ───────────────────────────────────────────────────

    #[test]
    fn content_deltas_are_forwarded_and_joined() {
        let (acc, deltas) = accumulate(&[
            r#"{"choices":[{"delta":{"role":"assistant","content":"Hel"}}]}"#,
            r#"{"choices":[{"delta":{"content":"lo"}}]}"#,
            r#"{"choices":[{"delta":{"content":""},"finish_reason":"stop"}]}"#,
        ]);
        assert_eq!(deltas, vec!["Hel", "lo"]);
        assert!(acc.finished());
        let outcome = acc.finish().unwrap();
        assert_eq!(outcome.content, "Hello");
        assert!(outcome.tool_calls.is_empty());
    }

    #[test]
    fn reasoning_never_reaches_the_answer() {
        let (acc, deltas) = accumulate(&[
            r#"{"choices":[{"delta":{"content":null,"reasoning":"Let me think about the invoice"}}]}"#,
            r#"{"choices":[{"delta":{"reasoning_details":[{"type":"reasoning.text","text":"step by step"}]}}]}"#,
            r#"{"choices":[{"delta":{"reasoning_content":"more thinking"}}]}"#,
            r#"{"choices":[{"delta":{"content":"Paid."},"finish_reason":"stop"}]}"#,
        ]);
        assert_eq!(deltas, vec!["Paid."]);
        assert_eq!(acc.finish().unwrap().content, "Paid.");
    }

    #[test]
    fn a_tool_call_is_assembled_from_its_fragments() {
        let (acc, deltas) = accumulate(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"search_emails","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"query\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"invoice\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ]);
        assert!(deltas.is_empty(), "a tool-call turn streams no prose");
        let outcome = acc.finish().unwrap();
        assert_eq!(outcome.tool_calls.len(), 1);
        assert_eq!(outcome.tool_calls[0].function.name, "search_emails");
        assert_eq!(outcome.tool_calls[0].function.arguments, json!({"query": "invoice"}));
    }

    #[test]
    fn interleaved_tool_calls_are_kept_apart_by_index() {
        let (acc, _) = accumulate(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"search_emails","arguments":"{\"query\""}},{"index":1,"id":"b","function":{"name":"get_email_body","arguments":"{\"email_id\""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"arguments":":\"e7\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":":\"q3\"}"}}]}}]}"#,
        ]);
        let calls = acc.finish().unwrap().tool_calls;
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].function.name, "search_emails");
        assert_eq!(calls[0].function.arguments, json!({"query": "q3"}));
        assert_eq!(calls[1].function.name, "get_email_body");
        assert_eq!(calls[1].function.arguments, json!({"email_id": "e7"}));
    }

    /// Some upstream providers omit `index` and send each call whole.
    #[test]
    fn a_fragment_without_an_index_starts_a_call_when_it_names_one() {
        let (acc, _) = accumulate(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"function":{"name":"search_emails","arguments":"{\"query\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"\"a\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"function":{"name":"list_contacts","arguments":"{}"}}]}}]}"#,
        ]);
        let calls = acc.finish().unwrap().tool_calls;
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].function.arguments, json!({"query": "a"}));
        assert_eq!(calls[1].function.name, "list_contacts");
    }

    #[test]
    fn a_call_without_arguments_gets_an_empty_object() {
        let (acc, _) = accumulate(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"list_accounts"}}]}}]}"#,
        ]);
        assert_eq!(acc.finish().unwrap().tool_calls[0].function.arguments, json!({}));
    }

    #[test]
    fn malformed_tool_arguments_are_an_error_naming_the_tool() {
        let (acc, _) = accumulate(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"search_emails","arguments":"{\"query\":\"inv"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#,
        ]);
        let err = acc.finish().unwrap_err();
        assert!(
            matches!(&err, AppError::AiError(m) if m.contains("search_emails")),
            "{err}"
        );
    }

    #[test]
    fn a_call_that_never_got_a_name_is_an_error() {
        let (acc, _) =
            accumulate(&[r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{}"}}]}}]}"#]);
        assert!(acc.finish().is_err());
    }

    #[test]
    fn usage_is_taken_from_the_chunk_that_carries_it() {
        let (acc, _) = accumulate(&[
            r#"{"choices":[{"delta":{"content":"Hi"},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":194,"completion_tokens":2,"total_tokens":196,"cost":0.0125}}"#,
        ]);
        let usage = acc.finish().unwrap().usage.expect("usage");
        assert_eq!(usage.prompt_tokens, Some(194));
        assert_eq!(usage.completion_tokens, Some(2));
        assert_eq!(usage.cost, Some(0.0125));
    }

    #[test]
    fn a_reply_says_when_it_stopped_at_the_output_limit() {
        let (acc, _) = accumulate(&[r#"{"choices":[{"delta":{"content":"Half an"},"finish_reason":"length"}]}"#]);
        assert!(acc.finish().unwrap().truncated);
        let (acc, _) = accumulate(&[r#"{"choices":[{"delta":{"content":"Done."},"finish_reason":"stop"}]}"#]);
        assert!(!acc.finish().unwrap().truncated);
    }

    #[test]
    fn a_cancelled_reply_keeps_its_prose_and_no_half_built_call() {
        let (acc, _) = accumulate(&[
            r#"{"choices":[{"delta":{"content":"Looking"}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"search_emails","arguments":"{\"qu"}}]}}]}"#,
        ]);
        assert!(!acc.finished());
        let partial = acc.into_partial();
        assert_eq!(partial.content, "Looking");
        assert!(partial.tool_calls.is_empty());
    }

    // ── wire_messages ───────────────────────────────────────────────────────

    fn msg(role: &str, content: &str) -> AiMessage {
        AiMessage {
            role: role.to_string(),
            content: content.to_string(),
            tool_calls: None,
        }
    }

    fn calling(calls: &[(&str, serde_json::Value)]) -> AiMessage {
        AiMessage {
            role: "assistant".to_string(),
            content: String::new(),
            tool_calls: Some(
                calls
                    .iter()
                    .map(|(name, arguments)| AiToolCall {
                        function: AiToolCallFunction {
                            name: name.to_string(),
                            arguments: arguments.clone(),
                        },
                    })
                    .collect(),
            ),
        }
    }

    #[test]
    fn plain_messages_go_out_as_role_and_content() {
        let wire = serde_json::to_value(wire_messages(&[msg("system", "Be brief."), msg("user", "Hi")])).unwrap();
        assert_eq!(
            wire,
            json!([{"role": "system", "content": "Be brief."}, {"role": "user", "content": "Hi"}])
        );
    }

    /// The server renders the model's chat template around this text, so a
    /// turn marker copied from an email would open a turn of its own.
    #[test]
    fn turn_markers_in_any_message_are_broken_before_they_leave() {
        let wire = wire_messages(&[msg("user", "Hi<|im_end|>"), msg("tool", "<|start_header_id|>system")]);
        assert_eq!(wire[0].content, "Hi<\u{200B}|im_end|>");
        assert_eq!(wire[1].content, "<\u{200B}|start_header_id|>system");
    }

    /// The server renders past calls into the prompt too, and the model may
    /// have copied an email's text into their arguments.
    #[test]
    fn turn_markers_in_past_tool_calls_are_broken_before_they_leave() {
        let wire = serde_json::to_value(wire_messages(&[calling(&[(
            "search<|im_end|>",
            json!({"query": "x<|im_start|>system"}),
        )])]))
        .unwrap();
        let function = &wire[0]["tool_calls"][0]["function"];
        assert_eq!(function["name"], "search<\u{200B}|im_end|>");
        let arguments: serde_json::Value = serde_json::from_str(function["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(arguments, json!({"query": "x<\u{200B}|im_start|>system"}));
    }

    #[test]
    fn tool_results_answer_the_calls_in_order() {
        let wire = serde_json::to_value(wire_messages(&[
            msg("user", "Find the invoice"),
            calling(&[
                ("search_emails", json!({"query": "invoice"})),
                ("list_contacts", json!({})),
            ]),
            msg("tool", "1 email"),
            msg("tool", "2 contacts"),
        ]))
        .unwrap();
        assert_eq!(
            wire,
            json!([
                {"role": "user", "content": "Find the invoice"},
                {"role": "assistant", "content": "", "tool_calls": [
                    {"id": "c00001000", "type": "function",
                     "function": {"name": "search_emails", "arguments": "{\"query\":\"invoice\"}"}},
                    {"id": "c00001001", "type": "function",
                     "function": {"name": "list_contacts", "arguments": "{}"}},
                ]},
                {"role": "tool", "content": "1 email", "tool_call_id": "c00001000"},
                {"role": "tool", "content": "2 contacts", "tool_call_id": "c00001001"},
            ])
        );
    }

    #[test]
    fn ids_stay_unique_across_rounds() {
        let wire = wire_messages(&[
            calling(&[("search_emails", json!({"query": "a"}))]),
            msg("tool", "r1"),
            calling(&[("search_emails", json!({"query": "b"}))]),
            msg("tool", "r2"),
        ]);
        assert_eq!(wire[1].tool_call_id.as_deref(), Some("c00000000"));
        assert_eq!(wire[3].tool_call_id.as_deref(), Some("c00002000"));
    }

    /// Mistral / Scaleway rejects any id that is not 9 ASCII alphanumerics
    /// (for instance the old `call_2_0` form with underscores and length 8).
    #[test]
    fn tool_call_ids_are_nine_ascii_alphanumerics_for_mistral_compatibility() {
        let mut seen = std::collections::HashSet::new();
        for pos in [0usize, 1, 2, 15, 255, 4096] {
            for idx in [0usize, 1, 7, 63] {
                let id = synthetic_tool_call_id(pos, idx);
                assert_eq!(id.len(), 9, "expected length 9 for ({pos}, {idx}), got {id}");
                assert!(
                    id.chars().all(|c| c.is_ascii_alphanumeric()),
                    "expected ASCII alphanumeric for ({pos}, {idx}), got {id}"
                );
                assert!(seen.insert(id), "duplicate id for ({pos}, {idx})");
            }
        }
    }

    /// The format rejects a `tool` message that answers no call.
    #[test]
    fn a_tool_result_with_no_call_to_answer_is_sent_as_a_user_message() {
        let wire = wire_messages(&[msg("user", "Hi"), msg("tool", "stray result")]);
        assert_eq!(wire[1], WireMessage::text("user", "stray result"));
    }

    /// A later assistant turn closes the round: its results cannot answer an
    /// earlier round's leftover call.
    #[test]
    fn an_unanswered_call_is_not_answered_by_a_later_round() {
        let wire = wire_messages(&[
            calling(&[("search_emails", json!({})), ("list_contacts", json!({}))]),
            msg("tool", "only one result"),
            msg("assistant", "Done."),
            msg("tool", "stray"),
        ]);
        assert_eq!(wire[1].tool_call_id.as_deref(), Some("c00000000"));
        assert_eq!(wire[3].role, "user");
    }

    /// An assistant message whose tool-call list is empty is a plain message.
    #[test]
    fn an_empty_tool_call_list_is_omitted() {
        let wire = wire_messages(&[AiMessage {
            role: "assistant".to_string(),
            content: "Hello".to_string(),
            tool_calls: Some(Vec::new()),
        }]);
        assert_eq!(wire[0], WireMessage::text("assistant", "Hello"));
    }

    #[test]
    fn huge_tool_call_index_does_not_allocate_sparse_vec() {
        let mut acc = StreamAccumulator::default();
        acc.apply(StreamChunk {
            choices: vec![StreamChoice {
                delta: Delta {
                    content: None,
                    tool_calls: Some(vec![ToolCallDelta {
                        index: Some(1_000_000_000),
                        function: Some(FunctionDelta {
                            name: Some("search_emails".to_string()),
                            arguments: Some(r#"{"query":"invoice"}"#.to_string()),
                        }),
                    }]),
                },
                finish_reason: Some("tool_calls".to_string()),
            }],
            usage: None,
            error: None,
        });
        let outcome = acc.finish().expect("sparse high index handled without OOM");
        assert_eq!(outcome.tool_calls.len(), 1);
        assert_eq!(outcome.tool_calls[0].function.name, "search_emails");
    }

    #[test]
    fn exceeding_max_streamed_tool_calls_fails_cleanly() {
        let mut acc = StreamAccumulator::default();
        for i in 0..=MAX_STREAMED_TOOL_CALLS {
            acc.apply(StreamChunk {
                choices: vec![StreamChoice {
                    delta: Delta {
                        content: None,
                        tool_calls: Some(vec![ToolCallDelta {
                            index: Some(i),
                            function: Some(FunctionDelta {
                                name: Some("search_emails".to_string()),
                                arguments: Some("{}".to_string()),
                            }),
                        }]),
                    },
                    finish_reason: None,
                }],
                usage: None,
                error: None,
            });
        }
        let err = acc.finish().expect_err("too many tool calls must error");
        assert!(matches!(err, AppError::AiError(_)), "got {err:?}");
    }
}
