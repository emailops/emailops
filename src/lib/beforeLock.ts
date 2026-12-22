import { useEffect, useRef } from 'react';
import { errorText } from '@/lib/errors';
import { useLogStore } from '@/stores/logStore';

/**
 * Closing the window to the background locks the app when a main password is
 * set, and a locked app refuses every command and unmounts the mailbox. Whoever
 * holds unsaved work saves it here first.
 */
const savers = new Set<() => Promise<unknown>>();

export function onBeforeLock(save: () => Promise<unknown>): () => void {
  savers.add(save);
  return () => {
    savers.delete(save);
  };
}

/** Run every saver at once. One that fails is logged and holds nobody up. */
export async function saveBeforeLock(): Promise<void> {
  const results = await Promise.allSettled([...savers].map(async (save) => save()));
  for (const result of results) {
    if (result.status === 'rejected') {
      useLogStore.getState().addLog('error', 'system', `Could not save before locking: ${errorText(result.reason)}`);
    }
  }
}

/** Register `save`, always in its latest version, while the component is mounted. */
export function useBeforeLock(save: () => Promise<unknown>) {
  const latest = useRef(save);
  latest.current = save;
  useEffect(() => onBeforeLock(() => latest.current()), []);
}
