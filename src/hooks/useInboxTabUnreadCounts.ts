import { useEffect, useMemo, useRef, useState } from 'react';
import * as api from '@/lib/api';
import { buildInboxTabCountQueries } from '@/lib/inboxCategories';
import type { EmailCategory, InboxTabCountQuery, VirtualCategory } from '@/types';

const ACTIVITY_DEBOUNCE_MS = 350;

export interface UseInboxTabUnreadCountsOptions {
  /** Backend account id (`null` = All accounts). */
  accountId: string | null;
  /** False when no account exists yet; clears counts immediately. */
  hasAccount: boolean;
  isUnified: boolean;
  visibleProviderKeys: readonly EmailCategory[];
  scopedVirtualCategories: readonly VirtualCategory[];
  /** True when the Inbox view is active and tabs have finished initializing. */
  enabled: boolean;
  /** Lightweight fingerprint of visible rows (id + read state) so marking read/unread,
   *  archiving, deleting, snoozing, or sync refreshes trigger a debounced recount. */
  activityKey: string;
  /** Monotonic bump for background events (e.g. classification batch finished). */
  refreshNonce: number;
}

/**
 * Fetch capped (`99+` -> `100`) unread thread counts per visible inbox tab.
 *
 * - Structural changes (account switch, virtual category list change) fetch immediately.
 * - Rapid activity changes (mark read, archive, sync batches, classification) debounce
 *   by 350ms so bursts coalesce into a single background SQLite query.
 * - Stale responses are dropped via a monotonic request id.
 */
export function useInboxTabUnreadCounts({
  accountId,
  hasAccount,
  isUnified,
  visibleProviderKeys,
  scopedVirtualCategories,
  enabled,
  activityKey,
  refreshNonce,
}: UseInboxTabUnreadCountsOptions): Record<string, number> {
  const [counts, setCounts] = useState<Record<string, number>>({});
  const reqIdRef = useRef(0);
  const lastStructureKeyRef = useRef<string | null>(null);

  const tabsKey = useMemo(() => {
    const queries = buildInboxTabCountQueries(visibleProviderKeys, scopedVirtualCategories, isUnified);
    return JSON.stringify(queries);
  }, [visibleProviderKeys, scopedVirtualCategories, isUnified]);

  const stableTabs: InboxTabCountQuery[] = useMemo(() => JSON.parse(tabsKey), [tabsKey]);
  const structureKey = `${accountId ?? '__all__'}|${tabsKey}`;

  // biome-ignore lint/correctness/useExhaustiveDependencies: activityKey and refreshNonce are deliberate debounced recount triggers
  useEffect(() => {
    if (!hasAccount || stableTabs.length === 0) {
      lastStructureKeyRef.current = null;
      setCounts({});
      return;
    }
    if (!enabled) return;

    const structureChanged = lastStructureKeyRef.current !== structureKey;
    lastStructureKeyRef.current = structureKey;

    const run = () => {
      const reqId = reqIdRef.current + 1;
      reqIdRef.current = reqId;
      api
        .getInboxTabUnreadCounts(accountId, stableTabs)
        .then((result) => {
          if (reqIdRef.current === reqId) setCounts(result);
        })
        .catch(() => {
          // Non-critical indicator: keep previous counts on transient errors.
        });
    };

    if (structureChanged) {
      run();
      return;
    }

    const timer = window.setTimeout(run, ACTIVITY_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [accountId, hasAccount, enabled, stableTabs, structureKey, activityKey, refreshNonce]);

  return counts;
}
