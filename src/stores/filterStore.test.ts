// Unit tests for filterStore: pure reducer + selectors (plain function calls)
// and async store actions (Zustand store with the api layer mocked).

import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { ActiveFilter, SmartFilter, SmartFilterPref, TagStat } from '@/types';
import {
  buildTagFilters,
  type FilterAction,
  type FilterState,
  filterReducer,
  initialFilterState,
  selectActiveFilter,
  selectDisplayedFilters,
  selectIsLoadingStats,
  useFilterStore,
} from './filterStore';

vi.mock('@/lib/api', () => ({
  getSavedSuggestions: vi.fn(async () => []),
  getTagBoardStats: vi.fn(async () => []),
  getFilterPrefs: vi.fn(async () => []),
  refreshFilterStats: vi.fn(async () => ({ topDomains: [], topSenders: [] })),
  pinFilter: vi.fn(async () => {}),
  removeFilter: vi.fn(async () => {}),
  deleteFilterPref: vi.fn(async () => {}),
  currentPlatform: vi.fn(() => ''),
}));

import * as api from '@/lib/api';
import { useEmailStore } from '@/stores/emailStore';
import { useLogStore } from '@/stores/logStore';

// ── helpers ───────────────────────────────────────────────────────────────────

function makeSuggestion(type: SmartFilter['type'], value: string, count = 5): SmartFilter {
  return { type, value, count };
}

function makePref(filterType: string, filterValue: string, status: 'pinned' | 'removed'): SmartFilterPref {
  return { id: `${filterType}:${filterValue}`, filterType, filterValue, status, accountId: 'acc-1' };
}

function makeFilter(type: ActiveFilter['type'], value: string): ActiveFilter {
  return { type, value };
}

function reduce(state: FilterState, action: FilterAction): FilterState {
  return filterReducer(state, action);
}

// ── SET_ACCOUNT_ID ────────────────────────────────────────────────────────────

describe('SET_ACCOUNT_ID', () => {
  it('updates currentAccountId', () => {
    const s = reduce(initialFilterState, { type: 'SET_ACCOUNT_ID', accountId: 'acc-42' });
    expect(s.currentAccountId).toBe('acc-42');
  });

  it('does not touch other fields', () => {
    const s0: FilterState = { ...initialFilterState, isLoadingStats: true };
    const s = reduce(s0, { type: 'SET_ACCOUNT_ID', accountId: 'x' });
    expect(s.isLoadingStats).toBe(true);
  });
});

// ── SET_SUGGESTIONS ───────────────────────────────────────────────────────────

describe('SET_SUGGESTIONS', () => {
  it('replaces suggestions list', () => {
    const suggestions = [makeSuggestion('domain', 'acme.com')];
    const s = reduce(initialFilterState, { type: 'SET_SUGGESTIONS', suggestions });
    expect(s.suggestions).toEqual(suggestions);
  });

  it('clears to empty when given []', () => {
    const s0: FilterState = {
      ...initialFilterState,
      suggestions: [makeSuggestion('sender', 'a@b.com')],
    };
    const s = reduce(s0, { type: 'SET_SUGGESTIONS', suggestions: [] });
    expect(s.suggestions).toHaveLength(0);
  });
});

// ── SET_PREFS ─────────────────────────────────────────────────────────────────

describe('SET_PREFS', () => {
  it('replaces prefs list', () => {
    const prefs = [makePref('domain', 'acme.com', 'pinned')];
    const s = reduce(initialFilterState, { type: 'SET_PREFS', prefs });
    expect(s.prefs).toEqual(prefs);
  });
});

// ── SET_LOADING_STATS ─────────────────────────────────────────────────────────

describe('SET_LOADING_STATS', () => {
  it('sets isLoadingStats to true', () => {
    const s = reduce(initialFilterState, { type: 'SET_LOADING_STATS', loading: true });
    expect(s.isLoadingStats).toBe(true);
  });

  it('clears isLoadingStats', () => {
    const s0: FilterState = { ...initialFilterState, isLoadingStats: true };
    const s = reduce(s0, { type: 'SET_LOADING_STATS', loading: false });
    expect(s.isLoadingStats).toBe(false);
  });
});

