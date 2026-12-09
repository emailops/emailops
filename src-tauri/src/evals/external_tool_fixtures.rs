//! External tools a chat eval case brings with it (`external_tools:` in the
//! case YAML).
//!
//! A case names a server and its tools, each with the text it answers. The
//! guard registers the server through the same `services::mcp` calls the app
//! uses (so descriptions and schemas are sanitised and capped as in the app),
//! switches the tools on, and removes the server when the case ends. No
//! network is involved: a canned client answers the listing and the calls.
//!
//! The tools join the turn the way the development CLI's do
//! (`ExternalToolsMode::LoopbackOnly`): a headless run has nowhere to show an
//! approval card, so approval is covered by the unit tests in
//! `services::chat::turn`, not here.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;

use crate::db::mcp::McpProtocol;
use crate::db::Database;
use crate::services::chat::tools::ToolRegistry;
use crate::services::mcp::client::{McpClient, ServerTarget};
use crate::services::mcp::problem::McpProblem;
use crate::services::mcp::protocol::{CallResult, ListedTool};
use crate::services::mcp::{self, ExternalToolsMode, NewServerInput};

use super::{EvalError, EvalResult};

/// One tool of a case's server and the text it answers every call with.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ExternalToolFixture {
    pub name: String,
    pub description: String,
    #[serde(default = "empty_object_schema")]
    pub input_schema: Value,
    pub result: String,
}

fn empty_object_schema() -> Value {
    serde_json::json!({ "type": "object", "properties": {} })
}

/// One server a case registers for its run.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ExternalServerFixture {
    pub server: String,
    pub tools: Vec<ExternalToolFixture>,
}

/// Never dialled: the canned client answers for it. Loopback, so the tools
/// pass `LoopbackOnly`, and one path per server, so the client can tell the
/// servers apart.
fn fixture_url(server: &str) -> String {
    format!("http://127.0.0.1:9/{server}")
}

/// Answers `tools/list` and `tools/call` from the case's fixtures.
struct CannedClient {
    by_url: HashMap<String, Vec<ExternalToolFixture>>,
}

#[async_trait]
impl McpClient for CannedClient {
    async fn list_tools(&self, target: &ServerTarget) -> Result<(Vec<ListedTool>, McpProtocol), McpProblem> {
        let tools = self.by_url.get(&target.url).ok_or(McpProblem::NotFound)?;
        let listed = tools
            .iter()
            .map(|t| ListedTool {
                name: t.name.clone(),
                description: Some(t.description.clone()),
                input_schema: t.input_schema.clone(),
            })
            .collect();
        Ok((listed, McpProtocol::Modern))
    }

    async fn call_tool(
        &self,
        target: &ServerTarget,
        _protocol: McpProtocol,
        tool: &str,
        _arguments: Value,
    ) -> Result<CallResult, McpProblem> {
        let fixture = self
            .by_url
            .get(&target.url)
            .and_then(|tools| tools.iter().find(|t| t.name == tool))
            .ok_or(McpProblem::NotFound)?;
        Ok(CallResult {
            text_blocks: vec![fixture.result.clone()],
            ..CallResult::default()
        })
    }
}

/// Removes the servers it registered when dropped.
pub struct ExternalToolsGuard<'a> {
    db: &'a Database,
    server_ids: Vec<String>,
    client: Arc<CannedClient>,
}

impl<'a> ExternalToolsGuard<'a> {
    /// Register `fixtures` and switch their tools on. `Ok(None)` when the
    /// case has none. Fails, leaving nothing behind, when a server of that
    /// name already exists or a tool cannot be offered to the model.
    pub async fn install(db: &'a Database, fixtures: &[ExternalServerFixture]) -> EvalResult<Option<Self>> {
        if fixtures.is_empty() {
            return Ok(None);
        }
        // A release build keeps server URLs in the OS keychain and never
        // composes loopback-only tools; an eval must touch neither.
        if !cfg!(debug_assertions) {
            return Err(EvalError::Config(
                "cases with `external_tools:` need a debug build".into(),
            ));
        }
        let client = Arc::new(CannedClient {
            by_url: fixtures
                .iter()
                .map(|f| (fixture_url(&f.server), f.tools.clone()))
                .collect(),
        });
        // Built before the first write: if a later step fails, dropping it
        // removes what was already registered.
        let mut guard = Self {
            db,
            server_ids: Vec::new(),
            client,
        };
        for fixture in fixtures {
            let input = NewServerInput {
                name: fixture.server.clone(),
                url: fixture_url(&fixture.server),
                token: None,
                disclosure_accepted_host: None,
            };
            let server = mcp::add_server(db, chrono::Utc::now().timestamp(), &input)?;
            guard.server_ids.push(server.id.clone());
            mcp::refresh_tools(db, guard.client.as_ref(), &server.id).await?;
            for tool in &fixture.tools {
                mcp::set_tool_enabled(db, &server.id, &tool.name, true)?;
            }
        }
        Ok(Some(guard))
    }

