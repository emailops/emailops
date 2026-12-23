import type {
  EmailCategory,
  InboxTabCountQuery,
  InboxTabKey,
  InboxTagFilter,
  ScopedTagExclude,
  TagCriterion,
  TagFilterType,
  VirtualCategory,
  VirtualCategoryColor,
} from '@/types';

export const BUILTIN_NEWSLETTERS_ID = 'builtin-newsletters';

/** Mirrors backend `TAB_UNREAD_CAP`: values above 99 render as `"99+"`. */
export const TAB_UNREAD_CAP = 99;

/** Mirrors backend `MAX_TAGS_PER_GROUP` so secondary chips never exceed IPC limits. */
export const MAX_TAGS_PER_GROUP = 20;

export const CANONICAL_PROVIDER_CATEGORIES: readonly EmailCategory[] = [
  'primary',
  'social',
  'updates',
  'forums',
  'promotions',
];

export const TAG_FILTER_TYPE_ORDER: readonly TagFilterType[] = ['priority', 'intent', 'topic', 'company'];

export const VIRTUAL_CATEGORY_COLORS: readonly VirtualCategoryColor[] = [
  'cyan',
  'purple',
  'emerald',
  'amber',
  'rose',
  'blue',
  'indigo',
  'orange',
];

export interface VirtualCategoryPreset {
  key: 'newsletters' | 'feedbackQuestions' | 'actionNeeded' | 'billingFinance' | 'notifications';
  color: VirtualCategoryColor;
  hideFromPrimary: boolean;
  tags: TagCriterion[];
}

export const VIRTUAL_CATEGORY_PRESETS: readonly VirtualCategoryPreset[] = [
  {
    key: 'newsletters',
    color: 'cyan',
    hideFromPrimary: true,
    tags: [{ tagType: 'intent', tagValue: 'newsletter' }],
  },
  {
    key: 'feedbackQuestions',
    color: 'purple',
    hideFromPrimary: false,
    tags: [
      { tagType: 'intent', tagValue: 'feedback' },
      { tagType: 'intent', tagValue: 'question' },
      { tagType: 'intent', tagValue: 'complaint' },
    ],
  },
  {
    key: 'actionNeeded',
    color: 'rose',
    hideFromPrimary: false,
    tags: [{ tagType: 'priority', tagValue: 'urgent' }],
  },
  {
    key: 'billingFinance',
    color: 'emerald',
    hideFromPrimary: false,
    tags: [
      { tagType: 'topic', tagValue: 'billing' },
      { tagType: 'topic', tagValue: 'finance' },
    ],
  },
  {
    key: 'notifications',
    color: 'amber',
    // `notification` is the classifier's fallback intent when a model emits an
    // unknown label, so this preset stays view-only unless the user opts in.
    hideFromPrimary: false,
    tags: [{ tagType: 'intent', tagValue: 'notification' }],
  },
];

const VALID_PROVIDER_SET = new Set<string>(CANONICAL_PROVIDER_CATEGORIES);

export function tagCriterionKey(tag: TagCriterion): string {
  return `${tag.tagType}:${tag.tagValue.trim().toLowerCase()}`;
}

export function hasTagCriterion(list: readonly TagCriterion[], target: TagCriterion): boolean {
  const key = tagCriterionKey(target);
  return list.some((item) => tagCriterionKey(item) === key);
}

export function toggleTagCriterion(
  list: readonly TagCriterion[],
  target: TagCriterion,
  maxPerType: number = MAX_TAGS_PER_GROUP,
): TagCriterion[] {
  const key = tagCriterionKey(target);
  if (list.some((item) => tagCriterionKey(item) === key)) {
    return list.filter((item) => tagCriterionKey(item) !== key);
  }
  const countOfType = list.filter((item) => item.tagType === target.tagType).length;
  if (countOfType >= maxPerType) return [...list];
  return [...list, target];
}

