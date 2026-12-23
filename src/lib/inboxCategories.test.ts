import { describe, expect, it } from 'vitest';
import type { EmailCategory, TagCriterion, VirtualCategory } from '@/types';
import {
  BUILTIN_NEWSLETTERS_ID,
  buildInboxQueryFilter,
  buildInboxTabCountQueries,
  formatUnreadBadge,
  groupTagCriteria,
  inboxShowsProviderTabs,
  MAX_TAGS_PER_GROUP,
  migrateLegacyInboxCategories,
  parseInboxTabKey,
  resolveActiveInboxTab,
  resolveVisibleProviderCategories,
  serializeInboxTabKey,
  shouldRefetchOnClassificationComplete,
  toggleTagCriterion,
  VIRTUAL_CATEGORY_PRESETS,
  virtualCategoriesForScope,
} from './inboxCategories';

const tag = (tagType: TagCriterion['tagType'], tagValue: string): TagCriterion => ({ tagType, tagValue });

const newsletters: VirtualCategory = {
  id: BUILTIN_NEWSLETTERS_ID,
  name: 'Newsletters',
  tags: [tag('intent', 'newsletter')],
  hideFromPrimary: true,
  color: 'cyan',
  enabled: true,
  accountIds: [],
  showInAllAccounts: true,
};

const product: VirtualCategory = {
  id: 'vc-product',
  name: 'Product',
  tags: [tag('intent', 'feedback'), tag('intent', 'bug'), tag('intent', 'question')],
  hideFromPrimary: true,
  color: 'purple',
  enabled: true,
  accountIds: [],
  showInAllAccounts: true,
};

const billingViewOnly: VirtualCategory = {
  id: 'vc-billing',
  name: 'Billing',
  tags: [tag('topic', 'billing')],
  hideFromPrimary: false,
  color: 'emerald',
  enabled: true,
  accountIds: [],
  showInAllAccounts: true,
};

const disabledVc: VirtualCategory = {
  id: 'vc-disabled',
  name: 'Disabled',
  tags: [tag('intent', 'promotion')],
  hideFromPrimary: true,
  color: 'amber',
  enabled: false,
  accountIds: [],
  showInAllAccounts: true,
};

describe('parseInboxTabKey / serializeInboxTabKey', () => {
  it('round-trips all, category, and virtual tab keys', () => {
    expect(parseInboxTabKey(serializeInboxTabKey({ kind: 'all' }))).toEqual({ kind: 'all' });
    expect(parseInboxTabKey(serializeInboxTabKey({ kind: 'category', category: 'updates' }))).toEqual({
      kind: 'category',
      category: 'updates',
    });
    expect(parseInboxTabKey(serializeInboxTabKey({ kind: 'virtual', id: 'vc-product' }))).toEqual({
      kind: 'virtual',
      id: 'vc-product',
    });
  });

  it('rejects malformed or unknown values', () => {
    expect(parseInboxTabKey('')).toBeNull();
    expect(parseInboxTabKey('category:invalid')).toBeNull();
    expect(parseInboxTabKey('virtual:')).toBeNull();
    expect(parseInboxTabKey('other:foo')).toBeNull();
  });
});

describe('resolveVisibleProviderCategories', () => {
  it('keeps provider categories in canonical order for Gmail/Outlook', () => {
    expect(resolveVisibleProviderCategories(['updates', 'primary', 'promotions'], [])).toEqual([
      'primary',
      'updates',
      'promotions',
    ]);
  });

  it('exposes Primary for IMAP accounts when at least one virtual category is enabled', () => {
    expect(resolveVisibleProviderCategories(undefined, [newsletters])).toEqual(['primary']);
    expect(resolveVisibleProviderCategories([], [newsletters])).toEqual(['primary']);
  });

  it('stays empty for IMAP accounts when no virtual categories are enabled', () => {
    expect(resolveVisibleProviderCategories(undefined, [])).toEqual([]);
    expect(resolveVisibleProviderCategories([], [disabledVc])).toEqual([]);
  });
});

