import { describe, expect, it } from 'vitest';
import type { EmailCategory, TagCriterion, VirtualCategory } from '@/types';
import {
  BUILTIN_NEWSLETTERS_ID,
  buildInboxQueryFilter,
  groupTagCriteria,
  parseInboxTabKey,
  resolveActiveInboxTab,
  resolveVisibleProviderCategories,
  serializeInboxTabKey,
  toggleTagCriterion,
} from './inboxCategories';

const tag = (tagType: TagCriterion['tagType'], tagValue: string): TagCriterion => ({ tagType, tagValue });

const newsletters: VirtualCategory = {
  id: BUILTIN_NEWSLETTERS_ID,
  name: 'Newsletters',
  tags: [tag('intent', 'newsletter')],
  hideFromPrimary: true,
  color: 'cyan',
  enabled: true,
};

const product: VirtualCategory = {
  id: 'vc-product',
  name: 'Product',
  tags: [tag('intent', 'feedback'), tag('intent', 'bug'), tag('intent', 'question')],
  hideFromPrimary: true,
  color: 'purple',
  enabled: true,
};

const billingViewOnly: VirtualCategory = {
  id: 'vc-billing',
  name: 'Billing',
  tags: [tag('topic', 'billing')],
  hideFromPrimary: false,
  color: 'emerald',
  enabled: true,
};

const disabledVc: VirtualCategory = {
  id: 'vc-disabled',
  name: 'Disabled',
  tags: [tag('intent', 'promotion')],
  hideFromPrimary: true,
  color: 'amber',
  enabled: false,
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
});