// ── SYNC_FROM_QUERY ───────────────────────────────────────────────────────────

describe('SYNC_FROM_QUERY', () => {
  it('highlights the filter whose token is the whole search query', () => {
    const s = reduce(initialFilterState, { type: 'SYNC_FROM_QUERY', query: 'tag:priority=urgent' });
    expect(s.activeFilter).toEqual(makeFilter('priority', 'urgent'));
  });

  it('highlights nothing for a query that is not exactly one filter token', () => {
    const s0: FilterState = { ...initialFilterState, activeFilter: makeFilter('priority', 'urgent') };
    for (const query of ['tag:priority=urgent invoice', 'invoice', '', null]) {
      expect(reduce(s0, { type: 'SYNC_FROM_QUERY', query }).activeFilter).toBeNull();
    }
  });
});

describe('the search query drives the highlighted filter', () => {
  beforeEach(() => {
    useEmailStore.getState().clearSearchQuery();
    useFilterStore.getState().reset();
  });

  it('follows the search text as it is set, edited and cleared', () => {
    useEmailStore.getState().setSearchQuery('tag:topic=billing');
    expect(useFilterStore.getState().activeFilter).toEqual(makeFilter('topic', 'billing'));

    useEmailStore.getState().setSearchQuery('tag:topic=billing invoice');
    expect(useFilterStore.getState().activeFilter).toBeNull();

    useEmailStore.getState().setSearchQuery('domain:vendor.example');
    expect(useFilterStore.getState().activeFilter).toEqual(makeFilter('domain', 'vendor.example'));

    useEmailStore.getState().clearSearchQuery();
    expect(useFilterStore.getState().activeFilter).toBeNull();
  });
});

// ── CLEAR_ACTIVE_FILTER ───────────────────────────────────────────────────────

describe('CLEAR_ACTIVE_FILTER', () => {
  it('sets activeFilter to null', () => {
    const s0: FilterState = {
      ...initialFilterState,
      activeFilter: makeFilter('domain', 'acme.com'),
    };
    const s = reduce(s0, { type: 'CLEAR_ACTIVE_FILTER' });
    expect(s.activeFilter).toBeNull();
  });

  it('is a no-op when already null', () => {
    const s = reduce(initialFilterState, { type: 'CLEAR_ACTIVE_FILTER' });
    expect(s.activeFilter).toBeNull();
  });
});

// ── RESET ─────────────────────────────────────────────────────────────────────

describe('RESET', () => {
  it('restores initial state', () => {
    const s0: FilterState = {
      suggestions: [makeSuggestion('domain', 'x.com')],
      prefs: [makePref('domain', 'x.com', 'pinned')],
      activeFilter: makeFilter('domain', 'x.com'),
      currentAccountId: 'acc-99',
      isLoadingStats: true,
    };
    const s = reduce(s0, { type: 'RESET' });
    expect(s).toEqual(initialFilterState);
  });
});

// ── Selectors ──────────────────────────────────────────────────────────────────

describe('selectActiveFilter', () => {
  it('returns null when nothing active', () => {
    expect(selectActiveFilter(initialFilterState)).toBeNull();
  });

  it('returns the active filter', () => {
    const filter = makeFilter('domain', 'acme.com');
    const s: FilterState = { ...initialFilterState, activeFilter: filter };
    expect(selectActiveFilter(s)).toEqual(filter);
  });
});

describe('selectIsLoadingStats', () => {
  it('false initially', () => {
    expect(selectIsLoadingStats(initialFilterState)).toBe(false);
  });

  it('true when set', () => {
    const s: FilterState = { ...initialFilterState, isLoadingStats: true };
    expect(selectIsLoadingStats(s)).toBe(true);
  });
});