describe('resolveActiveInboxTab', () => {
  const provider: EmailCategory[] = ['primary', 'updates'];
  const virtuals = [newsletters, disabledVc];

  it('returns All while a search query is active', () => {
    expect(resolveActiveInboxTab({ kind: 'virtual', id: newsletters.id }, provider, virtuals, 'invoice')).toEqual({
      kind: 'all',
    });
  });

  it('falls back to All when the chosen virtual category was disabled or deleted', () => {
    expect(resolveActiveInboxTab({ kind: 'virtual', id: disabledVc.id }, provider, virtuals, null)).toEqual({
      kind: 'all',
    });
    expect(resolveActiveInboxTab({ kind: 'virtual', id: 'deleted-id' }, provider, virtuals, null)).toEqual({
      kind: 'all',
    });
  });

  it('falls back to All when the chosen provider category is not visible', () => {
    expect(resolveActiveInboxTab({ kind: 'category', category: 'social' }, provider, virtuals, null)).toEqual({
      kind: 'all',
    });
  });

  it('keeps a valid enabled virtual category selected', () => {
    expect(resolveActiveInboxTab({ kind: 'virtual', id: newsletters.id }, provider, virtuals, null)).toEqual({
      kind: 'virtual',
      id: newsletters.id,
    });
  });
});

describe('toggleTagCriterion / groupTagCriteria', () => {
  it('toggles chips case-insensitively', () => {
    const first = toggleTagCriterion([], tag('intent', 'Bug'));
    expect(first).toEqual([tag('intent', 'Bug')]);
    const second = toggleTagCriterion(first, tag('intent', 'bug'));
    expect(second).toEqual([]);
  });

  it('groups chips by tagType (OR within type, AND across types)', () => {
    const groups = groupTagCriteria([
      tag('topic', 'billing'),
      tag('intent', 'feedback'),
      tag('priority', 'high'),
      tag('intent', 'question'),
      tag('intent', 'FEEDBACK'),
    ]);
    expect(groups).toEqual([
      [tag('priority', 'high')],
      [tag('intent', 'feedback'), tag('intent', 'question')],
      [tag('topic', 'billing')],
    ]);
  });
});

describe('buildInboxQueryFilter', () => {
  const allVirtuals = [newsletters, product, billingViewOnly, disabledVc];

  it('All tab with no chips produces no category and no tagFilter', () => {
    expect(buildInboxQueryFilter({ kind: 'all' }, allVirtuals, [])).toEqual({
      category: null,
      tagFilter: null,
    });
  });

  it('Primary tab excludes tags from enabled hideFromPrimary virtual categories only', () => {
    const result = buildInboxQueryFilter({ kind: 'category', category: 'primary' }, allVirtuals, []);
    expect(result).toEqual({
      category: 'primary',
      tagFilter: {
        includeGroups: [],
        excludeTags: [
          tag('intent', 'newsletter'),
          tag('intent', 'feedback'),
          tag('intent', 'bug'),
          tag('intent', 'question'),
        ],
      },
    });
  });

  it('Primary tab does not exclude a tag the user explicitly checked as a secondary chip', () => {
    const result = buildInboxQueryFilter({ kind: 'category', category: 'primary' }, allVirtuals, [
      tag('intent', 'newsletter'),
    ]);
    expect(result).toEqual({
      category: 'primary',
      tagFilter: {
        includeGroups: [[tag('intent', 'newsletter')]],
        excludeTags: [tag('intent', 'feedback'), tag('intent', 'bug'), tag('intent', 'question')],
      },
    });
  });

  it('non-Primary provider category does not apply hideFromPrimary exclusions', () => {
    const result = buildInboxQueryFilter({ kind: 'category', category: 'updates' }, allVirtuals, [
      tag('topic', 'billing'),
    ]);
    expect(result).toEqual({
      category: 'updates',
      tagFilter: {
        includeGroups: [[tag('topic', 'billing')]],
        excludeTags: [],
      },
    });
  });

  it('Virtual category tab spans all categories and ANDs secondary chips on top of its OR group', () => {
    const result = buildInboxQueryFilter({ kind: 'virtual', id: product.id }, allVirtuals, [
      tag('priority', 'high'),
      tag('topic', 'support'),
    ]);
    expect(result).toEqual({
      category: null,
      tagFilter: {
        includeGroups: [
          [tag('intent', 'feedback'), tag('intent', 'bug'), tag('intent', 'question')],
          [tag('priority', 'high')],
          [tag('topic', 'support')],
        ],
        excludeTags: [],
      },
    });
  });

  it('falls back to All behavior when the selected virtual category is disabled or missing', () => {
    expect(buildInboxQueryFilter({ kind: 'virtual', id: disabledVc.id }, allVirtuals, [])).toEqual({
      category: null,
      tagFilter: null,
    });
  });

  it('caps per-type secondary chips at MAX_TAGS_PER_GROUP so IPC limits are never exceeded', () => {
    let list: TagCriterion[] = [];
    for (let i = 0; i < MAX_TAGS_PER_GROUP + 5; i++) {
      list = toggleTagCriterion(list, tag('topic', `t-${i}`));
    }
    expect(list).toHaveLength(MAX_TAGS_PER_GROUP);
    const groups = groupTagCriteria([
      ...list,
      tag('topic', 'overflow-1'),
      tag('topic', 'overflow-2'),
      tag('intent', 'question'),
    ]);
    expect(groups).toHaveLength(2);
    expect(groups[0]).toHaveLength(1);
    expect(groups[1]).toHaveLength(MAX_TAGS_PER_GROUP);
  });
});

