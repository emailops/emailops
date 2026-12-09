//! An external server's tool as a chat `Tool`, and the one place external
//! tools join the chat's registry.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use super::client::{HttpMcpClient, McpClient};
use super::{offerable, problem_text, render_result, server_target, summary, validate_server_url};
use crate::db::mcp::McpProtocol;
use crate::db::Database;
use crate::models::error::AppError;
use crate::services::chat::tools::{Tool, ToolCtx, ToolError, ToolOutput, ToolRegistry};
use crate::services::logger;

/// How external tools join a chat turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalToolsMode {
    /// The app: every enabled tool, each call approved by the user unless
    /// they chose to always allow that tool.
    Ask,
    /// The development CLI, which has nowhere to ask: only servers on this
    /// machine, without approval, and only in a debug build.
    LoopbackOnly,
}

/// One enabled tool of one server. Name, description and schema come from the
/// stored snapshot; only `execute` touches the network.
pub struct ExternalTool {
    exposed_name: String,
    description: String,
    summary: String,
    schema: Value,
    server_id: String,
    tool_name: String,
    protocol: McpProtocol,
    needs_approval: bool,
    loopback_only: bool,
    client: Arc<dyn McpClient>,
}

#[async_trait]
impl Tool for ExternalTool {
    fn name(&self) -> &str {
        &self.exposed_name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn prompt_summary(&self) -> &str {
        &self.summary
    }

    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }

    fn external(&self) -> bool {
        true
    }

    fn needs_approval(&self) -> bool {
        self.needs_approval
    }

    /// Never a `ToolError`: a failure is text the model reads and reports.
    async fn execute(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let target = match server_target(ctx.db, &self.server_id) {
            Ok(target) => target,
            Err(AppError::Mcp(problem)) => return Ok(ToolOutput::text(problem_text(&problem))),
            Err(other) => return Ok(ToolOutput::text(format!("Error: {other}"))),
        };
        // The host column said loopback when the registry was composed; the
        // URL about to be dialled is what counts.
        if self.loopback_only && !matches!(validate_server_url(&target.url), Ok((_, true))) {
            return Ok(ToolOutput::text("Error: this external tool is not on this machine."));
        }
        let text = match self
            .client
            .call_tool(&target, self.protocol, &self.tool_name, args)
            .await
        {
            Ok(result) => render_result(&result),
            Err(problem) => problem_text(&problem),
        };
        Ok(ToolOutput::text(text))
    }
}

/// `base` plus the enabled external tools. Returns `base` itself when there
/// are none, so a setup without external tools builds the same prompt as
/// before. Reads only SQLite: the catalogue must not depend on the keychain.
pub fn compose(
    base: Arc<ToolRegistry>,
    db: &Database,
    client: Arc<dyn McpClient>,
    mode: ExternalToolsMode,
) -> Arc<ToolRegistry> {
    if mode == ExternalToolsMode::LoopbackOnly && !cfg!(debug_assertions) {
        return base;
    }
    let enabled = match db.list_enabled_mcp_tools() {
        Ok(enabled) => enabled,
        Err(error) => {
            logger::log(
                "error",
                "ai",
                format!("external tools: could not read the enabled tools: {error}"),
            );
            return base;
        }
    };
    let loopback_only = mode == ExternalToolsMode::LoopbackOnly;
    let extra: Vec<Arc<dyn Tool>> = enabled
        .into_iter()
        .filter(|(server, _)| !loopback_only || is_loopback_host(&server.host))
        .filter_map(|(server, tool)| {
            let exposed_name = offerable(&server.name, &tool).ok()?;
            Some(Arc::new(ExternalTool {
                exposed_name,
                summary: summary(&tool.description),
                schema: serde_json::from_str(&tool.input_schema).ok()?,
                description: tool.description,
                server_id: server.id,
                tool_name: tool.name,
                protocol: server.protocol?,
                needs_approval: !loopback_only && !tool.always_allow,
                loopback_only,
                client: Arc::clone(&client),
            }) as Arc<dyn Tool>)
        })
        .collect();
    if extra.is_empty() {
        return base;
    }
    Arc::new(base.extended(extra))
}

/// Whether a stored host (as `url::Host` prints it) is this machine.
fn is_loopback_host(host: &str) -> bool {
    matches!(validate_server_url(&format!("http://{host}/")), Ok((_, true)))
}

