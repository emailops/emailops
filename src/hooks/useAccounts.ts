import { listen } from '@tauri-apps/api/event';
import { useEffect } from 'react';
import { useShallow } from 'zustand/react/shallow';
import {
  isUnifiedMode,
  type SyncProgress,
  selectEffectiveAccountId,
  selectIsSyncing,
  toQueryAccountId,
  useAccountStore,
} from '@/stores/accountStore';
import { useLogStore } from '@/stores/logStore';

export function useAccounts() {
  const {
    accounts,
    activeAccountId,
    isLoading,
    syncingAccountIds,
    syncProgress,
    error,
    errorAccountId,
    failedAdd,
    setActiveAccount,
    fetchAccounts,
    addAccount,
    registerImapAccount,
    removeAccount,
    reauthenticateAccount,
    syncAccount,
    syncAllAccounts,
    setSyncProgress,
    moveAccountUp,
    moveAccountDown,
    setAccountEnabled,
    updateAccountSyncFrom,
    clearError,
  } = useAccountStore(
    useShallow((s) => ({
      accounts: s.accounts,
      activeAccountId: s.activeAccountId,
      isLoading: s.isLoading,
      syncingAccountIds: s.syncingAccountIds,
      syncProgress: s.syncProgress,
      error: s.error,
      errorAccountId: s.errorAccountId,
      failedAdd: s.failedAdd,
      setActiveAccount: s.setActiveAccount,
      fetchAccounts: s.fetchAccounts,
      addAccount: s.addAccount,
      registerImapAccount: s.registerImapAccount,
      removeAccount: s.removeAccount,
      reauthenticateAccount: s.reauthenticateAccount,
      syncAccount: s.syncAccount,
      syncAllAccounts: s.syncAllAccounts,
      setSyncProgress: s.setSyncProgress,
      moveAccountUp: s.moveAccountUp,
      moveAccountDown: s.moveAccountDown,
      setAccountEnabled: s.setAccountEnabled,
      updateAccountSyncFrom: s.updateAccountSyncFrom,
      clearError: s.clearError,
    })),
  );
  const addLog = useLogStore((s) => s.addLog);

  useEffect(() => {
    fetchAccounts();
  }, [fetchAccounts]);

  // Listen for sync progress events from the backend.
  //
  // Mirror progress events into the output panel, prefixing messages with
  // `[account@email]` so users with multiple accounts can tell which sync
  // each line belongs to. Account email is resolved from the current
  // accounts list at emit time.
  useEffect(() => {
    let disposed = false;
    let unlistenFn: (() => void) | null = null;

    listen<SyncProgress>('sync-progress', (event) => {
      setSyncProgress(event.payload);

      const { accountId, status, message } = event.payload;
      const accountEmail = useAccountStore.getState().accounts.find((a) => a.id === accountId)?.email;
      const prefixed = accountEmail ? `[${accountEmail}] ${message}` : message;
      // `complete` is intentionally not logged: an idle sync should stay quiet
      // (no "Inbox up to date" line), and a real sync's "Synced N new emails"
      // completion is already logged by the backend. Logging it here too would
      // duplicate that line in the output panel.
      if (status === 'error') {
        addLog('error', 'sync', prefixed);
      } else if (status === 'fetching') {
        addLog('info', 'sync', prefixed);
      }
    })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlistenFn = fn;
        }
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      unlistenFn?.();
    };
  }, [setSyncProgress, addLog]);

  return {
    accounts,
    activeAccountId,
    activeAccount: accounts.find((a) => a.id === activeAccountId) ?? null,
    /** True when the "All accounts" pseudo-entry is selected. */
    isUnified: isUnifiedMode(activeAccountId),
    /** Account id for backend queries: null in unified mode (= all enabled). */
    queryAccountId: toQueryAccountId(activeAccountId),
    /** Concrete account for surfaces that need exactly one (compose, chat…). */
    effectiveAccountId: selectEffectiveAccountId(accounts, activeAccountId),
    isLoading,
    /**
     * Is the mailbox currently on screen syncing? Scoped to `activeAccountId`
     * (any account in unified mode) rather than "is anything syncing anywhere",
     * so one account's multi-hour backfill can't disable another account's
     * refresh button or paint a spinner over its empty inbox.
     */
    isSyncing: selectIsSyncing(syncingAccountIds, activeAccountId),
    /** Every account with a sync enqueued or in flight, for per-account badges. */
    syncingAccountIds,
    syncProgress,
    error,
    errorAccountId,
    failedAdd,
    setActiveAccount,
    addAccount,
    registerImapAccount,
    removeAccount,
    reauthenticateAccount,
    syncAccount,
    syncAllAccounts,
    moveAccountUp,
    moveAccountDown,
    setAccountEnabled,
    updateAccountSyncFrom,
    clearError,
    refetch: fetchAccounts,
  };
}
