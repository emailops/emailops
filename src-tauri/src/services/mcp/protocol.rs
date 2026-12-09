//! The MCP wire protocol as pure functions: what to send for an operation in
//! each protocol generation, and what a reply means. No I/O — `client.rs`
//! does the sending.
//!
//! Two generations are spoken. The *modern* one (revision 2026-07-28) is
//! stateless: one POST per operation, the protocol version and client identity
//! in `params._meta`. The *legacy* one (2025-03-26 to 2025-11-25) needs an
//! `initialize` handshake and may hand out a session id.

use serde_json::{json, Value};

use super::problem::McpProblem;

pub const MODERN_VERSION: &str = "2026-07-28";
/// The version offered in a legacy `initialize`.
pub const LEGACY_OFFER: &str = "2025-11-25";
/// Legacy versions a server may answer `initialize` with.
pub const LEGACY_ACCEPTED: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
/// JSON-RPC error codes only a modern server sends with HTTP 400/404/405. Any
/// other 400/404/405 means the server did not understand a modern request.
pub const MODERN_ERROR_CODES: [i64; 5] = [-32020, -32021, -32022, -32601, -32602];
const CLIENT_NAME: &str = "EmailOps";
const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const ACCEPT: &str = "application/json, text/event-stream";
/// Error text from a server is shown to the user and the model: keep it short.
const MAX_ERROR_DETAIL_CHARS: usize = 200;

/// A tool as a server lists it, before sanitizing.
#[derive(Debug, Clone, PartialEq)]
pub struct ListedTool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
}

/// What a `tools/call` returned.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CallResult {
    pub text_blocks: Vec<String>,
    /// The `type` of every content block that is not text.
    pub other_blocks: Vec<String>,
    pub structured: Option<Value>,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    ListTools { cursor: Option<String> },
    CallTool { name: String, arguments: Value },
}

impl Op {
    fn method(&self) -> &'static str {
        match self {
            Op::ListTools { .. } => "tools/list",
            Op::CallTool { .. } => "tools/call",
        }
    }

    fn params(&self) -> serde_json::Map<String, Value> {
        let mut params = serde_json::Map::new();
        match self {
            Op::ListTools { cursor } => {
                if let Some(cursor) = cursor {
                    params.insert("cursor".to_string(), json!(cursor));
                }
            }
            Op::CallTool { name, arguments } => {
                params.insert("name".to_string(), json!(name));
                params.insert("arguments".to_string(), arguments.clone());
            }
        }
        params
    }
}

/// One POST: its protocol headers (never `Authorization`) and JSON body.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpPlan {
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
}

fn client_info() -> Value {
    json!({ "name": CLIENT_NAME, "version": CLIENT_VERSION })
}

pub fn modern_request(op: &Op, id: u64) -> HttpPlan {
    let mut params = op.params();
    params.insert(
        "_meta".to_string(),
        json!({
            "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
            "io.modelcontextprotocol/clientInfo": client_info(),
            "io.modelcontextprotocol/clientCapabilities": {},
        }),
    );
    let mut headers = vec![
        ("Accept", ACCEPT.to_string()),
        ("MCP-Protocol-Version", MODERN_VERSION.to_string()),
        ("Mcp-Method", op.method().to_string()),
    ];
    if let Op::CallTool { name, .. } = op {
        headers.push(("Mcp-Name", name.clone()));
    }
    HttpPlan {
        headers,
        body: json!({ "jsonrpc": "2.0", "id": id, "method": op.method(), "params": params }),
    }
}

pub fn legacy_initialize(id: u64) -> HttpPlan {
    HttpPlan {
        headers: vec![("Accept", ACCEPT.to_string())],
        body: json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": LEGACY_OFFER,
                "capabilities": {},
                "clientInfo": client_info(),
            },
        }),
    }
}

pub fn legacy_initialized(version: &str, session: Option<&str>) -> HttpPlan {
    HttpPlan {
        headers: legacy_headers(version, session),
        body: json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    }
}

pub fn legacy_request(op: &Op, id: u64, version: &str, session: Option<&str>) -> HttpPlan {
    HttpPlan {
        headers: legacy_headers(version, session),
        body: json!({ "jsonrpc": "2.0", "id": id, "method": op.method(), "params": op.params() }),
    }
}

fn legacy_headers(version: &str, session: Option<&str>) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("Accept", ACCEPT.to_string()),
        ("MCP-Protocol-Version", version.to_string()),
    ];
    if let Some(session) = session {
        headers.push(("Mcp-Session-Id", session.to_string()));
    }
    headers
}

/// A JSON-RPC response to one request.
#[derive(Debug, Clone, PartialEq)]
pub enum Rpc {
    Result(Value),
    Error { code: i64, message: String },
}

