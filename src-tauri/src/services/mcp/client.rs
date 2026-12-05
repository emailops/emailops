//! The network boundary of external tools: `McpClient`, its HTTP
//! implementation and the fake the rest of the crate tests against.
//!
//! Every operation is independent — no connection or session is kept between
//! chat turns. Redirects are never followed: a request carries the server's
//! token and may carry text from the mailbox.

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::Value;

use super::problem::McpProblem;
use super::protocol::{self, classify, extract_response, CallResult, HttpPlan, ListedTool, Op, Outcome, Rpc};
use super::MAX_TOOLS_PER_SERVER;
use crate::db::mcp::McpProtocol;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_TIMEOUT: Duration = Duration::from_secs(20);
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_LIST_PAGES: usize = 10;
const MAX_ERROR_DETAIL_CHARS: usize = 200;

/// Where a server is and how to authenticate to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerTarget {
    pub url: String,
    pub token: Option<String>,
}

#[async_trait]
pub trait McpClient: Send + Sync {
    /// Lists the server's tools and reports which protocol generation answered.
    async fn list_tools(&self, target: &ServerTarget) -> Result<(Vec<ListedTool>, McpProtocol), McpProblem>;

    /// Calls one tool, once, in the stored generation. Never re-sent: the
    /// user approved one call.
    async fn call_tool(
        &self,
        target: &ServerTarget,
        protocol: McpProtocol,
        tool: &str,
        arguments: Value,
    ) -> Result<CallResult, McpProblem>;
}

pub struct HttpMcpClient {
    pub list_timeout: Duration,
    pub call_timeout: Duration,
}

impl Default for HttpMcpClient {
    fn default() -> Self {
        Self {
            list_timeout: LIST_TIMEOUT,
            call_timeout: CALL_TIMEOUT,
        }
    }
}

struct Reply {
    status: u16,
    session: Option<String>,
    rpc: Option<Rpc>,
}

/// A legacy session: the agreed protocol version and the session id, if the
/// server handed one out.
struct LegacySession {
    version: String,
    id: Option<String>,
}

fn unreachable(error: reqwest::Error) -> McpProblem {
    let detail: String = error
        .without_url()
        .to_string()
        .chars()
        .take(MAX_ERROR_DETAIL_CHARS)
        .collect();
    McpProblem::Unreachable { detail }
}

fn bad_response(detail: &str) -> McpProblem {
    McpProblem::BadResponse {
        detail: detail.to_string(),
    }
}

fn http_client() -> Result<reqwest::Client, McpProblem> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(unreachable)
}

/// POSTs one plan. `id` is the JSON-RPC id whose response is read from the
/// reply; `None` for a notification, whose reply body is not read.
async fn send(
    client: &reqwest::Client,
    target: &ServerTarget,
    plan: &HttpPlan,
    id: Option<u64>,
) -> Result<Reply, McpProblem> {
    let mut request = client.post(&target.url).json(&plan.body);
    for (name, value) in &plan.headers {
        request = request.header(*name, value);
    }
    if let Some(token) = &target.token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.map_err(unreachable)?;
    let status = response.status().as_u16();
    let session = response
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let Some(id) = id else {
        return Ok(Reply {
            status,
            session,
            rpc: None,
        });
    };
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let is_stream = content_type
        .as_deref()
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/event-stream"));

    let mut body: Vec<u8> = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        body.extend_from_slice(&chunk.map_err(unreachable)?);
        if body.len() > MAX_BODY_BYTES {
            return Err(bad_response("the reply is larger than 1 MiB"));
        }
        // An event stream may stay open after the response: stop at it.
        if is_stream {
            if let Some(rpc) = extract_response(content_type.as_deref(), &body, id) {
                return Ok(Reply {
                    status,
                    session,
                    rpc: Some(rpc),
                });
            }
        }
    }
    let rpc = extract_response(content_type.as_deref(), &body, id);
    Ok(Reply { status, session, rpc })
}

