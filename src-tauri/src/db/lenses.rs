//! CRUD operations for the Lenses feature.
//!
//! Writes go through `connection()`. Reads use `reader()` so concurrent
//! Lens queries don't serialize behind the write mutex.

use rusqlite::{params, OptionalExtension};

use crate::models::error::{AppError, Result};
use crate::models::lens::{
    ChartAggregate, ChartPeriod, ColumnFilter, ColumnValueCount, CreateLensInput, Lens, LensChart, LensChartBucket,
    LensColumnType, LensRow, LensRowsPage, LensRunFailure, LensRunKind, LensSchema, LensScope, LensStatus, LensSummary,
    SortSpec, UpdateLensInput,
};

use super::Database;

/// (run_id, kind, processed, total, succeeded, failed)
pub type LensRunProgress = (String, String, i64, i64, i64, i64);

/// A Lens's unique-key JSON path (if any) and its `(key, type)` columns.
type LensSchemaCols = (Option<String>, Vec<(String, crate::models::lens::LensColumnType)>);

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn row_to_lens(row: &rusqlite::Row<'_>) -> rusqlite::Result<Lens> {
    let scope_json: String = row.get(5)?;
    let schema_json: String = row.get(6)?;
    let scope: LensScope = serde_json::from_str(&scope_json)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e)))?;
    let schema: LensSchema = serde_json::from_str(&schema_json)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(e)))?;
    let chart: Option<LensChart> = row
        .get::<_, Option<String>>(15)?
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(15, rusqlite::types::Type::Text, Box::new(e)))?;
    Ok(Lens {
        id: row.get(0)?,
        name: row.get(1)?,
        icon: row.get(2)?,
        template_key: row.get(3)?,
        account_id: row.get(4)?,
        scope,
        schema,
        prompt_text: row.get(7)?,
        prompt_version: row.get(8)?,
        model_provider: row.get(9)?,
        model_name: row.get(10)?,
        is_enabled: row.get::<_, i64>(11)? != 0,
        sort_order: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        chart,
    })
}

const LENS_COLS: &str = "id, name, icon, template_key, account_id, scope_json, schema_json, \
    prompt_text, prompt_version, model_provider, model_name, is_enabled, sort_order, created_at, updated_at, \
    chart_json";

impl Database {
    // ── Lens CRUD ──────────────────────────────────────────────────────────

