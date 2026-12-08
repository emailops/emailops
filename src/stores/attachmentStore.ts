import { create } from 'zustand';
import * as api from '@/lib/api';
import { sameTag } from '@/lib/attachmentTags';
import { errorText } from '@/lib/errors';
import type { Attachment, AttachmentRule, AttachmentRuleSuggestion } from '@/types';
import { toQueryAccountId } from './accountStore';

const PAGE_SIZE = 50;

/** Progress of applying one rule to existing mail. */
export interface RuleApplyState {
  processed: number;
  total: number;
  /** New attachments collected by this run. */
  saved: number;
  /** Every attachment the rule holds once the run is done (new + earlier). */
  collected?: number;
  status: 'running' | 'done' | 'failed';
  /** Which run this is: a newer apply of the rule supersedes an older one. */
  runId: string;
}

export interface RuleApplyProgress {
  ruleId: string;
  runId: string;
  processed: number;
  total: number;
  saved: number;
}

interface AttachmentStore {
  // Rules of the account in `rulesAccountId`, or of every enabled account when
  // it is ALL_ACCOUNTS_ID ("All accounts"). Each rule carries its account.
  rules: AttachmentRule[];
  rulesAccountId: string | null;
  isLoadingRules: boolean;

  // Candidate rules mined from recurring document attachments, for the
  // account in `suggestionsAccountId` (ALL_ACCOUNTS_ID: every enabled one).
  suggestions: AttachmentRuleSuggestion[];
  suggestionsAccountId: string | null;
  /** A re-mine is running (the modal says it is looking). */
  suggestionsLoading: boolean;
  /** Dismissed suggestions of that account, most recent first, for undo. */
  dismissedSuggestions: AttachmentRuleSuggestion[];

  // Rule applies to existing mail, per rule id. Kept here, not in the rules
  // modal, so a scan still shows its progress after the modal is reopened.
  ruleApplies: Record<string, RuleApplyState>;

  // Attachments list
  attachments: Attachment[];
  selectedAttachment: Attachment | null;
  checkedIds: Set<string>;
  isLoading: boolean;
  isLoadingMore: boolean;
  hasMore: boolean;
  totalCount: number;
  /** What the list shows: the account sent to the backend (null = all enabled) and the tag. */
  listQuery: { accountId: string | null; tag: string | null } | null;
  /** Scope key + tag of the list shown; a fetch with the same key is a refresh. */
  listKey: string | null;
  /** Loading the list (or every id for "select all") failed; shown in the list with Retry. */
  listError: string | null;
  /** "Select all" is fetching every id of the filter. */
  isSelectingAll: boolean;

  // Filters
  selectedTag: string | null;
  availableTags: string[];

  // Rules and suggestions error
  error: string | null;

  // Race condition prevention
  currentFetchId: number;

  // Rule actions
  // Rule and suggestion loads take an account id or ALL_ACCOUNTS_ID; the
  // actions on one rule or suggestion take its own account.
  fetchRules: (accountId: string) => Promise<void>;
  createRule: (
    accountId: string,
    name: string,
    senderEmailPattern: string | null,
    subjectPattern: string | null,
    filenamePattern: string | null,
    tags: string[],
    keepLatestPerThread: boolean,
  ) => Promise<AttachmentRule>;
  updateRule: (
    accountId: string,
    ruleId: string,
    name: string,
    senderEmailPattern: string | null,
    subjectPattern: string | null,
    filenamePattern: string | null,
    tags: string[],
    enabled: boolean,
    keepLatestPerThread: boolean,
  ) => Promise<AttachmentRule>;
  deleteRule: (ruleId: string, accountId: string) => Promise<void>;

