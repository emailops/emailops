import { listen } from '@tauri-apps/api/event';
import { useEffect, useRef } from 'react';
import * as api from '@/lib/api';
import { type ParsedMailto, parseMailtoRequest } from '@/lib/emailFormatting';
import { errorText } from '@/lib/errors';
import { useLogStore } from '@/stores/logStore';

/**
 * Opens the `mailto:` links the system hands to EmailOps: those waiting when
 * the app starts or is unlocked, and those that arrive later. Links keep
 * waiting in the backend until there is an account to write from.
 */
export function useMailtoRequests(accountId: string | null, open: (accountId: string, mailto: ParsedMailto) => void) {
  const openRef = useRef(open);
  openRef.current = open;

  useEffect(() => {
    if (!accountId) return;
    const takeAll = async () => {
      try {
        for (const link of await api.takeMailtoRequests()) {
          const mailto = parseMailtoRequest(link);
          if (mailto) openRef.current(accountId, mailto);
        }
      } catch (error) {
        useLogStore.getState().addLog('error', 'system', `Could not open an email link: ${errorText(error)}`);
      }
    };
    // Listen first: a link that arrives in between is then taken by either.
    const unlisten = listen('mailto-requested', () => void takeAll());
    void takeAll();
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [accountId]);
}