describe('selectDisplayedFilters', () => {
  it('returns all suggestions when no prefs', () => {
    const suggestions = [makeSuggestion('domain', 'a.com'), makeSuggestion('sender', 'b@c.com')];
    const s: FilterState = { ...initialFilterState, suggestions };
    expect(selectDisplayedFilters(s)).toEqual(suggestions);
  });

  it('excludes removed suggestions', () => {
    const suggestions = [makeSuggestion('domain', 'a.com'), makeSuggestion('domain', 'b.com')];
    const prefs = [makePref('domain', 'a.com', 'removed')];
    const s: FilterState = { ...initialFilterState, suggestions, prefs };
    const displayed = selectDisplayedFilters(s);
    expect(displayed.map((f) => f.value)).toEqual(['b.com']);
  });

  it('puts pinned filters first', () => {
    const suggestions = [makeSuggestion('domain', 'a.com'), makeSuggestion('domain', 'b.com')];
    const prefs = [makePref('domain', 'b.com', 'pinned')];
    const s: FilterState = { ...initialFilterState, suggestions, prefs };
    const displayed = selectDisplayedFilters(s);
    expect(displayed[0].value).toBe('b.com');
    expect(displayed[1].value).toBe('a.com');
  });

  it('pinned filter not present in suggestions gets count 0', () => {
    const prefs = [makePref('domain', 'new.com', 'pinned')];
    const s: FilterState = { ...initialFilterState, suggestions: [], prefs };
    const displayed = selectDisplayedFilters(s);
    expect(displayed).toHaveLength(1);
    expect(displayed[0].value).toBe('new.com');
    expect(displayed[0].count).toBe(0);
  });

  it('empty state returns empty list', () => {
    expect(selectDisplayedFilters(initialFilterState)).toHaveLength(0);
  });

  // Sender addresses are case-insensitive identifiers: a pref saved with one
  // casing (e.g. blockSender with the header's casing) must match a suggestion
  // stored with another.
  it('hides a sender suggestion removed under a different case', () => {
    const suggestions = [makeSuggestion('sender', 'alice@ex.com')];
    const prefs = [makePref('sender', 'Alice@Ex.com', 'removed')];
    const s: FilterState = { ...initialFilterState, suggestions, prefs };
    expect(selectDisplayedFilters(s)).toHaveLength(0);
  });

  it('does not duplicate a sender pinned under a different case', () => {
    const suggestions = [makeSuggestion('sender', 'alice@ex.com', 7)];
    const prefs = [makePref('sender', 'Alice@Ex.com', 'pinned')];
    const s: FilterState = { ...initialFilterState, suggestions, prefs };
    const displayed = selectDisplayedFilters(s);
    expect(displayed).toHaveLength(1);
    expect(displayed[0].count).toBe(7);
  });

  it('keeps non-sender filter values case-sensitive', () => {
    // Tag values like company names are display strings, not addresses —
    // "Acme" and "acme" stay distinct.
    const suggestions = [makeSuggestion('company', 'acme')];
    const prefs = [makePref('company', 'Acme', 'removed')];
    const s: FilterState = { ...initialFilterState, suggestions, prefs };
    expect(selectDisplayedFilters(s).map((f) => f.value)).toEqual(['acme']);
  });
});

// ── Async store actions (mocked api) ─────────────────────────────────────────

describe('forceRefresh', () => {
  beforeEach(() => {
    useFilterStore.setState({ ...initialFilterState });
    vi.clearAllMocks();
  });

  it('clears isLoadingStats when the account switches mid-refresh', async () => {
    vi.mocked(api.refreshFilterStats).mockImplementationOnce(async () => {
      // Simulate the user switching accounts while stats compute.
      useFilterStore.setState({ currentAccountId: 'acc-B' });
      return { topDomains: [], topSenders: [] };
    });

    await useFilterStore.getState().forceRefresh('acc-A');

    expect(useFilterStore.getState().isLoadingStats).toBe(false);
  });
});