/// Opens a legacy session. `None` when the server does not understand
/// `initialize` either; the caller knows what that means for its operation.
async fn legacy_session(client: &reqwest::Client, target: &ServerTarget) -> Result<Option<LegacySession>, McpProblem> {
    let reply = send(client, target, &protocol::legacy_initialize(1), Some(1)).await?;
    let result = match classify(reply.status, reply.rpc.as_ref()) {
        Outcome::Done(result) => result,
        Outcome::OtherGeneration => return Ok(None),
        Outcome::Failed(problem) => return Err(problem),
    };
    let session = LegacySession {
        version: protocol::parse_initialize(&result)?,
        id: reply.session,
    };
    let initialized = protocol::legacy_initialized(&session.version, session.id.as_deref());
    let ack = send(client, target, &initialized, None).await?;
    if !(200..300).contains(&ack.status) {
        return Err(bad_response("the server refused the initialized notification"));
    }
    Ok(Some(session))
}

/// Ends a legacy session out of courtesy; a failure changes nothing.
async fn legacy_close(client: &reqwest::Client, target: &ServerTarget, session: &LegacySession) {
    let Some(id) = &session.id else {
        return;
    };
    let mut request = client
        .delete(&target.url)
        .header("Mcp-Session-Id", id)
        .header("MCP-Protocol-Version", &session.version);
    if let Some(token) = &target.token {
        request = request.bearer_auth(token);
    }
    if let Err(error) = request.send().await {
        crate::services::logger::log(
            "debug",
            "ai",
            format!(
                "external tool server: closing the session failed: {}",
                error.without_url()
            ),
        );
    }
}

/// Reads tool pages, starting from an already fetched first page, until the
/// per-server cap or the page cap; anything past either is left unread.
async fn collect_pages(
    client: &reqwest::Client,
    target: &ServerTarget,
    first_page: Value,
    plan_for: impl Fn(&Op, u64) -> HttpPlan,
) -> Result<Vec<ListedTool>, McpProblem> {
    let (mut tools, mut cursor) = protocol::parse_tools_page(&first_page)?;
    let mut request_id = 10;
    for _ in 1..MAX_LIST_PAGES {
        let Some(next) = cursor.take() else {
            break;
        };
        if tools.len() >= MAX_TOOLS_PER_SERVER {
            break;
        }
        request_id += 1;
        let plan = plan_for(&Op::ListTools { cursor: Some(next) }, request_id);
        let reply = send(client, target, &plan, Some(request_id)).await?;
        let result = match classify(reply.status, reply.rpc.as_ref()) {
            Outcome::Done(result) => result,
            Outcome::OtherGeneration => return Err(bad_response("the server refused a later page of its tool list")),
            Outcome::Failed(problem) => return Err(problem),
        };
        let (page, next_cursor) = protocol::parse_tools_page(&result)?;
        tools.extend(page);
        cursor = next_cursor;
    }
    Ok(tools)
}

async fn list_tools_inner(target: &ServerTarget) -> Result<(Vec<ListedTool>, McpProtocol), McpProblem> {
    let client = http_client()?;
    let first = Op::ListTools { cursor: None };
    let reply = send(&client, target, &protocol::modern_request(&first, 2), Some(2)).await?;
    match classify(reply.status, reply.rpc.as_ref()) {
        Outcome::Done(page) => {
            let tools = collect_pages(&client, target, page, protocol::modern_request).await?;
            Ok((tools, McpProtocol::Modern))
        }
        Outcome::Failed(problem) => Err(problem),
        // Listing has no side effects, so asking again the legacy way is safe.
        Outcome::OtherGeneration => {
            let Some(session) = legacy_session(&client, target).await? else {
                return Err(bad_response("the server speaks no supported MCP version"));
            };
            let plan_for = |op: &Op, id: u64| protocol::legacy_request(op, id, &session.version, session.id.as_deref());
            let reply = send(&client, target, &plan_for(&first, 3), Some(3)).await?;
            let tools = match classify(reply.status, reply.rpc.as_ref()) {
                Outcome::Done(page) => collect_pages(&client, target, page, plan_for).await,
                Outcome::OtherGeneration => Err(bad_response("the server refused to list its tools")),
                Outcome::Failed(problem) => Err(problem),
            };
            legacy_close(&client, target, &session).await;
            Ok((tools?, McpProtocol::Legacy))
        }
    }
}