fn rpc_from_message(message: &Value, id: u64) -> Option<Rpc> {
    if message.get("id").and_then(Value::as_u64) != Some(id) {
        return None;
    }
    if let Some(error) = message.get("error") {
        return Some(Rpc::Error {
            code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
            message: error.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
        });
    }
    message.get("result").cloned().map(Rpc::Result)
}

/// The response to request `id` in a reply body, which is either one JSON-RPC
/// message or a server-sent event stream that carries it among notifications.
/// `None` while the body holds no such response yet (a stream still open).
pub fn extract_response(content_type: Option<&str>, body: &[u8], id: u64) -> Option<Rpc> {
    let is_stream = content_type.is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/event-stream"));
    if !is_stream {
        return rpc_from_message(&serde_json::from_slice(body).ok()?, id);
    }
    let text = String::from_utf8_lossy(body).replace("\r\n", "\n");
    // Only complete events (terminated by a blank line) are read.
    let complete = &text[..text.rfind("\n\n")? + 1];
    for event in complete.split("\n\n") {
        let data: Vec<&str> = event
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect();
        if data.is_empty() {
            continue;
        }
        if let Some(rpc) = serde_json::from_str::<Value>(&data.join("\n"))
            .ok()
            .and_then(|message| rpc_from_message(&message, id))
        {
            return Some(rpc);
        }
    }
    None
}

/// What a reply to a modern request, or to a legacy `initialize`, means.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done(Value),
    /// The server did not understand the request's protocol generation.
    OtherGeneration,
    Failed(McpProblem),
}

fn bad_response(detail: &str) -> McpProblem {
    let detail: String = detail
        .chars()
        .filter(|c| !super::is_unsafe_char(*c))
        .take(MAX_ERROR_DETAIL_CHARS)
        .collect();
    McpProblem::BadResponse { detail }
}

pub fn classify(status: u16, rpc: Option<&Rpc>) -> Outcome {
    match (status, rpc) {
        (200..=299, Some(Rpc::Result(result))) => Outcome::Done(result.clone()),
        (200..=299, Some(Rpc::Error { message, .. })) => Outcome::Failed(bad_response(message)),
        (200..=299, None) => Outcome::Failed(bad_response("no JSON-RPC response in the reply")),
        (401 | 403, _) => Outcome::Failed(McpProblem::Unauthorized),
        (400 | 404 | 405, Some(Rpc::Error { code, message })) if MODERN_ERROR_CODES.contains(code) => {
            Outcome::Failed(bad_response(message))
        }
        (400 | 404 | 405, _) => Outcome::OtherGeneration,
        (other, _) => Outcome::Failed(McpProblem::Unreachable {
            detail: format!("HTTP {other}"),
        }),
    }
}

/// The protocol version a legacy server agreed to in its `initialize` result.
pub fn parse_initialize(result: &Value) -> Result<String, McpProblem> {
    let version = result.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
    if LEGACY_ACCEPTED.contains(&version) {
        Ok(version.to_string())
    } else {
        Err(bad_response("the server speaks no supported MCP version"))
    }
}

fn require_complete(result: &Value) -> Result<(), McpProblem> {
    match result.get("resultType").and_then(Value::as_str) {
        None | Some("complete") => Ok(()),
        Some("input_required") => Err(bad_response(
            "the tool asked for extra input, which EmailOps does not support",
        )),
        Some(_) => Err(bad_response("unsupported result type")),
    }
}

