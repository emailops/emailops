//! Why an external tool server could not be added, refreshed or called.
//!
//! Every problem has a stable `code()` and structured `params()` so the UI
//! translates it (`errors:codes.<code>` on the frontend), and an English
//! `Display` that is the CLI text, the log line and what the chat model reads
//! when a call fails.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpProblem {
    #[error("the server name must be 1 to 24 lowercase letters, digits or hyphens")]
    InvalidName,
    #[error("a server named \"{name}\" already exists")]
    NameTaken { name: String },
    #[error("invalid server URL: {detail}")]
    InvalidUrl { detail: String },
    #[error("sending data to {host} needs your confirmation")]
    DisclosureRequired { host: String },
    #[error("no such external server or tool")]
    NotFound,
    /// The row exists but its URL is not in the vault (a backup restored on
    /// another machine).
    #[error("this server has no stored URL; edit it and type its URL again")]
    NeedsReadding,
    /// The server no longer speaks the protocol generation stored for it.
    #[error("the server changed; update its tools in Settings")]
    NeedsRefresh,
    #[error("this tool cannot be offered to the assistant ({reason})")]
    ToolNotOfferable { reason: String },
    #[error("enabling this tool needs {needed} characters; {used} of {limit} are in use")]
    CatalogFull { used: usize, needed: usize, limit: usize },
    #[error("the server could not be reached: {detail}")]
    Unreachable { detail: String },
    #[error("the server rejected the token")]
    Unauthorized,
    #[error("the server did not answer in time")]
    Timeout,
    #[error("the server sent an unexpected answer: {detail}")]
    BadResponse { detail: String },
}

impl McpProblem {
    /// Stable translation key suffix; renaming one breaks translations.
    pub fn code(&self) -> &'static str {
        match self {
            McpProblem::InvalidName => "mcp_invalid_name",
            McpProblem::NameTaken { .. } => "mcp_name_taken",
            McpProblem::InvalidUrl { .. } => "mcp_invalid_url",
            McpProblem::DisclosureRequired { .. } => "mcp_disclosure_required",
            McpProblem::NotFound => "mcp_not_found",
            McpProblem::NeedsReadding => "mcp_needs_readding",
            McpProblem::NeedsRefresh => "mcp_needs_refresh",
            McpProblem::ToolNotOfferable { .. } => "mcp_tool_not_offerable",
            McpProblem::CatalogFull { .. } => "mcp_catalog_full",
            McpProblem::Unreachable { .. } => "mcp_unreachable",
            McpProblem::Unauthorized => "mcp_unauthorized",
            McpProblem::Timeout => "mcp_timeout",
            McpProblem::BadResponse { .. } => "mcp_bad_response",
        }
    }

    /// Values the translated message interpolates.
    pub fn params(&self) -> BTreeMap<&'static str, String> {
        let mut p = BTreeMap::new();
        match self {
            McpProblem::NameTaken { name } => {
                p.insert("name", name.clone());
            }
            McpProblem::InvalidUrl { detail }
            | McpProblem::Unreachable { detail }
            | McpProblem::BadResponse { detail } => {
                p.insert("detail", detail.clone());
            }
            McpProblem::DisclosureRequired { host } => {
                p.insert("host", host.clone());
            }
            McpProblem::ToolNotOfferable { reason } => {
                p.insert("reason", reason.clone());
            }
            McpProblem::CatalogFull { used, needed, limit } => {
                p.insert("used", used.to_string());
                p.insert("needed", needed.to_string());
                p.insert("limit", limit.to_string());
            }
            McpProblem::InvalidName
            | McpProblem::NotFound
            | McpProblem::NeedsReadding
            | McpProblem::NeedsRefresh
            | McpProblem::Unauthorized
            | McpProblem::Timeout => {}
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_catalog_reports_the_three_sizes() {
        let problem = McpProblem::CatalogFull {
            used: 3_900,
            needed: 400,
            limit: 4_000,
        };

        assert_eq!(problem.code(), "mcp_catalog_full");
        let params = problem.params();
        assert_eq!(params.get("used").map(String::as_str), Some("3900"));
        assert_eq!(params.get("needed").map(String::as_str), Some("400"));
        assert_eq!(params.get("limit").map(String::as_str), Some("4000"));
    }

    #[test]
    fn a_missing_confirmation_names_the_host() {
        let problem = McpProblem::DisclosureRequired {
            host: "tools.example.com".to_string(),
        };

        assert_eq!(problem.code(), "mcp_disclosure_required");
        assert_eq!(
            problem.params().get("host").map(String::as_str),
            Some("tools.example.com")
        );
    }
}
