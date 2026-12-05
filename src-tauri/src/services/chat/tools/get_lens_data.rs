use async_trait::async_trait;
use serde_json::{json, Value};

use super::{Tool, ToolCtx, ToolError, ToolOutput};
use crate::db::Database;
use crate::services::chat::format_date;
use crate::services::lenses;

pub struct GetLensDataTool;

#[async_trait]
impl Tool for GetLensDataTool {
    fn name(&self) -> &'static str {
        "get_lens_data"
    }

    fn description(&self) -> &'static str {
        "Read the already-extracted rows of a Lens. Pass either `lens_id` (exact) or `lens_name` (case-insensitive — looked up via list_lenses). Returns each row's extracted JSON fields plus the source email's subject and sender. Does NOT trigger a new extraction run; if the lens has zero rows, returns a hint that the user can run the lens from the UI to populate it."
    }

    fn prompt_summary(&self) -> &'static str {
        "read already-extracted rows of a Lens (by lens_id or lens_name). Does NOT trigger extraction."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "lens_id": { "type": "string", "description": "Exact lens id (from list_lenses)." },
                "lens_name": { "type": "string", "description": "Case-insensitive lens name. Used when lens_id is omitted." },
                "limit": { "type": "integer", "description": "Max rows (default 20, max 50)." },
                "offset": { "type": "integer", "description": "Offset into the result set (default 0)." }
            },
            "required": []
        })
    }

    fn is_available(&self, db: &Database) -> bool {
        db.is_lenses_enabled().unwrap_or(false)
    }

    async fn execute(&self, ctx: &ToolCtx<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        // ── Resolve lens id ──
        let lens_id_arg = args
            .get("lens_id")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let lens_name_arg = args
            .get("lens_name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());

        let (lens_id, lens_name) = match (lens_id_arg, lens_name_arg) {
            (Some(id), _) => (id.to_string(), None),
            (None, Some(name)) => match resolve_lens_by_name(ctx, name) {
                Ok(Some((id, real_name))) => (id, Some(real_name)),
                Ok(None) => {
                    return Ok(ToolOutput::text(format!(
                        "No lens matched \"{name}\". Call list_lenses to see what's available."
                    )));
                }
                Err(e) => return Ok(ToolOutput::text(format!("Lens lookup error: {e}"))),
            },
            (None, None) => {
                return Ok(ToolOutput::text("Error: provide either `lens_id` or `lens_name`."));
            }
        };

        let limit = args.get("limit").and_then(|v| v.as_i64()).unwrap_or(20).clamp(1, 50);
        let offset = args.get("offset").and_then(|v| v.as_i64()).unwrap_or(0).max(0);

        let page = match lenses::get_lens_rows_for_account(ctx.db, &lens_id, ctx.account_id, None, limit, offset) {
            Ok(p) => p,
            Err(e) => return Ok(ToolOutput::text(format!("Lens data error: {e}"))),
        };

        if page.rows.is_empty() {
            // Don't trigger extraction — the user only asked to *see* the data.
            // Provide a hint so the chat can suggest the next action.
            let label = lens_name.unwrap_or_else(|| lens_id.clone());
            return Ok(ToolOutput::text(format!(
                "Lens \"{label}\" has no extracted rows yet. Run the lens from the sidebar (Lenses → {label}) to populate it."
            )));
        }

        let mut out = String::new();
        let mut email_refs: Vec<String> = Vec::with_capacity(page.rows.len());
        for r in &page.rows {
            if !email_refs.contains(&r.email_id) {
                email_refs.push(r.email_id.clone());
            }
            let data = serde_json::to_string(&r.data).unwrap_or_else(|_| "{}".into());
            out.push_str(&format!(
                "- email_id={} subject=\"{}\" sender=\"{}\" date={} data={}\n",
                r.email_id,
                r.email_subject,
                r.email_sender,
                format_date(r.email_timestamp),
                data,
            ));
        }
        Ok(ToolOutput::text_with_email_refs(out, email_refs))
    }
}

