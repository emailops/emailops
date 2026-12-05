-- External tool servers (MCP) the chat may call, and the snapshot of the tools
-- each one published the last time the user refreshed it. The server URL and
-- its token are credentials: they live in the secrets vault (debug builds:
-- mcp_dev_secrets), so mcp_servers only knows the host, for display.
CREATE TABLE IF NOT EXISTS mcp_servers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    host TEXT NOT NULL,
    -- Protocol generation that answered the last refresh; NULL until then.
    protocol TEXT CHECK (protocol IN ('modern', 'legacy')),
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_tools (
    server_id TEXT NOT NULL,
    name TEXT NOT NULL,
    -- Sanitized: exactly what the model reads.
    description TEXT NOT NULL DEFAULT '',
    input_schema TEXT NOT NULL,
    -- Why the published schema cannot be offered to the model, if it cannot.
    blocked TEXT CHECK (blocked IN
        ('needs_headers', 'unsupported_schema', 'unsafe_schema', 'schema_too_large')),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    -- Set when a refresh found an enabled tool with a new description or schema.
    changed INTEGER NOT NULL DEFAULT 0 CHECK (changed IN (0, 1)),
    PRIMARY KEY (server_id, name),
    FOREIGN KEY (server_id) REFERENCES mcp_servers(id) ON DELETE CASCADE
);

-- Debug builds only: they must not touch the installed app's keychain item.
CREATE TABLE IF NOT EXISTS mcp_dev_secrets (
    server_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('url', 'token')),
    value TEXT NOT NULL,
    PRIMARY KEY (server_id, kind),
    FOREIGN KEY (server_id) REFERENCES mcp_servers(id) ON DELETE CASCADE
);