describe('refreshAfterSync', () => {
  beforeEach(() => {
    useFilterStore.setState({ ...initialFilterState });
    vi.clearAllMocks();
  });

  it('in All accounts recomputes only the account that synced', async () => {
    const { ALL_ACCOUNTS_ID } = await import('./accountStore');
    useFilterStore.setState({ currentAccountId: ALL_ACCOUNTS_ID });

    await useFilterStore.getState().refreshAfterSync('acc-2');

    expect(vi.mocked(api.refreshFilterStats).mock.calls).toEqual([['acc-2']]);
  });

  it('in All accounts reloads the merged suggestions of every account', async () => {
    const { ALL_ACCOUNTS_ID } = await import('./accountStore');
    useFilterStore.setState({ currentAccountId: ALL_ACCOUNTS_ID });
    vi.mocked(api.getSavedSuggestions).mockResolvedValueOnce([
      { filterType: 'domain', filterValue: 'merged.example', count: 3 },
    ]);

    await useFilterStore.getState().refreshAfterSync('acc-2');

    expect(vi.mocked(api.getSavedSuggestions)).toHaveBeenCalledWith(null);
    expect(useFilterStore.getState().suggestions.map((s) => s.value)).toEqual(['merged.example']);
  });

  it('for a single account refreshes that account', async () => {
    useFilterStore.setState({ currentAccountId: 'acc-A' });

    await useFilterStore.getState().refreshAfterSync('acc-A');

    expect(vi.mocked(api.refreshFilterStats).mock.calls).toEqual([['acc-A']]);
    expect(vi.mocked(api.getSavedSuggestions)).toHaveBeenCalledWith('acc-A');
  });

  it('folds syncs that finish during a refresh into one more refresh', async () => {
    const { ALL_ACCOUNTS_ID } = await import('./accountStore');
    useFilterStore.setState({ currentAccountId: ALL_ACCOUNTS_ID });
    let release!: () => void;
    vi.mocked(api.refreshFilterStats).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = () => resolve({ topDomains: [], topSenders: [] });
        }),
    );

    const store = useFilterStore.getState();
    const done = Promise.all([
      store.refreshAfterSync('acc-1'),
      store.refreshAfterSync('acc-2'),
      store.refreshAfterSync('acc-3'),
      store.refreshAfterSync('acc-2'),
    ]);
    release();
    await done;

    expect(vi.mocked(api.refreshFilterStats).mock.calls).toEqual([['acc-1'], ['acc-2'], ['acc-3']]);
    expect(vi.mocked(api.getSavedSuggestions)).toHaveBeenCalledTimes(2);
  });

  it('does nothing when no account is shown', async () => {
    await useFilterStore.getState().refreshAfterSync('acc-1');

    expect(vi.mocked(api.refreshFilterStats)).not.toHaveBeenCalled();
  });
});

describe('fetchPrefs', () => {
  beforeEach(() => {
    useFilterStore.setState({ ...initialFilterState });
    vi.clearAllMocks();
  });

  it('discards a stale response after the account switched', async () => {
    useFilterStore.setState({ currentAccountId: 'acc-A' });
    vi.mocked(api.getFilterPrefs).mockImplementationOnce(async () => {
      useFilterStore.setState({ currentAccountId: 'acc-B' });
      return [makePref('domain', 'stale.com', 'pinned')];
    });

    await useFilterStore.getState().fetchPrefs('acc-A');

    expect(useFilterStore.getState().prefs).toHaveLength(0);
  });

  it('applies the response when the account is unchanged', async () => {
    useFilterStore.setState({ currentAccountId: 'acc-A' });
    vi.mocked(api.getFilterPrefs).mockResolvedValueOnce([makePref('domain', 'fresh.com', 'pinned')]);

    await useFilterStore.getState().fetchPrefs('acc-A');

    expect(useFilterStore.getState().prefs.map((p) => p.filterValue)).toEqual(['fresh.com']);
  });
});