    pub fn list_lenses(&self) -> Result<Vec<LensSummary>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT l.id, l.name, l.icon, l.template_key, l.account_id, l.is_enabled, \
                    l.sort_order, l.prompt_version, \
                    (SELECT COUNT(*) FROM lens_rows r JOIN emails e ON e.id = r.email_id \
                     WHERE r.lens_id = l.id AND r.status = 'ok' AND e.is_deleted = 0) AS row_count \
             FROM lenses l \
             ORDER BY l.sort_order ASC, l.created_at ASC",
        )?;
        let items = stmt
            .query_map([], |row| {
                Ok(LensSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    icon: row.get(2)?,
                    template_key: row.get(3)?,
                    account_id: row.get(4)?,
                    is_enabled: row.get::<_, i64>(5)? != 0,
                    sort_order: row.get(6)?,
                    prompt_version: row.get(7)?,
                    row_count: row.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(items)
    }

    /// Lenses visible to `account_id`: global lenses (`account_id IS NULL`)
    /// plus lenses scoped to `account_id`, with `row_count` counting ONLY rows
    /// belonging to `account_id`. Used by chat tools so cross-account lenses
    /// and foreign row counts are never exposed.
    pub fn list_lenses_for_account(&self, account_id: &str) -> Result<Vec<LensSummary>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT l.id, l.name, l.icon, l.template_key, l.account_id, l.is_enabled, \
                    l.sort_order, l.prompt_version, \
                    (SELECT COUNT(*) FROM lens_rows r JOIN emails e ON e.id = r.email_id \
                     WHERE r.lens_id = l.id AND r.account_id = ?1 AND r.status = 'ok' AND e.is_deleted = 0) AS row_count \
             FROM lenses l \
             WHERE l.account_id IS NULL OR l.account_id = ?1 \
             ORDER BY l.sort_order ASC, l.created_at ASC",
        )?;
        let items = stmt
            .query_map(params![account_id], |row| {
                Ok(LensSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    icon: row.get(2)?,
                    template_key: row.get(3)?,
                    account_id: row.get(4)?,
                    is_enabled: row.get::<_, i64>(5)? != 0,
                    sort_order: row.get(6)?,
                    prompt_version: row.get(7)?,
                    row_count: row.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(items)
    }

    pub fn get_lens(&self, lens_id: &str) -> Result<Lens> {
        let conn = self.reader();
        let sql = format!("SELECT {LENS_COLS} FROM lenses WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        let lens = stmt
            .query_row(params![lens_id], row_to_lens)
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("Lens {lens_id} not found")))?;
        Ok(lens)
    }

    pub fn create_lens(&self, input: &CreateLensInput) -> Result<Lens> {
        let conn = self.connection();
        let now = now_secs();
        let id = uuid::Uuid::new_v4().to_string();
        let scope_json = serde_json::to_string(&input.scope)?;
        let schema_json = serde_json::to_string(&input.schema)?;

        // Append to the end by default.
        let next_order: i64 = conn
            .query_row("SELECT COALESCE(MAX(sort_order), 0) + 1 FROM lenses", [], |row| {
                row.get(0)
            })
            .unwrap_or(1);

        conn.execute(
            "INSERT INTO lenses (id, name, icon, template_key, account_id, scope_json, schema_json, \
                                 prompt_text, prompt_version, model_provider, model_name, \
                                 is_enabled, sort_order, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, 1, ?11, ?12, ?12)",
            params![
                id,
                input.name,
                input.icon,
                input.template_key,
                input.account_id,
                scope_json,
                schema_json,
                input.prompt_text,
                input.model_provider,
                input.model_name,
                next_order,
                now,
            ],
        )?;
        drop(conn);
        self.get_lens(&id)
    }

    pub fn update_lens(&self, lens_id: &str, input: &UpdateLensInput) -> Result<Lens> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        let existing: Lens = tx
            .query_row(
                &format!("SELECT {LENS_COLS} FROM lenses WHERE id = ?1"),
                params![lens_id],
                row_to_lens,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("Lens {lens_id} not found")))?;

        // Bump prompt_version atomically inside the write transaction when prompt
        // or schema changes — drives the "N rows need re-extraction" banner.
        let new_prompt = input.prompt_text.clone().unwrap_or(existing.prompt_text.clone());
        let new_schema = input.schema.clone().unwrap_or(existing.schema.clone());
        let prompt_changed = new_prompt != existing.prompt_text;
        let schema_changed = serde_json::to_string(&new_schema)? != serde_json::to_string(&existing.schema)?;
        let new_version = if prompt_changed || schema_changed {
            existing.prompt_version + 1
        } else {
            existing.prompt_version
        };

        let new_name = input.name.clone().unwrap_or(existing.name.clone());
        let new_icon = match &input.icon {
            Some(v) => Some(v.clone()),
            None => existing.icon.clone(),
        };
        let new_account_id = match &input.account_id {
            Some(opt) => opt.clone(),
            None => existing.account_id.clone(),
        };
        let new_scope = input.scope.clone().unwrap_or(existing.scope);
        let new_provider = match &input.model_provider {
            Some(opt) => opt.clone(),
            None => existing.model_provider.clone(),
        };
        let new_model = match &input.model_name {
            Some(opt) => opt.clone(),
            None => existing.model_name.clone(),
        };
        let new_enabled = input.is_enabled.unwrap_or(existing.is_enabled);
        let new_order = input.sort_order.unwrap_or(existing.sort_order);

        let scope_json = serde_json::to_string(&new_scope)?;
        let schema_json = serde_json::to_string(&new_schema)?;

        tx.execute(
            "UPDATE lenses SET name = ?1, icon = ?2, account_id = ?3, scope_json = ?4, \
                                schema_json = ?5, prompt_text = ?6, prompt_version = ?7, \
                                model_provider = ?8, model_name = ?9, is_enabled = ?10, \
                                sort_order = ?11, updated_at = ?12 \
             WHERE id = ?13",
            params![
                new_name,
                new_icon,
                new_account_id,
                scope_json,
                schema_json,
                new_prompt,
                new_version,
                new_provider,
                new_model,
                new_enabled as i64,
                new_order,
                now_secs(),
                lens_id,
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.get_lens(lens_id)
    }

    /// A copy of the Lens under `new_name`: same scope, columns, prompt, model
    /// and chart, no rows. A duplicate is always a custom Lens, so the
    /// template link is cleared. The chart is copied as saved, without a new
    /// check: the copy has the same columns, so a chart the original can no
    /// longer draw is reported the same way on both.
    pub fn duplicate_lens(&self, lens_id: &str, new_name: &str) -> Result<Lens> {
        let existing = self.get_lens(lens_id)?;
        let copy = self.create_lens(&CreateLensInput {
            name: new_name.to_string(),
            icon: existing.icon,
            template_key: None,
            account_id: existing.account_id,
            scope: existing.scope,
            schema: existing.schema,
            prompt_text: existing.prompt_text,
            model_provider: existing.model_provider,
            model_name: existing.model_name,
        })?;
        if existing.chart.is_none() {
            return Ok(copy);
        }
        self.connection().execute(
            "UPDATE lenses SET chart_json = (SELECT chart_json FROM lenses WHERE id = ?1) WHERE id = ?2",
            params![lens_id, copy.id],
        )?;
        self.get_lens(&copy.id)
    }

    pub fn delete_lens(&self, lens_id: &str) -> Result<()> {
        let mut conn = self.connection();
        // The production inline schema does not declare ON DELETE CASCADE on
        // the lens_* child tables, so we clean them up explicitly inside a
        // single transaction to keep state consistent if any step fails.
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM lens_rows WHERE lens_id = ?1", params![lens_id])?;
        tx.execute("DELETE FROM lens_exclusions WHERE lens_id = ?1", params![lens_id])?;
        tx.execute("DELETE FROM lens_runs WHERE lens_id = ?1", params![lens_id])?;
        let affected = tx.execute("DELETE FROM lenses WHERE id = ?1", params![lens_id])?;
        if affected == 0 {
            return Err(AppError::NotFound(format!("Lens {lens_id} not found")));
        }
        tx.commit()?;
        Ok(())
    }

    // ── Rows ───────────────────────────────────────────────────────────────

    /// Upsert an extracted row. `overrides_json` on the existing row is preserved
    /// — this is the rule that lets users edit cells without fearing re-extraction.
    /// So is an exclusion: only the user puts a row back in the Lens.
    pub fn upsert_lens_row(
        &self,
        lens_id: &str,
        email_id: &str,
        account_id: &str,
        extracted_json: &str,
        prompt_version: i64,
        email_timestamp: i64,
        status: &str,
        error_message: Option<&str>,
    ) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO lens_rows (lens_id, email_id, account_id, extracted_json, overrides_json, \
                                    prompt_version, email_timestamp, extracted_at, status, error_message) \
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(lens_id, email_id) DO UPDATE SET \
                extracted_json = excluded.extracted_json, \
                prompt_version = excluded.prompt_version, \
                email_timestamp = excluded.email_timestamp, \
                extracted_at = excluded.extracted_at, \
                status = CASE status WHEN 'excluded' THEN status ELSE excluded.status END, \
                error_message = excluded.error_message",
            params![
                lens_id,
                email_id,
                account_id,
                extracted_json,
                prompt_version,
                email_timestamp,
                now_secs(),
                status,
                error_message,
            ],
        )?;
        Ok(())
    }

    /// Unique-key JSON path and `(key, type)` of every column, from the Lens
    /// schema. The column list whitelists user-supplied keys before they are
    /// spliced into a JSON path.
    fn lens_schema_cols(&self, lens_id: &str) -> Result<LensSchemaCols> {
        let conn = self.reader();
        let schema_json: Option<String> = conn
            .query_row(
                "SELECT schema_json FROM lenses WHERE id = ?1",
                params![lens_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(
            match schema_json.and_then(|s| serde_json::from_str::<crate::models::lens::LensSchema>(&s).ok()) {
                Some(schema) => schema_cols(schema),
                None => (None, Vec::new()),
            },
        )
    }

    /// Returns rows for a Lens with overrides merged, restricted strictly to
    /// rows belonging to `account_id`. Used by account-scoped chat tools.
    pub fn get_lens_rows_for_account(
        &self,
        lens_id: &str,
        account_id: &str,
        sort: Option<&SortSpec>,
        limit: i64,
        offset: i64,
    ) -> Result<LensRowsPage> {
        self.get_lens_rows_scoped(lens_id, Some(account_id), sort, &[], limit, offset)
    }

    /// Returns rows for a Lens with overrides merged. See
    /// [`Self::get_lens_rows_filtered`].
    pub fn get_lens_rows(
        &self,
        lens_id: &str,
        sort: Option<&SortSpec>,
        limit: i64,
        offset: i64,
    ) -> Result<LensRowsPage> {
        self.get_lens_rows_filtered(lens_id, sort, &[], limit, offset)
    }

    /// Distinct values of one column across the Lens's visible rows (as the
    /// table shows them, one per unique-key value), with their row counts:
    /// empty cells first, then values A→Z. Feeds the Excel-style column
    /// filter, so ticking one value keeps exactly its count of rows. An
    /// unknown key yields nothing.
    pub fn get_lens_column_values(&self, lens_id: &str, key: &str) -> Result<Vec<ColumnValueCount>> {
        let (unique_key, schema_cols) = self.lens_schema_cols(lens_id)?;
        if !schema_cols.iter().any(|(k, _)| k == key) {
            return Ok(Vec::new());
        }
        // `key` is whitelisted against the schema above.
        let value = effective_value_sql(key);
        let mut binds: Vec<rusqlite::types::Value> = vec![lens_id.to_string().into()];
        let visible = visible_rows_cte(None, &[], unique_key.as_deref(), &schema_cols, &mut binds)?;
        let sql = format!(
            "{visible} \
             SELECT NULLIF({value}, '') AS v, COUNT(*) FROM visible r \
             GROUP BY v ORDER BY v IS NOT NULL, v COLLATE NOCASE"
        );
        let conn = self.reader();
        let mut stmt = conn.prepare(&sql)?;
        let values = stmt
            .query_map(rusqlite::params_from_iter(binds.iter()), |row| {
                Ok(ColumnValueCount {
                    value: row.get(0)?,
                    count: row.get(1)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(values)
    }

    /// Returns rows for a Lens with overrides merged. Sort happens client-side
    /// over the page for v1 (PRD §7.1: extracted columns aren't indexed).
    /// When the schema has a column with `is_unique_key = true`, rows are
    /// deduplicated by that column's value — only the most recent email per
    /// unique value is returned (null/empty values each keep their own row).
    /// `total = -1` when not computed.
    /// `filters` keep only rows matching every column filter (see
    /// [`ColumnFilter`]); filters on keys outside the schema are ignored.
    pub fn get_lens_rows_filtered(
        &self,
        lens_id: &str,
        sort: Option<&SortSpec>,
        filters: &[ColumnFilter],
        limit: i64,
        offset: i64,
    ) -> Result<LensRowsPage> {
        self.get_lens_rows_scoped(lens_id, None, sort, filters, limit, offset)
    }

    fn get_lens_rows_scoped(
        &self,
        lens_id: &str,
        account_id: Option<&str>,
        sort: Option<&SortSpec>,
        filters: &[ColumnFilter],
        limit: i64,
        offset: i64,
    ) -> Result<LensRowsPage> {
        // Resolve unique-key column + schema columns from the lens schema.
        // The columns vec is used to whitelist `sort.key` so user-supplied input
        // can't be spliced into the ORDER BY clause, and to pick the right
        // numeric/text comparator for the sort key.
        let (unique_key, schema_cols) = self.lens_schema_cols(lens_id)?;

        // Build the ORDER BY fragment. The column expression is one of:
        //   - `email_timestamp` (default / "emailTimestamp" key)
        //   - the effective value (a hand edit wins over the extracted one),
        //     as a number for Number / Currency columns (`numeric_value_sql`)
        //     so "93.12" and "217.80" sort numerically, not lexicographically.
        // Direction is restricted to ASC/DESC (no parameterized direction in SQL).
        // Tiebreak by email_timestamp DESC so equal values are still deterministic.
        let (order_expr, tiebreak): (String, &str) = match sort {
            Some(s) if s.key == "emailTimestamp" || s.key == "email_timestamp" => {
                let dir = if s.desc { "DESC" } else { "ASC" };
                (format!("r.email_timestamp {dir}"), "")
            }
            Some(s) => match schema_cols.iter().find(|(k, _)| k == &s.key) {
                Some((_, col_type)) => {
                    let dir = if s.desc { "DESC" } else { "ASC" };
                    let comparable = match col_type {
                        LensColumnType::Number | LensColumnType::Currency => numeric_value_sql(&s.key, *col_type),
                        LensColumnType::Boolean => {
                            let key = key_literal(&s.key);
                            format!("CAST(COALESCE(r.overrides_json ->> {key}, r.extracted_json ->> {key}) AS INTEGER)")
                        }
                        // String / Text / Date (ISO 8601) / Enum / Email / Url
                        // all compare correctly as text.
                        _ => {
                            let key = key_literal(&s.key);
                            format!("COALESCE(r.overrides_json ->> {key}, r.extracted_json ->> {key})")
                        }
                    };
                    (format!("{comparable} {dir}"), ", r.email_timestamp DESC")
                }
                None => ("r.email_timestamp DESC".to_string(), ""),
            },
            None => ("r.email_timestamp DESC".to_string(), ""),
        };

        let conn = self.reader();
        let limit = limit.clamp(1, 1000);

        // ?1 lens, ?2 limit, ?3 offset; the CTE appends its own parameters.
        let mut binds: Vec<rusqlite::types::Value> =
            vec![lens_id.to_string().into(), limit.into(), offset.max(0).into()];
        let visible = visible_rows_cte(account_id, filters, unique_key.as_deref(), &schema_cols, &mut binds)?;
        let sql = format!(
            "{visible} \
             SELECT r.lens_id, r.email_id, r.account_id, r.extracted_json, r.overrides_json, \
                    r.prompt_version, r.email_timestamp, r.extracted_at, r.status, r.error_message, \
                    r.subject, r.sender, r.sender_email \
             FROM visible r \
             ORDER BY {order_expr}{tiebreak} \
             LIMIT ?2 OFFSET ?3",
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(binds.iter()), map_lens_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(LensRowsPage { rows, total: -1 })
    }

    /// Saves the bar chart drawn above the Lens's table (`None` removes it)
    /// and returns the Lens. A chart that cannot be drawn from the Lens's
    /// columns is refused (see [`validate_chart`]).
    pub fn set_lens_chart(&self, lens_id: &str, chart: Option<&LensChart>) -> Result<Lens> {
        // Read the columns and write on one connection, so an edit of the
        // columns cannot slip in between the check and the write.
        let conn = self.connection();
        let schema_json: String = conn
            .query_row(
                "SELECT schema_json FROM lenses WHERE id = ?1",
                params![lens_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("Lens {lens_id} not found")))?;
        let chart_json = match chart {
            Some(chart) => {
                let schema: crate::models::lens::LensSchema = serde_json::from_str(&schema_json)?;
                validate_chart(&schema_cols(schema).1, chart)?;
                Some(serde_json::to_string(chart)?)
            }
            None => None,
        };
        conn.execute(
            "UPDATE lenses SET chart_json = ?1 WHERE id = ?2",
            params![chart_json, lens_id],
        )?;
        drop(conn);
        self.get_lens(lens_id)
    }

    /// The bars of the Lens's saved chart, over every row the table shows with
    /// `table_filters` (its column filters) and the chart's own filter on top:
    /// one bucket per period (local time) and,
    /// for a currency sum, per currency, oldest first. Periods without rows
    /// are absent, and so are rows dated where SQLite's `date()` names no
    /// day (past the year 9999). No saved chart → empty. A chart whose columns left the
    /// schema since it was saved is `InvalidInput`, never silently widened.
    pub fn get_lens_chart_data(&self, lens_id: &str, table_filters: &[ColumnFilter]) -> Result<Vec<LensChartBucket>> {
        let lens = self.get_lens(lens_id)?;
        let Some(chart) = lens.chart else {
            return Ok(Vec::new());
        };
        let (unique_key, schema_cols) = schema_cols(lens.schema);
        let value_type = validate_chart(&schema_cols, &chart)?;

        let period = match chart.period {
            ChartPeriod::Week => "date(r.email_timestamp, 'unixepoch', 'localtime', '-6 days', 'weekday 1')",
            ChartPeriod::Month => "date(r.email_timestamp, 'unixepoch', 'localtime', 'start of month')",
            ChartPeriod::Year => "date(r.email_timestamp, 'unixepoch', 'localtime', 'start of year')",
        };
        // `value_key` is whitelisted against the schema by `validate_chart`.
        let (value, currency) = match (chart.aggregate, chart.value_key.as_deref(), value_type) {
            (ChartAggregate::Sum, Some(key), Some(col_type)) => {
                let currency = if col_type == LensColumnType::Currency {
                    format!("UPPER(NULLIF(TRIM({} ->> 'currency'), ''))", effective_cell_sql(key))
                } else {
                    "NULL".to_string()
                };
                (numeric_value_sql(key, col_type), currency)
            }
            _ => ("1".to_string(), "NULL".to_string()),
        };

        let mut binds: Vec<rusqlite::types::Value> = vec![lens_id.to_string().into()];
        let filters: Vec<ColumnFilter> = table_filters.iter().cloned().chain(chart.filter).collect();
        let visible = visible_rows_cte(None, &filters, unique_key.as_deref(), &schema_cols, &mut binds)?;
        let sql = format!(
            "{visible} \
             SELECT p, cur, TOTAL(v), COUNT(v) FROM ( \
               SELECT {period} AS p, {currency} AS cur, {value} AS v FROM visible r \
             ) WHERE v IS NOT NULL AND p IS NOT NULL \
             GROUP BY p, cur ORDER BY p, cur"
        );
        let conn = self.reader();
        let mut stmt = conn.prepare(&sql)?;
        let buckets = stmt
            .query_map(rusqlite::params_from_iter(binds.iter()), |row| {
                Ok(LensChartBucket {
                    period: row.get(0)?,
                    currency: row.get(1)?,
                    value: row.get(2)?,
                    rows: row.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(buckets)
    }

    /// The rows the user has excluded from this Lens, newest email first.
    ///
    /// `get_lens_rows` hard-filters `status = 'ok'`, so an excluded row vanishes
    /// from every listing even though it keeps its extracted values. Without a
    /// way to see them, excluding was irreversible in practice: the undo command
    /// existed but there was no screen on which to name a row to undo.
    ///
    /// Deliberately simpler than `get_lens_rows` — no schema-driven sort, no
    /// unique-key deduplication. An exclusion list is short and is read to find
    /// one row and put it back, not to analyse.
    pub fn get_excluded_lens_rows(&self, lens_id: &str, limit: i64, offset: i64) -> Result<LensRowsPage> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT r.lens_id, r.email_id, r.account_id, r.extracted_json, r.overrides_json, \
                    r.prompt_version, r.email_timestamp, r.extracted_at, r.status, r.error_message, \
                    e.subject, e.sender, e.sender_email \
             FROM lens_rows r \
             JOIN emails e ON e.id = r.email_id \
             WHERE r.lens_id = ?1 AND r.status = 'excluded' AND e.is_deleted = 0 \
             ORDER BY r.email_timestamp DESC, r.email_id DESC \
             LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt
            .query_map(params![lens_id, limit, offset.max(0)], map_lens_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(LensRowsPage { rows, total: -1 })
    }

    /// `email_ids` whose `lens_rows.prompt_version < lens.prompt_version` —
    /// the set of rows that need re-extraction after a prompt/schema edit.
    /// An excluded row or one of deleted mail needs none: nobody sees it.
    pub fn list_stale_row_email_ids(&self, lens_id: &str) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT r.email_id \
             FROM lens_rows r \
             JOIN lenses l ON l.id = r.lens_id \
             JOIN emails e ON e.id = r.email_id \
             WHERE r.lens_id = ?1 AND r.prompt_version < l.prompt_version \
               AND r.status != 'excluded' AND e.is_deleted = 0",
        )?;
        let ids = stmt
            .query_map(params![lens_id], |row| row.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// How many rows [`Self::list_stale_row_email_ids`] lists.
    pub fn count_stale_rows(&self, lens_id: &str) -> Result<i64> {
        let conn = self.reader();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM lens_rows r \
             JOIN lenses l ON l.id = r.lens_id \
             JOIN emails e ON e.id = r.email_id \
             WHERE r.lens_id = ?1 AND r.prompt_version < l.prompt_version \
               AND r.status != 'excluded' AND e.is_deleted = 0",
            params![lens_id],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// True if an extracted row exists OR the email is in `lens_exclusions`.
    /// Used by `runner` to skip already-processed emails during backfill.
    pub fn lens_row_exists(&self, lens_id: &str, email_id: &str) -> Result<bool> {
        let conn = self.reader();
        let exists: bool = conn.query_row(
            "SELECT EXISTS( \
                SELECT 1 FROM lens_rows WHERE lens_id = ?1 AND email_id = ?2 \
                UNION ALL \
                SELECT 1 FROM lens_exclusions WHERE lens_id = ?1 AND email_id = ?2 \
             )",
            params![lens_id, email_id],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    /// Batch version of [`Self::lens_row_exists`] for a slice of candidate
    /// email IDs, avoiding N+1 queries during incremental sync.
    pub fn existing_lens_email_ids(
        &self,
        lens_id: &str,
        email_ids: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        let mut out = std::collections::HashSet::new();
        if email_ids.is_empty() {
            return Ok(out);
        }
        let conn = self.reader();
        for chunk in email_ids.chunks(500) {
            let placeholders = (0..chunk.len())
                .map(|i| format!("?{}", i + 2))
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT email_id FROM lens_rows WHERE lens_id = ?1 AND email_id IN ({placeholders})
                 UNION
                 SELECT email_id FROM lens_exclusions WHERE lens_id = ?1 AND email_id IN ({placeholders})"
            );
            let mut binds: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
            binds.push(&lens_id);
            for id in chunk {
                binds.push(id);
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(binds.as_slice(), |row| row.get::<_, String>(0))?;
            for row in rows {
                out.insert(row?);
            }
        }
        Ok(out)
    }

    /// Batch version of [`Self::lens_row_completed_or_excluded`] returning every
    /// email ID already completed (non-failed, current `prompt_version`) or
    /// excluded for `lens_id`, eliminating up to 5,000 per-row checks during
    /// backfill.
    pub fn completed_or_excluded_lens_email_ids(&self, lens_id: &str) -> Result<std::collections::HashSet<String>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT r.email_id FROM lens_rows r JOIN lenses l ON l.id = r.lens_id
               WHERE r.lens_id = ?1 AND r.status != 'failed'
                 AND r.prompt_version >= l.prompt_version
             UNION
             SELECT email_id FROM lens_exclusions WHERE lens_id = ?1",
        )?;
        let rows = stmt.query_map(params![lens_id], |row| row.get::<_, String>(0))?;
        let mut out = std::collections::HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    /// Like `lens_row_exists` but ignores rows with `status = 'failed'` and
    /// rows extracted under an older `prompt_version` (a prompt or column
    /// edit since), so a subsequent backfill picks them back up. Returns
    /// `true` when there is a current row in `ok` / `excluded` state, or a
    /// matching exclusion entry.
    pub fn lens_row_completed_or_excluded(&self, lens_id: &str, email_id: &str) -> Result<bool> {
        let conn = self.reader();
        let exists: bool = conn.query_row(
            "SELECT EXISTS( \
                SELECT 1 FROM lens_rows r JOIN lenses l ON l.id = r.lens_id \
                  WHERE r.lens_id = ?1 AND r.email_id = ?2 AND r.status != 'failed' \
                    AND r.prompt_version >= l.prompt_version \
                UNION ALL \
                SELECT 1 FROM lens_exclusions WHERE lens_id = ?1 AND email_id = ?2 \
             )",
            params![lens_id, email_id],
            |row| row.get(0),
        )?;
        Ok(exists)
    }

    pub fn set_lens_row_override(&self, lens_id: &str, email_id: &str, overrides: &serde_json::Value) -> Result<()> {
        let conn = self.connection();
        let json = serde_json::to_string(overrides)?;
        let affected = conn.execute(
            "UPDATE lens_rows SET overrides_json = ?1 WHERE lens_id = ?2 AND email_id = ?3",
            params![json, lens_id, email_id],
        )?;
        if affected == 0 {
            return Err(AppError::NotFound(format!("No lens row for ({lens_id}, {email_id})")));
        }
        Ok(())
    }

    pub fn add_lens_exclusion(&self, lens_id: &str, email_id: &str) -> Result<()> {
        let mut conn = self.connection();
        // Use a transaction so the exclusion + row-marking happen atomically.
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO lens_exclusions (lens_id, email_id, excluded_at) \
             VALUES (?1, ?2, ?3)",
            params![lens_id, email_id, now_secs()],
        )?;
        tx.execute(
            "UPDATE lens_rows SET status = 'excluded' WHERE lens_id = ?1 AND email_id = ?2",
            params![lens_id, email_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Undo [`Self::add_lens_exclusion`]: drop the exclusion and put the row
    /// back in the Lens.
    ///
    /// The status flip is what makes this an undo rather than half of one.
    /// `add_lens_exclusion` sets `status = 'excluded'` and `get_lens_rows`
    /// filters on `status = 'ok'`, so clearing only the `lens_exclusions` entry
    /// left the row invisible — the user would press "include" and see nothing
    /// come back. The extracted values are still on the row, so there is nothing
    /// to recompute: `exclude` sets `excluded`, `include` sets `ok`, a symmetric
    /// pair.
    ///
    /// There is deliberately no "was it any good?" guard. `extracted_json` is
    /// NOT NULL and a failed extraction still writes valid JSON, so no column
    /// distinguishes a row that never produced anything; judging extraction
    /// quality is the re-extraction banner's job, not this one's.
    pub fn remove_lens_exclusion(&self, lens_id: &str, email_id: &str) -> Result<()> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM lens_exclusions WHERE lens_id = ?1 AND email_id = ?2",
            params![lens_id, email_id],
        )?;
        tx.execute(
            "UPDATE lens_rows SET status = 'ok' \
             WHERE lens_id = ?1 AND email_id = ?2 AND status = 'excluded'",
            params![lens_id, email_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ── Runs ───────────────────────────────────────────────────────────────

    /// Insert a new lens_runs row. `total` is the scope size known up-front
    /// (number of candidate emails) so the UI can show a progress bar without
    /// waiting for the run to finish; pass 0 when unknown.
    pub fn insert_lens_run(&self, lens_id: &str, kind: LensRunKind, total: i64) -> Result<String> {
        let conn = self.connection();
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO lens_runs (id, lens_id, kind, started_at, status, processed, total, succeeded, failed) \
             VALUES (?1, ?2, ?3, ?4, 'running', 0, ?5, 0, 0)",
            params![id, lens_id, kind.as_str(), now_secs(), total],
        )?;
        Ok(id)
    }

    /// The run a row re-extract counts in: the Lens's running single run,
    /// one more row to do, or a new single run of one row. Called when the
    /// user clicks, so the header counts every click still waiting in the
    /// queue (0/3, 1/3…) instead of showing a fresh 0/1 per row.
    pub fn enqueue_single_lens_run(&self, lens_id: &str) -> Result<String> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        let running: Option<String> = tx
            .query_row(
                "SELECT id FROM lens_runs WHERE lens_id = ?1 AND kind = ?2 AND status = 'running' \
                 ORDER BY started_at DESC LIMIT 1",
                params![lens_id, LensRunKind::Single.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let id = match running {
            Some(id) => {
                tx.execute("UPDATE lens_runs SET total = total + 1 WHERE id = ?1", params![id])?;
                id
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO lens_runs (id, lens_id, kind, started_at, status, processed, total, succeeded, failed) \
                     VALUES (?1, ?2, ?3, ?4, 'running', 0, 1, 0, 0)",
                    params![id, lens_id, LensRunKind::Single.as_str(), now_secs()],
                )?;
                id
            }
        };
        tx.commit()?;
        Ok(id)
    }

    /// Whether `run_id` is still running (not finished, failed or cancelled).
    pub fn lens_run_is_running(&self, run_id: &str) -> Result<bool> {
        let conn = self.reader();
        let running = conn
            .query_row(
                "SELECT 1 FROM lens_runs WHERE id = ?1 AND status = 'running'",
                params![run_id],
                |_| Ok(()),
            )
            .optional()?;
        Ok(running.is_some())
    }

    /// Count one finished row of a single run; the row that reaches the
    /// run's total ends it, `failed` if any of its rows errored. A run that
    /// was cancelled meanwhile keeps the counts it had.
    pub fn record_single_lens_row(&self, run_id: &str, succeeded: bool, error: Option<&str>) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE lens_runs SET processed = processed + 1, \
                                  succeeded = succeeded + ?2, \
                                  failed = failed + ?3, \
                                  error_message = COALESCE(?4, error_message) \
             WHERE id = ?1 AND status = 'running'",
            params![run_id, i64::from(succeeded), i64::from(!succeeded), error],
        )?;
        conn.execute(
            "UPDATE lens_runs SET finished_at = ?2, \
                                  status = CASE WHEN error_message IS NULL THEN 'complete' ELSE 'failed' END \
             WHERE id = ?1 AND status = 'running' AND processed >= total",
            params![run_id, now_secs()],
        )?;
        Ok(())
    }

    pub fn update_lens_run_progress(&self, run_id: &str, processed: i64, succeeded: i64, failed: i64) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE lens_runs SET processed = ?1, succeeded = ?2, failed = ?3 WHERE id = ?4",
            params![processed, succeeded, failed, run_id],
        )?;
        Ok(())
    }

    /// Rows that failed extraction while `run_id` ran: still `failed`, and
    /// extracted between the run's start and its end (now, if still running).
    ///
    /// Runs keep only counts, and each row keeps only its latest attempt, so
    /// this is the run's failure list as far as the rows remember it: a row a
    /// later run fixed (or failed again) is no longer attributed to this run.
    pub fn list_lens_run_failures(&self, lens_id: &str, run_id: &str) -> Result<Vec<LensRunFailure>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT r.email_id, e.subject, e.sender, r.error_message, r.extracted_at \
             FROM lens_rows r \
             JOIN emails e ON e.id = r.email_id \
             JOIN lens_runs lr ON lr.id = ?2 AND lr.lens_id = r.lens_id \
             WHERE r.lens_id = ?1 AND r.status = 'failed' \
               AND r.extracted_at >= lr.started_at \
               AND r.extracted_at <= COALESCE(lr.finished_at, ?3) \
             ORDER BY r.extracted_at ASC",
        )?;
        let failures = stmt
            .query_map(params![lens_id, run_id, now_secs()], |row| {
                Ok(LensRunFailure {
                    email_id: row.get(0)?,
                    subject: row.get(1)?,
                    sender: row.get(2)?,
                    error_message: row.get(3)?,
                    extracted_at: row.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(failures)
    }

    pub fn finish_lens_run(&self, run_id: &str, status: &str, error_message: Option<&str>) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "UPDATE lens_runs SET status = ?1, finished_at = ?2, error_message = ?3 WHERE id = ?4",
            params![status, now_secs(), error_message, run_id],
        )?;
        Ok(())
    }

    /// Mark any `lens_runs` still in `running` status as `failed`. Called at
    /// startup so a crashed/restarted app doesn't leave the UI showing a
    /// permanently-running Lens. Returns the number of rows recovered.
    pub fn reset_orphan_lens_runs(&self) -> Result<usize> {
        let conn = self.connection();
        let n = conn.execute(
            "UPDATE lens_runs SET status = 'failed', finished_at = ?1, \
                                  error_message = COALESCE(error_message, 'interrupted by app restart') \
             WHERE status = 'running'",
            params![now_secs()],
        )?;
        Ok(n)
    }

    /// One-time, idempotent schema patch: for built-in templates whose
    /// canonical schema acquired an `is_unique_key` column after lenses were
    /// already created (e.g. invoices_received / invoices_sent → invoice_number),
    /// ensure existing lenses derived from those templates have the flag set.
    ///
    /// Without this, users created from older builds keep seeing duplicates
    /// because dedup in `get_lens_rows` only kicks in when a column carries
    /// `is_unique_key = true`. We patch the JSON in place (no prompt_version
    /// bump) so previously-extracted rows stay valid — dedup happens at read
    /// time and doesn't require re-extraction.
    ///
    /// Returns the number of lenses whose schema_json was updated.
    pub fn migrate_template_unique_keys(&self) -> Result<usize> {
        // (template_key, column key that should be marked unique).
        let mappings: &[(&str, &str)] = &[
            ("invoices_received", "invoice_number"),
            ("invoices_sent", "invoice_number"),
        ];
        let conn = self.connection();
        let mut updated = 0usize;
        for (template_key, col_key) in mappings {
            let rows: Vec<(String, String)> = {
                let mut stmt = conn.prepare("SELECT id, schema_json FROM lenses WHERE template_key = ?1")?;
                let collected = stmt
                    .query_map(params![template_key], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                collected
            };
            for (id, schema_json) in rows {
                let mut schema: LensSchema = match serde_json::from_str(&schema_json) {
                    Ok(s) => s,
                    Err(_) => continue, // corrupt schema — leave it alone
                };
                let mut changed = false;
                for c in schema.columns.iter_mut() {
                    if c.key == *col_key && !c.is_unique_key {
                        c.is_unique_key = true;
                        changed = true;
                    }
                }
                if changed {
                    let new_json = serde_json::to_string(&schema)?;
                    conn.execute(
                        "UPDATE lenses SET schema_json = ?1, updated_at = ?2 WHERE id = ?3",
                        params![new_json, now_secs(), id],
                    )?;
                    updated += 1;
                }
            }
        }
        Ok(updated)
    }

    /// Idempotently add the `total` column to `lens_runs` on databases that
    /// were created before the column existed. New databases ship with it via
    /// `schema.rs`, so this is a no-op there.
    pub fn ensure_lens_runs_total_column(&self) -> Result<bool> {
        let conn = self.connection();
        let mut stmt = conn.prepare("PRAGMA table_info(lens_runs)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if cols.iter().any(|c| c == "total") {
            return Ok(false);
        }
        drop(stmt);
        conn.execute("ALTER TABLE lens_runs ADD COLUMN total INTEGER NOT NULL DEFAULT 0", [])?;
        Ok(true)
    }

    /// Force-mark any currently `running` run for a Lens as `cancelled`. Used
    /// by `cancel_lens_run` to recover from orphaned rows whose in-memory
    /// worker is no longer alive (so the cancel flag has no reader).
    pub fn force_cancel_running_lens_runs(&self, lens_id: &str) -> Result<usize> {
        let conn = self.connection();
        let n = conn.execute(
            "UPDATE lens_runs SET status = 'cancelled', finished_at = ?1, \
                                  error_message = COALESCE(error_message, 'cancelled by user (no live worker)') \
             WHERE lens_id = ?2 AND status = 'running'",
            params![now_secs(), lens_id],
        )?;
        Ok(n)
    }

    /// Current running run for a Lens, if any. Returns `(run_id, kind, processed, total, succeeded, failed)`.
    pub fn current_lens_run(&self, lens_id: &str) -> Result<Option<LensRunProgress>> {
        let conn = self.reader();
        let row = conn
            .query_row(
                "SELECT id, kind, processed, total, succeeded, failed FROM lens_runs \
                 WHERE lens_id = ?1 AND status = 'running' \
                 ORDER BY started_at DESC LIMIT 1",
                params![lens_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn last_lens_run_error(&self, lens_id: &str) -> Result<Option<String>> {
        let conn = self.reader();
        let row = conn
            .query_row(
                "SELECT error_message FROM lens_runs \
                 WHERE lens_id = ?1 AND status = 'failed' \
                 ORDER BY started_at DESC LIMIT 1",
                params![lens_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?;
        Ok(row.flatten())
    }

    /// Most recent runs for a Lens (any status), newest first.
    pub fn list_lens_runs(&self, lens_id: &str, limit: i64) -> Result<Vec<crate::models::lens::LensRunHistoryEntry>> {
        let conn = self.reader();
        let mut stmt = conn.prepare(
            "SELECT id, kind, status, started_at, finished_at, processed, succeeded, failed, error_message \
             FROM lens_runs WHERE lens_id = ?1 ORDER BY started_at DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![lens_id, limit], |row| {
                Ok(crate::models::lens::LensRunHistoryEntry {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    status: row.get(2)?,
                    started_at: row.get(3)?,
                    finished_at: row.get(4)?,
                    processed: row.get(5)?,
                    succeeded: row.get(6)?,
                    failed: row.get(7)?,
                    error_message: row.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Compose a `LensStatus` snapshot for the frontend.
    pub fn get_lens_status(&self, lens_id: &str) -> Result<LensStatus> {
        let current = self.current_lens_run(lens_id)?;
        let pending = self.count_stale_rows(lens_id)?;
        let last_error = self.last_lens_run_error(lens_id)?;
        let (state, run_id, kind, processed, total, succeeded, failed) = match current {
            // `total` is the candidate count captured by the runner when the
            // run started — 0 means unknown (legacy rows) and the UI falls back
            // to "running…" without a progress bar.
            Some((id, k, p, t, s, f)) => ("running".to_string(), Some(id), Some(k), p, t, s, f),
            None => (
                if last_error.is_some() {
                    "error".to_string()
                } else {
                    "idle".to_string()
                },
                None,
                None,
                0,
                -1,
                0,
                0,
            ),
        };
        Ok(LensStatus {
            lens_id: lens_id.to_string(),
            state,
            current_run_id: run_id,
            current_run_kind: kind,
            processed,
            total,
            succeeded,
            failed,
            pending_reextract: pending,
            last_error,
        })
    }
}

/// Row mapper shared by both query paths in `get_lens_rows`.
/// Must be a free function (not a closure) so it has no captured lifetime and
/// can be passed to `query_map` without borrow-checker complaints.
fn map_lens_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LensRow> {
    let extracted: String = row.get(3)?;
    let overrides: Option<String> = row.get(4)?;
    let mut data: serde_json::Value = serde_json::from_str(&extracted)
        .ok()
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
    let mut has_overrides = false;
    if let Some(ov_str) = overrides.as_deref() {
        if let Ok(ov) = serde_json::from_str::<serde_json::Value>(ov_str) {
            merge_json(&mut data, &ov);
            has_overrides = !ov.is_null() && !matches!(&ov, serde_json::Value::Object(m) if m.is_empty());
        }
    }
    Ok(LensRow {
        lens_id: row.get(0)?,
        email_id: row.get(1)?,
        account_id: row.get(2)?,
        data,
        has_overrides,
        prompt_version: row.get(5)?,
        email_timestamp: row.get(6)?,
        extracted_at: row.get(7)?,
        status: row.get(8)?,
        error_message: row.get(9)?,
        email_subject: row.get(10)?,
        email_sender: row.get(11)?,
        email_sender_email: row.get(12)?,
    })
}

/// Deep-merge JSON object `patch` into `target` (overrides win). For arrays
/// and scalars, `patch` replaces `target` wholesale (consistent with how
/// users edit a cell — the new value is the value, not a merge).
fn merge_json(target: &mut serde_json::Value, patch: &serde_json::Value) {
    match (target, patch) {
        (serde_json::Value::Object(t), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                merge_json(t.entry(k.clone()).or_insert(serde_json::Value::Null), v);
            }
        }
        (slot, val) => {
            *slot = val.clone();
        }
    }
}

/// The unique-key column and every column's key and type.
fn schema_cols(schema: crate::models::lens::LensSchema) -> LensSchemaCols {
    let ukey = schema.columns.iter().find(|c| c.is_unique_key).map(|c| c.key.clone());
    let cols = schema.columns.into_iter().map(|c| (c.key, c.column_type)).collect();
    (ukey, cols)
}

/// A Lens column key as a SQL string literal. Keys are free text typed by the
/// user, so they are never spliced raw: quotes are doubled (SQLite literals
/// have no other escapes) and the literal is used with `->`/`->>`, which read
/// a non-`$` text operand as a plain object label rather than a JSON path.
fn key_literal(key: &str) -> String {
    format!("'{}'", key.replace('\'', "''"))
}

/// The cell a column shows in the table, as JSON: a hand edit
/// (`overrides_json`) wins over the extracted value, also when it emptied the
/// cell (`->` gives the text `null` for a JSON null, and SQL `NULL` only for
/// an absent key), as [`merge_json`] does for the table.
fn effective_cell_sql(key: &str) -> String {
    let key = key_literal(key);
    format!(
        "(CASE WHEN r.overrides_json -> {key} IS NOT NULL THEN r.overrides_json -> {key} \
         ELSE r.extracted_json -> {key} END)"
    )
}

/// The value a column shows in the table, as text (`NULL` when empty).
fn effective_value_sql(key: &str) -> String {
    format!("CAST({} ->> '$' AS TEXT)", effective_cell_sql(key))
}

/// The value a Number or Currency column shows, as a number (a Currency's
/// `amount`). An empty cell, and text that is not a plain number ("N/A",
/// "1,250"), is `NULL`: `CAST` would read it as 0 or as its leading digits.
/// Sorting and chart sums read the same number.
fn numeric_value_sql(key: &str, col_type: LensColumnType) -> String {
    let field = match col_type {
        LensColumnType::Currency => "'amount'",
        _ => "'$'",
    };
    format!(
        "(SELECT CASE \
           WHEN typeof(x) IN ('integer', 'real') THEN CAST(x AS REAL) \
           WHEN typeof(x) = 'text' AND TRIM(x) GLOB '*[0-9]*' AND TRIM(x) NOT GLOB '*[^0-9.eE+-]*' \
             THEN CAST(TRIM(x) AS REAL) \
         END FROM (SELECT {} ->> {field} AS x))",
        effective_cell_sql(key)
    )
}

/// `WITH visible AS (…)`: the rows a Lens shows, with the columns of
/// `lens_rows` and the email's `subject`, `sender` and `sender_email`. A row
/// is visible when its extraction is `ok`, its email is not deleted, it
/// belongs to `account_id` (when given) and it matches every column filter;
/// with a unique key, only the newest email per value stays (empty values
/// each keep their own row). Deduplication comes first and the column
/// filters after it: a filter never brings back an email a newer one
/// replaced (an invoice's "unpaid" reminder once its receipt says "paid").
///
/// The table and the chart both read this, so their numbers agree. `binds`
/// must already hold the lens id as `?1`; the CTE appends its own parameters.
/// Filter keys outside the schema are ignored.
fn visible_rows_cte(
    account_id: Option<&str>,
    filters: &[ColumnFilter],
    unique_key: Option<&str>,
    schema_cols: &[(String, LensColumnType)],
    binds: &mut Vec<rusqlite::types::Value>,
) -> Result<String> {
    let mut account_sql = String::new();
    if let Some(acct) = account_id {
        binds.push(acct.to_string().into());
        account_sql.push_str(&format!(" AND r.account_id = ?{}", binds.len()));
    }
    let mut filter_sql = String::new();
    for f in filters.iter().filter(|f| schema_cols.iter().any(|(k, _)| k == &f.key)) {
        // `f.key` is whitelisted against the schema above.
        let value = effective_value_sql(&f.key);
        let mut alternatives: Vec<String> = Vec::new();
        if !f.values.is_empty() {
            // Pass filter values as a single JSON array parameter via
            // `json_each` so arbitrarily large column selections never hit
            // SQLite's parameter limit.
            binds.push(serde_json::to_string(&f.values)?.into());
            alternatives.push(format!("{value} IN (SELECT value FROM json_each(?{}))", binds.len()));
        }
        if f.include_empty {
            alternatives.push(format!("NULLIF({value}, '') IS NULL"));
        }
        if alternatives.is_empty() {
            // Nothing ticked: like Excel, the column hides every row.
            alternatives.push("0".into());
        }
        filter_sql.push_str(&format!(" AND ({})", alternatives.join(" OR ")));
    }

    // COALESCE(NULLIF(..., ''), email_id) keeps null/empty unique-key values
    // as separate rows rather than collapsing them all into one.
    let rank = match unique_key {
        Some(key) => {
            binds.push(key.to_string().into());
            format!(
                ", ROW_NUMBER() OVER ( \
                     PARTITION BY COALESCE(NULLIF((SELECT value FROM json_each(r.extracted_json) WHERE key = ?{}), ''), r.email_id) \
                     ORDER BY r.email_timestamp DESC \
                   ) AS rn",
                binds.len()
            )
        }
        None => String::new(),
    };
    let rows = format!(
        "SELECT r.lens_id, r.email_id, r.account_id, r.extracted_json, r.overrides_json, \
                r.prompt_version, r.email_timestamp, r.extracted_at, r.status, r.error_message, \
                e.subject, e.sender, e.sender_email{rank} \
         FROM lens_rows r \
         JOIN emails e ON e.id = r.email_id \
         WHERE r.lens_id = ?1 AND r.status = 'ok' AND e.is_deleted = 0{account_sql}"
    );
    // `ranked` keeps the column names of `lens_rows`, so the filters read
    // `r.extracted_json` / `r.overrides_json` there as in the plain query.
    Ok(if unique_key.is_some() {
        format!("WITH ranked AS ({rows}), visible AS (SELECT * FROM ranked r WHERE rn = 1{filter_sql})")
    } else {
        format!("WITH visible AS ({rows}{filter_sql})")
    })
}

/// Checks that `chart` can be drawn from the Lens's columns and returns the
/// type of the summed column. A sum needs a Number or Currency column; a
/// filter needs a text or choice column the Lens has, and a value to keep. Run when the chart is saved and again
/// when it is read, because the columns can change in between.
fn validate_chart(schema_cols: &[(String, LensColumnType)], chart: &LensChart) -> Result<Option<LensColumnType>> {
    let column_type = |key: &str| schema_cols.iter().find(|(k, _)| k == key).map(|(_, t)| *t);
    if let Some(filter) = &chart.filter {
        match column_type(&filter.key) {
            None => {
                return Err(AppError::InvalidInput(format!(
                    "The chart filters on the column \"{}\", which this Lens does not have",
                    filter.key
                )))
            }
            Some(LensColumnType::Enum | LensColumnType::String) => {}
            Some(_) => {
                return Err(AppError::InvalidInput(format!(
                    "The chart can only filter on a text or choice column, not \"{}\"",
                    filter.key
                )))
            }
        }
        if filter.values.is_empty() && !filter.include_empty {
            // Like an Excel filter with nothing ticked, it would keep no rows.
            return Err(AppError::InvalidInput("The chart filter has no value to keep".into()));
        }
    }
    if chart.aggregate == ChartAggregate::Count {
        return Ok(None);
    }
    let Some(key) = chart.value_key.as_deref() else {
        return Err(AppError::InvalidInput(
            "A chart that adds up needs a column to add up".into(),
        ));
    };
    match column_type(key) {
        Some(t @ (LensColumnType::Number | LensColumnType::Currency)) => Ok(Some(t)),
        Some(_) => Err(AppError::InvalidInput(format!(
            "The chart adds up the column \"{key}\", which does not hold numbers"
        ))),
        None => Err(AppError::InvalidInput(format!(
            "The chart adds up the column \"{key}\", which this Lens does not have"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::lens::{CreateLensInput, LensColumn, LensColumnType, LensSchema, LensScope};

    pub(super) fn sample_input() -> CreateLensInput {
        CreateLensInput {
            name: "Test Lens".into(),
            icon: None,
            template_key: None,
            account_id: None,
            scope: LensScope::default(),
            schema: LensSchema {
                columns: vec![LensColumn {
                    key: "vendor".into(),
                    label: "Vendor".into(),
                    column_type: LensColumnType::String,
                    description: "Who sent the invoice".into(),
                    enum_values: None,
                    required: false,
                    is_unique_key: false,
                }],
            },
            prompt_text: "Extract the vendor name.".into(),
            model_provider: None,
            model_name: None,
        }
    }

    #[test]
    fn a_second_row_reextract_joins_the_running_single_run() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).expect("create");

        let first = db.enqueue_single_lens_run(&lens.id).expect("first");
        let second = db.enqueue_single_lens_run(&lens.id).expect("second");

        assert_eq!(first, second);
        let (_, kind, processed, total, _, _) = db.current_lens_run(&lens.id).expect("read").expect("running");
        assert_eq!((kind.as_str(), processed, total), ("single", 0, 2));
    }

    #[test]
    fn the_single_run_counts_each_row_and_ends_with_the_last() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).expect("create");
        let run = db.enqueue_single_lens_run(&lens.id).expect("enqueue");
        db.enqueue_single_lens_run(&lens.id).expect("enqueue again");

        db.record_single_lens_row(&run, true, None).expect("first row");
        let (_, _, processed, total, _, _) = db.current_lens_run(&lens.id).expect("read").expect("still running");
        assert_eq!((processed, total), (1, 2));

        db.record_single_lens_row(&run, false, None).expect("second row");
        assert!(db.current_lens_run(&lens.id).expect("read").is_none());
        let done = &db.list_lens_runs(&lens.id, 1).expect("runs")[0];
        assert_eq!(
            (done.status.as_str(), done.processed, done.succeeded, done.failed),
            ("complete", 2, 1, 1)
        );
    }

    #[test]
    fn a_row_that_errors_marks_the_single_run_failed_when_it_ends() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).expect("create");
        let run = db.enqueue_single_lens_run(&lens.id).expect("enqueue");

        db.record_single_lens_row(&run, false, Some("model error"))
            .expect("row");

        let done = &db.list_lens_runs(&lens.id, 1).expect("runs")[0];
        assert_eq!(done.status, "failed");
        assert_eq!(done.error_message.as_deref(), Some("model error"));
    }

    #[test]
    fn a_row_reextract_after_the_run_ended_starts_a_new_run() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).expect("create");
        let first = db.enqueue_single_lens_run(&lens.id).expect("enqueue");
        db.record_single_lens_row(&first, true, None).expect("row");

        let next = db.enqueue_single_lens_run(&lens.id).expect("enqueue again");

        assert_ne!(first, next);
        let (_, _, _, total, _, _) = db.current_lens_run(&lens.id).expect("read").expect("running");
        assert_eq!(total, 1);
    }

    #[test]
    fn a_row_reextract_does_not_join_a_running_backfill() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).expect("create");
        let backfill = db
            .insert_lens_run(&lens.id, LensRunKind::Backfill, 10)
            .expect("backfill");

        let single = db.enqueue_single_lens_run(&lens.id).expect("enqueue");

        assert_ne!(backfill, single);
    }

    #[test]
    fn create_and_get_lens_roundtrip() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).expect("create");
        assert_eq!(lens.name, "Test Lens");
        assert_eq!(lens.prompt_version, 1);
        assert!(lens.is_enabled);

        let fetched = db.get_lens(&lens.id).expect("get");
        assert_eq!(fetched.id, lens.id);
        assert_eq!(fetched.schema.columns.len(), 1);
        assert_eq!(fetched.schema.columns[0].key, "vendor");
    }

    #[test]
    fn update_lens_bumps_prompt_version_on_prompt_change() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        let v1 = lens.prompt_version;

        let updated = db
            .update_lens(
                &lens.id,
                &UpdateLensInput {
                    prompt_text: Some("New prompt".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(updated.prompt_version, v1 + 1);

        // Name-only edit must NOT bump prompt_version.
        let again = db
            .update_lens(
                &lens.id,
                &UpdateLensInput {
                    name: Some("Renamed".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(again.prompt_version, v1 + 1);
        assert_eq!(again.name, "Renamed");
    }

    #[test]
    fn delete_unknown_lens_returns_not_found() {
        let db = Database::new_for_testing().expect("test db");
        match db.delete_lens("nope") {
            Err(AppError::NotFound(_)) => {}
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    /// Regression: scope edits coming from the frontend's `LensConfigModal`
    /// must round-trip through `update_lens` and survive a subsequent
    /// `get_lens`. Uses the exact JSON shape `buildScope()` emits — camelCase
    /// keys, `null` for cleared fields, ISO direction string — so that any
    /// serde/DB mistake is caught here instead of in the UI.
    #[test]
    fn update_lens_persists_scope_edits_from_frontend_payload() {
        let db = Database::new_for_testing().expect("test db");

        // Seed with the invoices template's wide default scope (lastDays=365,
        // no mailbox filter, etc).
        let initial = CreateLensInput {
            name: "Invoices received".into(),
            icon: Some("🧾".into()),
            template_key: Some("invoices_received".into()),
            account_id: None,
            scope: serde_json::from_value(serde_json::json!({
                "direction": "inbound",
                "dateRange": { "lastDays": 365 },
                "query": "invoice OR receipt"
            }))
            .unwrap(),
            schema: sample_input().schema,
            prompt_text: "Extract invoices.".into(),
            model_provider: None,
            model_name: None,
        };
        let lens = db.create_lens(&initial).expect("create");
        assert_eq!(lens.scope.date_range.as_ref().unwrap().last_days, Some(365));

        // Build the exact payload the UI emits when the user narrows the
        // scope to: inbox only, Primary, 5 days, one sender domain.
        let payload = serde_json::json!({
            "scope": {
                "accountIds": null,
                "mailboxes": ["inbox"],
                "categories": ["Primary"],
                "direction": "inbound",
                "query": "invoice OR receipt",
                "senderDomains": ["madrid.barcelo@impacthub.net"],
                "senderEmails": null,
                "dateRange": { "lastDays": 5 }
            }
        });
        let input: UpdateLensInput = serde_json::from_value(payload).expect("deserialize UpdateLensInput");

        let returned = db.update_lens(&lens.id, &input).expect("update");
        // The value the command would return to the frontend must reflect the
        // edits — the UI uses this to refresh `activeLens` without re-fetching.
        assert_eq!(returned.scope.date_range.as_ref().unwrap().last_days, Some(5));
        assert_eq!(returned.scope.mailboxes.as_deref(), Some(&["inbox".into()][..]));
        assert_eq!(returned.scope.categories.as_deref(), Some(&["Primary".into()][..]));
        assert_eq!(
            returned.scope.sender_domains.as_deref(),
            Some(&["madrid.barcelo@impacthub.net".into()][..])
        );
        // Scope-only edits MUST NOT bump prompt_version (existing extracted
        // rows should stay valid — only the next backfill pulls new emails).
        assert_eq!(returned.prompt_version, lens.prompt_version);

        // And a fresh `get_lens` must see the same values — proves we wrote to
        // the DB and didn't just mutate the returned struct.
        let fetched = db.get_lens(&lens.id).expect("get after update");
        assert_eq!(fetched.scope.date_range.as_ref().unwrap().last_days, Some(5));
        assert_eq!(fetched.scope.mailboxes.as_deref(), Some(&["inbox".into()][..]));
        assert_eq!(fetched.scope.categories.as_deref(), Some(&["Primary".into()][..]));
        assert_eq!(
            fetched.scope.sender_domains.as_deref(),
            Some(&["madrid.barcelo@impacthub.net".into()][..])
        );
        assert!(fetched.scope.sender_emails.is_none());
        assert!(fetched.scope.account_ids.is_none());

        // Now widen back: the user clears mailboxes and bumps the window to
        // 60 days. Empty arrays in the UI are sent as `null` (per
        // buildScope), so we mirror that here.
        let widen = serde_json::json!({
            "scope": {
                "accountIds": null,
                "mailboxes": null,
                "categories": null,
                "direction": "either",
                "query": null,
                "senderDomains": null,
                "senderEmails": null,
                "dateRange": { "lastDays": 60 }
            }
        });
        let input: UpdateLensInput = serde_json::from_value(widen).unwrap();
        db.update_lens(&lens.id, &input).expect("widen");
        let fetched = db.get_lens(&lens.id).expect("get after widen");
        assert!(fetched.scope.mailboxes.is_none(), "mailboxes should clear back to None");
        assert!(fetched.scope.categories.is_none());
        assert!(fetched.scope.sender_domains.is_none());
        assert!(fetched.scope.query.is_none());
        assert_eq!(fetched.scope.date_range.as_ref().unwrap().last_days, Some(60));
        // `direction: "either"` from the UI is sent literally — confirm it
        // round-trips so the editor's "Either" option survives a save.
        use crate::models::lens::Direction;
        assert!(matches!(fetched.scope.direction, Some(Direction::Either)));
    }
}

#[cfg(test)]
mod exclusion_round_trip_tests {
    use super::tests::sample_input;
    use crate::db::Database;

    /// Seed an account, an email and an extracted lens row for it.
    fn seed_row(db: &Database, lens_id: &str, email_id: &str) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES ('acc1', 'gmail', 'me@example.test', 'Test', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                                 recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1,'acc1',?1,'Invoice','Vendor','billing@vendor.test','vendor.test','[]','[]','snip',100,0,'primary',0)",
            rusqlite::params![email_id],
        )
        .unwrap();
        drop(conn);
        db.upsert_lens_row(lens_id, email_id, "acc1", r#"{"vendor":"Acme"}"#, 1, 100, "ok", None)
            .unwrap();
    }

    /// Excluding a row hides it from every listing. Until this query existed
    /// there was no way to see what had been excluded, so the `include_lens_row`
    /// command — implemented, registered and wrapped — had no row to name.
    #[test]
    fn an_excluded_row_is_listed_as_excluded_and_hidden_from_the_lens() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "e1");

        db.add_lens_exclusion(&lens.id, "e1").unwrap();

        let visible = db.get_lens_rows(&lens.id, None, 50, 0).unwrap();
        assert!(visible.rows.is_empty(), "an excluded row must leave the Lens");
        let excluded = db.get_excluded_lens_rows(&lens.id, 50, 0).unwrap();
        assert_eq!(
            excluded.rows.iter().map(|r| r.email_id.as_str()).collect::<Vec<_>>(),
            vec!["e1"]
        );
    }

    /// Move the Lens past the version its rows were extracted with, as a
    /// prompt or column edit does.
    fn make_rows_stale(db: &Database, lens_id: &str) {
        db.connection()
            .execute(
                "UPDATE lenses SET prompt_version = prompt_version + 1 WHERE id = ?1",
                rusqlite::params![lens_id],
            )
            .unwrap();
    }

    fn soft_delete(db: &Database, email_id: &str) {
        db.delete_email(email_id).unwrap();
    }

    #[test]
    fn an_excluded_row_is_not_stale() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "kept");
        seed_row(&db, &lens.id, "excluded");
        db.add_lens_exclusion(&lens.id, "excluded").unwrap();
        make_rows_stale(&db, &lens.id);

        assert_eq!(db.list_stale_row_email_ids(&lens.id).unwrap(), vec!["kept"]);
        assert_eq!(db.count_stale_rows(&lens.id).unwrap(), 1);
    }

    /// The row may be excluded while an extraction of it is in flight.
    #[test]
    fn an_extraction_does_not_bring_an_excluded_row_back() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "e1");
        db.add_lens_exclusion(&lens.id, "e1").unwrap();

        db.upsert_lens_row(&lens.id, "e1", "acc1", r#"{"vendor":"New"}"#, 2, 100, "ok", None)
            .unwrap();

        assert!(db.get_lens_rows(&lens.id, None, 50, 0).unwrap().rows.is_empty());
        assert_eq!(db.get_excluded_lens_rows(&lens.id, 50, 0).unwrap().rows.len(), 1);
    }

    #[test]
    fn a_stale_row_of_deleted_mail_is_not_extracted_again() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "e1");
        make_rows_stale(&db, &lens.id);
        soft_delete(&db, "e1");

        assert!(db.list_stale_row_email_ids(&lens.id).unwrap().is_empty());
        assert_eq!(db.count_stale_rows(&lens.id).unwrap(), 0);
    }

    #[test]
    fn deleted_mail_leaves_the_excluded_list() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "e1");
        db.add_lens_exclusion(&lens.id, "e1").unwrap();
        soft_delete(&db, "e1");

        assert!(db.get_excluded_lens_rows(&lens.id, 50, 0).unwrap().rows.is_empty());
    }

    /// Fail every `lens_rows` status update, as a disk error would.
    fn block_row_updates(db: &Database) {
        db.connection()
            .execute_batch(
                "CREATE TRIGGER block_lens_rows BEFORE UPDATE ON lens_rows
                 BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
            )
            .unwrap();
    }

    fn exclusions(db: &Database) -> i64 {
        db.connection()
            .query_row("SELECT COUNT(*) FROM lens_exclusions", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn excluding_a_row_is_all_or_nothing() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "e1");
        block_row_updates(&db);

        assert!(db.add_lens_exclusion(&lens.id, "e1").is_err());

        assert_eq!(
            exclusions(&db),
            0,
            "a row still listed must not be recorded as excluded"
        );
    }

    #[test]
    fn including_a_row_is_all_or_nothing() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "e1");
        db.add_lens_exclusion(&lens.id, "e1").unwrap();
        block_row_updates(&db);

        assert!(db.remove_lens_exclusion(&lens.id, "e1").is_err());

        assert_eq!(exclusions(&db), 1, "a row still hidden must stay recorded as excluded");
    }

    /// The undo must actually undo. Clearing only the `lens_exclusions` entry
    /// left `lens_rows.status = 'excluded'`, which `get_lens_rows` filters out —
    /// so the user pressed "include" and nothing came back.
    #[test]
    fn including_a_row_puts_it_back_in_the_lens() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed_row(&db, &lens.id, "e1");
        db.add_lens_exclusion(&lens.id, "e1").unwrap();

        db.remove_lens_exclusion(&lens.id, "e1").unwrap();

        let visible = db.get_lens_rows(&lens.id, None, 50, 0).unwrap();
        assert_eq!(
            visible.rows.iter().map(|r| r.email_id.as_str()).collect::<Vec<_>>(),
            vec!["e1"],
            "including a row must restore it to the Lens"
        );
        assert!(
            db.get_excluded_lens_rows(&lens.id, 50, 0).unwrap().rows.is_empty(),
            "and drop it from the excluded list"
        );
    }
}

#[cfg(test)]
mod column_filter_tests {
    use super::tests::sample_input;
    use crate::db::Database;
    use crate::models::lens::{ColumnFilter, ColumnValueCount};

    /// One email + one extracted row whose `vendor` is `vendor` (None = absent).
    fn seed(db: &Database, lens_id: &str, email_id: &str, vendor: Option<&str>, ts: i64) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES ('acc1', 'imap', 'me@example.test', 'Test', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                                 recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1,'acc1',?1,'Invoice','Vendor','billing@vendor.test','vendor.test','[]','[]','',?2,0,'primary',0)",
            rusqlite::params![email_id, ts],
        )
        .unwrap();
        drop(conn);
        let data = match vendor {
            Some(v) => serde_json::json!({ "vendor": v }).to_string(),
            None => "{}".to_string(),
        };
        db.upsert_lens_row(lens_id, email_id, "acc1", &data, 1, ts, "ok", None)
            .unwrap();
    }

    fn ids(page: &crate::models::lens::LensRowsPage) -> Vec<&str> {
        page.rows.iter().map(|r| r.email_id.as_str()).collect()
    }

    fn filter(values: &[&str], include_empty: bool) -> Vec<ColumnFilter> {
        vec![ColumnFilter {
            key: "vendor".into(),
            values: values.iter().map(|v| (*v).to_string()).collect(),
            include_empty,
        }]
    }

    fn setup() -> (Database, String) {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap();
        seed(&db, &lens.id, "acme", Some("Acme"), 300);
        seed(&db, &lens.id, "globex", Some("Globex"), 200);
        seed(&db, &lens.id, "blank", None, 100);
        (db, lens.id)
    }

    /// A Lens whose only column key is free text crafted to break out of a
    /// SQL string literal, with one row per vendor value.
    fn setup_with_key(key: &str) -> (Database, String) {
        let db = Database::new_for_testing().expect("test db");
        let mut input = sample_input();
        input.schema.columns[0].key = key.to_string();
        let lens = db.create_lens(&input).unwrap();
        for (id, vendor, ts) in [("acme", "Acme", 300), ("globex", "Globex", 200)] {
            seed(&db, &lens.id, id, None, ts);
            let data = serde_json::json!({ key: vendor }).to_string();
            db.upsert_lens_row(&lens.id, id, "acc1", &data, 1, ts, "ok", None)
                .unwrap();
        }
        (db, lens.id)
    }

    #[test]
    fn a_column_key_with_quotes_is_data_not_sql() {
        let key = "vendor's name') OR 1=1 --";
        let (db, lens) = setup_with_key(key);
        let filters = vec![ColumnFilter {
            key: key.into(),
            values: vec!["Globex".into()],
            include_empty: false,
        }];
        let page = db.get_lens_rows_filtered(&lens, None, &filters, 50, 0).unwrap();
        assert_eq!(ids(&page), vec!["globex"]);
    }

    #[test]
    fn sorting_by_a_column_key_with_quotes_works() {
        let key = "vendor's name') OR 1=1 --";
        let (db, lens) = setup_with_key(key);
        let sort = crate::models::lens::SortSpec {
            key: key.into(),
            desc: true,
        };
        let page = db.get_lens_rows_filtered(&lens, Some(&sort), &[], 50, 0).unwrap();
        // Globex > Acme; the timestamp tiebreak alone would put acme first.
        assert_eq!(ids(&page), vec!["globex", "acme"]);
    }

    #[test]
    fn column_values_for_a_key_with_quotes_are_listed() {
        let key = "vendor's name') OR 1=1 --";
        let (db, lens) = setup_with_key(key);
        let values: Vec<_> = db
            .get_lens_column_values(&lens, key)
            .unwrap()
            .into_iter()
            .map(|v| v.value)
            .collect();
        assert_eq!(values, vec![Some("Acme".to_string()), Some("Globex".to_string())]);
    }

    #[test]
    fn a_filter_keeps_only_the_selected_values() {
        let (db, lens) = setup();
        let page = db
            .get_lens_rows_filtered(&lens, None, &filter(&["Acme"], false), 50, 0)
            .unwrap();
        assert_eq!(ids(&page), vec!["acme"]);
    }

    #[test]
    fn empty_cells_are_their_own_choice() {
        let (db, lens) = setup();
        let page = db
            .get_lens_rows_filtered(&lens, None, &filter(&["Globex"], true), 50, 0)
            .unwrap();
        assert_eq!(ids(&page), vec!["globex", "blank"]);
        let only_empty = db
            .get_lens_rows_filtered(&lens, None, &filter(&[], true), 50, 0)
            .unwrap();
        assert_eq!(ids(&only_empty), vec!["blank"]);
    }

    #[test]
    fn a_hand_edited_value_wins_over_the_extracted_one() {
        // The table shows the override, so the filter must match what is shown.
        let (db, lens) = setup();
        db.set_lens_row_override(&lens, "acme", &serde_json::json!({"vendor": "Initech"}))
            .unwrap();
        let page = db
            .get_lens_rows_filtered(&lens, None, &filter(&["Initech"], false), 50, 0)
            .unwrap();
        assert_eq!(ids(&page), vec!["acme"]);
        let old = db
            .get_lens_rows_filtered(&lens, None, &filter(&["Acme"], false), 50, 0)
            .unwrap();
        assert!(old.rows.is_empty());
    }

    #[test]
    fn a_key_that_is_not_a_column_is_ignored() {
        // Keys are spliced into a JSON path, so only schema columns may reach SQL.
        let (db, lens) = setup();
        let bogus = vec![ColumnFilter {
            key: "vendor') OR 1=1 --".into(),
            values: vec!["x".into()],
            include_empty: false,
        }];
        let page = db.get_lens_rows_filtered(&lens, None, &bogus, 50, 0).unwrap();
        assert_eq!(page.rows.len(), 3);
    }

    #[test]
    fn column_values_list_each_value_once_with_its_count() {
        let (db, lens) = setup();
        seed(&db, &lens, "acme2", Some("Acme"), 50);
        let values = db.get_lens_column_values(&lens, "vendor").unwrap();
        assert_eq!(
            values,
            vec![
                ColumnValueCount { value: None, count: 1 },
                ColumnValueCount {
                    value: Some("Acme".into()),
                    count: 2
                },
                ColumnValueCount {
                    value: Some("Globex".into()),
                    count: 1
                },
            ]
        );
    }

    #[test]
    fn filters_apply_before_unique_key_deduplication() {
        // Lenses with a unique key (e.g. the contact-form template) go through
        // the deduplicating query: the filter must work there too.
        let db = Database::new_for_testing().expect("test db");
        let mut input = sample_input();
        input.schema.columns[0].is_unique_key = true;
        let lens = db.create_lens(&input).unwrap();
        seed(&db, &lens.id, "acme-old", Some("Acme"), 100);
        seed(&db, &lens.id, "acme-new", Some("Acme"), 200);
        seed(&db, &lens.id, "globex", Some("Globex"), 150);
        let page = db
            .get_lens_rows_filtered(&lens.id, None, &filter(&["Acme"], false), 50, 0)
            .unwrap();
        assert_eq!(ids(&page), vec!["acme-new"], "one row per unique value, newest wins");
    }

    #[test]
    fn deleted_mail_leaves_the_rows_the_count_and_the_column_values() {
        let (db, lens) = setup();
        db.delete_email("globex").unwrap();

        assert_eq!(
            ids(&db.get_lens_rows(&lens, None, 50, 0).unwrap()),
            vec!["acme", "blank"]
        );
        assert_eq!(
            db.get_lens_column_values(&lens, "vendor").unwrap(),
            vec![
                ColumnValueCount { value: None, count: 1 },
                ColumnValueCount {
                    value: Some("Acme".into()),
                    count: 1
                },
            ]
        );
        let lenses = db.list_lenses().unwrap();
        assert_eq!(lenses.iter().find(|l| l.id == lens).unwrap().row_count, 2);
    }

    #[test]
    fn deleted_mail_leaves_a_lens_with_a_unique_key() {
        let db = Database::new_for_testing().expect("test db");
        let mut input = sample_input();
        input.schema.columns[0].is_unique_key = true;
        let lens = db.create_lens(&input).unwrap();
        seed(&db, &lens.id, "acme-old", Some("Acme"), 100);
        seed(&db, &lens.id, "acme-new", Some("Acme"), 200);
        db.delete_email("acme-new").unwrap();

        let page = db.get_lens_rows(&lens.id, None, 50, 0).unwrap();

        assert_eq!(
            ids(&page),
            vec!["acme-old"],
            "the newest row left, the older one stands in"
        );
    }

    #[test]
    fn column_values_for_an_unknown_key_are_empty() {
        let (db, lens) = setup();
        assert!(db.get_lens_column_values(&lens, "nope").unwrap().is_empty());
    }
}

#[cfg(test)]
mod run_failure_tests {
    use super::tests::sample_input;
    use crate::db::Database;

    fn seed_email(db: &Database, id: &str, subject: &str) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES ('acc1', 'imap', 'me@example.test', 'Test', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                                 recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1,'acc1',?1,?2,'Vendor','billing@vendor.test','vendor.test','[]','[]','',100,0,'primary',0)",
            rusqlite::params![id, subject],
        )
        .unwrap();
    }

    /// A row with the given status and error, extracted at `at`.
    fn row(db: &Database, lens: &str, id: &str, status: &str, error: Option<&str>, at: i64) {
        seed_email(db, id, &format!("Subject {id}"));
        db.upsert_lens_row(lens, id, "acc1", "{}", 1, 100, status, error)
            .unwrap();
        db.connection()
            .execute(
                "UPDATE lens_rows SET extracted_at = ?1 WHERE lens_id = ?2 AND email_id = ?3",
                rusqlite::params![at, lens, id],
            )
            .unwrap();
    }

    fn run(db: &Database, lens: &str, id: &str, started: i64, finished: Option<i64>) {
        db.connection()
            .execute(
                "INSERT INTO lens_runs (id, lens_id, kind, started_at, finished_at, status) VALUES (?1, ?2, 'backfill', ?3, ?4, 'failed')",
                rusqlite::params![id, lens, started, finished],
            )
            .unwrap();
    }

    #[test]
    fn a_run_lists_the_rows_that_failed_while_it_ran() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap().id;
        run(&db, &lens, "old", 1_000, Some(1_100));
        run(&db, &lens, "new", 2_000, Some(2_100));
        row(&db, &lens, "e-old", "failed", Some("model timeout"), 1_050);
        row(&db, &lens, "e-new", "failed", Some("not a JSON object"), 2_050);
        row(&db, &lens, "e-ok", "ok", None, 2_060);

        let failures = db.list_lens_run_failures(&lens, "new").unwrap();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].email_id, "e-new");
        assert_eq!(failures[0].subject, "Subject e-new");
        assert_eq!(failures[0].error_message.as_deref(), Some("not a JSON object"));
    }

    #[test]
    fn a_running_run_counts_up_to_now() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap().id;
        run(&db, &lens, "live", 1_000, None);
        row(&db, &lens, "e1", "failed", Some("boom"), super::now_secs());
        assert_eq!(db.list_lens_run_failures(&lens, "live").unwrap().len(), 1);
    }

    #[test]
    fn an_unknown_run_has_no_failures() {
        let db = Database::new_for_testing().expect("test db");
        let lens = db.create_lens(&sample_input()).unwrap().id;
        assert!(db.list_lens_run_failures(&lens, "nope").unwrap().is_empty());
    }

    #[test]
    fn unique_key_with_dot_space_or_quote_deduplicates_rows() {
        let db = Database::new_for_testing().expect("test db");
        let mut input = sample_input();
        input.schema = crate::models::lens::LensSchema {
            columns: vec![crate::models::lens::LensColumn {
                key: r#"a."b c"#.into(),
                label: "Invoice #".into(),
                column_type: crate::models::lens::LensColumnType::String,
                description: "Unique invoice key".into(),
                enum_values: None,
                required: false,
                is_unique_key: true,
            }],
        };
        let lens = db.create_lens(&input).unwrap().id;
        db.seed_test_account_with_provider("acc1", "gmail");
        row(&db, &lens, "e1", "ok", None, 100);
        row(&db, &lens, "e2", "ok", None, 200);
        let payload = serde_json::json!({ r#"a."b c"#: "INV-42" }).to_string();
        db.upsert_lens_row(&lens, "e1", "acc1", &payload, 1, 100, "ok", None)
            .unwrap();
        db.upsert_lens_row(&lens, "e2", "acc1", &payload, 1, 200, "ok", None)
            .unwrap();

        let page = db.get_lens_rows(&lens, None, 50, 0).unwrap();
        assert_eq!(
            page.rows.len(),
            1,
            "rows sharing dotted/quoted/spaced unique key must deduplicate to 1"
        );
        assert_eq!(page.rows[0].email_id, "e2");
    }
}

#[cfg(test)]
mod chart_tests {
    use super::tests::sample_input;
    use crate::db::Database;
    use crate::models::error::AppError;
    use crate::models::lens::{
        ChartAggregate, ChartPeriod, ColumnFilter, LensChart, LensChartBucket, LensColumn, LensColumnType,
    };

    // Noon UTC, at least a day away from the edge of its week, month and year:
    // from UTC-12 to UTC+11 the local-time grouping keeps every row in the
    // same week, month and year.
    const JAN_15: i64 = 1_768_478_400; // Thu 2026-01-15
    const MAR_18: i64 = 1_773_835_200; // Wed 2026-03-18
    const MAR_20: i64 = 1_774_008_000; // Fri 2026-03-20
    const MAY_15: i64 = 1_778_846_400; // Fri 2026-05-15
    const FEB_15_2027: i64 = 1_802_692_800; // Mon 2027-02-15

    fn col(key: &str, column_type: LensColumnType) -> LensColumn {
        LensColumn {
            key: key.into(),
            label: key.into(),
            column_type,
            description: String::new(),
            enum_values: None,
            required: false,
            is_unique_key: false,
        }
    }

    /// A Lens with a text `vendor`, an enum `kind`, a currency `amount` and a
    /// number `qty`.
    fn lens(db: &Database) -> String {
        let mut input = sample_input();
        input.schema.columns = vec![
            col("vendor", LensColumnType::String),
            col("kind", LensColumnType::Enum),
            col("amount", LensColumnType::Currency),
            col("qty", LensColumnType::Number),
        ];
        db.create_lens(&input).unwrap().id
    }

    fn seed(db: &Database, lens_id: &str, email_id: &str, ts: i64, data: serde_json::Value) {
        seed_with_status(db, lens_id, email_id, ts, data, "ok");
    }

    fn seed_with_status(db: &Database, lens_id: &str, email_id: &str, ts: i64, data: serde_json::Value, status: &str) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES ('acc1', 'imap', 'me@example.test', 'Test', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                                 recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1,'acc1',?1,'Subject','Sender','sender@example.test','example.test','[]','[]','',?2,0,'primary',0)",
            rusqlite::params![email_id, ts],
        )
        .unwrap();
        drop(conn);
        db.upsert_lens_row(lens_id, email_id, "acc1", &data.to_string(), 1, ts, status, None)
            .unwrap();
    }

    fn count(period: ChartPeriod) -> LensChart {
        LensChart {
            aggregate: ChartAggregate::Count,
            value_key: None,
            period,
            filter: None,
        }
    }

    fn sum(key: &str) -> LensChart {
        LensChart {
            aggregate: ChartAggregate::Sum,
            value_key: Some(key.into()),
            period: ChartPeriod::Month,
            filter: None,
        }
    }

    fn bucket(period: &str, currency: Option<&str>, value: f64, rows: i64) -> LensChartBucket {
        LensChartBucket {
            period: period.into(),
            currency: currency.map(Into::into),
            value,
            rows,
        }
    }

    fn filtered(filter: ColumnFilter) -> LensChart {
        LensChart {
            filter: Some(filter),
            ..count(ChartPeriod::Month)
        }
    }

    /// Saves `chart` on the Lens and reads its data back, the way the panel does.
    fn chart_data(db: &Database, lens_id: &str, chart: &LensChart) -> Vec<LensChartBucket> {
        db.set_lens_chart(lens_id, Some(chart)).unwrap();
        db.get_lens_chart_data(lens_id, &[]).unwrap()
    }

    #[test]
    fn the_table_column_filters_narrow_the_chart() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", JAN_15, serde_json::json!({"vendor": "Acme"}));
        seed(&db, &lens, "b", MAR_18, serde_json::json!({"vendor": "Globex"}));
        seed(&db, &lens, "c", MAR_20, serde_json::json!({"vendor": "Acme"}));
        db.set_lens_chart(&lens, Some(&count(ChartPeriod::Month))).unwrap();
        let table_filter = ColumnFilter {
            key: "vendor".into(),
            values: vec!["Acme".into()],
            include_empty: false,
        };

        let data = db.get_lens_chart_data(&lens, &[table_filter]).unwrap();

        assert_eq!(
            data,
            vec![bucket("2026-01-01", None, 1.0, 1), bucket("2026-03-01", None, 1.0, 1)]
        );
    }

    #[test]
    fn the_chart_filter_and_the_table_filters_both_apply() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(
            &db,
            &lens,
            "a",
            MAR_18,
            serde_json::json!({"vendor": "Acme", "kind": "new_invoice"}),
        );
        seed(
            &db,
            &lens,
            "b",
            MAR_18,
            serde_json::json!({"vendor": "Acme", "kind": "reminder"}),
        );
        seed(
            &db,
            &lens,
            "c",
            MAR_20,
            serde_json::json!({"vendor": "Globex", "kind": "new_invoice"}),
        );
        db.set_lens_chart(
            &lens,
            Some(&filtered(ColumnFilter {
                key: "kind".into(),
                values: vec!["new_invoice".into()],
                include_empty: false,
            })),
        )
        .unwrap();
        let table_filter = ColumnFilter {
            key: "vendor".into(),
            values: vec!["Acme".into()],
            include_empty: false,
        };

        let data = db.get_lens_chart_data(&lens, &[table_filter]).unwrap();

        assert_eq!(data, vec![bucket("2026-03-01", None, 1.0, 1)]);
    }

    #[test]
    fn counting_by_month_groups_rows_by_the_month_they_arrived_in() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", JAN_15, serde_json::json!({}));
        seed(&db, &lens, "b", MAR_18, serde_json::json!({}));
        seed(&db, &lens, "c", MAR_20, serde_json::json!({}));

        let data = chart_data(&db, &lens, &count(ChartPeriod::Month));

        assert_eq!(
            data,
            vec![bucket("2026-01-01", None, 1.0, 1), bucket("2026-03-01", None, 2.0, 2)]
        );
    }

    #[test]
    fn a_saturday_and_a_sunday_belong_to_the_week_of_the_monday_before() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "sat", MAR_20 + 86_400, serde_json::json!({})); // Sat 2026-03-21
        seed(&db, &lens, "sun", MAR_20 + 2 * 86_400, serde_json::json!({})); // Sun 2026-03-22

        let data = chart_data(&db, &lens, &count(ChartPeriod::Week));

        assert_eq!(data, vec![bucket("2026-03-16", None, 2.0, 2)]);
    }

    #[test]
    fn a_week_is_keyed_by_its_monday() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", JAN_15, serde_json::json!({}));
        seed(&db, &lens, "b", MAR_18, serde_json::json!({}));
        seed(&db, &lens, "c", MAR_20, serde_json::json!({}));
        seed(&db, &lens, "d", FEB_15_2027, serde_json::json!({}));

        let data = chart_data(&db, &lens, &count(ChartPeriod::Week));

        assert_eq!(
            data,
            vec![
                bucket("2026-01-12", None, 1.0, 1),
                bucket("2026-03-16", None, 2.0, 2),
                bucket("2027-02-15", None, 1.0, 1),
            ]
        );
    }

    #[test]
    fn a_year_is_keyed_by_its_first_day() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", JAN_15, serde_json::json!({}));
        seed(&db, &lens, "b", MAY_15, serde_json::json!({}));
        seed(&db, &lens, "c", FEB_15_2027, serde_json::json!({}));

        let data = chart_data(&db, &lens, &count(ChartPeriod::Year));

        assert_eq!(
            data,
            vec![bucket("2026-01-01", None, 2.0, 2), bucket("2027-01-01", None, 1.0, 1)]
        );
    }

    #[test]
    fn a_number_sum_uses_the_hand_edited_value_and_skips_empty_cells() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", MAR_18, serde_json::json!({"qty": 2}));
        seed(&db, &lens, "b", MAR_20, serde_json::json!({"qty": 3}));
        seed(&db, &lens, "c", MAR_20, serde_json::json!({"qty": null}));
        db.set_lens_row_override(&lens, "b", &serde_json::json!({"qty": 10}))
            .unwrap();

        let data = chart_data(&db, &lens, &sum("qty"));

        assert_eq!(data, vec![bucket("2026-03-01", None, 12.0, 2)]);
    }

    #[test]
    fn a_number_cell_holding_text_that_is_no_number_adds_nothing() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "number", MAR_18, serde_json::json!({"qty": 5}));
        seed(&db, &lens, "numeric-text", MAR_18, serde_json::json!({"qty": " 7 "}));
        seed(&db, &lens, "words", MAR_18, serde_json::json!({"qty": "N/A"}));
        // A thousands separator is not read as the 1 before it.
        seed(&db, &lens, "separator", MAR_18, serde_json::json!({"qty": "1,250"}));

        let data = chart_data(&db, &lens, &sum("qty"));

        assert_eq!(data, vec![bucket("2026-03-01", None, 12.0, 2)]);
    }

    #[test]
    fn a_cell_emptied_by_hand_or_left_blank_adds_nothing() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "kept", MAR_18, serde_json::json!({"qty": 2}));
        seed(&db, &lens, "cleared", MAR_18, serde_json::json!({"qty": 3}));
        seed(&db, &lens, "blank", MAR_18, serde_json::json!({"qty": ""}));
        // The table shows a cell emptied by hand as empty, not the extracted 3.
        db.set_lens_row_override(&lens, "cleared", &serde_json::json!({"qty": null}))
            .unwrap();

        let data = chart_data(&db, &lens, &sum("qty"));

        assert_eq!(data, vec![bucket("2026-03-01", None, 2.0, 1)]);
    }

    #[test]
    fn amounts_without_a_currency_are_a_bucket_of_their_own() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(
            &db,
            &lens,
            "named",
            MAR_18,
            serde_json::json!({"amount": {"amount": 4, "currency": "EUR"}}),
        );
        seed(
            &db,
            &lens,
            "blank",
            MAR_18,
            serde_json::json!({"amount": {"amount": 1, "currency": " "}}),
        );
        seed(
            &db,
            &lens,
            "missing",
            MAR_18,
            serde_json::json!({"amount": {"amount": 2}}),
        );

        let data = chart_data(&db, &lens, &sum("amount"));

        assert_eq!(
            data,
            vec![
                bucket("2026-03-01", None, 3.0, 2),
                bucket("2026-03-01", Some("EUR"), 4.0, 1),
            ]
        );
    }

    #[test]
    fn the_chart_counts_more_rows_than_the_table_loads() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        for i in 0..1_005 {
            seed(&db, &lens, &format!("e{i}"), MAR_18, serde_json::json!({}));
        }

        let data = chart_data(&db, &lens, &count(ChartPeriod::Month));

        assert_eq!(data, vec![bucket("2026-03-01", None, 1_005.0, 1_005)]);
    }

    #[test]
    fn the_filter_reads_a_value_emptied_by_hand_as_empty() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", MAR_18, serde_json::json!({"kind": "invoice"}));
        seed(&db, &lens, "b", MAR_18, serde_json::json!({"kind": "invoice"}));
        db.set_lens_row_override(&lens, "b", &serde_json::json!({"kind": null}))
            .unwrap();

        let data = chart_data(
            &db,
            &lens,
            &filtered(ColumnFilter {
                key: "kind".into(),
                values: vec!["invoice".into()],
                include_empty: false,
            }),
        );

        assert_eq!(data, vec![bucket("2026-03-01", None, 1.0, 1)]);
    }

    #[test]
    fn a_currency_sum_keeps_each_currency_apart() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(
            &db,
            &lens,
            "a",
            MAR_18,
            serde_json::json!({"amount": {"amount": 9.5, "currency": "EUR"}}),
        );
        seed(
            &db,
            &lens,
            "b",
            MAR_20,
            serde_json::json!({"amount": {"amount": 0.5, "currency": "eur"}}),
        );
        seed(
            &db,
            &lens,
            "c",
            MAR_20,
            serde_json::json!({"amount": {"amount": 20, "currency": "USD"}}),
        );

        let data = chart_data(&db, &lens, &sum("amount"));

        assert_eq!(
            data,
            vec![
                bucket("2026-03-01", Some("EUR"), 10.0, 2),
                bucket("2026-03-01", Some("USD"), 20.0, 1),
            ]
        );
    }

    #[test]
    fn the_filter_keeps_only_rows_with_the_chosen_value() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", MAR_18, serde_json::json!({"kind": "new_invoice"}));
        seed(&db, &lens, "b", MAR_20, serde_json::json!({"kind": "reminder"}));
        let mut chart = count(ChartPeriod::Month);
        chart.filter = Some(ColumnFilter {
            key: "kind".into(),
            values: vec!["new_invoice".into()],
            include_empty: false,
        });

        let data = chart_data(&db, &lens, &chart);

        assert_eq!(data, vec![bucket("2026-03-01", None, 1.0, 1)]);
    }

    #[test]
    fn a_row_dated_beyond_what_sqlite_can_name_is_left_out_of_the_chart() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", MAR_18, serde_json::json!({}));
        // A timestamp in milliseconds lands past the year 9999, where `date()` is NULL.
        seed(&db, &lens, "b", MAR_18 * 1000, serde_json::json!({}));

        let data = chart_data(&db, &lens, &count(ChartPeriod::Month));

        assert_eq!(data, vec![bucket("2026-03-01", None, 1.0, 1)]);
    }

    #[test]
    fn the_filter_keeps_the_rows_with_any_of_its_values() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", MAR_18, serde_json::json!({"kind": "new_invoice"}));
        seed(&db, &lens, "b", MAR_20, serde_json::json!({"kind": "renewal"}));
        seed(&db, &lens, "c", MAR_20, serde_json::json!({"kind": "reminder"}));
        let mut chart = count(ChartPeriod::Month);
        chart.filter = Some(ColumnFilter {
            key: "kind".into(),
            values: vec!["new_invoice".into(), "renewal".into()],
            include_empty: false,
        });

        let data = chart_data(&db, &lens, &chart);

        assert_eq!(data, vec![bucket("2026-03-01", None, 2.0, 2)]);
    }

    /// An invoice whose January email said "unpaid" and whose March email
    /// says "paid": with `vendor` as the unique key, only March is the row.
    fn invoice_paid_after_a_reminder(db: &Database) -> String {
        let mut input = sample_input();
        input.schema.columns = vec![col("vendor", LensColumnType::String), col("kind", LensColumnType::Enum)];
        input.schema.columns[0].is_unique_key = true;
        let lens = db.create_lens(&input).unwrap().id;
        seed(
            db,
            &lens,
            "reminder",
            JAN_15,
            serde_json::json!({"vendor": "Acme", "kind": "unpaid"}),
        );
        seed(
            db,
            &lens,
            "receipt",
            MAR_18,
            serde_json::json!({"vendor": "Acme", "kind": "paid"}),
        );
        lens
    }

    fn kind_is(value: &str) -> ColumnFilter {
        ColumnFilter {
            key: "kind".into(),
            values: vec![value.into()],
            include_empty: false,
        }
    }

    #[test]
    fn a_filter_never_brings_back_an_email_a_newer_one_replaced() {
        let db = Database::new_for_testing().expect("test db");
        let lens = invoice_paid_after_a_reminder(&db);

        let table = db
            .get_lens_rows_filtered(&lens, None, &[kind_is("unpaid")], 100, 0)
            .unwrap();
        let mut chart = count(ChartPeriod::Month);
        chart.filter = Some(kind_is("unpaid"));
        let charted = chart_data(&db, &lens, &chart);

        assert!(
            table.rows.is_empty(),
            "{:?}",
            table.rows.iter().map(|r| &r.email_id).collect::<Vec<_>>()
        );
        assert!(charted.is_empty(), "{charted:?}");
    }

    #[test]
    fn a_filter_keeps_the_newest_email_of_each_unique_value() {
        let db = Database::new_for_testing().expect("test db");
        let lens = invoice_paid_after_a_reminder(&db);

        let table = db
            .get_lens_rows_filtered(&lens, None, &[kind_is("paid")], 100, 0)
            .unwrap();

        assert_eq!(
            table.rows.iter().map(|r| r.email_id.as_str()).collect::<Vec<_>>(),
            ["receipt"]
        );
    }

    #[test]
    fn the_column_values_count_one_row_per_unique_value() {
        let db = Database::new_for_testing().expect("test db");
        let lens = invoice_paid_after_a_reminder(&db);

        let values = db.get_lens_column_values(&lens, "kind").unwrap();

        assert_eq!(
            values,
            vec![crate::models::lens::ColumnValueCount {
                value: Some("paid".into()),
                count: 1
            }]
        );
    }

    #[test]
    fn a_unique_key_counts_one_row_per_value_like_the_table() {
        let db = Database::new_for_testing().expect("test db");
        let mut input = sample_input();
        input.schema.columns[0].is_unique_key = true;
        let lens = db.create_lens(&input).unwrap().id;
        seed(&db, &lens, "acme-old", JAN_15, serde_json::json!({"vendor": "Acme"}));
        seed(&db, &lens, "acme-new", MAR_18, serde_json::json!({"vendor": "Acme"}));
        seed(&db, &lens, "globex", MAR_20, serde_json::json!({"vendor": "Globex"}));

        let data = chart_data(&db, &lens, &count(ChartPeriod::Month));

        assert_eq!(data, vec![bucket("2026-03-01", None, 2.0, 2)]);
    }

    #[test]
    fn excluded_failed_and_deleted_rows_do_not_count() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "kept", MAR_18, serde_json::json!({}));
        seed(&db, &lens, "excluded", MAR_18, serde_json::json!({}));
        seed(&db, &lens, "deleted", MAR_18, serde_json::json!({}));
        seed_with_status(&db, &lens, "failed", MAR_18, serde_json::json!({}), "failed");
        db.add_lens_exclusion(&lens, "excluded").unwrap();
        db.delete_email("deleted").unwrap();

        let data = chart_data(&db, &lens, &count(ChartPeriod::Month));

        assert_eq!(data, vec![bucket("2026-03-01", None, 1.0, 1)]);
    }

    #[test]
    fn a_chart_that_cannot_be_drawn_is_not_saved() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        let mut stale_filter = count(ChartPeriod::Month);
        stale_filter.filter = Some(ColumnFilter {
            key: "missing".into(),
            values: vec!["x".into()],
            include_empty: false,
        });

        for chart in [
            sum("vendor"),
            sum("missing"),
            LensChart {
                value_key: None,
                ..sum("qty")
            },
            stale_filter,
            filtered(ColumnFilter {
                key: "qty".into(),
                values: vec!["2".into()],
                include_empty: false,
            }),
            filtered(ColumnFilter {
                key: "kind".into(),
                values: vec![],
                include_empty: false,
            }),
        ] {
            let err = db.set_lens_chart(&lens, Some(&chart)).unwrap_err();
            assert!(matches!(err, AppError::InvalidInput(_)), "{chart:?}: {err:?}");
        }
        assert_eq!(db.get_lens(&lens).unwrap().chart, None);
    }

    #[test]
    fn a_chart_whose_column_left_the_schema_is_reported_not_ignored() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        db.set_lens_chart(&lens, Some(&sum("qty"))).unwrap();
        let mut schema = db.get_lens(&lens).unwrap().schema;
        schema.columns.retain(|c| c.key != "qty");
        db.update_lens(
            &lens,
            &crate::models::lens::UpdateLensInput {
                schema: Some(schema),
                ..Default::default()
            },
        )
        .unwrap();

        let err = db.get_lens_chart_data(&lens, &[]).unwrap_err();

        assert!(matches!(err, AppError::InvalidInput(_)), "{err:?}");
    }

    #[test]
    fn a_lens_without_a_chart_has_no_chart_data() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        seed(&db, &lens, "a", MAR_18, serde_json::json!({}));

        assert!(db.get_lens_chart_data(&lens, &[]).unwrap().is_empty());
        let err = db.get_lens_chart_data("nope", &[]).unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");
    }

    #[test]
    fn a_filter_key_with_quotes_is_data_not_sql() {
        let db = Database::new_for_testing().expect("test db");
        let key = "kind's') OR 1=1 --";
        let mut input = sample_input();
        input.schema.columns = vec![col(key, LensColumnType::Enum)];
        let lens = db.create_lens(&input).unwrap().id;
        seed(&db, &lens, "a", MAR_18, serde_json::json!({ key: "yes" }));
        seed(&db, &lens, "b", MAR_20, serde_json::json!({ key: "no" }));
        let mut chart = count(ChartPeriod::Month);
        chart.filter = Some(ColumnFilter {
            key: key.into(),
            values: vec!["yes".into()],
            include_empty: false,
        });

        let data = chart_data(&db, &lens, &chart);

        assert_eq!(data, vec![bucket("2026-03-01", None, 1.0, 1)]);
    }

    #[test]
    fn a_saved_chart_comes_back_with_the_lens_and_can_be_removed() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);

        let saved = db.set_lens_chart(&lens, Some(&sum("amount"))).unwrap();
        assert_eq!(saved.chart, Some(sum("amount")));
        assert_eq!(db.get_lens(&lens).unwrap().chart, Some(sum("amount")));

        let cleared = db.set_lens_chart(&lens, None).unwrap();
        assert_eq!(cleared.chart, None);
    }

    #[test]
    fn saving_a_chart_on_an_unknown_lens_is_not_found() {
        let db = Database::new_for_testing().expect("test db");

        let err = db.set_lens_chart("nope", Some(&count(ChartPeriod::Month))).unwrap_err();

        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");
    }

    #[test]
    fn a_duplicate_keeps_the_chart_and_drops_the_template_link() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        db.connection()
            .execute("UPDATE lenses SET template_key = 'invoices' WHERE id = ?1", [&lens])
            .unwrap();
        db.set_lens_chart(&lens, Some(&sum("amount"))).unwrap();

        let copy = db.duplicate_lens(&lens, "Copy").unwrap();

        assert_ne!(copy.id, lens);
        assert_eq!(copy.name, "Copy");
        assert_eq!(copy.chart, Some(sum("amount")));
        assert_eq!(copy.schema.columns.len(), 4);
        assert_eq!(copy.template_key, None, "a duplicate is a custom Lens");
    }

    #[test]
    fn a_duplicate_keeps_a_chart_whose_column_left_the_schema() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        db.set_lens_chart(&lens, Some(&sum("qty"))).unwrap();
        let mut schema = db.get_lens(&lens).unwrap().schema;
        schema.columns.retain(|c| c.key != "qty");
        db.update_lens(
            &lens,
            &crate::models::lens::UpdateLensInput {
                schema: Some(schema),
                ..Default::default()
            },
        )
        .unwrap();
        let lenses_before = db.list_lenses().unwrap().len();

        let copy = db.duplicate_lens(&lens, "Copy").expect("duplicate");

        assert_eq!(copy.chart, Some(sum("qty")));
        assert_eq!(db.list_lenses().unwrap().len(), lenses_before + 1);
    }

    #[test]
    fn editing_a_lens_keeps_its_chart() {
        let db = Database::new_for_testing().expect("test db");
        let lens = lens(&db);
        db.set_lens_chart(&lens, Some(&count(ChartPeriod::Week))).unwrap();

        let renamed = db
            .update_lens(
                &lens,
                &crate::models::lens::UpdateLensInput {
                    name: Some("Renamed".into()),
                    ..Default::default()
                },
            )
            .unwrap();

        assert_eq!(renamed.chart, Some(count(ChartPeriod::Week)));
    }
}