describe('migrateLegacyInboxCategories', () => {
  it('migrates a single persisted category and keeps all other states on All', () => {
    expect(migrateLegacyInboxCategories('["primary"]')).toEqual({ kind: 'category', category: 'primary' });
    expect(migrateLegacyInboxCategories('["updates"]')).toEqual({ kind: 'category', category: 'updates' });
    expect(migrateLegacyInboxCategories('["primary","social","updates","forums","promotions"]')).toEqual({
      kind: 'all',
    });
    expect(migrateLegacyInboxCategories('["primary","updates"]')).toEqual({ kind: 'all' });
    expect(migrateLegacyInboxCategories('[]')).toEqual({ kind: 'all' });
    expect(migrateLegacyInboxCategories(null)).toEqual({ kind: 'all' });
    expect(migrateLegacyInboxCategories('{bad json')).toEqual({ kind: 'all' });
  });
});

describe('VIRTUAL_CATEGORY_PRESETS', () => {
  it('uses only valid classifier priority levels and keeps fallback notifications view-only', () => {
    const actionNeeded = VIRTUAL_CATEGORY_PRESETS.find((p) => p.key === 'actionNeeded');
    expect(actionNeeded?.tags).toEqual([tag('priority', 'urgent')]);
    const notifications = VIRTUAL_CATEGORY_PRESETS.find((p) => p.key === 'notifications');
    expect(notifications?.hideFromPrimary).toBe(false);
  });
});

describe('virtualCategoriesForScope', () => {
  const onlyAcc1Shown: VirtualCategory = {
    ...product,
    id: 'vc-acc1',
    accountIds: ['acc-1'],
    showInAllAccounts: true,
  };
  const acc1And2Hidden: VirtualCategory = {
    ...billingViewOnly,
    id: 'vc-12-hidden',
    accountIds: ['acc-1', 'acc-2'],
    showInAllAccounts: false,
  };
  const onlyDisabledAcc: VirtualCategory = {
    ...billingViewOnly,
    id: 'vc-disabled-acc',
    accountIds: ['acc-disabled'],
    showInAllAccounts: true,
  };
  const all = [newsletters, onlyAcc1Shown, acc1And2Hidden, onlyDisabledAcc];

  it('shows global categories and matching account-scoped ones in single-account views', () => {
    expect(virtualCategoriesForScope(all, 'acc-1', false).map((c) => c.id)).toEqual([
      BUILTIN_NEWSLETTERS_ID,
      'vc-acc1',
      'vc-12-hidden',
    ]);
    expect(virtualCategoriesForScope(all, 'acc-2', false).map((c) => c.id)).toEqual([
      BUILTIN_NEWSLETTERS_ID,
      'vc-12-hidden',
    ]);
    expect(virtualCategoriesForScope(all, 'acc-3', false).map((c) => c.id)).toEqual([BUILTIN_NEWSLETTERS_ID]);
  });

  it('shows global and showInAllAccounts=true categories in unified All-accounts view and hides showInAllAccounts=false or disabled-only ones', () => {
    const unified = virtualCategoriesForScope(all, '__all__', true, ['acc-1', 'acc-2']);
    expect(unified.map((c) => c.id)).toEqual([BUILTIN_NEWSLETTERS_ID, 'vc-acc1']);

    // Selecting an account-scoped virtual tab in unified mode passes its accountIds allowlist.
    const scopedTabFilter = buildInboxQueryFilter({ kind: 'virtual', id: 'vc-acc1' }, unified, [], true);
    expect(scopedTabFilter).toEqual({
      category: null,
      tagFilter: {
        includeGroups: [onlyAcc1Shown.tags],
        excludeTags: [],
        accountIds: ['acc-1'],
      },
    });

    // Primary in unified mode puts global hideFromPrimary tags in excludeTags and
    // account-scoped hideFromPrimary tags in scopedExcludes (so other accounts stay untouched).
    const primaryFilter = buildInboxQueryFilter({ kind: 'category', category: 'primary' }, unified, [], true);
    expect(primaryFilter).toEqual({
      category: 'primary',
      tagFilter: {
        includeGroups: [],
        excludeTags: [tag('intent', 'newsletter')],
        scopedExcludes: [{ accountIds: ['acc-1'], tags: onlyAcc1Shown.tags }],
      },
    });
  });
});

