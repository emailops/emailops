use async_trait::async_trait;
use serde_json::{json, Value};

use super::{Tool, ToolCtx, ToolError, ToolOutput};
use crate::services::chat::format_date;
use crate::services::memory;

pub struct ListOpenThreadsTool;

#[async_trait]
impl Tool for ListOpenThreadsTool {
    fn name(&self) -> &'static str {
        "list_open_threads"
    }

    fn description(&self) -> &'static str {
        "Return threads with open conversational state — who owes the next reply, summary, deadline. Useful for 'what am I waiting on', 'what did I leave hanging'. This is reply state, not read state: for mail the user has not read, use search_emails with unread=true."
    }

    fn prompt_summary(&self) -> &'static str {
        "list threads awaiting a reply (who owes it, deadlines) — not unread mail."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "awaiting": { "type": "string", "description": "Filter by who owes the next reply: user, them, resolved. Default: any non-resolved." },
                "limit": { "type": "integer", "description": "Max threads (default 10)." }
            },
            "required": []
        })
    }

    async fn execute(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let awaiting = args.get("awaiting").and_then(|v| v.as_str());
        let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(10).clamp(1, 50) as i32;
        match memory::list_open_threads(ctx.db, ctx.account_id, awaiting, limit) {
            Ok(threads) if threads.is_empty() => Ok(ToolOutput::text("No open threads.")),
            Ok(threads) => {
                // Who wrote last and which email to link: without them the
                // model named the user as the sender and invented ids.
                let thread_ids: Vec<String> = threads.iter().map(|t| t.thread_id.clone()).collect();
                let inbound = match ctx.db.latest_inbound_by_thread(ctx.account_id, &thread_ids) {
                    Ok(inbound) => inbound,
                    Err(e) => return Ok(ToolOutput::text(format!("Thread list error: {}", e))),
                };
                let mut out = String::new();
                let mut email_refs: Vec<String> = Vec::new();
                for t in &threads {
                    let summary = t.summary.clone().unwrap_or_default();
                    let deadline = t.deadline_at.map(format_date).unwrap_or_else(|| "-".into());
                    let last_inbound = inbound
                        .get(&t.thread_id)
                        .map(|e| {
                            if !email_refs.contains(&e.email_id) {
                                email_refs.push(e.email_id.clone());
                            }
                            let from = if e.sender.trim().is_empty() {
                                e.sender_email.clone()
                            } else {
                                format!("{} <{}>", e.sender, e.sender_email)
                            };
                            format!(
                                " from=\"{}\" last_inbound={} email_id={}",
                                from,
                                format_date(e.timestamp),
                                e.email_id
                            )
                        })
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "- thread_id={} awaiting={}{} deadline={} summary=\"{}\"\n",
                        t.thread_id, t.awaiting, last_inbound, deadline, summary
                    ));
                }
                Ok(ToolOutput::text_with_email_refs(out, email_refs))
            }
            Err(e) => Ok(ToolOutput::text(format!("Thread list error: {}", e))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::db::Database;

    #[tokio::test]
    async fn list_open_threads_populates_email_refs_for_latest_inbound() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at)
                 VALUES ('acc', 'gmail', 'me@example.com', 'Me', 0)",
                [],
            )
            .unwrap();
        let email = crate::services::attachments::tests::make_email("acc", "in-1", "nadia@example.org", "Re: Contract");
        db.insert_email(&email).unwrap();
        db.upsert_thread_state(&crate::models::ThreadState {
            account_id: "acc".into(),
            thread_id: email.thread_id.clone(),
            awaiting: "user".into(),
            last_inbound_at: Some(1_700_000_000),
            last_outbound_at: None,
            last_touched_at: 1_700_000_000,
            summary: Some("Awaiting reply".into()),
            commitment: None,
            deadline_at: None,
            participants: vec!["nadia@example.org".into()],
            updated_at: 1_700_000_000,
        })
        .unwrap();

        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &[],
            page: None,
        };
        let out = ListOpenThreadsTool
            .execute(&ctx, serde_json::json!({"awaiting": "user"}))
            .await
            .unwrap();
        assert!(out.text.contains("email_id=in-1"), "{}", out.text);
        assert_eq!(out.email_refs, vec!["in-1".to_string()]);
    }
}