  // Suggestion actions
  fetchSuggestions: (accountId: string) => Promise<void>;
  refreshSuggestions: (accountId: string) => Promise<void>;
  dismissSuggestion: (accountId: string, suggestionId: string) => Promise<void>;
  acceptSuggestion: (accountId: string, suggestionId: string) => Promise<void>;
  fetchDismissedSuggestions: (accountId: string) => Promise<void>;
  restoreSuggestion: (accountId: string, suggestionId: string) => Promise<void>;

  // Rule apply actions. `beginRuleApply` returns the run id the other
  // actions take, so a superseded run can never overwrite the newer one.
  beginRuleApply: (ruleId: string) => string;
  reportRuleApplyProgress: (progress: RuleApplyProgress) => void;
  finishRuleApply: (ruleId: string, runId: string, saved: number, collected: number | undefined) => void;
  failRuleApply: (ruleId: string, runId: string) => void;
  dropRuleApply: (ruleId: string, runId: string) => void;

  // Attachment actions. `accountId` null = every enabled account; `scopeKey`
  // names the scope (which accounts), so enabling one starts a new list.
  fetchAttachments: (accountId: string | null, tag: string | null, scopeKey: string) => Promise<void>;
  /** Rejects on failure; the rows already loaded stay. */
  loadMoreAttachments: () => Promise<void>;
  selectAttachment: (attachment: Attachment | null) => void;
  toggleChecked: (id: string) => void;
  /** Clears the selection when everything is checked, else checks every id of the filter. */
  toggleSelectAll: () => Promise<void>;
  clearChecked: () => void;

  // Tag actions
  setSelectedTag: (tag: string | null) => void;
  /** Rejects on failure. */
  fetchTags: (accountId: string | null) => Promise<void>;

  // Utility
  clearError: () => void;
  reset: () => void;
}

/** Every attachment of the filter is checked. Counts only, so an id that left the list still counts. */
export const isAllChecked = (checkedIds: Set<string>, totalCount: number): boolean =>
  totalCount > 0 && checkedIds.size >= totalCount;

const listKeyOf = (scopeKey: string, tag: string | null) => `${scopeKey}|${tag ?? ''}`;

/** Pending suggestion count, shown as a badge next to the rules entry points. */
export const selectSuggestionCount = (state: Pick<AttachmentStore, 'suggestions'>): number => state.suggestions.length;

const withoutSuggestion = (suggestions: AttachmentRuleSuggestion[], id: string) =>
  suggestions.filter((s) => s.id !== id);

// Monotonic id of the latest suggestion load, so a slow response for an
// account the user already switched away from never overwrites the list.
let suggestionsLoadId = 0;

// Same guard for the rules list.
let rulesLoadId = 0;

// Monotonic id for tag fetches so stale account responses never overwrite newer tags.
let tagsFetchSeq = 0;

// Suggestions the user accepted or dismissed in this session. A load that was
// already in flight when they did must not bring them back.
const resolvedSuggestionIds = new Set<string>();

let ruleApplyRunCounter = 0;

async function loadSuggestions(
  set: (partial: Partial<AttachmentStore>) => void,
  get: () => AttachmentStore,
  accountId: string,
  load: (accountId: string | null) => Promise<AttachmentRuleSuggestion[]>,
) {
  const loadId = ++suggestionsLoadId;
  // Another account's suggestions must not linger (badge, Review) while
  // this one loads — or after its load fails.
  if (get().suggestionsAccountId !== accountId) {
    set({ suggestions: [], dismissedSuggestions: [], suggestionsAccountId: accountId });
  }
  set({ suggestionsLoading: true });
  try {
    const suggestions = await load(toQueryAccountId(accountId));
    if (loadId === suggestionsLoadId) {
      set({
        suggestions: suggestions.filter((s) => !resolvedSuggestionIds.has(s.id)),
        suggestionsAccountId: accountId,
      });
    }
  } catch (error) {
    if (loadId === suggestionsLoadId) set({ error: errorText(error) });
    throw error;
  } finally {
    if (loadId === suggestionsLoadId) set({ suggestionsLoading: false });
  }
}