/// Case-insensitive name resolution against `list_lenses`. Returns the
/// (id, real_name) pair so callers can show the canonical capitalisation
/// back in error messages. Returns Ok(None) for no match.
fn resolve_lens_by_name(
    ctx: &ToolCtx<'_>,
    name: &str,
) -> Result<Option<(String, String)>, crate::models::error::AppError> {
    let needle = name.to_ascii_lowercase();
    let visible = lenses::list_lenses_for_account(ctx.db, ctx.account_id)?;
    for l in &visible {
        if l.name.to_ascii_lowercase() == needle {
            return Ok(Some((l.id.clone(), l.name.clone())));
        }
    }
    // Fall back to substring match in case the user gave a partial name.
    for l in &visible {
        if l.name.to_ascii_lowercase().contains(&needle) {
            return Ok(Some((l.id.clone(), l.name.clone())));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::db::Database;

    fn enabled_db() -> Arc<Database> {
        let db = Database::new_for_testing().expect("db");
        db.set_preference("lenses_enabled", "true").unwrap();
        Arc::new(db)
    }

    #[tokio::test]
    async fn missing_both_args_returns_validation_error() {
        let db = enabled_db();
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &[],
            page: None,
        };
        let out = GetLensDataTool.execute(&ctx, serde_json::json!({})).await.unwrap();
        assert!(out.text.starts_with("Error:"));
    }

    #[tokio::test]
    async fn unknown_lens_name_returns_helpful_hint() {
        let db = enabled_db();
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &[],
            page: None,
        };
        let out = GetLensDataTool
            .execute(&ctx, serde_json::json!({ "lens_name": "Receipts" }))
            .await
            .unwrap();
        assert!(out.text.contains("No lens matched"), "got: {}", out.text);
    }

    #[test]
    fn gated_off_when_lenses_disabled() {
        let db = Database::new_for_testing().expect("db");
        db.set_preference("lenses_enabled", "false").unwrap();
        assert!(!GetLensDataTool.is_available(&db));
    }

    #[tokio::test]
    async fn get_lens_data_populates_email_refs_for_returned_rows() {
        use crate::models::lens::{CreateLensInput, LensColumn, LensColumnType, LensSchema, LensScope};
        let db = enabled_db();
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at)
                 VALUES ('acc', 'gmail', 'me@example.com', 'Me', 0)",
                [],
            )
            .unwrap();
        let email =
            crate::services::attachments::tests::make_email("acc", "e-lens-1", "billing@acme.example", "Invoice #42");
        db.insert_email(&email).unwrap();
        let lens = db
            .create_lens(&CreateLensInput {
                name: "Invoices".into(),
                icon: None,
                template_key: None,
                account_id: Some("acc".into()),
                scope: LensScope::default(),
                schema: LensSchema {
                    columns: vec![LensColumn {
                        key: "vendor".into(),
                        label: "Vendor".into(),
                        column_type: LensColumnType::Text,
                        required: true,
                        enum_values: None,
                        description: String::new(),
                        is_unique_key: false,
                    }],
                },
                prompt_text: "Extract vendor".into(),
                model_provider: None,
                model_name: None,
            })
            .unwrap();
        db.upsert_lens_row(
            &lens.id,
            "e-lens-1",
            "acc",
            r#"{"vendor":"Acme"}"#,
            1,
            email.timestamp,
            "ok",
            None,
        )
        .unwrap();

        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &[],
            page: None,
        };
        let out = GetLensDataTool
            .execute(&ctx, serde_json::json!({ "lens_id": lens.id }))
            .await
            .unwrap();
        assert!(out.text.contains("email_id=e-lens-1"), "{}", out.text);
        assert_eq!(out.email_refs, vec!["e-lens-1".to_string()]);
    }

    #[tokio::test]
    async fn get_lens_data_blocks_foreign_account_lenses_and_global_lens_foreign_rows() {
        use crate::models::lens::{CreateLensInput, LensColumn, LensColumnType, LensSchema, LensScope};
        let db = enabled_db();
        for (id, addr) in [("acc-a", "a@example.com"), ("acc-b", "b@example.com")] {
            db.connection()
                .execute(
                    "INSERT INTO accounts (id, provider, email, name, created_at) VALUES (?1, 'gmail', ?2, ?1, 0)",
                    rusqlite::params![id, addr],
                )
                .unwrap();
        }
        let email_a =
            crate::services::attachments::tests::make_email("acc-a", "e-a-1", "vendor@a.example", "Invoice A");
        let email_b =
            crate::services::attachments::tests::make_email("acc-b", "e-b-1", "secret@b.example", "Confidential B");
        db.insert_email(&email_a).unwrap();
        db.insert_email(&email_b).unwrap();

        let schema = LensSchema {
            columns: vec![LensColumn {
                key: "vendor".into(),
                label: "Vendor".into(),
                column_type: LensColumnType::Text,
                required: true,
                enum_values: None,
                description: String::new(),
                is_unique_key: false,
            }],
        };

        // 1. Account-B-scoped lens queried from Account A by id or name -> denied.
        let foreign_lens = db
            .create_lens(&CreateLensInput {
                name: "B Secrets".into(),
                icon: None,
                template_key: None,
                account_id: Some("acc-b".into()),
                scope: LensScope::default(),
                schema: schema.clone(),
                prompt_text: "Extract".into(),
                model_provider: None,
                model_name: None,
            })
            .unwrap();
        db.upsert_lens_row(
            &foreign_lens.id,
            "e-b-1",
            "acc-b",
            r#"{"vendor":"SecretCorp"}"#,
            1,
            email_b.timestamp,
            "ok",
            None,
        )
        .unwrap();

        let ctx_a = ToolCtx {
            db: &db,
            account_id: "acc-a",
            categories: &[],
            page: None,
        };
        let by_id = GetLensDataTool
            .execute(&ctx_a, serde_json::json!({ "lens_id": foreign_lens.id }))
            .await
            .unwrap();
        assert!(!by_id.text.contains("SecretCorp"), "leaked by id: {}", by_id.text);
        assert!(by_id.email_refs.is_empty());

        let by_name = GetLensDataTool
            .execute(&ctx_a, serde_json::json!({ "lens_name": "B Secrets" }))
            .await
            .unwrap();
        assert!(
            by_name.text.contains("No lens matched"),
            "leaked by name: {}",
            by_name.text
        );
        assert!(by_name.email_refs.is_empty());

        // 2. Global lens with mixed A + B rows queried from Account A -> only A's row.
        let global_lens = db
            .create_lens(&CreateLensInput {
                name: "All Invoices".into(),
                icon: None,
                template_key: None,
                account_id: None,
                scope: LensScope::default(),
                schema,
                prompt_text: "Extract".into(),
                model_provider: None,
                model_name: None,
            })
            .unwrap();
        db.upsert_lens_row(
            &global_lens.id,
            "e-a-1",
            "acc-a",
            r#"{"vendor":"Alpha"}"#,
            1,
            email_a.timestamp,
            "ok",
            None,
        )
        .unwrap();
        db.upsert_lens_row(
            &global_lens.id,
            "e-b-1",
            "acc-b",
            r#"{"vendor":"SecretCorp"}"#,
            1,
            email_b.timestamp,
            "ok",
            None,
        )
        .unwrap();

        let global_out = GetLensDataTool
            .execute(&ctx_a, serde_json::json!({ "lens_id": global_lens.id }))
            .await
            .unwrap();
        assert!(global_out.text.contains("email_id=e-a-1"), "{}", global_out.text);
        assert!(global_out.text.contains("Alpha"), "{}", global_out.text);
        assert!(
            !global_out.text.contains("e-b-1"),
            "leaked foreign row: {}",
            global_out.text
        );
        assert!(
            !global_out.text.contains("SecretCorp"),
            "leaked foreign data: {}",
            global_out.text
        );
        assert_eq!(global_out.email_refs, vec!["e-a-1".to_string()]);
    }
}
