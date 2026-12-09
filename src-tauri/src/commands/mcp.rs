//! Tauri commands backing Settings → External tools. Thin wrappers around
//! `services::mcp`.

use tauri::State;

use crate::services::mcp::client::HttpMcpClient;
use crate::services::mcp::{self, EditServerInput, McpOverview, McpServerInfo, NewServerInput};
use crate::{AppError, AppState};

#[tauri::command]
pub async fn mcp_overview(state: State<'_, AppState>) -> Result<McpOverview, AppError> {
    mcp::overview(&state.db)
}

/// Store a new server. Fails with `mcp_disclosure_required` until the user
/// has confirmed a remote host; the frontend asks and repeats the call.
#[tauri::command]
pub async fn mcp_add_server(state: State<'_, AppState>, input: NewServerInput) -> Result<McpServerInfo, AppError> {
    mcp::add_server(&state.db, crate::services::clock::now_secs(), &input)
}

/// Rename a server, point it at another address or change its token. A new
/// remote host fails with `mcp_disclosure_required` like `mcp_add_server`.
#[tauri::command]
pub async fn mcp_edit_server(state: State<'_, AppState>, input: EditServerInput) -> Result<McpServerInfo, AppError> {
    mcp::edit_server(&state.db, &input)
}

/// The stored address of a server, shown when the user edits it.
#[tauri::command]
pub async fn mcp_server_url(state: State<'_, AppState>, id: String) -> Result<Option<String>, AppError> {
    mcp::server_url(&state.db, &id)
}

#[tauri::command]
pub async fn mcp_remove_server(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    mcp::remove_server(&state.db, &id)
}

/// Fetch the server's tool list and store it as the new snapshot.
#[tauri::command]
pub async fn mcp_refresh_tools(state: State<'_, AppState>, id: String) -> Result<McpServerInfo, AppError> {
    mcp::refresh_tools(&state.db, &HttpMcpClient::default(), &id).await
}

/// Switch one stored tool on or off for the chat.
#[tauri::command]
pub async fn mcp_set_tool_enabled(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    enabled: bool,
) -> Result<(), AppError> {
    mcp::set_tool_enabled(&state.db, &server_id, &name, enabled)
}

/// Let the chat call one tool without asking, or go back to asking.
#[tauri::command]
pub async fn mcp_set_tool_always_allow(
    state: State<'_, AppState>,
    server_id: String,
    name: String,
    always: bool,
) -> Result<(), AppError> {
    mcp::set_tool_always_allow(&state.db, &server_id, &name, always)
}