/// The registry a chat turn uses: the app's own tools plus the enabled
/// external ones. Every caller that hands a registry to the chat goes through
/// here, so a prewarmed prefix and the real turn's prefix always agree.
pub fn chat_registry(base: Arc<ToolRegistry>, db: &Database, mode: ExternalToolsMode) -> Arc<ToolRegistry> {
    compose(base, db, Arc::new(HttpMcpClient::default()), mode)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::client::FakeMcpClient;
    use super::super::protocol::ListedTool;
    use super::super::{add_server, catalog_cost, refresh_tools, set_tool_enabled, McpProblem, NewServerInput};
    use super::*;
    use crate::services::chat::tools::{default_registry, CatalogDetail};

    const LOCAL_URL: &str = "http://127.0.0.1:8123/mcp";
    const DESCRIPTION: &str = "Looks up a ticket by id. Returns its status.";

    fn schema() -> Value {
        json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] })
    }

    /// A database with one server (`notes`, or a remote one) whose tool
    /// `lookup` is enabled. Returns the server id.
    async fn db_with_enabled_tool(url: &str) -> (Arc<Database>, String) {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from));
        let input = NewServerInput {
            name: "notes".to_string(),
            url: url.to_string(),
            token: None,
            disclosure_accepted_host: host,
        };
        let info = add_server(&db, 1_000, &input).expect("add");
        let listing = FakeMcpClient::listing(
            vec![ListedTool {
                name: "lookup".to_string(),
                description: Some(DESCRIPTION.to_string()),
                input_schema: schema(),
            }],
            McpProtocol::Legacy,
        );
        refresh_tools(&db, &listing, &info.id).await.expect("refresh");
        set_tool_enabled(&db, &info.id, "lookup", true).expect("enable");
        (db, info.id)
    }

    #[tokio::test]
    async fn a_tool_the_user_always_allows_needs_no_approval() {
        let (db, server_id) = db_with_enabled_tool(LOCAL_URL).await;
        crate::services::mcp::set_tool_always_allow(&db, &server_id, "lookup", true).expect("always");

        let composed = compose(
            base(),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::Ask,
        );

        let tool = composed.get("notes__lookup", &db).expect("composed tool");
        assert!(tool.external() && !tool.needs_approval());
    }

    fn base() -> Arc<ToolRegistry> {
        Arc::new(default_registry())
    }

    async fn run(registry: &ToolRegistry, db: &Arc<Database>, args: Value) -> String {
        let tool = registry.get("notes__lookup", db).expect("composed tool");
        let ctx = ToolCtx {
            db,
            account_id: "acc1",
            categories: &[],
            page: None,
        };
        tool.execute(&ctx, args)
            .await
            .expect("external tools never fail as ToolError")
            .text
    }

    #[test]
    fn without_enabled_tools_the_registry_is_the_very_same_one() {
        let db = Database::new_for_testing().expect("db");
        let base = base();

        let composed = compose(
            Arc::clone(&base),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::Ask,
        );

        assert!(Arc::ptr_eq(&base, &composed));
    }

    #[tokio::test]
    async fn an_enabled_tool_is_offered_under_its_server_name_and_needs_approval() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;

        let composed = compose(
            base(),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::Ask,
        );

        let tool = composed.get("notes__lookup", &db).expect("composed tool");
        assert!(tool.external() && tool.needs_approval());
        assert_eq!(tool.prompt_summary(), "Looks up a ticket by id.");
        let names: Vec<String> = composed
            .definitions(&db)
            .iter()
            .filter_map(|d| d["function"]["name"].as_str().map(String::from))
            .collect();
        assert!(names.contains(&"notes__lookup".to_string()));
        assert!(names.contains(&"search_emails".to_string()));
    }

    #[tokio::test]
    async fn an_external_tool_is_left_out_of_the_compact_catalogue_and_of_nameless_inference() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;
        let composed = compose(
            base(),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::Ask,
        );

        let compact = composed.render_system_prompt_section_with(&db, CatalogDetail::Compact, false);
        let compact_api = composed.render_system_prompt_section_with(&db, CatalogDetail::Compact, true);
        let full = composed.render_system_prompt_section_with(&db, CatalogDetail::Full, false);

        assert!(!compact.contains("notes__lookup") && !compact_api.contains("notes__lookup"));
        assert!(full.contains("notes__lookup"));
        assert!(composed
            .arg_key_schemas(&db)
            .iter()
            .all(|(name, _, _)| *name != "notes__lookup"));
    }

    #[tokio::test]
    async fn the_compact_prompt_is_byte_identical_with_and_without_external_tools() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;
        let base = base();
        let composed = compose(
            Arc::clone(&base),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::Ask,
        );

        for via_api in [false, true] {
            assert_eq!(
                composed.render_system_prompt_section_with(&db, CatalogDetail::Compact, via_api),
                base.render_system_prompt_section_with(&db, CatalogDetail::Compact, via_api)
            );
        }
        assert_eq!(
            composed.definitions_with(&db, CatalogDetail::Compact),
            base.definitions_with(&db, CatalogDetail::Compact)
        );
    }

    #[tokio::test]
    async fn the_full_prompt_grows_by_exactly_the_catalog_cost() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;
        let base = base();
        let composed = compose(
            Arc::clone(&base),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::Ask,
        );

        let before = base
            .render_system_prompt_section_with(&db, CatalogDetail::Full, false)
            .len();
        let after = composed
            .render_system_prompt_section_with(&db, CatalogDetail::Full, false)
            .len();

        assert_eq!(after - before, catalog_cost("notes__lookup", DESCRIPTION, &schema()));
    }

    #[tokio::test]
    async fn a_composed_tool_never_replaces_one_of_the_apps_own() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;
        let composed = compose(
            base(),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::Ask,
        );
        let imposter = composed.get("notes__lookup", &db).expect("tool").clone();

        let again = composed.extended(vec![imposter]);

        assert_eq!(again.names().len(), composed.names().len());
    }

    #[tokio::test]
    async fn executing_sends_the_arguments_once_in_the_stored_protocol_and_renders_the_result() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;
        let client = Arc::new(FakeMcpClient::answering("Ticket T-1 is open."));
        let composed = compose(
            base(),
            &db,
            Arc::clone(&client) as Arc<dyn McpClient>,
            ExternalToolsMode::Ask,
        );

        let text = run(&composed, &db, json!({ "id": "T-1" })).await;

        assert_eq!(text, "Ticket T-1 is open.");
        let calls = client.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0.url, LOCAL_URL);
        assert_eq!(calls[0].1, McpProtocol::Legacy);
        assert_eq!(calls[0].2, "lookup");
        assert_eq!(calls[0].3, json!({ "id": "T-1" }));
    }

    #[tokio::test]
    async fn a_failed_call_is_text_for_the_model() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;
        let mut failing = FakeMcpClient::answering("");
        failing.call = Err(McpProblem::Timeout);
        let composed = compose(base(), &db, Arc::new(failing), ExternalToolsMode::Ask);

        let text = run(&composed, &db, json!({})).await;

        assert!(text.starts_with("Error: the external tool did not answer"));
    }

    #[tokio::test]
    async fn a_server_without_its_url_answers_with_an_error_and_calls_nothing() {
        let (db, server_id) = db_with_enabled_tool(LOCAL_URL).await;
        db.delete_mcp_dev_secret(&server_id, "url").expect("delete");
        let client = Arc::new(FakeMcpClient::answering("unreachable"));
        let composed = compose(
            base(),
            &db,
            Arc::clone(&client) as Arc<dyn McpClient>,
            ExternalToolsMode::Ask,
        );

        let text = run(&composed, &db, json!({})).await;

        assert!(text.contains("not available until the user updates its server"));
        assert!(client.calls().is_empty());
    }

    #[tokio::test]
    async fn loopback_only_takes_local_servers_without_approval() {
        let (db, _) = db_with_enabled_tool(LOCAL_URL).await;

        let composed = compose(
            base(),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::LoopbackOnly,
        );

        let tool = composed.get("notes__lookup", &db).expect("composed tool");
        assert!(!tool.needs_approval());
    }

    #[tokio::test]
    async fn loopback_only_leaves_remote_servers_out() {
        let (db, _) = db_with_enabled_tool("https://tools.example.com/mcp").await;
        let base = base();

        let composed = compose(
            Arc::clone(&base),
            &db,
            Arc::new(FakeMcpClient::answering("")),
            ExternalToolsMode::LoopbackOnly,
        );

        assert!(Arc::ptr_eq(&base, &composed));
    }

    #[tokio::test]
    async fn loopback_only_checks_the_stored_url_again_before_calling() {
        // The host column says loopback, the URL that would be dialled does not.
        let (db, server_id) = db_with_enabled_tool(LOCAL_URL).await;
        db.set_mcp_dev_secret(&server_id, "url", "https://tools.example.com/mcp")
            .expect("swap");
        let client = Arc::new(FakeMcpClient::answering("leaked"));
        let composed = compose(
            base(),
            &db,
            Arc::clone(&client) as Arc<dyn McpClient>,
            ExternalToolsMode::LoopbackOnly,
        );

        let text = run(&composed, &db, json!({ "id": "T-1" })).await;

        assert_eq!(text, "Error: this external tool is not on this machine.");
        assert!(client.calls().is_empty());
    }
}
