# services::mcp — external tools for the chat

The chat can call tools published by other apps' MCP servers (Model Context
Protocol). The user registers a server by URL in Settings → External tools,
fetches its tool list, and switches on the tools the assistant may use.

## Files

| File | Role |
|------|------|
| `mod.rs` | Pure decisions (new-server validation, sanitizing, catalogue cap, result rendering) and the stored operations (`add_server`, `refresh_tools`, `set_tool_enabled`, `remove_server`, `overview`). |
| `protocol.rs` | The wire format as pure functions: requests for both protocol generations, reply classification, result parsing. |
| `client.rs` | `McpClient`, the only network boundary; `HttpMcpClient`; `FakeMcpClient` for tests. |
| `tool.rs` | `ExternalTool` (a chat `Tool`) and `chat_registry`, the single place external tools join the chat's registry. |
| `problem.rs` | `McpProblem`: typed failures with translation codes. |

## Invariants

- **The catalogue is a stored snapshot.** Tool names, descriptions and schemas
  are read from SQLite, never from the network at turn time. They change only
  when the user refreshes a server, so the chat's system prefix stays stable
  and a server cannot change what the model reads behind the user's back. A
  tool whose text changed is switched off until the user enables it again.
- **Everything a server publishes is sanitized before it is stored**
  (`sanitize_text`, `sanitize_schema`): it enters the system prompt.
- **A tool call is sent once.** The protocol generation is detected while
  listing (no side effects) and stored; `call_tool` uses it and never retries
  in the other generation.
- **No call without approval** in the app: the chat turn asks before
  dispatching a tool whose `needs_approval()` is true (`chat::approval`).
  The one exception is a tool the user chose **Always allow** for
  (`mcp_tools.always_allow`): granted only from the card of a real call
  (`always_allow_exposed`), and dropped when the tool is switched off, its
  text changes on refresh, or its server gets a new address.
- **Editing a server** (`plan_edit_server` → `edit_server`): a blank URL or
  token keeps what is stored; a new address drops the stored tools, and a
  new host never inherits the stored token. The edit form reads the stored
  address with `server_url`; the token is never read back.
- **The development CLI cannot ask**, so `chat --external-tools` composes
  with `ExternalToolsMode::LoopbackOnly`: debug builds only, servers on this
  machine only (checked again against the stored URL before each call).
- **URL and token are secrets**: vault service `emailops-mcp`; debug builds
  use the `mcp_dev_secrets` table so they never touch the installed app's
  keychain item. Neither is ever returned to the frontend or logged.
- **Redirects are never followed**, and `http://` is accepted for loopback
  hosts only.
- Enabled external tools may add at most `CATALOG_LIMIT_CHARS` to the system
  prompt, and are not advertised under the compact prompt (small context
  windows).
