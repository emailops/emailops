use serde::{Deserialize, Serialize};

#[cfg(feature = "ts")]
use ts_rs::TS;

/// Tag types that can participate in inbox virtual categories and tag filter chips.
pub const ALLOWED_TAG_TYPES: &[&str] = &["priority", "intent", "topic", "company"];

/// Provider inbox category keys accepted by `get_emails`.
pub const ALLOWED_INBOX_CATEGORIES: &[&str] = &["primary", "social", "updates", "forums", "promotions"];

/// Allowed accent color keys for virtual category tabs (matches the dark-theme-safe palette).
pub const ALLOWED_VIRTUAL_CATEGORY_COLORS: &[&str] =
    &["blue", "emerald", "amber", "purple", "rose", "cyan", "indigo", "orange"];

/// Maximum number of virtual categories a user can save.
pub const MAX_VIRTUAL_CATEGORIES: usize = 20;

/// Maximum number of tag matchers per virtual category or per tag-filter group.
pub const MAX_TAGS_PER_GROUP: usize = 20;

/// Maximum number of include groups in a single `InboxTagFilter`.
pub const MAX_INCLUDE_GROUPS: usize = 10;

/// Maximum number of excluded tags in a single `InboxTagFilter`.
pub const MAX_EXCLUDE_TAGS: usize = 100;

/// Maximum number of explicit account IDs on a single `VirtualCategory`.
pub const MAX_ACCOUNTS_PER_VIRTUAL_CATEGORY: usize = 50;

/// One `(tag_type, tag_value)` predicate used by virtual categories and inbox tag filter chips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct TagCriterion {
    pub tag_type: String,
    pub tag_value: String,
}

/// A user-configurable virtual inbox category tab backed by an OR-group of tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct VirtualCategory {
    pub id: String,
    pub name: String,
    pub tags: Vec<TagCriterion>,
    /// When true, matching threads are excluded from the Primary tab (All still shows everything).
    pub hide_from_primary: bool,
    /// Palette key (`blue` | `emerald` | `amber` | `purple` | `rose` | `cyan` | `indigo` | `orange`).
    pub color: String,
    pub enabled: bool,
    /// Account IDs this virtual category applies to.
    /// Empty (`[]`) means **All accounts** (appears in every single account view and in the
    /// unified "All accounts" view). Non-empty means exclusive to those accounts (hidden in
    /// other accounts and in the unified "All accounts" view).
    #[serde(default)]
    pub account_ids: Vec<String>,
}

/// Thread-level tag filter passed to `get_emails` for inbox virtual categories and secondary chips.
///
/// - `include_groups`: AND across groups, OR within each group. A thread matches a group when
///   any non-deleted, non-spam/trash email in that thread carries at least one tag in the group.
/// - `exclude_tags`: NOR across all tags. A thread is excluded when any non-deleted,
///   non-spam/trash email in that thread carries any excluded tag.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct InboxTagFilter {
    #[serde(default)]
    pub include_groups: Vec<Vec<TagCriterion>>,
    #[serde(default)]
    pub exclude_tags: Vec<TagCriterion>,
}

impl InboxTagFilter {
    pub fn is_empty(&self) -> bool {
        self.include_groups.iter().all(|g| g.is_empty()) && self.exclude_tags.is_empty()
    }
}