describe('unified (All accounts) mode', () => {
  beforeEach(() => {
    useFilterStore.setState({ ...initialFilterState });
    vi.clearAllMocks();
  });

  it('loadSaved with the sentinel id queries the API with accountId: null', async () => {
    const { ALL_ACCOUNTS_ID } = await import('./accountStore');
    await useFilterStore.getState().loadSaved(ALL_ACCOUNTS_ID);

    expect(vi.mocked(api.getSavedSuggestions)).toHaveBeenCalledWith(null);
    // The sidebar now orders classified tags with the tag board's ranking, so
    // the sentinel has to reach that call as null too.
    expect(vi.mocked(api.getTagBoardStats)).toHaveBeenCalledWith(
      null,
      'company',
      { matchList: true },
      expect.any(Number),
    );
    expect(vi.mocked(api.getTagBoardStats)).toHaveBeenCalledWith(
      null,
      'topic',
      { matchList: true },
      expect.any(Number),
    );
    // Identity tracking keeps the sentinel, so stale-response guards still work.
    expect(useFilterStore.getState().currentAccountId).toBe(ALL_ACCOUNTS_ID);
  });

  it('pinFilter with the sentinel id writes and re-reads with accountId: null', async () => {
    const { ALL_ACCOUNTS_ID } = await import('./accountStore');
    await useFilterStore.getState().pinFilter(ALL_ACCOUNTS_ID, makeFilter('domain', 'acme.com'));

    expect(vi.mocked(api.pinFilter)).toHaveBeenCalledWith(null, 'domain', 'acme.com');
    expect(vi.mocked(api.getFilterPrefs)).toHaveBeenCalledWith(null);
  });

  it('a real account id passes through unchanged', async () => {
    await useFilterStore.getState().fetchPrefs('acc-1');
    expect(vi.mocked(api.getFilterPrefs)).toHaveBeenCalledWith('acc-1');
  });
});

describe('buildTagFilters', () => {
  const st = (accountId: string, tagValue: string, count: number): TagStat => ({
    accountId,
    tagValue,
    count,
    sentShare: 0,
    readShare: 0,
    lastActivityAt: null,
    score: 0,
  });

  it('keeps the ranked order the board returned', () => {
    const out = buildTagFilters({ company: [st('a1', 'c', 3), st('a1', 'a', 1), st('a1', 'b', 2)] });
    expect(out.map((f) => f.value)).toEqual(['c', 'a', 'b']);
  });

  it('shows a value once, at its best rank, across accounts', () => {
    // The board renders one block per (account, tag); the sidebar filters the
    // whole scope, so it lists the value once.
    const out = buildTagFilters({ company: [st('a1', 'globex', 3), st('a2', 'globex', 4), st('a1', 'acme', 1)] });
    expect(out.map((f) => f.value)).toEqual(['globex', 'acme']);
  });

  it('sums the per-account counts for a merged value', () => {
    // Distinct threads per account, so the scope total is the sum.
    const out = buildTagFilters({ company: [st('a1', 'globex', 3), st('a2', 'globex', 4)] });
    expect(out[0].count).toBe(7);
  });

  it('groups the tag types in the sidebar order', () => {
    const out = buildTagFilters({
      topic: [st('a1', 'billing', 1)],
      company: [st('a1', 'globex', 1)],
      intent: [st('a1', 'request', 1)],
      priority: [st('a1', 'urgent', 1)],
    });
    expect(out.map((f) => f.type)).toEqual(['company', 'priority', 'intent', 'topic']);
  });

  it('carries the tag type onto each filter', () => {
    const out = buildTagFilters({ intent: [st('a1', 'request', 2)] });
    expect(out[0]).toEqual({ type: 'intent', value: 'request', count: 2 });
  });

  it('returns nothing when no type was ranked', () => {
    expect(buildTagFilters({})).toEqual([]);
  });

  it('skips a type whose ranking came back empty', () => {
    const out = buildTagFilters({ company: [], topic: [st('a1', 'billing', 1)] });
    expect(out.map((f) => f.value)).toEqual(['billing']);
  });
});