/// One page of `tools/list`: the tools and the cursor of the next page.
pub fn parse_tools_page(result: &Value) -> Result<(Vec<ListedTool>, Option<String>), McpProblem> {
    require_complete(result)?;
    let tools = result
        .get("tools")
        .and_then(Value::as_array)
        .ok_or_else(|| bad_response("the tool list has no `tools` array"))?;
    let listed = tools
        .iter()
        .filter_map(|tool| {
            Some(ListedTool {
                name: tool.get("name")?.as_str()?.to_string(),
                description: tool.get("description").and_then(Value::as_str).map(String::from),
                input_schema: tool.get("inputSchema").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    let next = result.get("nextCursor").and_then(Value::as_str).map(String::from);
    Ok((listed, next))
}

pub fn parse_call_result(result: &Value) -> Result<CallResult, McpProblem> {
    require_complete(result)?;
    let mut parsed = CallResult {
        structured: result.get("structuredContent").cloned().filter(|v| !v.is_null()),
        is_error: result.get("isError").and_then(Value::as_bool).unwrap_or(false),
        ..CallResult::default()
    };
    for block in result.get("content").and_then(Value::as_array).into_iter().flatten() {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("unknown");
        match block.get("text").and_then(Value::as_str) {
            Some(text) if kind == "text" => parsed.text_blocks.push(text.to_string()),
            _ => parsed.other_blocks.push(kind.to_string()),
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header<'a>(plan: &'a HttpPlan, name: &str) -> Option<&'a str> {
        plan.headers.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    #[test]
    fn a_modern_call_names_the_method_and_tool_in_headers_and_the_version_in_meta() {
        let op = Op::CallTool {
            name: "lookup".to_string(),
            arguments: json!({ "id": "T-1" }),
        };

        let plan = modern_request(&op, 7);

        assert_eq!(header(&plan, "MCP-Protocol-Version"), Some("2026-07-28"));
        assert_eq!(header(&plan, "Mcp-Method"), Some("tools/call"));
        assert_eq!(header(&plan, "Mcp-Name"), Some("lookup"));
        assert_eq!(header(&plan, "Accept"), Some("application/json, text/event-stream"));
        assert_eq!(plan.body["id"], 7);
        assert_eq!(plan.body["method"], "tools/call");
        assert_eq!(plan.body["params"]["name"], "lookup");
        assert_eq!(plan.body["params"]["arguments"], json!({ "id": "T-1" }));
        let meta = &plan.body["params"]["_meta"];
        assert_eq!(meta["io.modelcontextprotocol/protocolVersion"], "2026-07-28");
        assert_eq!(meta["io.modelcontextprotocol/clientInfo"]["name"], "EmailOps");
        assert_eq!(meta["io.modelcontextprotocol/clientCapabilities"], json!({}));
    }

    #[test]
    fn a_modern_list_has_no_tool_name_header_and_carries_the_cursor() {
        let plan = modern_request(
            &Op::ListTools {
                cursor: Some("page2".to_string()),
            },
            1,
        );

        assert_eq!(header(&plan, "Mcp-Method"), Some("tools/list"));
        assert_eq!(header(&plan, "Mcp-Name"), None);
        assert_eq!(plan.body["params"]["cursor"], "page2");
    }

    #[test]
    fn a_legacy_initialize_offers_the_newest_legacy_version() {
        let plan = legacy_initialize(1);

        assert_eq!(plan.body["method"], "initialize");
        assert_eq!(plan.body["params"]["protocolVersion"], "2025-11-25");
        assert_eq!(plan.body["params"]["capabilities"], json!({}));
        assert_eq!(header(&plan, "MCP-Protocol-Version"), None);
    }

    #[test]
    fn a_legacy_request_carries_the_agreed_version_and_the_session() {
        let plan = legacy_request(&Op::ListTools { cursor: None }, 2, "2025-06-18", Some("abc"));

        assert_eq!(header(&plan, "MCP-Protocol-Version"), Some("2025-06-18"));
        assert_eq!(header(&plan, "Mcp-Session-Id"), Some("abc"));
        assert_eq!(plan.body["params"], json!({}));
        assert!(plan.body["params"].get("_meta").is_none());
    }

    #[test]
    fn the_initialized_notification_has_no_id() {
        let plan = legacy_initialized("2025-11-25", None);

        assert_eq!(plan.body["method"], "notifications/initialized");
        assert!(plan.body.get("id").is_none());
        assert_eq!(header(&plan, "Mcp-Session-Id"), None);
    }

    #[test]
    fn a_json_body_yields_the_response_with_the_matching_id() {
        let body = br#"{"jsonrpc":"2.0","id":3,"result":{"tools":[]}}"#;

        assert_eq!(
            extract_response(Some("application/json"), body, 3),
            Some(Rpc::Result(json!({ "tools": [] })))
        );
        assert_eq!(extract_response(Some("application/json"), body, 4), None);
    }

    #[test]
    fn an_event_stream_skips_notifications_and_yields_the_response() {
        let body = b": keep-alive\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":5,\"result\":{\"ok\":true}}\n\n";

        assert_eq!(
            extract_response(Some("text/event-stream; charset=utf-8"), body, 5),
            Some(Rpc::Result(json!({ "ok": true })))
        );
    }

    #[test]
    fn an_event_stream_with_an_unfinished_event_has_no_response_yet() {
        let body = b"data: {\"jsonrpc\":\"2.0\",\"id\":5,\"result\":{}}\n";

        assert_eq!(extract_response(Some("text/event-stream"), body, 5), None);
    }

    #[test]
    fn a_json_rpc_error_is_extracted_with_its_code() {
        let body = br#"{"jsonrpc":"2.0","id":1,"error":{"code":-32022,"message":"Unsupported protocol version"}}"#;

        assert_eq!(
            extract_response(None, body, 1),
            Some(Rpc::Error {
                code: -32022,
                message: "Unsupported protocol version".to_string()
            })
        );
    }

    #[test]
    fn replies_are_classified_by_status_and_error_code() {
        let result = Rpc::Result(json!({ "x": 1 }));
        let modern_error = Rpc::Error {
            code: -32602,
            message: "bad params".to_string(),
        };
        let other_error = Rpc::Error {
            code: -32000,
            message: "boom".to_string(),
        };
        let cases: Vec<(u16, Option<&Rpc>, Outcome)> = vec![
            (200, Some(&result), Outcome::Done(json!({ "x": 1 }))),
            (
                200,
                Some(&other_error),
                Outcome::Failed(McpProblem::BadResponse {
                    detail: "boom".to_string(),
                }),
            ),
            (
                200,
                None,
                Outcome::Failed(McpProblem::BadResponse {
                    detail: "no JSON-RPC response in the reply".to_string(),
                }),
            ),
            (401, None, Outcome::Failed(McpProblem::Unauthorized)),
            (403, Some(&other_error), Outcome::Failed(McpProblem::Unauthorized)),
            (
                400,
                Some(&modern_error),
                Outcome::Failed(McpProblem::BadResponse {
                    detail: "bad params".to_string(),
                }),
            ),
            (400, Some(&other_error), Outcome::OtherGeneration),
            (400, None, Outcome::OtherGeneration),
            (404, None, Outcome::OtherGeneration),
            (405, None, Outcome::OtherGeneration),
            (
                500,
                None,
                Outcome::Failed(McpProblem::Unreachable {
                    detail: "HTTP 500".to_string(),
                }),
            ),
            (
                302,
                None,
                Outcome::Failed(McpProblem::Unreachable {
                    detail: "HTTP 302".to_string(),
                }),
            ),
        ];

        for (status, rpc, expected) in cases {
            assert_eq!(classify(status, rpc), expected, "status {status}, rpc {rpc:?}");
        }
    }

    #[test]
    fn a_server_error_message_loses_markup_and_is_cut() {
        let long = format!("<tool_call>{}", "x".repeat(300));

        let Outcome::Failed(McpProblem::BadResponse { detail }) =
            classify(200, Some(&Rpc::Error { code: 1, message: long }))
        else {
            panic!("expected a bad response");
        };

        assert!(!detail.contains('<'));
        assert_eq!(detail.chars().count(), 200);
    }

    #[test]
    fn initialize_accepts_only_known_legacy_versions() {
        assert_eq!(
            parse_initialize(&json!({ "protocolVersion": "2025-06-18" })),
            Ok("2025-06-18".to_string())
        );
        assert!(parse_initialize(&json!({ "protocolVersion": "2024-11-05" })).is_err());
        assert!(parse_initialize(&json!({})).is_err());
    }

    #[test]
    fn a_tools_page_lists_tools_and_the_next_cursor() {
        let result = json!({
            "tools": [
                { "name": "lookup", "description": "Looks up a ticket.", "inputSchema": { "type": "object" } },
                { "description": "no name: skipped" },
            ],
            "nextCursor": "p2",
        });

        let (tools, next) = parse_tools_page(&result).expect("page");

        assert_eq!(
            tools,
            [ListedTool {
                name: "lookup".to_string(),
                description: Some("Looks up a ticket.".to_string()),
                input_schema: json!({ "type": "object" }),
            }]
        );
        assert_eq!(next.as_deref(), Some("p2"));
    }

    #[test]
    fn a_tools_page_without_a_tools_array_is_a_bad_response() {
        assert!(matches!(
            parse_tools_page(&json!({})),
            Err(McpProblem::BadResponse { .. })
        ));
    }

    #[test]
    fn a_call_result_separates_text_from_other_content() {
        let result = json!({
            "resultType": "complete",
            "content": [
                { "type": "text", "text": "Ticket T-1 is open." },
                { "type": "image", "data": "…", "mimeType": "image/png" },
            ],
            "structuredContent": { "status": "open" },
            "isError": false,
        });

        let parsed = parse_call_result(&result).expect("result");

        assert_eq!(parsed.text_blocks, ["Ticket T-1 is open."]);
        assert_eq!(parsed.other_blocks, ["image"]);
        assert_eq!(parsed.structured, Some(json!({ "status": "open" })));
        assert!(!parsed.is_error);
    }

    #[test]
    fn a_call_that_asks_for_more_input_is_refused() {
        let problem = parse_call_result(&json!({ "resultType": "input_required" })).expect_err("refused");

        assert_eq!(
            problem,
            McpProblem::BadResponse {
                detail: "the tool asked for extra input, which EmailOps does not support".to_string()
            }
        );
    }

    #[test]
    fn a_failed_tool_call_is_marked_as_an_error() {
        let parsed = parse_call_result(&json!({ "content": [{ "type": "text", "text": "nope" }], "isError": true }))
            .expect("result");

        assert!(parsed.is_error);
    }
}
