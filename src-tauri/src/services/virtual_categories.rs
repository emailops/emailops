use std::collections::{HashMap, HashSet};

use crate::db::{AccountScope, Database};
use crate::models::error::{AppError, Result};
use crate::models::{
    InboxTabCountQuery, InboxTagFilter, ScopedTagExclude, TagCriterion, VirtualCategory, ALLOWED_INBOX_CATEGORIES,
    ALLOWED_TAG_TYPES, ALLOWED_VIRTUAL_CATEGORY_COLORS, MAX_ACCOUNTS_PER_VIRTUAL_CATEGORY, MAX_EXCLUDE_TAGS,
    MAX_INCLUDE_GROUPS, MAX_TAB_COUNT_QUERIES, MAX_TAGS_PER_GROUP, MAX_VIRTUAL_CATEGORIES, TAB_UNREAD_CAP,
};

pub const VIRTUAL_CATEGORIES_PREF_KEY: &str = "virtual_categories";
pub const BUILTIN_NEWSLETTERS_ID: &str = "builtin-newsletters";

/// Pre-populated virtual categories returned when the user has not yet customized them.
pub fn default_virtual_categories() -> Vec<VirtualCategory> {
    vec![VirtualCategory {
        id: BUILTIN_NEWSLETTERS_ID.to_string(),
        name: "Newsletters".to_string(),
        tags: vec![TagCriterion {
            tag_type: "intent".to_string(),
            tag_value: "newsletter".to_string(),
        }],
        hide_from_primary: true,
        color: "cyan".to_string(),
        enabled: true,
        account_ids: Vec::new(),
        show_in_all_accounts: true,
    }]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValidationMode {
    Strict,
    Lenient,
}

fn process_account_ids(raw: &[String], mode: ValidationMode) -> Result<(Vec<String>, usize)> {
    if mode == ValidationMode::Strict && raw.len() > MAX_ACCOUNTS_PER_VIRTUAL_CATEGORY {
        return Err(AppError::InvalidInput(format!(
            "At most {MAX_ACCOUNTS_PER_VIRTUAL_CATEGORY} accounts per virtual category are allowed"
        )));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(raw.len().min(MAX_ACCOUNTS_PER_VIRTUAL_CATEGORY));
    let mut issues = 0usize;
    for raw_id in raw {
        if out.len() >= MAX_ACCOUNTS_PER_VIRTUAL_CATEGORY {
            issues += 1;
            break;
        }
        let id = raw_id.trim().to_string();
        if id.is_empty() || id.chars().count() > 128 {
            if mode == ValidationMode::Strict {
                return Err(AppError::InvalidInput(
                    "Account id in virtual category must be between 1 and 128 characters".to_string(),
                ));
            }
            issues += 1;
            continue;
        }
        if seen.insert(id.clone()) {
            out.push(id);
        }
    }
    Ok((out, issues))
}

fn normalize_account_ids(raw: &[String]) -> Result<Vec<String>> {
    process_account_ids(raw, ValidationMode::Strict).map(|(ids, _)| ids)
}

/// Validate and normalize a single `TagCriterion`.
pub fn normalize_tag_criterion(raw: &TagCriterion) -> Result<TagCriterion> {
    let tag_type = raw.tag_type.trim().to_ascii_lowercase();
    if !ALLOWED_TAG_TYPES.contains(&tag_type.as_str()) {
        return Err(AppError::InvalidInput(format!(
            "Unsupported tag type '{}'",
            raw.tag_type
        )));
    }
    let tag_value = raw.tag_value.trim().to_string();
    if tag_value.is_empty() {
        return Err(AppError::InvalidInput("Tag value cannot be empty".to_string()));
    }
    if tag_value.chars().count() > 100 {
        return Err(AppError::InvalidInput("Tag value is too long".to_string()));
    }
    Ok(TagCriterion { tag_type, tag_value })
}

/// Validate an optional inbox category key passed to `get_emails`.
pub fn validate_inbox_category(category: Option<&str>) -> Result<Option<String>> {
    match category {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim().to_ascii_lowercase();
            if ALLOWED_INBOX_CATEGORIES.contains(&trimmed.as_str()) {
                Ok(Some(trimmed))
            } else {
                Err(AppError::InvalidInput(format!("Unsupported inbox category '{raw}'")))
            }
        }
    }
}

/// Validate and normalize an `InboxTagFilter` at the command/service boundary.
pub fn validate_inbox_tag_filter(filter: Option<&InboxTagFilter>) -> Result<Option<InboxTagFilter>> {
    let Some(filter) = filter else {
        return Ok(None);
    };
    if filter.include_groups.len() > MAX_INCLUDE_GROUPS {
        return Err(AppError::InvalidInput(format!(
            "At most {MAX_INCLUDE_GROUPS} tag filter groups are allowed"
        )));
    }
    if filter.exclude_tags.len() > MAX_EXCLUDE_TAGS {
        return Err(AppError::InvalidInput(format!(
            "At most {MAX_EXCLUDE_TAGS} excluded tags are allowed"
        )));
    }

    if filter.scoped_excludes.len() > MAX_VIRTUAL_CATEGORIES {
        return Err(AppError::InvalidInput(format!(
            "At most {MAX_VIRTUAL_CATEGORIES} scoped exclusions are allowed"
        )));
    }

    let mut include_groups = Vec::new();
    for group in &filter.include_groups {
        if group.is_empty() {
            continue;
        }
        if group.len() > MAX_TAGS_PER_GROUP {
            return Err(AppError::InvalidInput(format!(
                "At most {MAX_TAGS_PER_GROUP} tags per filter group are allowed"
            )));
        }
        let mut seen = HashSet::new();
        let mut normalized = Vec::with_capacity(group.len());
        for tag in group {
            let clean = normalize_tag_criterion(tag)?;
            let key = (clean.tag_type.clone(), clean.tag_value.to_lowercase());
            if seen.insert(key) {
                normalized.push(clean);
            }
        }
        if !normalized.is_empty() {
            include_groups.push(normalized);
        }
    }

    let mut seen_excluded = HashSet::new();
    let mut exclude_tags = Vec::new();
    for tag in &filter.exclude_tags {
        let clean = normalize_tag_criterion(tag)?;
        let key = (clean.tag_type.clone(), clean.tag_value.to_lowercase());
        if seen_excluded.insert(key) {
            exclude_tags.push(clean);
        }
    }

    let account_ids = normalize_account_ids(&filter.account_ids)?;

    let mut scoped_excludes = Vec::new();
    let mut total_excluded_tags = exclude_tags.len();
    for entry in &filter.scoped_excludes {
        if entry.account_ids.is_empty() || entry.tags.is_empty() {
            continue;
        }
        let clean_accounts = normalize_account_ids(&entry.account_ids)?;
        if entry.tags.len() > MAX_TAGS_PER_GROUP {
            return Err(AppError::InvalidInput(format!(
                "At most {MAX_TAGS_PER_GROUP} tags per scoped exclusion are allowed"
            )));
        }
        let mut seen = HashSet::new();
        let mut clean_tags = Vec::with_capacity(entry.tags.len());
        for tag in &entry.tags {
            let clean = normalize_tag_criterion(tag)?;
            let key = (clean.tag_type.clone(), clean.tag_value.to_lowercase());
            if seen.insert(key) {
                clean_tags.push(clean);
            }
        }
        if !clean_tags.is_empty() {
            total_excluded_tags += clean_tags.len();
            if total_excluded_tags > MAX_EXCLUDE_TAGS {
                return Err(AppError::InvalidInput(format!(
                    "At most {MAX_EXCLUDE_TAGS} excluded tags are allowed"
                )));
            }
            scoped_excludes.push(ScopedTagExclude {
                account_ids: clean_accounts,
                tags: clean_tags,
            });
        }
    }

    let out = InboxTagFilter {
        include_groups,
        exclude_tags,
        account_ids,
        scoped_excludes,
    };
    if out.is_empty() {
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

/// Validate `category` and `tag_filter` together against the requested `mailbox`.
/// Category and tag filters are inbox-only: rejecting them on `archive`, `sent`,
/// `spam`, `trash`, or custom folders prevents bypassing view-specific queries
/// such as `resolve_archive_targets`.
pub fn validate_inbox_list_filters(
    mailbox: Option<&str>,
    category: Option<&str>,
    tag_filter: Option<&InboxTagFilter>,
) -> Result<(Option<String>, Option<InboxTagFilter>)> {
    let clean_category = validate_inbox_category(category)?;
    let clean_tag_filter = validate_inbox_tag_filter(tag_filter)?;
    let is_inbox = matches!(mailbox, None | Some("inbox"));
    if !is_inbox && (clean_category.is_some() || clean_tag_filter.is_some()) {
        return Err(AppError::InvalidInput(
            "Category and tag filters are only supported in the inbox view".to_string(),
        ));
    }
    Ok((clean_category, clean_tag_filter))
}

/// Shared normalization core for both strict save-time validation
/// ([`validate_virtual_categories`]) and lenient load-time recovery
/// ([`sanitize_stored_virtual_categories`]), ensuring every invariant (caps,
/// tag normalization, account scoping, Primary exclusion budget) lives in one
/// place.
fn process_virtual_categories(raw: &[VirtualCategory], mode: ValidationMode) -> Result<(Vec<VirtualCategory>, usize)> {
    if mode == ValidationMode::Strict && raw.len() > MAX_VIRTUAL_CATEGORIES {
        return Err(AppError::InvalidInput(format!(
            "At most {MAX_VIRTUAL_CATEGORIES} virtual categories are allowed"
        )));
    }

    let mut seen_ids = HashSet::new();
    let mut global_primary_exclusions = HashSet::new();
    let mut scoped_primary_exclusion_count = 0usize;
    let mut clean_list = Vec::with_capacity(raw.len().min(MAX_VIRTUAL_CATEGORIES));
    let mut issues = 0usize;

    for item in raw {
        if clean_list.len() >= MAX_VIRTUAL_CATEGORIES {
            issues += 1;
            continue;
        }

        let id = item.id.trim().to_string();
        if id.is_empty() || id.chars().count() > 64 {
            if mode == ValidationMode::Strict {
                return Err(AppError::InvalidInput(
                    "Virtual category id must be between 1 and 64 characters".to_string(),
                ));
            }
            issues += 1;
            continue;
        }
        if !seen_ids.insert(id.clone()) {
            if mode == ValidationMode::Strict {
                return Err(AppError::InvalidInput(format!("Duplicate virtual category id '{id}'")));
            }
            issues += 1;
            continue;
        }

        let name = item.name.trim().to_string();
        if name.is_empty() || name.chars().count() > 40 {
            if mode == ValidationMode::Strict {
                return Err(AppError::InvalidInput(
                    "Virtual category name must be between 1 and 40 characters".to_string(),
                ));
            }
            issues += 1;
            continue;
        }

        if mode == ValidationMode::Strict {
            if item.tags.is_empty() {
                return Err(AppError::InvalidInput(format!(
                    "Virtual category '{name}' must include at least one tag"
                )));
            }
            if item.tags.len() > MAX_TAGS_PER_GROUP {
                return Err(AppError::InvalidInput(format!(
                    "Virtual category '{name}' can have at most {MAX_TAGS_PER_GROUP} tags"
                )));
            }
        }

        let mut seen_tags = HashSet::new();
        let mut tags = Vec::with_capacity(item.tags.len().min(MAX_TAGS_PER_GROUP));
        for tag in &item.tags {
            if tags.len() >= MAX_TAGS_PER_GROUP {
                issues += 1;
                break;
            }
            match normalize_tag_criterion(tag) {
                Ok(clean) => {
                    let key = (clean.tag_type.clone(), clean.tag_value.to_lowercase());
                    if seen_tags.insert(key) {
                        tags.push(clean);
                    }
                }
                Err(err) => {
                    if mode == ValidationMode::Strict {
                        return Err(err);
                    }
                    issues += 1;
                }
            }
        }
        if tags.is_empty() {
            if mode == ValidationMode::Strict {
                return Err(AppError::InvalidInput(format!(
                    "Virtual category '{name}' must include at least one tag"
                )));
            }
            issues += 1;
            continue;
        }

        let (account_ids, acct_issues) = process_account_ids(&item.account_ids, mode)?;
        issues += acct_issues;

        let mut hide_from_primary = item.hide_from_primary;
        if item.enabled && hide_from_primary {
            if account_ids.is_empty() {
                let new_keys: Vec<(String, String)> = tags
                    .iter()
                    .map(|t| (t.tag_type.clone(), t.tag_value.to_lowercase()))
                    .filter(|k| !global_primary_exclusions.contains(k))
                    .collect();
                if global_primary_exclusions.len() + scoped_primary_exclusion_count + new_keys.len() > MAX_EXCLUDE_TAGS
                {
                    if mode == ValidationMode::Strict {
                        return Err(AppError::InvalidInput(format!(
                            "At most {MAX_EXCLUDE_TAGS} unique tags can be hidden from Primary across enabled virtual categories"
                        )));
                    }
                    hide_from_primary = false;
                    issues += 1;
                } else {
                    global_primary_exclusions.extend(new_keys);
                }
            } else if global_primary_exclusions.len() + scoped_primary_exclusion_count + tags.len() > MAX_EXCLUDE_TAGS {
                if mode == ValidationMode::Strict {
                    return Err(AppError::InvalidInput(format!(
                        "At most {MAX_EXCLUDE_TAGS} unique tags can be hidden from Primary across enabled virtual categories"
                    )));
                }
                hide_from_primary = false;
                issues += 1;
            } else {
                scoped_primary_exclusion_count += tags.len();
            }
        }

        let color_lower = item.color.trim().to_ascii_lowercase();
        let color = if ALLOWED_VIRTUAL_CATEGORY_COLORS.contains(&color_lower.as_str()) {
            color_lower
        } else {
            if mode == ValidationMode::Lenient {
                issues += 1;
            }
            "cyan".to_string()
        };

        clean_list.push(VirtualCategory {
            id,
            name,
            tags,
            hide_from_primary,
            color,
            enabled: item.enabled,
            account_ids,
            show_in_all_accounts: item.show_in_all_accounts,
        });
    }

    Ok((clean_list, issues))
}

/// Pure planner: validate and normalize a list of virtual categories before persistence.
pub fn validate_virtual_categories(raw: &[VirtualCategory]) -> Result<Vec<VirtualCategory>> {
    process_virtual_categories(raw, ValidationMode::Strict).map(|(list, _)| list)
}

/// Pure sanitizer for stored virtual categories read from SQLite.
///
/// Unlike [`validate_virtual_categories`] (which rejects invalid input at save
/// time), reading stored data from disk or a restored backup drops invalid
/// entries/tags and clears `hide_from_primary` on excess categories if the
/// exclusion cap would be exceeded — returning `(sanitized, issues_repaired)` so
/// the caller can log a warning without locking the user out of their inbox.
pub fn sanitize_stored_virtual_categories(raw: Vec<VirtualCategory>) -> (Vec<VirtualCategory>, usize) {
    process_virtual_categories(&raw, ValidationMode::Lenient).unwrap_or_else(|_| (Vec::new(), raw.len()))
}

/// Load the user's virtual categories, returning the built-in defaults when none have been saved yet.
/// An explicitly saved empty list (`"[]"`) stays empty so deleting every virtual category persists.
/// Sanitizes individual invalid entries/tags with a warning log; returns an error only if the
/// stored JSON itself cannot be parsed (the UI offers Retry and Reset to defaults for recovery).
pub fn get_virtual_categories(db: &Database) -> Result<Vec<VirtualCategory>> {
    let Some(raw) = db.get_preference(VIRTUAL_CATEGORIES_PREF_KEY)? else {
        return Ok(default_virtual_categories());
    };
    let parsed: Vec<VirtualCategory> = serde_json::from_str(&raw)
        .map_err(|e| AppError::InvalidInput(format!("Stored virtual categories are corrupt: {e}")))?;
    let (clean, issues) = sanitize_stored_virtual_categories(parsed);
    if issues > 0 {
        crate::services::logger::log(
            "warn",
            "system",
            format!("Sanitized {issues} invalid stored virtual category item(s)"),
        );
    }
    Ok(clean)
}

/// Validate and persist the user's virtual categories.
pub fn save_virtual_categories(db: &Database, categories: &[VirtualCategory]) -> Result<Vec<VirtualCategory>> {
    let normalized = validate_virtual_categories(categories)?;
    let json = serde_json::to_string(&normalized)?;
    db.set_preference(VIRTUAL_CATEGORIES_PREF_KEY, &json)?;
    Ok(normalized)
}

/// Explicitly restore the built-in default virtual categories (recovery path for corrupt config).
pub fn reset_virtual_categories(db: &Database) -> Result<Vec<VirtualCategory>> {
    let defaults = default_virtual_categories();
    let json = serde_json::to_string(&defaults)?;
    db.set_preference(VIRTUAL_CATEGORIES_PREF_KEY, &json)?;
    Ok(defaults)
}

/// Autocomplete observed tag values for `tag_type` (e.g. `company`), optionally scoped to `account_ids`.
pub fn autocomplete_tag_values(
    db: &Database,
    tag_type: &str,
    prefix: &str,
    account_ids: &[String],
    limit: Option<i32>,
) -> Result<Vec<String>> {
    let clean_type = tag_type.trim().to_ascii_lowercase();
    if !ALLOWED_TAG_TYPES.contains(&clean_type.as_str()) {
        return Err(AppError::InvalidInput(format!("Unsupported tag type '{tag_type}'")));
    }
    let clean_accounts = normalize_account_ids(account_ids)?;
    let clamped_limit = limit.unwrap_or(12).clamp(1, 50);
    db.autocomplete_tag_values(&clean_type, prefix, &clean_accounts, clamped_limit)
}

/// Compute capped (`TAB_UNREAD_CAP + 1` = 100 for `99+`) unread thread counts
/// for each requested inbox tab in one batch call.
pub fn get_inbox_tab_unread_counts(
    db: &Database,
    account_id: Option<&str>,
    tabs: &[InboxTabCountQuery],
) -> Result<HashMap<String, i32>> {
    if tabs.len() > MAX_TAB_COUNT_QUERIES {
        return Err(AppError::InvalidInput(format!(
            "At most {MAX_TAB_COUNT_QUERIES} inbox tabs can be counted per request"
        )));
    }
    let scope = match account_id {
        Some(id) => AccountScope::Account(id),
        None => AccountScope::AllEnabled,
    };
    let mut out = HashMap::with_capacity(tabs.len());
    for tab in tabs {
        let key = tab.key.trim();
        if key.is_empty() || key.chars().count() > 128 {
            return Err(AppError::InvalidInput(
                "Inbox tab key must be between 1 and 128 characters".to_string(),
            ));
        }
        let clean_cat = validate_inbox_category(tab.category.as_deref())?;
        let clean_tf = validate_inbox_tag_filter(tab.tag_filter.as_ref())?;
        let count =
            db.count_unread_inbox_threads_capped(scope, clean_cat.as_deref(), clean_tf.as_ref(), TAB_UNREAD_CAP)?;
        out.insert(key.to_string(), count);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(tag_type: &str, tag_value: &str) -> TagCriterion {
        TagCriterion {
            tag_type: tag_type.to_string(),
            tag_value: tag_value.to_string(),
        }
    }

    fn vc(id: &str, name: &str, tags: Vec<TagCriterion>) -> VirtualCategory {
        VirtualCategory {
            id: id.to_string(),
            name: name.to_string(),
            tags,
            hide_from_primary: true,
            color: "purple".to_string(),
            enabled: true,
            account_ids: Vec::new(),
            show_in_all_accounts: true,
        }
    }

    #[test]
    fn fresh_database_returns_default_newsletters_virtual_category() {
        let db = Database::new_for_testing().unwrap();
        let list = get_virtual_categories(&db).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, BUILTIN_NEWSLETTERS_ID);
        assert_eq!(list[0].tags, vec![tag("intent", "newsletter")]);
        assert!(list[0].hide_from_primary);
        assert!(list[0].enabled);
    }

    #[test]
    fn saving_empty_list_persists_empty_instead_of_reseeding_defaults() {
        let db = Database::new_for_testing().unwrap();
        let saved = save_virtual_categories(&db, &[]).unwrap();
        assert!(saved.is_empty());

        let reloaded = get_virtual_categories(&db).unwrap();
        assert!(reloaded.is_empty());
    }

    #[test]
    fn saves_and_reloads_multi_tag_or_virtual_categories() {
        let db = Database::new_for_testing().unwrap();
        let input = vec![
            vc("news", "Newsletters", vec![tag("intent", "newsletter")]),
            vc(
                "product",
                "  Product Feedback  ",
                vec![
                    tag("INTENT", "feedback"),
                    tag("intent", "bug"),
                    tag("intent", "question"),
                    tag("intent", "Feedback"), // case-insensitive duplicate dropped
                ],
            ),
        ];

        let saved = save_virtual_categories(&db, &input).unwrap();
        assert_eq!(saved[1].name, "Product Feedback");
        assert_eq!(
            saved[1].tags,
            vec![
                tag("intent", "feedback"),
                tag("intent", "bug"),
                tag("intent", "question")
            ]
        );

        let reloaded = get_virtual_categories(&db).unwrap();
        assert_eq!(reloaded, saved);
    }

    #[test]
    fn unknown_color_falls_back_to_cyan() {
        let mut item = vc("c1", "Custom", vec![tag("topic", "billing")]);
        item.color = "neon-pink".to_string();
        let validated = validate_virtual_categories(&[item]).unwrap();
        assert_eq!(validated[0].color, "cyan");
    }

    #[test]
    fn rejects_empty_name_empty_tags_duplicate_ids_and_invalid_tag_type() {
        assert!(matches!(
            validate_virtual_categories(&[vc("a", "   ", vec![tag("intent", "bug")])]),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            validate_virtual_categories(&[vc("a", "Valid", vec![])]),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            validate_virtual_categories(&[
                vc("dup", "One", vec![tag("intent", "bug")]),
                vc("dup", "Two", vec![tag("topic", "billing")]),
            ]),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            validate_virtual_categories(&[vc("a", "BadType", vec![tag("sender", "x@example.com")])]),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn rejects_exceeding_max_virtual_categories() {
        let too_many: Vec<VirtualCategory> = (0..=MAX_VIRTUAL_CATEGORIES)
            .map(|i| vc(&format!("vc-{i}"), &format!("Tab {i}"), vec![tag("intent", "bug")]))
            .collect();
        assert!(matches!(
            validate_virtual_categories(&too_many),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn validates_inbox_category_and_tag_filter() {
        assert_eq!(validate_inbox_category(None).unwrap(), None);
        assert_eq!(
            validate_inbox_category(Some("Primary")).unwrap(),
            Some("primary".into())
        );
        assert!(matches!(
            validate_inbox_category(Some("unknown")),
            Err(AppError::InvalidInput(_))
        ));

        let empty_filter = InboxTagFilter::default();
        assert_eq!(validate_inbox_tag_filter(Some(&empty_filter)).unwrap(), None);

        let filter = InboxTagFilter {
            include_groups: vec![vec![tag("INTENT", "bug"), tag("intent", "BUG")], vec![]],
            exclude_tags: vec![tag("intent", "newsletter")],
            account_ids: vec![" acc-1 ".to_string(), "acc-1".to_string()],
            scoped_excludes: vec![ScopedTagExclude {
                account_ids: vec!["acc-2".to_string()],
                tags: vec![tag("INTENT", "feedback"), tag("intent", "Feedback")],
            }],
        };
        let clean = validate_inbox_tag_filter(Some(&filter)).unwrap().unwrap();
        assert_eq!(clean.include_groups, vec![vec![tag("intent", "bug")]]);
        assert_eq!(clean.exclude_tags, vec![tag("intent", "newsletter")]);
        assert_eq!(clean.account_ids, vec!["acc-1"]);
        assert_eq!(
            clean.scoped_excludes,
            vec![ScopedTagExclude {
                account_ids: vec!["acc-2".to_string()],
                tags: vec![tag("intent", "feedback")],
            }]
        );

        let bad_account = InboxTagFilter {
            account_ids: vec!["   ".to_string()],
            ..Default::default()
        };
        assert!(matches!(
            validate_inbox_tag_filter(Some(&bad_account)),
            Err(AppError::InvalidInput(_))
        ));

        let bad_scoped = InboxTagFilter {
            scoped_excludes: vec![ScopedTagExclude {
                account_ids: vec!["acc-1".to_string()],
                tags: vec![tag("sender", "x@example.com")],
            }],
            ..Default::default()
        };
        assert!(matches!(
            validate_inbox_tag_filter(Some(&bad_scoped)),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn rejects_saving_more_than_max_exclude_tags_across_enabled_hide_from_primary_categories() {
        let categories: Vec<VirtualCategory> = (0..6)
            .map(|c| {
                let tags = (0..20).map(|t| tag("topic", &format!("t-{c}-{t}"))).collect();
                vc(&format!("vc-{c}"), &format!("Cat {c}"), tags)
            })
            .collect();
        assert!(matches!(
            validate_virtual_categories(&categories),
            Err(AppError::InvalidInput(_))
        ));

        let mut allowed = categories;
        allowed[4].hide_from_primary = false;
        allowed[5].hide_from_primary = false;
        assert!(validate_virtual_categories(&allowed).is_ok());
    }

    #[test]
    fn get_virtual_categories_sanitizes_invalid_entries_and_caps_exclusions() {
        let db = Database::new_for_testing().unwrap();
        let good = vc("good", "Good", vec![tag("intent", "newsletter")]);
        let bad = vc("bad", "Bad", vec![tag("sender", "alice@example.com")]);
        let stored_json = serde_json::to_string(&vec![good.clone(), bad]).unwrap();
        db.set_preference(VIRTUAL_CATEGORIES_PREF_KEY, &stored_json).unwrap();

        let loaded = get_virtual_categories(&db).unwrap();
        assert_eq!(loaded, vec![good]);

        // Unparseable JSON returns an error, and reset_virtual_categories recovers cleanly.
        db.set_preference(VIRTUAL_CATEGORIES_PREF_KEY, "{not valid json")
            .unwrap();
        assert!(matches!(get_virtual_categories(&db), Err(AppError::InvalidInput(_))));
        let reset = reset_virtual_categories(&db).unwrap();
        assert_eq!(reset, default_virtual_categories());
        assert_eq!(get_virtual_categories(&db).unwrap(), default_virtual_categories());
    }

    #[test]
    fn rejects_category_or_tag_filter_outside_inbox_mailbox() {
        let filter = InboxTagFilter {
            include_groups: vec![vec![tag("intent", "newsletter")]],
            exclude_tags: vec![],
            account_ids: vec![],
            scoped_excludes: vec![],
        };
        assert!(validate_inbox_list_filters(Some("inbox"), Some("primary"), Some(&filter)).is_ok());
        assert!(validate_inbox_list_filters(None, Some("primary"), Some(&filter)).is_ok());
        assert!(matches!(
            validate_inbox_list_filters(Some("archive"), None, Some(&filter)),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            validate_inbox_list_filters(Some("sent"), Some("primary"), None),
            Err(AppError::InvalidInput(_))
        ));
        assert!(validate_inbox_list_filters(Some("archive"), None, None).is_ok());
    }

    #[test]
    fn account_ids_default_to_empty_on_legacy_json_and_deduplicate_on_save() {
        let db = Database::new_for_testing().unwrap();
        // Legacy stored JSON without `accountIds` or `showInAllAccounts` must deserialize cleanly
        // as [] (All accounts) and show_in_all_accounts = true.
        let legacy = r#"[{"id":"vc-old","name":"Old","tags":[{"tagType":"intent","tagValue":"newsletter"}],"hideFromPrimary":true,"color":"cyan","enabled":true}]"#;
        db.set_preference(VIRTUAL_CATEGORIES_PREF_KEY, legacy).unwrap();
        let loaded = get_virtual_categories(&db).unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].account_ids.is_empty());
        assert!(loaded[0].show_in_all_accounts);

        // Saving account-scoped virtual categories trims & deduplicates accountIds, preserves
        // showInAllAccounts, and rejects blank accountIds.
        let mut scoped = vc("vc-work", "Work", vec![tag("intent", "feedback")]);
        scoped.account_ids = vec![" acc-1 ".to_string(), "acc-2".to_string(), "acc-1".to_string()];
        scoped.show_in_all_accounts = false;
        let saved = save_virtual_categories(&db, &[scoped]).unwrap();
        assert_eq!(saved[0].account_ids, vec!["acc-1", "acc-2"]);
        assert!(!saved[0].show_in_all_accounts);
        let reloaded = get_virtual_categories(&db).unwrap();
        assert!(!reloaded[0].show_in_all_accounts);

        let mut bad = vc("vc-bad", "Bad", vec![tag("intent", "bug")]);
        bad.account_ids = vec!["   ".to_string()];
        assert!(matches!(
            validate_virtual_categories(&[bad]),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn autocomplete_tag_values_validates_type_and_accounts() {
        let db = Database::new_for_testing().unwrap();
        assert!(matches!(
            autocomplete_tag_values(&db, "sender", "ac", &[], None),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            autocomplete_tag_values(&db, "company", "ac", &["   ".to_string()], None),
            Err(AppError::InvalidInput(_))
        ));
        assert!(autocomplete_tag_values(&db, "COMPANY", "ac", &[], Some(200))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn get_inbox_tab_unread_counts_validates_inputs_and_returns_counts_per_tab() {
        let db = Database::new_for_testing().unwrap();
        let too_many: Vec<InboxTabCountQuery> = (0..=MAX_TAB_COUNT_QUERIES)
            .map(|i| InboxTabCountQuery {
                key: format!("virtual:vc-{i}"),
                category: None,
                tag_filter: None,
            })
            .collect();
        assert!(matches!(
            get_inbox_tab_unread_counts(&db, None, &too_many),
            Err(AppError::InvalidInput(_))
        ));

        let bad_cat = vec![InboxTabCountQuery {
            key: "category:invalid".to_string(),
            category: Some("invalid".to_string()),
            tag_filter: None,
        }];
        assert!(matches!(
            get_inbox_tab_unread_counts(&db, None, &bad_cat),
            Err(AppError::InvalidInput(_))
        ));

        let valid = vec![
            InboxTabCountQuery {
                key: "all".to_string(),
                category: None,
                tag_filter: None,
            },
            InboxTabCountQuery {
                key: "category:primary".to_string(),
                category: Some("primary".to_string()),
                tag_filter: None,
            },
        ];
        let counts = get_inbox_tab_unread_counts(&db, None, &valid).unwrap();
        assert_eq!(counts.get("all"), Some(&0));
        assert_eq!(counts.get("category:primary"), Some(&0));
    }
}