describe('refreshTags', () => {
  beforeEach(() => {
    useFilterStore.setState({ ...initialFilterState });
    vi.clearAllMocks();
  });

  it('reloads live ranked tags in place without running refreshFilterStats or toggling spinner', async () => {
    useFilterStore.setState({
      currentAccountId: 'acc-A',
      suggestions: [{ type: 'topic', value: 'operations', count: 5 }],
    });
    vi.mocked(api.getTagBoardStats).mockImplementation(async (_acct, tagType) =>
      tagType === 'topic'
        ? [
            {
              accountId: 'acc-A',
              tagValue: 'product',
              count: 4,
              sentShare: 0,
              readShare: 0,
              lastActivityAt: null,
              score: 1,
            },
          ]
        : [],
    );

    await useFilterStore.getState().refreshTags('acc-A');

    expect(vi.mocked(api.refreshFilterStats)).not.toHaveBeenCalled();
    expect(useFilterStore.getState().isLoadingStats).toBe(false);
    expect(useFilterStore.getState().suggestions).toEqual([{ type: 'topic', value: 'product', count: 4 }]);
  });

  it('ignores classification updates for another account when viewing a single account', async () => {
    useFilterStore.setState({ currentAccountId: 'acc-A' });

    await useFilterStore.getState().refreshTags('acc-B');

    expect(vi.mocked(api.getTagBoardStats)).not.toHaveBeenCalled();
    expect(vi.mocked(api.getSavedSuggestions)).not.toHaveBeenCalled();
  });

  it('reloads unified All accounts filters when any account finishes classifying', async () => {
    const { ALL_ACCOUNTS_ID } = await import('./accountStore');
    useFilterStore.setState({ currentAccountId: ALL_ACCOUNTS_ID });

    await useFilterStore.getState().refreshTags('acc-2');

    expect(vi.mocked(api.getSavedSuggestions)).toHaveBeenCalledWith(null);
    expect(vi.mocked(api.getTagBoardStats)).toHaveBeenCalledWith(null, 'topic', { matchList: true }, 40);
  });

  it('coalesces concurrent calls into one in-flight and one trailing reload', async () => {
    useFilterStore.setState({ currentAccountId: 'acc-A' });
    let release!: () => void;
    vi.mocked(api.getSavedSuggestions).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = () => resolve([]);
        }),
    );

    const store = useFilterStore.getState();
    const done = Promise.all([store.refreshTags('acc-A'), store.refreshTags('acc-A'), store.refreshTags('acc-A')]);
    release();
    await done;

    expect(vi.mocked(api.getSavedSuggestions)).toHaveBeenCalledTimes(2);
  });

  it('refreshes sidebar filters when emailStore bumps filterStatsRevision', async () => {
    useFilterStore.setState({ currentAccountId: 'acc-A' });
    useEmailStore.getState().bumpFilterStats();
    await new Promise((r) => setTimeout(r, 0));

    expect(vi.mocked(api.getSavedSuggestions)).toHaveBeenCalledWith('acc-A');
    expect(vi.mocked(api.getTagBoardStats)).toHaveBeenCalledWith('acc-A', 'intent', { matchList: true }, 40);
  });

  it('logs a failed refresh after an email mutation instead of dropping it', async () => {
    useFilterStore.setState({ currentAccountId: 'acc-A' });
    useLogStore.getState().clear();
    vi.mocked(api.getSavedSuggestions).mockRejectedValueOnce(new Error('db locked'));

    useEmailStore.getState().bumpFilterStats();
    await new Promise((r) => setTimeout(r, 0));

    const errors = useLogStore.getState().entries.filter((e) => e.level === 'error');
    expect(errors.map((e) => e.message)).toEqual([expect.stringContaining('db locked')]);
  });
});
