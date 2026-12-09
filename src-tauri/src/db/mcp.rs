//! External tool servers (MCP) and the stored snapshot of their tools — see
//! `migrations/V048__mcp_servers.sql` and `V049__mcp_tool_always_allow.sql`. The server URL and token are not here:
//! `services::mcp` keeps them in the secrets vault.

use rusqlite::{params, OptionalExtension};

use crate::db::Database;
use crate::models::error::Result;

/// Which generation of the MCP protocol a server answered its last refresh in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpProtocol {
    /// Revision 2026-07-28: stateless, no handshake.
    Modern,
    /// Revisions 2025-03-26 to 2025-11-25: `initialize` and a session.
    Legacy,
}

impl McpProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            McpProtocol::Modern => "modern",
            McpProtocol::Legacy => "legacy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "modern" => Some(McpProtocol::Modern),
            "legacy" => Some(McpProtocol::Legacy),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerRow {
    pub id: String,
    pub name: String,
    pub host: String,
    pub protocol: Option<McpProtocol>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpToolRow {
    pub server_id: String,
    pub name: String,
    pub description: String,
    /// Sanitized JSON Schema, serialized.
    pub input_schema: String,
    pub blocked: Option<String>,
    pub enabled: bool,
    pub changed: bool,
    /// The chat may call it without asking. Only ever set on an enabled tool.
    pub always_allow: bool,
}

const SERVER_COLUMNS: &str = "s.id, s.name, s.host, s.protocol, s.created_at";
const TOOL_COLUMNS: &str =
    "t.server_id, t.name, t.description, t.input_schema, t.blocked, t.enabled, t.changed, t.always_allow";

fn row_to_server(row: &rusqlite::Row, at: usize) -> rusqlite::Result<McpServerRow> {
    let protocol: Option<String> = row.get(at + 3)?;
    Ok(McpServerRow {
        id: row.get(at)?,
        name: row.get(at + 1)?,
        host: row.get(at + 2)?,
        protocol: protocol.as_deref().and_then(McpProtocol::parse),
        created_at: row.get(at + 4)?,
    })
}

fn row_to_tool(row: &rusqlite::Row, at: usize) -> rusqlite::Result<McpToolRow> {
    Ok(McpToolRow {
        server_id: row.get(at)?,
        name: row.get(at + 1)?,
        description: row.get(at + 2)?,
        input_schema: row.get(at + 3)?,
        blocked: row.get(at + 4)?,
        enabled: row.get(at + 5)?,
        changed: row.get(at + 6)?,
        always_allow: row.get(at + 7)?,
    })
}

impl Database {
    /// Every server, by name.
    pub fn list_mcp_servers(&self) -> Result<Vec<McpServerRow>> {
        let conn = self.reader();
        let sql = format!("SELECT {SERVER_COLUMNS} FROM mcp_servers s ORDER BY s.name ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| row_to_server(row, 0))?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    pub fn get_mcp_server(&self, id: &str) -> Result<Option<McpServerRow>> {
        let conn = self.reader();
        let sql = format!("SELECT {SERVER_COLUMNS} FROM mcp_servers s WHERE s.id = ?1");
        Ok(conn
            .query_row(&sql, params![id], |row| row_to_server(row, 0))
            .optional()?)
    }

    pub fn get_mcp_server_by_name(&self, name: &str) -> Result<Option<McpServerRow>> {
        let conn = self.reader();
        let sql = format!("SELECT {SERVER_COLUMNS} FROM mcp_servers s WHERE s.name = ?1");
        Ok(conn
            .query_row(&sql, params![name], |row| row_to_server(row, 0))
            .optional()?)
    }

    pub fn insert_mcp_server(&self, server: &McpServerRow) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO mcp_servers (id, name, host, protocol, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                server.id,
                server.name,
                server.host,
                server.protocol.map(McpProtocol::as_str),
                server.created_at
            ],
        )?;
        Ok(())
    }

    /// Removes a server; its tools and debug-build secrets go with it. `false`
    /// when there was no such server.
    pub fn delete_mcp_server(&self, id: &str) -> Result<bool> {
        let conn = self.connection();
        Ok(conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])? > 0)
    }

    /// The stored tools of one server, by name.
    pub fn list_mcp_tools(&self, server_id: &str) -> Result<Vec<McpToolRow>> {
        let conn = self.reader();
        let sql = format!("SELECT {TOOL_COLUMNS} FROM mcp_tools t WHERE t.server_id = ?1 ORDER BY t.name ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![server_id], |row| row_to_tool(row, 0))?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    /// Every enabled tool with its server, by server name then tool name: a
    /// stable order, because it becomes part of the chat's system prompt.
    pub fn list_enabled_mcp_tools(&self) -> Result<Vec<(McpServerRow, McpToolRow)>> {
        let conn = self.reader();
        let sql = format!(
            "SELECT {SERVER_COLUMNS}, {TOOL_COLUMNS} FROM mcp_tools t \
             JOIN mcp_servers s ON s.id = t.server_id \
             WHERE t.enabled = 1 ORDER BY s.name ASC, t.name ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| Ok((row_to_server(row, 0)?, row_to_tool(row, 5)?)))?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    /// Stores the generation that answered a refresh and replaces the server's
    /// tool snapshot, in one transaction: a server with tools always has a
    /// protocol.
    pub fn replace_mcp_tools(&self, server_id: &str, protocol: McpProtocol, tools: &[McpToolRow]) -> Result<()> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE mcp_servers SET protocol = ?2 WHERE id = ?1",
            params![server_id, protocol.as_str()],
        )?;
        tx.execute("DELETE FROM mcp_tools WHERE server_id = ?1", params![server_id])?;
        for tool in tools {
            tx.execute(
                "INSERT INTO mcp_tools \
                 (server_id, name, description, input_schema, blocked, enabled, changed, always_allow) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    server_id,
                    tool.name,
                    tool.description,
                    tool.input_schema,
                    tool.blocked,
                    tool.enabled,
                    tool.changed,
                    tool.always_allow
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Turns a tool on or off; turning it on also clears `changed`, since the
    /// user has now seen the new text, and turning it off forgets
    /// `always_allow`. `false` when there is no such tool.
    pub fn set_mcp_tool_enabled(&self, server_id: &str, name: &str, enabled: bool) -> Result<bool> {
        let conn = self.connection();
        let updated = conn.execute(
            "UPDATE mcp_tools SET enabled = ?3, changed = CASE WHEN ?3 THEN 0 ELSE changed END, \
             always_allow = CASE WHEN ?3 THEN always_allow ELSE 0 END \
             WHERE server_id = ?1 AND name = ?2",
            params![server_id, name, enabled],
        )?;
        Ok(updated > 0)
    }

    /// Lets the chat call a tool without asking, or goes back to asking.
    /// Granting needs the tool to be on. `false` when nothing changed hands:
    /// no such tool, or a grant for a tool that is off.
    pub fn set_mcp_tool_always_allow(&self, server_id: &str, name: &str, always: bool) -> Result<bool> {
        let conn = self.connection();
        let updated = conn.execute(
            "UPDATE mcp_tools SET always_allow = ?3 \
             WHERE server_id = ?1 AND name = ?2 AND (enabled = 1 OR NOT ?3)",
            params![server_id, name, always],
        )?;
        Ok(updated > 0)
    }

    /// Renames a server and, when `new_host` is given, points it somewhere
    /// else: the stored tools described the old address, so they and the
    /// protocol go, in the same transaction. `false` when there is no such
    /// server.
    pub fn update_mcp_server(&self, id: &str, name: &str, new_host: Option<&str>) -> Result<bool> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        if tx.execute("UPDATE mcp_servers SET name = ?2 WHERE id = ?1", params![id, name])? == 0 {
            return Ok(false);
        }
        if let Some(host) = new_host {
            tx.execute(
                "UPDATE mcp_servers SET host = ?2, protocol = NULL WHERE id = ?1",
                params![id, host],
            )?;
            tx.execute("DELETE FROM mcp_tools WHERE server_id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn get_mcp_dev_secret(&self, server_id: &str, kind: &str) -> Result<Option<String>> {
        let conn = self.reader();
        Ok(conn
            .query_row(
                "SELECT value FROM mcp_dev_secrets WHERE server_id = ?1 AND kind = ?2",
                params![server_id, kind],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_mcp_dev_secret(&self, server_id: &str, kind: &str, value: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO mcp_dev_secrets (server_id, kind, value) VALUES (?1, ?2, ?3) \
             ON CONFLICT(server_id, kind) DO UPDATE SET value = excluded.value",
            params![server_id, kind, value],
        )?;
        Ok(())
    }

    pub fn delete_mcp_dev_secret(&self, server_id: &str, kind: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "DELETE FROM mcp_dev_secrets WHERE server_id = ?1 AND kind = ?2",
            params![server_id, kind],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(id: &str, name: &str) -> McpServerRow {
        McpServerRow {
            id: id.to_string(),
            name: name.to_string(),
            host: "tools.example.com".to_string(),
            protocol: None,
            created_at: 1_000,
        }
    }

    fn tool(server_id: &str, name: &str, enabled: bool) -> McpToolRow {
        McpToolRow {
            server_id: server_id.to_string(),
            name: name.to_string(),
            description: "Looks something up.".to_string(),
            input_schema: r#"{"type":"object"}"#.to_string(),
            blocked: None,
            enabled,
            changed: false,
            always_allow: false,
        }
    }

    #[test]
    fn servers_are_listed_by_name() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s2", "notes")).expect("insert");
        db.insert_mcp_server(&server("s1", "issues")).expect("insert");

        let names: Vec<String> = db
            .list_mcp_servers()
            .expect("list")
            .into_iter()
            .map(|s| s.name)
            .collect();

        assert_eq!(names, ["issues", "notes"]);
        assert_eq!(db.get_mcp_server("s2").expect("get"), Some(server("s2", "notes")));
        assert_eq!(
            db.get_mcp_server_by_name("issues").expect("get"),
            Some(server("s1", "issues"))
        );
    }

    #[test]
    fn a_second_server_with_the_same_name_is_rejected() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s1", "notes")).expect("insert");

        assert!(db.insert_mcp_server(&server("s2", "notes")).is_err());
    }

    #[test]
    fn replacing_tools_stores_the_protocol_that_answered() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s1", "notes")).expect("insert");

        db.replace_mcp_tools("s1", McpProtocol::Legacy, &[tool("s1", "search", false)])
            .expect("replace");

        let stored = db.get_mcp_server("s1").expect("get").expect("server");
        assert_eq!(stored.protocol, Some(McpProtocol::Legacy));
        assert_eq!(db.list_mcp_tools("s1").expect("tools"), [tool("s1", "search", false)]);
    }

    #[test]
    fn replacing_tools_drops_the_previous_snapshot() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s1", "notes")).expect("insert");
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "old", true)])
            .expect("replace");

        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "new", false)])
            .expect("replace");

        assert_eq!(db.list_mcp_tools("s1").expect("tools"), [tool("s1", "new", false)]);
    }

    #[test]
    fn only_enabled_tools_are_listed_for_the_chat_in_a_stable_order() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s2", "notes")).expect("insert");
        db.insert_mcp_server(&server("s1", "issues")).expect("insert");
        db.replace_mcp_tools(
            "s2",
            McpProtocol::Modern,
            &[tool("s2", "search", true), tool("s2", "add", false)],
        )
        .expect("replace");
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "lookup", true)])
            .expect("replace");

        let enabled: Vec<(String, String)> = db
            .list_enabled_mcp_tools()
            .expect("enabled")
            .into_iter()
            .map(|(s, t)| (s.name, t.name))
            .collect();

        assert_eq!(
            enabled,
            [
                ("issues".to_string(), "lookup".to_string()),
                ("notes".to_string(), "search".to_string())
            ]
        );
    }

    #[test]
    fn enabling_a_tool_clears_its_changed_mark() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s1", "notes")).expect("insert");
        let mut changed = tool("s1", "search", false);
        changed.changed = true;
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[changed])
            .expect("replace");

        assert!(db.set_mcp_tool_enabled("s1", "search", true).expect("enable"));

        assert_eq!(db.list_mcp_tools("s1").expect("tools"), [tool("s1", "search", true)]);
    }

    #[test]
    fn enabling_a_tool_that_does_not_exist_reports_it() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s1", "notes")).expect("insert");

        assert!(!db.set_mcp_tool_enabled("s1", "missing", true).expect("enable"));
    }

    #[test]
    fn deleting_a_server_removes_its_tools_and_dev_secrets() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s1", "notes")).expect("insert");
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "search", true)])
            .expect("replace");
        db.set_mcp_dev_secret("s1", "url", "http://127.0.0.1:9/mcp")
            .expect("secret");

        assert!(db.delete_mcp_server("s1").expect("delete"));

        assert!(db.list_mcp_tools("s1").expect("tools").is_empty());
        assert_eq!(db.get_mcp_dev_secret("s1", "url").expect("secret"), None);
        assert!(!db.delete_mcp_server("s1").expect("delete again"));
    }

    #[test]
    fn a_dev_secret_can_be_overwritten_and_deleted() {
        let db = Database::new_for_testing().expect("db");
        db.insert_mcp_server(&server("s1", "notes")).expect("insert");
        db.set_mcp_dev_secret("s1", "token", "first").expect("set");
        db.set_mcp_dev_secret("s1", "token", "second").expect("set");
        assert_eq!(
            db.get_mcp_dev_secret("s1", "token").expect("get").as_deref(),
            Some("second")
        );

        db.delete_mcp_dev_secret("s1", "token").expect("delete");

        assert_eq!(db.get_mcp_dev_secret("s1", "token").expect("get"), None);
    }

    #[test]
    fn always_allow_is_granted_only_to_a_tool_that_is_on() {
        let db = Database::new_for_testing().unwrap();
        db.insert_mcp_server(&server("s1", "notes")).unwrap();
        db.replace_mcp_tools(
            "s1",
            McpProtocol::Modern,
            &[tool("s1", "on", true), tool("s1", "off", false)],
        )
        .unwrap();

        assert!(db.set_mcp_tool_always_allow("s1", "on", true).unwrap());
        assert!(!db.set_mcp_tool_always_allow("s1", "off", true).unwrap());
        assert!(!db.set_mcp_tool_always_allow("s1", "missing", true).unwrap());

        let allowed: Vec<(String, bool)> = db
            .list_mcp_tools("s1")
            .unwrap()
            .into_iter()
            .map(|t| (t.name, t.always_allow))
            .collect();
        assert_eq!(allowed, [("off".to_string(), false), ("on".to_string(), true)]);
    }

    #[test]
    fn always_allow_can_be_taken_back() {
        let db = Database::new_for_testing().unwrap();
        db.insert_mcp_server(&server("s1", "notes")).unwrap();
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "lookup", true)])
            .unwrap();
        db.set_mcp_tool_always_allow("s1", "lookup", true).unwrap();

        assert!(db.set_mcp_tool_always_allow("s1", "lookup", false).unwrap());

        assert!(!db.list_mcp_tools("s1").unwrap()[0].always_allow);
    }

    #[test]
    fn switching_a_tool_off_forgets_always_allow() {
        let db = Database::new_for_testing().unwrap();
        db.insert_mcp_server(&server("s1", "notes")).unwrap();
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "lookup", true)])
            .unwrap();
        db.set_mcp_tool_always_allow("s1", "lookup", true).unwrap();

        db.set_mcp_tool_enabled("s1", "lookup", false).unwrap();
        db.set_mcp_tool_enabled("s1", "lookup", true).unwrap();

        assert!(!db.list_mcp_tools("s1").unwrap()[0].always_allow);
    }

    #[test]
    fn renaming_a_server_keeps_its_tools() {
        let db = Database::new_for_testing().unwrap();
        db.insert_mcp_server(&server("s1", "notes")).unwrap();
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "lookup", true)])
            .unwrap();

        assert!(db.update_mcp_server("s1", "journal", None).unwrap());

        let stored = db.get_mcp_server("s1").unwrap().unwrap();
        assert_eq!(
            (stored.name.as_str(), stored.protocol),
            ("journal", Some(McpProtocol::Modern))
        );
        assert_eq!(db.list_mcp_tools("s1").unwrap().len(), 1);
    }

    #[test]
    fn pointing_a_server_elsewhere_drops_its_tools_and_protocol() {
        let db = Database::new_for_testing().unwrap();
        db.insert_mcp_server(&server("s1", "notes")).unwrap();
        db.replace_mcp_tools("s1", McpProtocol::Modern, &[tool("s1", "lookup", true)])
            .unwrap();

        assert!(db.update_mcp_server("s1", "notes", Some("other.example")).unwrap());

        let stored = db.get_mcp_server("s1").unwrap().unwrap();
        assert_eq!((stored.host.as_str(), stored.protocol), ("other.example", None));
        assert!(db.list_mcp_tools("s1").unwrap().is_empty());
    }

    #[test]
    fn updating_a_server_that_does_not_exist_reports_it() {
        let db = Database::new_for_testing().unwrap();
        assert!(!db.update_mcp_server("missing", "notes", None).unwrap());
    }
}