/** Group selected secondary tag chips by `tagType` (OR within same type, AND across types). */
export function groupTagCriteria(tags: readonly TagCriterion[]): TagCriterion[][] {
  const buckets = new Map<TagFilterType, TagCriterion[]>();
  const seen = new Set<string>();
  for (const tag of tags) {
    const cleanValue = tag.tagValue.trim();
    if (!cleanValue) continue;
    const key = `${tag.tagType}:${cleanValue.toLowerCase()}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const list = buckets.get(tag.tagType) ?? [];
    if (list.length >= MAX_TAGS_PER_GROUP) continue;
    list.push({ tagType: tag.tagType, tagValue: cleanValue });
    buckets.set(tag.tagType, list);
  }
  const groups: TagCriterion[][] = [];
  for (const type of TAG_FILTER_TYPE_ORDER) {
    const list = buckets.get(type);
    if (list && list.length > 0) groups.push(list);
  }
  return groups;
}

/**
 * Migrate the legacy `inbox_categories` JSON array into an `InboxTabKey` when
 * `inbox_active_tab` has not been written yet.
 *
 * On `main`, `DEFAULT_CATEGORIES` is all five categories (showing the All tab).
 * Only a deliberate single-category choice (e.g. `["primary"]` or `["updates"]`)
 * migrates to that category tab; everything else (all 5, multi-select, empty,
 * absent, or malformed) stays on `{ kind: 'all' }` so upgrading never silently
 * hides mail.
 */
export function migrateLegacyInboxCategories(raw: string | null): InboxTabKey {
  if (!raw) return { kind: 'all' };
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return { kind: 'all' };
    const valid = Array.from(
      new Set(parsed.filter((v): v is EmailCategory => typeof v === 'string' && VALID_PROVIDER_SET.has(v))),
    );
    if (valid.length === 1) return { kind: 'category', category: valid[0] };
    return { kind: 'all' };
  } catch {
    return { kind: 'all' };
  }
}

export function serializeInboxTabKey(tab: InboxTabKey): string {
  switch (tab.kind) {
    case 'all':
      return 'all';
    case 'category':
      return `category:${tab.category}`;
    case 'virtual':
      return `virtual:${tab.id}`;
  }
}

export function parseInboxTabKey(raw: string): InboxTabKey | null {
  const trimmed = raw.trim();
  if (trimmed === 'all') return { kind: 'all' };
  if (trimmed.startsWith('category:')) {
    const cat = trimmed.slice('category:'.length);
    return VALID_PROVIDER_SET.has(cat) ? { kind: 'category', category: cat as EmailCategory } : null;
  }
  if (trimmed.startsWith('virtual:')) {
    const id = trimmed.slice('virtual:'.length).trim();
    return id ? { kind: 'virtual', id } : null;
  }
  return null;
}

/**
 * Filter virtual categories to those applicable in the current account scope.
 *
 * - `accountIds.length === 0` → global ("All accounts"): applies in every
 *   single-account view AND in the unified "All accounts" view.
 * - `accountIds.length > 0` → scoped to the listed account(s):
 *   - In single-account views, applies only when `activeAccountId` is listed.
 *   - In unified "All accounts", applies when `showInAllAccounts !== false`
 *     (and, if `enabledAccountIds` is provided, at least one listed account is enabled).
 */
export function virtualCategoriesForScope(
  virtualCategories: readonly VirtualCategory[],
  activeAccountId: string | null,
  isUnified: boolean,
  enabledAccountIds?: readonly string[],
): VirtualCategory[] {
  const enabledSet = enabledAccountIds ? new Set(enabledAccountIds) : null;
  return virtualCategories.filter((vc) => {
    const ids = vc.accountIds ?? [];
    if (ids.length === 0) return true;
    if (isUnified) {
      if (vc.showInAllAccounts === false) return false;
      return enabledSet ? ids.some((id) => enabledSet.has(id)) : true;
    }
    if (!activeAccountId) return false;
    return ids.includes(activeAccountId);
  });
}

/**
 * Provider category tabs visible in the Inbox.
 *
 * Gmail/Outlook accounts expose their synced provider categories. IMAP accounts
 * have no provider categories, so when at least one virtual category is enabled
 * we synthesize `['primary']` so IMAP users get `All | Primary | <virtuals>`
 * with real split-inbox noise reduction.
 */
/** Whether the inbox shows provider category tabs: IMAP has no provider
 *  categories, so a single IMAP account shows none, and All accounts shows them
 *  when any enabled account is not IMAP. The inbox strip and cmd+k share it. */
export function inboxShowsProviderTabs(
  accounts: ReadonlyArray<{ provider: string; enabled: boolean }>,
  activeAccount: { provider: string } | null,
  isUnified: boolean,
): boolean {
  return isUnified ? accounts.some((a) => a.enabled && a.provider !== 'imap') : activeAccount?.provider !== 'imap';
}

export function resolveVisibleProviderCategories(
  availableCategories: readonly EmailCategory[] | undefined,
  virtualCategories: readonly VirtualCategory[],
): EmailCategory[] {
  if (availableCategories && availableCategories.length > 0) {
    const allowed = new Set(availableCategories);
    return CANONICAL_PROVIDER_CATEGORIES.filter((c) => allowed.has(c));
  }
  if (virtualCategories.some((vc) => vc.enabled)) {
    return ['primary'];
  }
  return [];
}

/** Resolve the effective active tab, falling back to All during search or if a tab vanished. */
export function resolveActiveInboxTab(
  requested: InboxTabKey,
  visibleProviderCategories: readonly EmailCategory[],
  virtualCategories: readonly VirtualCategory[],
  searchQuery: string | null,
): InboxTabKey {
  if (searchQuery) return { kind: 'all' };
  if (requested.kind === 'all') return requested;
  if (requested.kind === 'category') {
    return visibleProviderCategories.includes(requested.category) ? requested : { kind: 'all' };
  }
  const found = virtualCategories.some((vc) => vc.enabled && vc.id === requested.id);
  return found ? requested : { kind: 'all' };
}

export interface InboxQueryFilter {
  category: EmailCategory | null;
  tagFilter: InboxTagFilter | null;
}

/**
 * Whether a completed background classification batch should trigger a silent
 * inbox refetch: only when the user is currently looking at a tag-filtered
 * inbox view (virtual category tab, Primary with hideFromPrimary exclusions,
 * or checked secondary tag chips), avoiding pointless reloads on Sent,
 * Archive, or unfiltered tabs.
 */
export function shouldRefetchOnClassificationComplete(
  viewMode: string,
  inboxQueryFilter: InboxQueryFilter | null,
  payload: { status: string; total: number },
): boolean {
  if (payload.status !== 'complete' || payload.total <= 0) return false;
  if (viewMode !== 'inbox') return false;
  return inboxQueryFilter?.tagFilter !== null && inboxQueryFilter?.tagFilter !== undefined;
}

/** Format an inbox tab unread count (`0` -> hidden, `1..99` -> `"N"`, `>= 100` -> `"99+"`). */
export function formatUnreadBadge(count: number | undefined): string | null {
  if (typeof count !== 'number' || !Number.isFinite(count) || count <= 0) return null;
  return count > TAB_UNREAD_CAP ? `${TAB_UNREAD_CAP}+` : String(Math.floor(count));
}

/** Build the batch query descriptors for every visible inbox tab's unread counter. */
export function buildInboxTabCountQueries(
  visibleProviderKeys: readonly EmailCategory[],
  scopedVirtualCategories: readonly VirtualCategory[],
  isUnified: boolean,
): InboxTabCountQuery[] {
  const enabledVirtuals = scopedVirtualCategories.filter((vc) => vc.enabled);
  const totalTabs = visibleProviderKeys.length + enabledVirtuals.length;
  const queries: InboxTabCountQuery[] = [];

  if (totalTabs > 1) {
    queries.push({ key: 'all', category: null, tagFilter: null });
  }
  for (const cat of visibleProviderKeys) {
    const filter = buildInboxQueryFilter({ kind: 'category', category: cat }, scopedVirtualCategories, [], isUnified);
    queries.push({
      key: serializeInboxTabKey({ kind: 'category', category: cat }),
      category: filter.category,
      tagFilter: filter.tagFilter,
    });
  }
  for (const vc of enabledVirtuals) {
    const filter = buildInboxQueryFilter({ kind: 'virtual', id: vc.id }, scopedVirtualCategories, [], isUnified);
    queries.push({
      key: serializeInboxTabKey({ kind: 'virtual', id: vc.id }),
      category: filter.category,
      tagFilter: filter.tagFilter,
    });
  }
  return queries;
}

/**
 * Pure planner translating the active Inbox tab, enabled virtual categories,
 * and checked secondary tag chips into the backend `get_emails` filter arguments.
 */
export function buildInboxQueryFilter(
  activeTab: InboxTabKey,
  virtualCategories: readonly VirtualCategory[],
  selectedTagChips: readonly TagCriterion[],
  isUnified = false,
): InboxQueryFilter {
  const chipGroups = groupTagCriteria(selectedTagChips);

  if (activeTab.kind === 'all') {
    return {
      category: null,
      tagFilter: chipGroups.length > 0 ? { includeGroups: chipGroups, excludeTags: [] } : null,
    };
  }

  if (activeTab.kind === 'category') {
    const excludeTags: TagCriterion[] = [];
    const scopedExcludes: ScopedTagExclude[] = [];
    if (activeTab.category === 'primary') {
      const selectedKeys = new Set(selectedTagChips.map(tagCriterionKey));
      const seenExcluded = new Set<string>();
      for (const vc of virtualCategories) {
        if (!vc.enabled || !vc.hideFromPrimary) continue;
        const vcAccountIds = vc.accountIds ?? [];
        if (isUnified && vcAccountIds.length > 0) {
          if (vc.showInAllAccounts === false) continue;
          const seenScoped = new Set<string>();
          const scopedTags: TagCriterion[] = [];
          for (const tag of vc.tags) {
            const key = tagCriterionKey(tag);
            if (selectedKeys.has(key) || seenScoped.has(key)) continue;
            seenScoped.add(key);
            scopedTags.push(tag);
          }
          if (scopedTags.length > 0) {
            scopedExcludes.push({ accountIds: vcAccountIds, tags: scopedTags });
          }
        } else {
          for (const tag of vc.tags) {
            const key = tagCriterionKey(tag);
            if (selectedKeys.has(key) || seenExcluded.has(key)) continue;
            seenExcluded.add(key);
            excludeTags.push(tag);
          }
        }
      }
    }
    const hasTagFilter = chipGroups.length > 0 || excludeTags.length > 0 || scopedExcludes.length > 0;
    return {
      category: activeTab.category,
      tagFilter: hasTagFilter
        ? {
            includeGroups: chipGroups,
            excludeTags,
            ...(scopedExcludes.length > 0 ? { scopedExcludes } : {}),
          }
        : null,
    };
  }

  const activeVirtual = virtualCategories.find((vc) => vc.enabled && vc.id === activeTab.id);
  if (!activeVirtual || activeVirtual.tags.length === 0) {
    return {
      category: null,
      tagFilter: chipGroups.length > 0 ? { includeGroups: chipGroups, excludeTags: [] } : null,
    };
  }

  const vcAccountIds = activeVirtual.accountIds ?? [];
  return {
    category: null,
    tagFilter: {
      includeGroups: [activeVirtual.tags, ...chipGroups],
      excludeTags: [],
      ...(isUnified && vcAccountIds.length > 0 ? { accountIds: vcAccountIds } : {}),
    },
  };
}

/** Dark-theme-safe text color classes per virtual category palette key. */
export const VIRTUAL_CATEGORY_TAB_TEXT: Record<VirtualCategoryColor, string> = {
  blue: 'text-blue-600',
  emerald: 'text-emerald-600',
  amber: 'text-amber-600',
  purple: 'text-purple-600',
  rose: 'text-rose-600',
  cyan: 'text-cyan-600',
  indigo: 'text-indigo-600',
  orange: 'text-orange-600',
};

/** Dark-theme-safe active tab color classes per virtual category palette key. */
export const VIRTUAL_CATEGORY_TAB_ACTIVE: Record<VirtualCategoryColor, string> = {
  blue: 'text-blue-600 border-blue-600',
  emerald: 'text-emerald-600 border-emerald-600',
  amber: 'text-amber-600 border-amber-600',
  purple: 'text-purple-600 border-purple-600',
  rose: 'text-rose-600 border-rose-600',
  cyan: 'text-cyan-600 border-cyan-600',
  indigo: 'text-indigo-600 border-indigo-600',
  orange: 'text-orange-600 border-orange-600',
};

/** Dark-theme-safe swatch / dot classes per virtual category palette key. */
export const VIRTUAL_CATEGORY_DOT: Record<VirtualCategoryColor, string> = {
  blue: 'bg-blue-500',
  emerald: 'bg-emerald-500',
  amber: 'bg-amber-500',
  purple: 'bg-purple-500',
  rose: 'bg-rose-500',
  cyan: 'bg-cyan-500',
  indigo: 'bg-indigo-500',
  orange: 'bg-orange-500',
};