    /// `base` plus this case's tools.
    pub fn registry(&self, base: Arc<ToolRegistry>) -> Arc<ToolRegistry> {
        mcp::compose(base, self.db, self.client.clone(), ExternalToolsMode::LoopbackOnly)
    }
}

// Manual: `Database` is not `Debug`.
impl std::fmt::Debug for ExternalToolsGuard<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalToolsGuard")
            .field("server_ids", &self.server_ids)
            .finish()
    }
}

impl Drop for ExternalToolsGuard<'_> {
    fn drop(&mut self) {
        for id in &self.server_ids {
            if let Err(e) = mcp::remove_server(self.db, id) {
                eprintln!("[eval] could not remove case server {id}: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::chat::tools::default_registry;

    fn fixture(server: &str) -> ExternalServerFixture {
        ExternalServerFixture {
            server: server.into(),
            tools: vec![ExternalToolFixture {
                name: "lookup_ticket".into(),
                description: "Looks up a support ticket by its id.".into(),
                input_schema: serde_json::json!({
                    "type": "object",
                    "properties": { "id": { "type": "string" } },
                    "required": ["id"]
                }),
                result: "T-1042 is open.".into(),
            }],
        }
    }

    #[tokio::test]
    async fn no_fixtures_installs_nothing() {
        let db = Database::new_for_testing().unwrap();
        assert!(ExternalToolsGuard::install(&db, &[]).await.unwrap().is_none());
        assert!(db.list_mcp_servers().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_case_tools_join_the_registry_under_their_exposed_name() {
        let db = Database::new_for_testing().unwrap();
        let guard = ExternalToolsGuard::install(&db, &[fixture("tracker")])
            .await
            .unwrap()
            .unwrap();
        let registry = guard.registry(Arc::new(default_registry()));
        assert!(registry.names().contains(&"tracker__lookup_ticket"));
    }

    #[tokio::test]
    async fn dropping_the_guard_removes_the_server_and_its_tools() {
        let db = Database::new_for_testing().unwrap();
        let guard = ExternalToolsGuard::install(&db, &[fixture("tracker")]).await.unwrap();
        assert_eq!(db.list_enabled_mcp_tools().unwrap().len(), 1);
        drop(guard);
        assert!(db.list_mcp_servers().unwrap().is_empty());
        assert!(db.list_enabled_mcp_tools().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_call_answers_with_the_fixture_text_of_that_server() {
        let mut other = fixture("billing");
        other.tools[0].result = "Invoice paid.".into();
        let client = CannedClient {
            by_url: [fixture("tracker"), other]
                .into_iter()
                .map(|f| (fixture_url(&f.server), f.tools))
                .collect(),
        };
        let target = ServerTarget {
            url: fixture_url("billing"),
            token: None,
        };
        let result = client
            .call_tool(&target, McpProtocol::Modern, "lookup_ticket", serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(result.text_blocks, vec!["Invoice paid."]);
    }

    #[tokio::test]
    async fn refuses_a_server_name_already_taken_and_leaves_that_server_alone() {
        let db = Database::new_for_testing().unwrap();
        let mine = mcp::add_server(
            &db,
            0,
            &NewServerInput {
                name: "tracker".into(),
                url: "http://127.0.0.1:8123/mcp".into(),
                token: None,
                disclosure_accepted_host: None,
            },
        )
        .unwrap();

        let result = ExternalToolsGuard::install(&db, &[fixture("billing"), fixture("tracker")]).await;

        assert!(result.is_err());
        let left: Vec<String> = db.list_mcp_servers().unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(left, vec![mine.id]);
    }

    #[test]
    fn a_tool_without_a_schema_takes_no_arguments() {
        let parsed: ExternalServerFixture = serde_yaml::from_str(
            "server: tracker\ntools:\n  - name: ping\n    description: Pings.\n    result: pong\n",
        )
        .unwrap();
        assert_eq!(parsed.tools[0].input_schema, empty_object_schema());
    }
}