describe('shouldRefetchOnClassificationComplete', () => {
  const virtualFilter = buildInboxQueryFilter({ kind: 'virtual', id: newsletters.id }, [newsletters], []);
  const primaryHiddenFilter = buildInboxQueryFilter({ kind: 'category', category: 'primary' }, [newsletters], []);
  const allUnfiltered = buildInboxQueryFilter({ kind: 'all' }, [newsletters], []);
  const allWithChip = buildInboxQueryFilter({ kind: 'all' }, [newsletters], [tag('intent', 'bug')]);

  it('refetches only on completed non-empty batches when viewing a tag-filtered inbox', () => {
    expect(shouldRefetchOnClassificationComplete('inbox', virtualFilter, { status: 'complete', total: 5 })).toBe(true);
    expect(shouldRefetchOnClassificationComplete('inbox', primaryHiddenFilter, { status: 'complete', total: 5 })).toBe(
      true,
    );
    expect(shouldRefetchOnClassificationComplete('inbox', allWithChip, { status: 'complete', total: 1 })).toBe(true);
  });

  it('skips refetching on unfiltered tabs, non-inbox views, in-progress events, or empty batches', () => {
    expect(shouldRefetchOnClassificationComplete('inbox', allUnfiltered, { status: 'complete', total: 5 })).toBe(false);
    expect(shouldRefetchOnClassificationComplete('sent', virtualFilter, { status: 'complete', total: 5 })).toBe(false);
    expect(shouldRefetchOnClassificationComplete('archive', virtualFilter, { status: 'complete', total: 5 })).toBe(
      false,
    );
    expect(shouldRefetchOnClassificationComplete('inbox', virtualFilter, { status: 'classifying', total: 5 })).toBe(
      false,
    );
    expect(shouldRefetchOnClassificationComplete('inbox', virtualFilter, { status: 'complete', total: 0 })).toBe(false);
    expect(shouldRefetchOnClassificationComplete('inbox', null, { status: 'complete', total: 5 })).toBe(false);
  });
});

describe('formatUnreadBadge / buildInboxTabCountQueries', () => {
  it('hides zero/missing counts, formats 1..99 literally, and caps >99 as 99+', () => {
    expect(formatUnreadBadge(undefined)).toBeNull();
    expect(formatUnreadBadge(0)).toBeNull();
    expect(formatUnreadBadge(-3)).toBeNull();
    expect(formatUnreadBadge(1)).toBe('1');
    expect(formatUnreadBadge(42)).toBe('42');
    expect(formatUnreadBadge(99)).toBe('99');
    expect(formatUnreadBadge(100)).toBe('99+');
    expect(formatUnreadBadge(5400)).toBe('99+');
  });

  it('builds one query per visible tab matching buildInboxQueryFilter without ad-hoc chips', () => {
    const scopedVc: VirtualCategory = { ...product, id: 'vc-work', accountIds: ['acc-1'], showInAllAccounts: true };
    const queries = buildInboxTabCountQueries(['primary', 'updates'], [newsletters, scopedVc, disabledVc], true);
    expect(queries.map((q) => q.key)).toEqual([
      'all',
      'category:primary',
      'category:updates',
      `virtual:${newsletters.id}`,
      'virtual:vc-work',
    ]);
    expect(queries[1].tagFilter?.excludeTags).toEqual([tag('intent', 'newsletter')]);
    expect(queries[1].tagFilter?.scopedExcludes).toEqual([{ accountIds: ['acc-1'], tags: scopedVc.tags }]);
    expect(queries[4].tagFilter?.accountIds).toEqual(['acc-1']);
  });
});

describe('inboxShowsProviderTabs', () => {
  const acc = (id: string, provider: 'gmail' | 'imap', enabled = true) => ({ id, provider, enabled });

  it('shows provider tabs for a single non-IMAP account only', () => {
    expect(inboxShowsProviderTabs([acc('g', 'gmail')], acc('g', 'gmail'), false)).toBe(true);
    expect(inboxShowsProviderTabs([acc('i', 'imap')], acc('i', 'imap'), false)).toBe(false);
  });

  it('shows them in All accounts when any enabled account is not IMAP', () => {
    expect(inboxShowsProviderTabs([acc('i', 'imap'), acc('g', 'gmail')], null, true)).toBe(true);
    expect(inboxShowsProviderTabs([acc('i', 'imap'), acc('g', 'gmail', false)], null, true)).toBe(false);
  });
});