async function resolveSuggestion(
  set: (partial: Partial<AttachmentStore> | ((state: AttachmentStore) => Partial<AttachmentStore>)) => void,
  suggestionId: string,
  resolve: () => Promise<void>,
) {
  try {
    await resolve();
  } catch (error) {
    set({ error: errorText(error) });
    throw error;
  }
  resolvedSuggestionIds.add(suggestionId);
  set((state) => ({ suggestions: withoutSuggestion(state.suggestions, suggestionId) }));
}

/** Apply `update` to the rule's apply state only while `runId` is its current run. */
function forRun(
  applies: Record<string, RuleApplyState>,
  ruleId: string,
  runId: string,
  update: (current: RuleApplyState) => RuleApplyState | null,
): Record<string, RuleApplyState> {
  const current = applies[ruleId];
  if (current?.runId !== runId) return applies;
  const next = update(current);
  if (next) return { ...applies, [ruleId]: next };
  const { [ruleId]: _dropped, ...rest } = applies;
  return rest;
}

export const useAttachmentStore = create<AttachmentStore>((set, get) => ({
  rules: [],
  rulesAccountId: null,
  isLoadingRules: false,
  suggestions: [],
  suggestionsAccountId: null,
  suggestionsLoading: false,
  dismissedSuggestions: [],
  ruleApplies: {},
  attachments: [],
  selectedAttachment: null,
  checkedIds: new Set<string>(),
  isLoading: false,
  isLoadingMore: false,
  hasMore: false,
  totalCount: 0,
  listQuery: null,
  listKey: null,
  listError: null,
  isSelectingAll: false,
  selectedTag: null,
  availableTags: [],
  error: null,
  currentFetchId: 0,

  fetchRules: async (accountId) => {
    const loadId = ++rulesLoadId;
    // Another account's rules must not show (or be edited) while these load.
    if (get().rulesAccountId !== accountId) set({ rules: [], rulesAccountId: accountId });
    set({ isLoadingRules: true });
    try {
      const rules = await api.listAttachmentRules(toQueryAccountId(accountId));
      if (loadId === rulesLoadId) set({ rules });
    } catch (error) {
      if (loadId === rulesLoadId) set({ error: errorText(error) });
    } finally {
      if (loadId === rulesLoadId) set({ isLoadingRules: false });
    }
  },

  createRule: async (
    accountId,
    name,
    senderEmailPattern,
    subjectPattern,
    filenamePattern,
    tags,
    keepLatestPerThread,
  ) => {
    const rule = await api.createAttachmentRule(
      accountId,
      name,
      senderEmailPattern,
      subjectPattern,
      filenamePattern,
      tags,
      keepLatestPerThread,
    );
    set((state) => ({ rules: [rule, ...state.rules] }));
    return rule;
  },

  updateRule: async (
    accountId,
    ruleId,
    name,
    senderEmailPattern,
    subjectPattern,
    filenamePattern,
    tags,
    enabled,
    keepLatestPerThread,
  ) => {
    const rule = await api.updateAttachmentRule(
      accountId,
      ruleId,
      name,
      senderEmailPattern,
      subjectPattern,
      filenamePattern,
      tags,
      enabled,
      keepLatestPerThread,
    );
    set((state) => ({
      rules: state.rules.map((r) => (r.id === ruleId ? rule : r)),
    }));
    return rule;
  },

  deleteRule: async (ruleId, accountId) => {
    await api.deleteAttachmentRule(ruleId, accountId);
    set((state) => ({
      rules: state.rules.filter((r) => r.id !== ruleId),
    }));
  },

  fetchSuggestions: (accountId) => loadSuggestions(set, get, accountId, api.listAttachmentRuleSuggestions),

  refreshSuggestions: (accountId) => loadSuggestions(set, get, accountId, api.refreshAttachmentRuleSuggestions),

  dismissSuggestion: async (accountId, suggestionId) => {
    const dismissed = get().suggestions.find((s) => s.id === suggestionId);
    await resolveSuggestion(set, suggestionId, () => api.dismissAttachmentRuleSuggestion(accountId, suggestionId));
    if (dismissed) {
      set((state) => ({
        dismissedSuggestions: [
          { ...dismissed, status: 'dismissed' },
          ...withoutSuggestion(state.dismissedSuggestions, suggestionId),
        ],
      }));
    }
  },

  fetchDismissedSuggestions: async (accountId) => {
    try {
      const dismissed = await api.listDismissedAttachmentRuleSuggestions(toQueryAccountId(accountId));
      if (get().suggestionsAccountId === accountId || get().suggestionsAccountId === null) {
        set({ dismissedSuggestions: dismissed });
      }
    } catch (error) {
      set({ error: errorText(error) });
      throw error;
    }
  },

  restoreSuggestion: async (accountId, suggestionId) => {
    let pending: AttachmentRuleSuggestion[];
    try {
      pending = await api.restoreAttachmentRuleSuggestion(accountId, suggestionId);
    } catch (error) {
      set({ error: errorText(error) });
      throw error;
    }
    resolvedSuggestionIds.delete(suggestionId);
    // The restore re-mined `accountId`: its list is newer than any load in
    // flight. In "All accounts" the other accounts' suggestions stay.
    suggestionsLoadId++;
    set((state) => ({
      suggestions: [
        ...state.suggestions.filter((s) => s.accountId !== accountId),
        ...pending.filter((s) => !resolvedSuggestionIds.has(s.id)),
      ],
      suggestionsAccountId: state.suggestionsAccountId ?? accountId,
      suggestionsLoading: false,
      dismissedSuggestions: withoutSuggestion(state.dismissedSuggestions, suggestionId),
    }));
  },

  acceptSuggestion: (accountId, suggestionId) =>
    resolveSuggestion(set, suggestionId, () => api.acceptAttachmentRuleSuggestion(accountId, suggestionId)),

  beginRuleApply: (ruleId) => {
    const runId = `${Date.now()}-${++ruleApplyRunCounter}`;
    set((state) => ({
      ruleApplies: { ...state.ruleApplies, [ruleId]: { processed: 0, total: 0, saved: 0, status: 'running', runId } },
    }));
    return runId;
  },

  reportRuleApplyProgress: ({ ruleId, runId, processed, total, saved }) =>
    set((state) => {
      const current = state.ruleApplies[ruleId];
      if (current?.status !== 'running' || current.runId !== runId) return {};
      return { ruleApplies: { ...state.ruleApplies, [ruleId]: { ...current, processed, total, saved } } };
    }),

  finishRuleApply: (ruleId, runId, saved, collected) =>
    set((state) => ({
      ruleApplies: forRun(state.ruleApplies, ruleId, runId, (c) => ({ ...c, saved, collected, status: 'done' })),
    })),

  failRuleApply: (ruleId, runId) =>
    set((state) => ({
      ruleApplies: forRun(state.ruleApplies, ruleId, runId, (c) => ({ ...c, status: 'failed' })),
    })),

  dropRuleApply: (ruleId, runId) =>
    set((state) => ({ ruleApplies: forRun(state.ruleApplies, ruleId, runId, () => null) })),

  fetchAttachments: async (accountId, tag, scopeKey) => {
    const key = listKeyOf(scopeKey, tag);
    const fetchId = get().currentFetchId + 1;
    const isRefresh = get().listKey === key;
    // A background refresh keeps the rows, the selection and the viewer until
    // the new rows arrive, and reloads every row already scrolled in.
    const limit = isRefresh ? Math.max(PAGE_SIZE, get().attachments.length) : PAGE_SIZE;
    if (isRefresh) {
      set({ currentFetchId: fetchId });
    } else {
      set({
        currentFetchId: fetchId,
        listKey: key,
        listQuery: { accountId, tag },
        isLoading: true,
        isLoadingMore: false,
        isSelectingAll: false,
        attachments: [],
        selectedAttachment: null,
        checkedIds: new Set(),
        totalCount: 0,
        hasMore: false,
      });
    }

    try {
      const [attachments, totalCount] = await Promise.all([
        api.getAttachments(accountId, tag, limit, 0),
        api.countAttachments(accountId, tag),
      ]);

      if (get().currentFetchId === fetchId) {
        set({
          attachments,
          totalCount,
          hasMore: attachments.length === limit && attachments.length < totalCount,
          isLoading: false,
          listError: null,
        });
      }
    } catch (error) {
      if (get().currentFetchId === fetchId) {
        set({ listError: errorText(error), isLoading: false });
      }
    }
  },

  loadMoreAttachments: async () => {
    const { attachments, hasMore, isLoadingMore, listQuery, currentFetchId } = get();
    if (!hasMore || isLoadingMore || !listQuery) return;

    set({ isLoadingMore: true });
    try {
      const more = await api.getAttachments(listQuery.accountId, listQuery.tag, PAGE_SIZE, attachments.length);
      if (get().currentFetchId !== currentFetchId) return;
      set((state) => {
        // A row that arrived since the first page shifts the rest down one:
        // its neighbour comes back on this page.
        const loaded = new Set(state.attachments.map((a) => a.id));
        const next = [...state.attachments, ...more.filter((a) => !loaded.has(a.id))];
        return { attachments: next, hasMore: more.length === PAGE_SIZE && next.length < state.totalCount };
      });
    } finally {
      if (get().currentFetchId === currentFetchId) {
        set({ isLoadingMore: false });
      }
    }
  },

  selectAttachment: (attachment) => set({ selectedAttachment: attachment }),

  toggleChecked: (id) =>
    set((state) => {
      const next = new Set(state.checkedIds);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return { checkedIds: next };
    }),

  toggleSelectAll: async () => {
    const { checkedIds, totalCount, listKey, listQuery, isSelectingAll } = get();
    if (isAllChecked(checkedIds, totalCount)) {
      set({ checkedIds: new Set() });
      return;
    }
    if (!listQuery || isSelectingAll) return;

    set({ isSelectingAll: true });
    try {
      const ids = await api.listAttachmentIds(listQuery.accountId, listQuery.tag);
      // A refresh of the same list may land meanwhile; only a new list drops the ids.
      if (get().listKey === listKey) set({ checkedIds: new Set(ids) });
    } catch (error) {
      if (get().listKey === listKey) set({ listError: errorText(error) });
    } finally {
      if (get().listKey === listKey) {
        set({ isSelectingAll: false });
      }
    }
  },

  clearChecked: () => set({ checkedIds: new Set() }),

  setSelectedTag: (tag) => set({ selectedTag: tag }),

  fetchTags: async (accountId) => {
    const seq = ++tagsFetchSeq;
    const tags = await api.getAttachmentTags(accountId);
    if (seq !== tagsFetchSeq) return;
    // A tag picked on another account, or whose last attachment went with a
    // deleted rule, would keep filtering the list to nothing with no chip lit
    // to show why: fall back to "All". The same tag spelled differently in
    // the new scope stays selected, under the spelling its chip shows.
    set((state) => ({
      availableTags: tags,
      selectedTag: state.selectedTag === null ? null : (tags.find((t) => sameTag(t, state.selectedTag ?? '')) ?? null),
    }));
  },

  clearError: () => set({ error: null }),

  reset: () =>
    set({
      attachments: [],
      selectedAttachment: null,
      checkedIds: new Set(),
      isLoading: false,
      isLoadingMore: false,
      hasMore: false,
      totalCount: 0,
      listQuery: null,
      listKey: null,
      listError: null,
      isSelectingAll: false,
      error: null,
    }),
}));