async fn call_tool_inner(
    target: &ServerTarget,
    generation: McpProtocol,
    tool: &str,
    arguments: Value,
) -> Result<CallResult, McpProblem> {
    let client = http_client()?;
    let op = Op::CallTool {
        name: tool.to_string(),
        arguments,
    };
    match generation {
        McpProtocol::Modern => {
            let reply = send(&client, target, &protocol::modern_request(&op, 2), Some(2)).await?;
            match classify(reply.status, reply.rpc.as_ref()) {
                Outcome::Done(result) => protocol::parse_call_result(&result),
                // Not retried the legacy way: the server may have run the call.
                Outcome::OtherGeneration => Err(McpProblem::NeedsRefresh),
                Outcome::Failed(problem) => Err(problem),
            }
        }
        McpProtocol::Legacy => {
            let Some(session) = legacy_session(&client, target).await? else {
                return Err(McpProblem::NeedsRefresh);
            };
            let plan = protocol::legacy_request(&op, 3, &session.version, session.id.as_deref());
            let outcome = send(&client, target, &plan, Some(3)).await;
            legacy_close(&client, target, &session).await;
            let reply = outcome?;
            match classify(reply.status, reply.rpc.as_ref()) {
                Outcome::Done(result) => protocol::parse_call_result(&result),
                Outcome::OtherGeneration => Err(bad_response("the server refused the tool call")),
                Outcome::Failed(problem) => Err(problem),
            }
        }
    }
}

#[async_trait]
impl McpClient for HttpMcpClient {
    async fn list_tools(&self, target: &ServerTarget) -> Result<(Vec<ListedTool>, McpProtocol), McpProblem> {
        tokio::time::timeout(self.list_timeout, list_tools_inner(target))
            .await
            .map_err(|_| McpProblem::Timeout)?
    }

    async fn call_tool(
        &self,
        target: &ServerTarget,
        protocol: McpProtocol,
        tool: &str,
        arguments: Value,
    ) -> Result<CallResult, McpProblem> {
        tokio::time::timeout(self.call_timeout, call_tool_inner(target, protocol, tool, arguments))
            .await
            .map_err(|_| McpProblem::Timeout)?
    }
}

/// A scripted `McpClient` that records the calls it receives.
#[cfg(test)]
pub(crate) struct FakeMcpClient {
    pub list: Result<(Vec<ListedTool>, McpProtocol), McpProblem>,
    pub call: Result<CallResult, McpProblem>,
    /// How long `call_tool` takes to answer.
    pub call_delay: Duration,
    pub listed: std::sync::Mutex<Vec<ServerTarget>>,
    pub called: std::sync::Mutex<Vec<(ServerTarget, McpProtocol, String, Value)>>,
}

