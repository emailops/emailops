use async_trait::async_trait;
use serde_json::{json, Value};

use super::{Tool, ToolCtx, ToolError, ToolOutput};
use crate::db::Database;
use crate::services::lenses;

pub struct ListLensesTool;

#[async_trait]
impl Tool for ListLensesTool {
    fn name(&self) -> &'static str {
        "list_lenses"
    }

    fn description(&self) -> &'static str {
        "List the user's saved Lenses (custom AI-extracted views of the mailbox like 'Invoices', 'Job applicants'). Each row returns id, name, icon, the account it's scoped to, whether it's enabled, and the count of already-extracted rows. Call this BEFORE `get_lens_data` whenever the user names a lens informally so you can resolve the id."
    }

    fn prompt_summary(&self) -> &'static str {
        "list user-defined Lenses (custom AI views of the mailbox). Call BEFORE get_lens_data to resolve a lens name to its id."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {},
            "required": []
        })
    }

    fn is_available(&self, db: &Database) -> bool {
        db.is_lenses_enabled().unwrap_or(false)
    }

    async fn execute(&self, ctx: &ToolCtx<'_>, _args: Value) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(
            match lenses::list_lenses_for_account(ctx.db, ctx.account_id) {
                Ok(items) if items.is_empty() => "No lenses defined.".to_string(),
                Ok(items) => {
                    let mut out = String::new();
                    for l in &items {
                        out.push_str(&format!(
                            "- id={} name=\"{}\" icon={} enabled={} rows={}\n",
                            l.id,
                            l.name,
                            l.icon.as_deref().unwrap_or("-"),
                            l.is_enabled,
                            l.row_count,
                        ));
                    }
                    out
                }
                Err(e) => format!("Lens list error: {}", e),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::db::Database;

    #[test]
    fn gated_off_when_lenses_disabled() {
        let db = Database::new_for_testing().expect("db");
        db.set_preference("lenses_enabled", "false").unwrap();
        assert!(!ListLensesTool.is_available(&db));
    }

    #[test]
    fn available_when_lenses_enabled() {
        let db = Database::new_for_testing().expect("db");
        db.set_preference("lenses_enabled", "true").unwrap();
        assert!(ListLensesTool.is_available(&db));
    }

    #[tokio::test]
    async fn empty_when_no_lenses() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.set_preference("lenses_enabled", "true").unwrap();
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &[],
            page: None,
        };
        let out = ListLensesTool.execute(&ctx, serde_json::json!({})).await.unwrap();
        assert_eq!(out.text, "No lenses defined.");
    }

    #[tokio::test]
    async fn excludes_lenses_scoped_to_other_accounts_and_foreign_row_counts() {
        use crate::models::lens::{CreateLensInput, LensColumn, LensColumnType, LensSchema, LensScope};
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.set_preference("lenses_enabled", "true").unwrap();
        for (id, addr) in [("acc-a", "a@example.com"), ("acc-b", "b@example.com")] {
            db.connection()
                .execute(
                    "INSERT INTO accounts (id, provider, email, name, created_at) VALUES (?1, 'gmail', ?2, ?1, 0)",
                    rusqlite::params![id, addr],
                )
                .unwrap();
        }
        let email_b = crate::services::attachments::tests::make_email("acc-b", "e-b-1", "hr@corp.example", "Salary");
        db.insert_email(&email_b).unwrap();

        let schema = LensSchema {
            columns: vec![LensColumn {
                key: "note".into(),
                label: "Note".into(),
                column_type: LensColumnType::Text,
                required: false,
                enum_values: None,
                description: String::new(),
                is_unique_key: false,
            }],
        };
        let foreign = db
            .create_lens(&CreateLensInput {
                name: "Private B".into(),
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
        let global = db
            .create_lens(&CreateLensInput {
                name: "Shared Global".into(),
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
        db.upsert_lens_row(&global.id, "e-b-1", "acc-b", r#"{"note":"secret"}"#, 1, 100, "ok", None)
            .unwrap();

        let ctx = ToolCtx {
            db: &db,
            account_id: "acc-a",
            categories: &[],
            page: None,
        };
        let out = ListLensesTool.execute(&ctx, serde_json::json!({})).await.unwrap();
        assert!(!out.text.contains(&foreign.id), "must hide foreign lens: {}", out.text);
        assert!(!out.text.contains("Private B"), "must hide foreign name: {}", out.text);
        assert!(
            out.text.contains(&format!("id={} name=\"Shared Global\"", global.id)),
            "global lens remains visible: {}",
            out.text
        );
        assert!(
            out.text.contains("rows=0"),
            "global lens must not count foreign account rows: {}",
            out.text
        );
    }
}
