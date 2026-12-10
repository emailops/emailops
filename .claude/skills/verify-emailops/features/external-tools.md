# External tools (MCP)

The chat can call tools published by other apps' MCP servers. The user registers a server
(HTTP only: `https://`, or `http://` on loopback), fetches its tool list, and switches on
the tools the assistant may use. Nothing is on by default, and every call waits for the
user's approval. Module notes: `src-tauri/src/services/mcp/MODULE.md`.

## Sub-features

- `external-tools.servers` Settings → **External tools** lists the servers (name, host) with **Refresh tools** (`mcp-refresh-<name>`), **Edit** (`mcp-edit-<name>`) and **Remove** (`mcp-remove-<name>`). The list never shows the URL or the token.
- `external-tools.edit` **Edit** opens a form under the server (`mcp-edit-form`: `mcp-edit-name`, `mcp-edit-url`, `mcp-edit-token`, `mcp-edit-clear-token` when a token is stored, `mcp-edit-save`, `mcp-edit-cancel`). The URL field shows the stored address; the token starts blank, and a blank field keeps what is stored. A new address removes the stored tools; a new remote host opens the same confirmation as adding.
- `external-tools.always-allow` the card's **Always allow** (`chat-tool-approval-always`) approves the call and stops asking for that tool. Settings marks it (`mcp-tool-always-<server>-<tool>`) with **Ask every time** (`mcp-tool-ask-<server>-<tool>`). Switching the tool off, a changed description or schema, or a new server address ends it.
- `external-tools.add` the form (`mcp-name`, `mcp-url`, `mcp-token`, `mcp-add`). A host on another machine opens a confirmation (`mcp-disclosure`, `mcp-disclosure-confirm`, `mcp-disclosure-cancel`) before anything is stored.
- `external-tools.tools` each stored tool shows its sanitized description, its schema in a collapsed block (`mcp-tool-schema-<server>-<tool>`) and a switch (`mcp-tool-toggle-<server>-<tool>`), disabled with the reason when the tool cannot be offered. A tool whose text changed at a refresh is switched off and marked **changed**.
- `external-tools.catalog` enabled tools may add at most 4,000 characters to the system prompt (`mcp-catalog` shows the use); enabling past it fails with `mcp_catalog_full` in the banner above the list (`mcp-error`).
- `external-tools.approval` a call pauses the turn and the bubble shows the card (`chat-tool-approval`) with the server, the tool and the arguments (`chat-tool-approval-arguments`), and **Allow** / **Deny** (`chat-tool-approval-allow`, `chat-tool-approval-deny`). Deny, two minutes without an answer, or cancelling the turn: nothing is sent, and the rest of the turn's external calls are refused unasked.
- `external-tools.compact` with a context window under 16,384 tokens the tools are not advertised and the prompt is byte-identical to an install without them.
- `external-tools.cli` debug builds only: `emailops-cli mcp list|add|refresh|enable|remove` and `chat --external-tools`, for servers on this machine, without approval.

## How to get to it (user POV)

- Settings (gear, `aria/Application settings`) → **External tools**. The tab needs AI on.
- In the chat, ask something an enabled tool answers; the card appears in the answer's bubble.

## Driving it

Needs an MCP server on loopback; none ships with the repo. A throwaway one that answers
`initialize`, `tools/list` and `tools/call` over HTTP POST is enough (keep it outside the repo).
With the demo data dir and a model whose context window is 16,384 tokens or more:

- `make cli-demo ARGS="mcp add demo http://127.0.0.1:<port>/mcp --json"`, `mcp refresh demo`, `mcp enable demo <tool>` → the envelope lists the tool as enabled.
- `make cli-demo ARGS="chat '<question the tool answers>' --json --trace --external-tools"` → `data.trace.toolCalls` names `demo__<tool>` and the answer carries what only the tool returned.
- `mcp remove demo` afterwards: the demo DB is shared by the eval cases.

## Gotchas

- The sweep's **Herramientas externas** step serves its own loopback MCP server from the sweep process (`node:http`, one `get_weather` tool) and drives Settings only: add, **Refresh tools**, enable, the remote-host confirmation with **Cancel**, rename, **Remove**. Its servers are named `verify-*`; the step refuses to start if one is left over and removes its own whatever fails.
- The approval card has no e2e step yet: it needs a chat turn on a model with a 16,384-token window, which the sweep does not run. It is covered by vitest and by the loop tests in `services::chat::turn::external_tool_tests`.
- Debug builds keep the URL and token in the `mcp_dev_secrets` table, never in the keychain; a release build uses the vault.
- A server whose URL is gone (a restored backup, another machine) shows "edit it and type its URL again".

| Case | Test kind |
|---|---|
| URL and name validation, sanitizing, schema allowlist, snapshot merge, catalogue cap, result rendering | unit (`services::mcp::tests`) |
| add / refresh / enable / remove against the test DB and a fake client | unit (`services::mcp::stored_tests`) |
| both protocol generations, no retry of a call, redirects, timeouts, size limit | unit, wiremock (`services::mcp::client::tests`) |
| registry composition, compact prompt identity, catalogue cost vs real prompt growth, loopback-only mode | unit (`services::mcp::tool::tests`) |
| approval request, denial latch, timeout, cancel | unit (`services::chat::approval::tests`) |
| approve / deny / time out / cancel inside the tool loop, fenced result | unit (`services::chat::turn::external_tool_tests`) |
| settings panel, host confirmation, disabled switch, error above the scroll | vitest (`McpSettings`) |
| add a loopback server, refresh and enable its tool, remote host asks and Cancel stores nothing, rename keeps the tool, remove | e2e (sweep `Herramientas externas`, against the real app and demo DB) |
| approval card, invisible characters written out | vitest (`ToolApprovalCard`, `toolApproval`) |
| edit plan (blank keeps, new host drops the token and asks), edit against the test DB, always-allow grant / revoke / loss | unit (`services::mcp::tests`, `services::mcp::stored_tests`, `db::mcp::tests`) |
| an always-allowed tool needs no approval; a pending request knows its tool | unit (`services::mcp::tool::tests`, `services::chat::approval::tests`) |
| edit form, always-allowed mark and **Ask every time**, **Always allow** on the card | vitest (`McpSettings`, `ToolApprovalCard`) |
| command arguments | contract (`src/lib/apiContract/mcp.api.test.ts`) |
| the model calls the tool when only it can answer (EN, ES), leaves it alone for a mailbox question, cannot call it in a small window, treats its result as data | eval (`external_tool_*` in `src-tauri/evals/chat/cases/external_tools.yaml`, canned server from `evals::external_tool_fixtures`) |