#[cfg(test)]
impl FakeMcpClient {
    pub fn answering(text: &str) -> Self {
        Self {
            list: Ok((Vec::new(), McpProtocol::Modern)),
            call: Ok(CallResult {
                text_blocks: vec![text.to_string()],
                ..CallResult::default()
            }),
            call_delay: Duration::ZERO,
            listed: std::sync::Mutex::new(Vec::new()),
            called: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub fn calls(&self) -> Vec<(ServerTarget, McpProtocol, String, Value)> {
        self.called
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn listing(tools: Vec<ListedTool>, protocol: McpProtocol) -> Self {
        Self {
            list: Ok((tools, protocol)),
            ..Self::answering("")
        }
    }
}

#[cfg(test)]
#[async_trait]
impl McpClient for FakeMcpClient {
    async fn list_tools(&self, target: &ServerTarget) -> Result<(Vec<ListedTool>, McpProtocol), McpProblem> {
        self.listed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(target.clone());
        self.list.clone()
    }

    async fn call_tool(
        &self,
        target: &ServerTarget,
        protocol: McpProtocol,
        tool: &str,
        arguments: Value,
    ) -> Result<CallResult, McpProblem> {
        self.called
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((target.clone(), protocol, tool.to_string(), arguments));
        tokio::time::sleep(self.call_delay).await;
        self.call.clone()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, header, header_exists, method};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::*;

    fn target(server: &MockServer, token: Option<&str>) -> ServerTarget {
        ServerTarget {
            url: format!("{}/mcp", server.uri()),
            token: token.map(String::from),
        }
    }

    fn rpc_result(id: u64, result: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn lookup_tool() -> Value {
        json!({ "name": "lookup", "description": "Looks up a ticket.", "inputSchema": { "type": "object" } })
    }

    async fn requests_with_method(server: &MockServer, rpc_method: &str) -> Vec<Request> {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|r| serde_json::from_slice::<Value>(&r.body).is_ok_and(|body| body["method"] == rpc_method))
            .collect()
    }

    /// A server that only speaks the legacy generation: no JSON-RPC answer to
    /// a modern request, a session on `initialize`.
    async fn legacy_server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(header_exists("Mcp-Method"))
            .respond_with(ResponseTemplate::new(400).set_body_string("Bad Request: missing session"))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "initialize" })))
            .respond_with(
                rpc_result(
                    1,
                    json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {} }),
                )
                .insert_header("Mcp-Session-Id", "session-1"),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "method": "notifications/initialized" })))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn a_modern_server_lists_its_tools_and_gets_the_token() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(header("Mcp-Method", "tools/list"))
            .and(header("MCP-Protocol-Version", "2026-07-28"))
            .and(header("Authorization", "Bearer token-1"))
            .respond_with(rpc_result(2, json!({ "tools": [lookup_tool()] })))
            .mount(&server)
            .await;

        let (tools, protocol) = HttpMcpClient::default()
            .list_tools(&target(&server, Some("token-1")))
            .await
            .expect("list");

        assert_eq!(protocol, McpProtocol::Modern);
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "lookup");
    }

    #[tokio::test]
    async fn a_modern_list_follows_the_cursor() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(json!({ "params": { "cursor": "p2" } })))
            .respond_with(rpc_result(
                11,
                json!({ "tools": [{ "name": "second", "inputSchema": { "type": "object" } }] }),
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(rpc_result(2, json!({ "tools": [lookup_tool()], "nextCursor": "p2" })))
            .mount(&server)
            .await;

        let (tools, _) = HttpMcpClient::default()
            .list_tools(&target(&server, None))
            .await
            .expect("list");

        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["lookup", "second"]);
    }

    #[tokio::test]
    async fn a_modern_call_names_the_tool_in_a_header_and_reads_an_event_stream() {
        let server = MockServer::start().await;
        let stream = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\"}\n\n\
                      event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"open\"}]}}\n\n";
        Mock::given(method("POST"))
            .and(header("Mcp-Method", "tools/call"))
            .and(header("Mcp-Name", "lookup"))
            .and(body_partial_json(
                json!({ "params": { "name": "lookup", "arguments": { "id": "T-1" } } }),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_raw(stream, "text/event-stream"))
            .mount(&server)
            .await;

        let result = HttpMcpClient::default()
            .call_tool(
                &target(&server, None),
                McpProtocol::Modern,
                "lookup",
                json!({ "id": "T-1" }),
            )
            .await
            .expect("call");

        assert_eq!(result.text_blocks, ["open"]);
    }

    #[tokio::test]
    async fn a_legacy_server_is_detected_when_listing_and_its_session_is_closed() {
        let server = legacy_server().await;
        Mock::given(method("POST"))
            .and(header("Mcp-Session-Id", "session-1"))
            .and(header("MCP-Protocol-Version", "2025-06-18"))
            .and(body_partial_json(json!({ "method": "tools/list" })))
            .respond_with(rpc_result(3, json!({ "tools": [lookup_tool()] })))
            .mount(&server)
            .await;

        let (tools, protocol) = HttpMcpClient::default()
            .list_tools(&target(&server, None))
            .await
            .expect("list");

        assert_eq!(protocol, McpProtocol::Legacy);
        assert_eq!(tools[0].name, "lookup");
        let requests = server.received_requests().await.unwrap_or_default();
        assert!(requests.iter().any(|r| r.method.as_str() == "DELETE"));
    }

    #[tokio::test]
    async fn a_legacy_call_is_sent_exactly_once_and_closes_its_session() {
        let server = legacy_server().await;
        Mock::given(method("POST"))
            .and(header("Mcp-Session-Id", "session-1"))
            .and(body_partial_json(json!({ "method": "tools/call" })))
            .respond_with(rpc_result(
                3,
                json!({ "content": [{ "type": "text", "text": "done" }] }),
            ))
            .mount(&server)
            .await;

        let result = HttpMcpClient::default()
            .call_tool(&target(&server, None), McpProtocol::Legacy, "lookup", json!({}))
            .await
            .expect("call");

        assert_eq!(result.text_blocks, ["done"]);
        assert_eq!(requests_with_method(&server, "tools/call").await.len(), 1);
        let requests = server.received_requests().await.unwrap_or_default();
        assert_eq!(requests.iter().filter(|r| r.method.as_str() == "DELETE").count(), 1);
    }

    #[tokio::test]
    async fn a_modern_call_refused_with_a_plain_400_is_not_retried_the_legacy_way() {
        // A server that speaks both generations and answers 400 after running
        // the tool: a retry would run it twice under one approval.
        let server = legacy_server().await;

        let result = HttpMcpClient::default()
            .call_tool(&target(&server, None), McpProtocol::Modern, "lookup", json!({}))
            .await;

        assert_eq!(result, Err(McpProblem::NeedsRefresh));
        assert_eq!(requests_with_method(&server, "tools/call").await.len(), 1);
        assert!(requests_with_method(&server, "initialize").await.is_empty());
    }

    #[tokio::test]
    async fn a_modern_call_refused_with_a_server_error_code_is_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_json(
                json!({ "jsonrpc": "2.0", "id": 2, "error": { "code": -32000, "message": "failed after running" } }),
            ))
            .mount(&server)
            .await;

        let result = HttpMcpClient::default()
            .call_tool(&target(&server, None), McpProtocol::Modern, "lookup", json!({}))
            .await;

        assert_eq!(result, Err(McpProblem::NeedsRefresh));
        assert_eq!(server.received_requests().await.unwrap_or_default().len(), 1);
    }

    #[tokio::test]
    async fn a_server_that_speaks_neither_generation_cannot_be_listed() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let result = HttpMcpClient::default().list_tools(&target(&server, None)).await;

        assert_eq!(
            result,
            Err(McpProblem::BadResponse {
                detail: "the server speaks no supported MCP version".to_string()
            })
        );
    }

    #[tokio::test]
    async fn a_redirect_is_not_followed() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "https://elsewhere.example.com/mcp"))
            .mount(&server)
            .await;

        let result = HttpMcpClient::default()
            .list_tools(&target(&server, Some("token-1")))
            .await;

        assert_eq!(
            result,
            Err(McpProblem::Unreachable {
                detail: "HTTP 302".to_string()
            })
        );
        assert_eq!(server.received_requests().await.unwrap_or_default().len(), 1);
    }

    #[tokio::test]
    async fn a_rejected_token_is_reported_as_such() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let result = HttpMcpClient::default()
            .list_tools(&target(&server, Some("wrong")))
            .await;

        assert_eq!(result, Err(McpProblem::Unauthorized));
    }

    #[tokio::test]
    async fn a_reply_larger_than_the_limit_is_refused() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw("x".repeat(MAX_BODY_BYTES + 1024), "application/json"),
            )
            .mount(&server)
            .await;

        let result = HttpMcpClient::default().list_tools(&target(&server, None)).await;

        assert_eq!(
            result,
            Err(McpProblem::BadResponse {
                detail: "the reply is larger than 1 MiB".to_string()
            })
        );
    }

    #[tokio::test]
    async fn a_call_slower_than_its_limit_times_out() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(rpc_result(2, json!({ "content": [] })).set_delay(Duration::from_secs(5)))
            .mount(&server)
            .await;
        let client = HttpMcpClient {
            list_timeout: LIST_TIMEOUT,
            call_timeout: Duration::from_millis(100),
        };

        let result = client
            .call_tool(&target(&server, None), McpProtocol::Modern, "lookup", json!({}))
            .await;

        assert_eq!(result, Err(McpProblem::Timeout));
    }

    #[tokio::test]
    async fn an_unreachable_server_error_does_not_show_the_url() {
        let target = ServerTarget {
            url: "http://127.0.0.1:1/secret-path".to_string(),
            token: None,
        };

        let result = HttpMcpClient::default().list_tools(&target).await;

        let Err(McpProblem::Unreachable { detail }) = result else {
            panic!("expected unreachable, got {result:?}");
        };
        assert!(!detail.contains("secret-path"));
    }
}
