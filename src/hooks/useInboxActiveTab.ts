import { type Dispatch, type SetStateAction, useCallback, useEffect, useRef, useState } from 'react';
import * as api from '@/lib/api';
import { migrateLegacyInboxCategories, parseInboxTabKey, serializeInboxTabKey } from '@/lib/inboxCategories';
import { useLogStore } from '@/stores/logStore';
import type { InboxTabKey } from '@/types';

const ACTIVE_TAB_KEY = 'inbox_active_tab';
const LEGACY_CATEGORIES_KEY = 'inbox_categories';

/**
 * Load and persist the active Inbox tab (`inbox_active_tab`), migrating once
 * from the legacy `inbox_categories` preference when `inbox_active_tab` has
 * not been saved yet. Defaults to `{ kind: 'all' }` so upgrading never silently
 * hides categories or newsletters.
 */
export function useInboxActiveTab(): readonly [InboxTabKey, Dispatch<SetStateAction<InboxTabKey>>, boolean] {
  const [tab, setTabState] = useState<InboxTabKey>({ kind: 'all' });
  const loadedRef = useRef(false);
  const userTouchedRef = useRef(false);
  const [isLoaded, setIsLoaded] = useState(false);
  const addLog = useLogStore((s) => s.addLog);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const rawTab = await api.getPref(ACTIVE_TAB_KEY);
        if (cancelled || userTouchedRef.current) return;
        const parsed = rawTab != null ? parseInboxTabKey(rawTab) : null;
        if (parsed) {
          setTabState(parsed);
        } else {
          const legacyRaw = await api.getPref(LEGACY_CATEGORIES_KEY);
          if (cancelled || userTouchedRef.current) return;
          setTabState(migrateLegacyInboxCategories(legacyRaw));
        }
      } catch (err) {
        if (!cancelled) {
          addLog('error', 'system', `Failed to load inbox tab preference: ${err}`);
        }
      } finally {
        if (!cancelled) {
          loadedRef.current = true;
          setIsLoaded(true);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [addLog]);

  useEffect(() => {
    if (!loadedRef.current) return;
    api.setPref(ACTIVE_TAB_KEY, serializeInboxTabKey(tab)).catch((err) => {
      addLog('error', 'system', `Failed to save pref "${ACTIVE_TAB_KEY}": ${err}`);
    });
  }, [tab, addLog]);

  const setTab = useCallback<Dispatch<SetStateAction<InboxTabKey>>>((next) => {
    // An explicit user click before the async preference read resolves wins
    // and persists immediately instead of being overwritten by stale storage.
    userTouchedRef.current = true;
    loadedRef.current = true;
    setTabState(next);
  }, []);

  return [tab, setTab, isLoaded] as const;
}
