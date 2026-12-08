import { listen } from '@tauri-apps/api/event';
import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { getDashboardStats, getQueueState, getStorageStats } from '@/lib/api';
import { errorText } from '@/lib/errors';
import type { Account, AccountDashboard, AllQueuesState, StorageStats } from '@/types';
import { AccountPanel } from './AccountPanel';
import { QueuePanel } from './QueuePanel';
import { StorageCard } from './StorageCard';

const DASHBOARD_POLL_MS = 5_000;
const QUEUE_POLL_MS = 1_500;
const APP_LOG_THROTTLE_MS = 1_000;

interface DashboardProps {
  accounts: Account[];
  onOpenAccountSettings: (accountId: string) => void;
}

export function Dashboard({ accounts, onOpenAccountSettings }: DashboardProps) {
  const { t } = useTranslation(['dashboard']);
  const [stats, setStats] = useState<AccountDashboard[] | null>(null);
  const [queues, setQueues] = useState<AllQueuesState | null>(null);
  const [storage, setStorage] = useState<StorageStats | null>(null);
  const [storageErr, setStorageErr] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const statsInFlightRef = useRef(false);

  const refreshStats = useCallback(async () => {
    if (statsInFlightRef.current) return;
    statsInFlightRef.current = true;
    try {
      const s = await getDashboardStats();
      setStats(s);
      setErr(null);
    } catch (e) {
      setErr(errorText(e));
    } finally {
      statsInFlightRef.current = false;
    }
  }, []);

  const refreshQueues = useCallback(async () => {
    try {
      const q = await getQueueState();
      setQueues(q);
    } catch {
      // queue state errors are not fatal — leave the previous snapshot
    }
  }, []);

  // Initial load. Storage stats are computed once on mount: they walk
  // the filesystem (cheap) but the result rarely changes during a single
  // dashboard session, so polling would just spam disk reads.
  useEffect(() => {
    void refreshStats();
    void refreshQueues();
    getStorageStats()
      .then((s) => {
        setStorage(s);
        setStorageErr(null);
      })
      .catch((e) => setStorageErr(errorText(e)));
  }, [refreshStats, refreshQueues]);

  // Polling
  useEffect(() => {
    const statsT = setInterval(() => {
      void refreshStats();
    }, DASHBOARD_POLL_MS);
    const queueT = setInterval(() => {
      void refreshQueues();
    }, QUEUE_POLL_MS);
    return () => {
      clearInterval(statsT);
      clearInterval(queueT);
    };
  }, [refreshStats, refreshQueues]);

  // Re-fetch when an app-log event fires (sync done, embeddings done, etc.),
  // throttled so a burst of log lines during sync/classification does not
  // trigger an IPC + SQLite storm.
  useEffect(() => {
    let disposed = false;
    let unlistenFn: (() => void) | null = null;
    let lastTriggered = 0;
    let trailingTimer: ReturnType<typeof setTimeout> | null = null;

    const scheduleRefresh = () => {
      if (disposed) return;
      const now = Date.now();
      const elapsed = now - lastTriggered;
      if (elapsed >= APP_LOG_THROTTLE_MS) {
        lastTriggered = now;
        void refreshStats();
        return;
      }
      if (trailingTimer === null) {
        trailingTimer = setTimeout(() => {
          trailingTimer = null;
          if (disposed) return;
          lastTriggered = Date.now();
          void refreshStats();
        }, APP_LOG_THROTTLE_MS - elapsed);
      }
    };

    listen('app-log', scheduleRefresh)
      .then((u) => {
        if (disposed) {
          u();
        } else {
          unlistenFn = u;
        }
      })
      .catch(() => undefined);

    return () => {
      disposed = true;
      if (trailingTimer !== null) {
        clearTimeout(trailingTimer);
        trailingTimer = null;
      }
      unlistenFn?.();
    };
  }, [refreshStats]);

  return (
    <div className="flex-1 overflow-auto bg-gray-50 text-gray-800 p-6">
      <div className="max-w-6xl mx-auto space-y-6">
        <header>
          <h1 className="text-2xl font-semibold text-gray-900">{t('dashboard:title')}</h1>
          <p className="text-sm text-gray-500">{t('dashboard:subtitle', { seconds: DASHBOARD_POLL_MS / 1000 })}</p>
        </header>

        {err && (
          <div className="border border-red-200 bg-red-50 text-red-700 text-sm rounded p-3">
            {t('dashboard:loadError', { error: err })}
          </div>
        )}

        <section>
          <h2 className="text-sm font-semibold text-gray-700 mb-2 uppercase tracking-wider">
            {t('dashboard:queues.title')}
          </h2>
          {queues ? (
            <QueuePanel state={queues} accounts={accounts} />
          ) : (
            <div className="text-xs text-gray-500 italic">{t('dashboard:queues.loading')}</div>
          )}
        </section>

        <section>
          <h2 className="text-sm font-semibold text-gray-700 mb-2 uppercase tracking-wider">
            {t('dashboard:storage.title')}
          </h2>
          <StorageCard stats={storage} error={storageErr} />
        </section>

        <section>
          <h2 className="text-sm font-semibold text-gray-700 mb-2 uppercase tracking-wider">
            {t('dashboard:accounts.title')}
          </h2>
          {stats === null ? (
            <div className="text-xs text-gray-500 italic">{t('dashboard:loading')}</div>
          ) : stats.length === 0 ? (
            <div className="text-xs text-gray-500 italic">{t('dashboard:noAccounts')}</div>
          ) : (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
              {stats.map((s) => (
                <AccountPanel
                  key={s.account.id}
                  data={s}
                  onRefreshed={refreshStats}
                  onOpenSettings={() => onOpenAccountSettings(s.account.id)}
                />
              ))}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
