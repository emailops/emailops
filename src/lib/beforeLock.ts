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

/** Work that must reach the backend before it locks: a send, a file being stored. */
const underWay = new Set<Promise<unknown>>();

/** Hold the lock until `work` ends, well or not: its owner reports failures. */
export function delayLock(work: Promise<unknown> | undefined): void {
  if (!work) return;
  const settled = work.then(
    () => undefined,
    () => undefined,
  );
  underWay.add(settled);
  void settled.then(() => underWay.delete(settled));
}

/** Run every saver at once. One that fails is logged and holds nobody up. */
async function runSavers(): Promise<void> {
  const results = await Promise.allSettled([...savers].map(async (save) => save()));
  for (const result of results) {
    if (result.status === 'rejected') {
      useLogStore.getState().addLog('error', 'system', `Could not save before locking: ${errorText(result.reason)}`);
    }
  }
}

/** Save what is open, wait for the work under way, and save what that left behind. */
export async function saveBeforeLock(): Promise<void> {
  // Read first: work that ends while the savers run left them behind too.
  let busy = underWay.size > 0;
  await runSavers();
  while (busy || underWay.size > 0) {
    busy = false;
    await Promise.all(underWay);
    // Let React render the result, which the savers read.
    await new Promise((resolve) => setTimeout(resolve));
    await runSavers();
  }
}

/** Register `save`, always in its latest version, while the component is mounted. */
export function useBeforeLock(save: () => Promise<unknown>) {
  const latest = useRef(save);
  latest.current = save;
  useEffect(() => onBeforeLock(() => latest.current()), []);
}
