import { useCallback, useEffect, useMemo } from 'react';
import type { MailboxView } from '@/lib/api';
import type { InboxQueryFilter } from '@/lib/inboxCategories';
import { selectHasMore, selectIsLoadingMore } from '@/lib/listPaging';
import { toQueryAccountId, useAccountStore } from '@/stores/accountStore';
import { useEmailStore } from '@/stores/emailStore';
import { useFilterStore } from '@/stores/filterStore';
import type { EmailCategory } from '@/types';

export function useEmails(
  selectedCategories: EmailCategory[] = [],
  mailbox: MailboxView = 'inbox',
  inboxFilter: InboxQueryFilter | null = null,
  ready: boolean = true,
) {
  const {
    emails,
    isLoading,
    paging,
    isLoadingThread,
    totalCount,
    error,
    searchQuery,
    fetchEmails,
    loadMoreEmails,
    retryList,
    selectedEmail,
    threadEmails,
    selectEmail,
    clearError,
    reset,
  } = useEmailStore();
  const { activeAccountId } = useAccountStore();
  const activeFilter = useFilterStore((s) => s.activeFilter);
  const unreadOnly = useEmailStore((s) => s.unreadOnly);
  const listSort = useEmailStore((s) => s.listSort);
  // The truthy gate below keeps its "no accounts" meaning — the All-accounts
  // sentinel is truthy. Queries receive the translated id (null = unified).
  const queryAccountId = toQueryAccountId(activeAccountId);

  // Value-stable key so object identity changes in the parent don't trigger redundant refetches.
  const inboxFilterKey = useMemo(() => JSON.stringify(inboxFilter ?? null), [inboxFilter]);
  const stableInboxFilter: InboxQueryFilter | null = useMemo(() => JSON.parse(inboxFilterKey), [inboxFilterKey]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: searchQuery, unreadOnly and listSort are deliberate refetch triggers (fetchEmails reads them from the store)
  useEffect(() => {
    if (activeAccountId) {
      if (!ready) return;
      fetchEmails(queryAccountId, activeFilter, selectedCategories, false, mailbox, stableInboxFilter);
    } else {
      // No account selected — either startup before accounts load (list is
      // already empty, a no-op) or the last remaining account was just
      // deleted (activeAccountId dropped to null). Without this, the
      // previously active account's emails stayed in the store forever.
      reset();
    }
  }, [
    activeAccountId,
    queryAccountId,
    activeFilter,
    searchQuery,
    unreadOnly,
    listSort,
    fetchEmails,
    selectedCategories,
    mailbox,
    stableInboxFilter,
    ready,
    reset,
  ]);

  const loadMore = useCallback(() => {
    if (activeAccountId) {
      loadMoreEmails(queryAccountId, activeFilter, selectedCategories, mailbox, stableInboxFilter);
    }
  }, [activeAccountId, queryAccountId, activeFilter, loadMoreEmails, selectedCategories, mailbox, stableInboxFilter]);

  const retry = useCallback(() => {
    if (activeAccountId) void retryList(queryAccountId, mailbox);
  }, [activeAccountId, queryAccountId, retryList, mailbox]);

  const refetch = useCallback(() => {
    if (!activeAccountId) {
      return;
    }
    fetchEmails(queryAccountId, activeFilter, selectedCategories, false, mailbox, stableInboxFilter);
  }, [activeAccountId, queryAccountId, activeFilter, fetchEmails, selectedCategories, mailbox, stableInboxFilter]);

  /** Refresh emails in the background without showing a loading state or clearing the list.
   *  Use this after background syncs so the UI update is transparent to the user. */
  const silentRefetch = useCallback(() => {
    if (!activeAccountId) {
      return;
    }
    fetchEmails(queryAccountId, activeFilter, selectedCategories, true, mailbox, stableInboxFilter);
  }, [activeAccountId, queryAccountId, activeFilter, fetchEmails, selectedCategories, mailbox, stableInboxFilter]);

  return {
    emails,
    isLoading,
    isLoadingMore: selectIsLoadingMore(paging),
    isLoadingThread,
    hasMore: selectHasMore(paging),
    totalCount,
    error,
    selectedEmail,
    threadEmails,
    selectEmail,
    loadMore,
    retry,
    searchQuery,
    clearError,
    reset,
    refetch,
    silentRefetch,
  };
}
