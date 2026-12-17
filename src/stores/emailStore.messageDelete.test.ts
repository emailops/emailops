// Deleting one message of a conversation: hidden from the conversation at
// once, sent to the Trash when the undo window closes, back on Undo or on a
// refusal — through the same undo queue as archiving or deleting a
// conversation.

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

import type { Email } from '@/types';

vi.mock('@/lib/api', () => ({
  applyThreadAction: vi.fn(),
  deleteEmail: vi.fn(),
  getEmails: vi.fn(async () => []),
  getEmailCount: vi.fn(async () => 0),
  getThread: vi.fn(),
  getEmailBody: vi.fn(async () => 'body'),
  markAsRead: vi.fn(async () => undefined),
}));

import { initI18n } from '@/i18n';
import * as api from '@/lib/api';
import { DEFAULT_UNDO_WINDOW_SECS } from '@/lib/undoWindow';
import { pendingThreadActions, useEmailStore, withoutPendingMessages } from './emailStore';
import { useLogStore } from './logStore';
import { useToastStore } from './toastStore';
import { useUndoWindowStore } from './undoWindowStore';

const UNDO_WINDOW_MS = DEFAULT_UNDO_WINDOW_SECS * 1000;

function email(id: string, timestamp: number, extra: Partial<Email> = {}): Email {
  return {
    id,
    accountId: 'acc',
    threadId: 't1',
    isRead: true,
    isStarred: false,
    timestamp,
    subject: 'Plans',
    mailbox: 'inbox',
    isSent: false,
    ...extra,
  } as Email;
}

const m1 = email('m1', 1);
const m2 = email('m2', 2);
const m3 = email('m3', 3);

describe('withoutPendingMessages', () => {
  it('hides the messages waiting out their undo window', () => {
    expect(withoutPendingMessages([m1, m2, m3], new Set(['m2'])).map((e) => e.id)).toEqual(['m1', 'm3']);
  });

  it('returns the same list when nothing is pending', () => {
    const thread = [m1, m2];
    expect(withoutPendingMessages(thread, new Set())).toBe(thread);
  });
});

describe('deleteThreadMessage', () => {
  beforeAll(async () => {
    await initI18n('en');
  });

  beforeEach(async () => {
    vi.useFakeTimers();
    await pendingThreadActions.flushAll();
    useEmailStore.getState().reset();
    useToastStore.setState({ toasts: [] });
    useLogStore.setState({ entries: [] });
    useUndoWindowStore.setState({ secs: DEFAULT_UNDO_WINDOW_SECS });
    vi.clearAllMocks();
    vi.mocked(api.deleteEmail).mockResolvedValue(undefined);
    vi.mocked(api.getThread).mockResolvedValue([m1, m2]);
    vi.mocked(api.applyThreadAction).mockResolvedValue({ failed: [] });
    useEmailStore.setState({
      emails: [m3],
      threadEmails: [m1, m2, m3],
      selectedEmail: m3,
      totalCount: 1,
      listScope: 'inbox',
      pendingMessageRemovals: new Set(),
    });
  });
  afterEach(() => vi.useRealTimers());

  const pending = () => [...useEmailStore.getState().pendingMessageRemovals];
  const logs = (level: string) => useLogStore.getState().entries.filter((l) => l.level === level);

  it('hides the message at once and offers Undo for the whole window', async () => {
    const done = useEmailStore.getState().deleteThreadMessage(m2);

    expect(pending()).toEqual(['m2']);
    expect(api.deleteEmail).not.toHaveBeenCalled();
    const [toast] = useToastStore.getState().toasts;
    expect(toast.message).toBe('Message deleted');
    expect(toast.actionLabel).toBe('Undo');
    expect(toast.durationMs).toBe(UNDO_WINDOW_MS);

    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await done;
  });

  it('Undo brings it back without calling the provider', async () => {
    const done = useEmailStore.getState().deleteThreadMessage(m2);
    useToastStore.getState().toasts[0].onAction?.();
    await done;
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS * 2);

    expect(pending()).toEqual([]);
    expect(api.deleteEmail).not.toHaveBeenCalled();
    expect(logs('info').map((l) => l.message)).toContain('Message delete undone');
  });

  it('sends it to the Trash once the window closes, then refreshes the conversation and the list', async () => {
    vi.mocked(api.getThread).mockResolvedValue([m1, m3]);
    const tick = useEmailStore.getState().sentRefreshTick;
    const done = useEmailStore.getState().deleteThreadMessage(m2);
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await done;

    expect(api.deleteEmail).toHaveBeenCalledTimes(1);
    expect(api.deleteEmail).toHaveBeenCalledWith('acc', 'm2');
    expect(api.getThread).toHaveBeenCalledWith('acc', 't1');
    expect(useEmailStore.getState().threadEmails.map((e) => e.id)).toEqual(['m1', 'm3']);
    expect(useEmailStore.getState().sentRefreshTick).toBe(tick + 1);
    expect(useToastStore.getState().toasts).toEqual([]);
  });

  it('keeps a deleted message hidden when an Undo of the conversation brings old rows back', async () => {
    // Deleting the conversation commits the message delete at once; its Undo
    // restores the conversation as it was before, the deleted message with it.
    const first = useEmailStore.getState().deleteThreadMessage(m1);
    const second = useEmailStore.getState().deleteThreads([{ accountId: 'acc', threadId: 't1' }]);
    await first;
    expect(api.deleteEmail).toHaveBeenCalledWith('acc', 'm1');

    useToastStore.getState().toasts.slice(-1)[0]?.onAction?.();
    await second;

    const state = useEmailStore.getState();
    expect(withoutPendingMessages(state.threadEmails, state.pendingMessageRemovals).map((e) => e.id)).toEqual([
      'm2',
      'm3',
    ]);
  });

  it('keeps a deleted message hidden when the conversation cannot be read again', async () => {
    vi.mocked(api.getThread).mockRejectedValue(new Error('offline'));
    const done = useEmailStore.getState().deleteThreadMessage(m2);
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await done;

    const state = useEmailStore.getState();
    expect(withoutPendingMessages(state.threadEmails, state.pendingMessageRemovals).map((e) => e.id)).toEqual([
      'm1',
      'm3',
    ]);
  });

  it('clears the selection when no message of the conversation is left', async () => {
    vi.mocked(api.getThread).mockResolvedValue([]);
    const done = useEmailStore.getState().deleteThreadMessage(m3);
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await done;

    expect(useEmailStore.getState().selectedEmail).toBeNull();
  });

  it('moves the selection to the latest message left when the selected one was deleted', async () => {
    const done = useEmailStore.getState().deleteThreadMessage(m3);
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await done;

    expect(useEmailStore.getState().selectedEmail?.id).toBe('m2');
  });

  it('brings it back with one toast and one error line when the provider refuses', async () => {
    vi.mocked(api.deleteEmail).mockRejectedValue({ code: 'sync', params: {}, message: 'offline' });

    const done = useEmailStore.getState().deleteThreadMessage(m2);
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await done;

    expect(pending()).toEqual([]);
    const toasts = useToastStore.getState().toasts;
    expect(toasts).toHaveLength(1);
    expect(toasts[0].message).toMatch(/^Could not delete the message: /);
    expect(logs('error')).toHaveLength(1);
    expect(logs('error')[0].source).toBe('sync');
  });

  it('counts a message the account no longer has as deleted', async () => {
    vi.mocked(api.deleteEmail).mockRejectedValue({ code: 'not_found', params: {}, message: 'gone' });

    const done = useEmailStore.getState().deleteThreadMessage(m2);
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await done;

    expect(useToastStore.getState().toasts).toEqual([]);
    expect(logs('error')).toEqual([]);
    expect(api.getThread).toHaveBeenCalledWith('acc', 't1');
  });

  it('with the window off, reaches the provider at once and offers no Undo', async () => {
    useUndoWindowStore.setState({ secs: 0 });

    await useEmailStore.getState().deleteThreadMessage(m2);

    expect(api.deleteEmail).toHaveBeenCalledWith('acc', 'm2');
    expect(useToastStore.getState().toasts).toEqual([]);
  });

  it('is committed by the next archive or delete', async () => {
    const first = useEmailStore.getState().deleteThreadMessage(m2);
    const second = useEmailStore.getState().archiveThreads([{ accountId: 'acc', threadId: 't9' }]);
    await first;

    expect(api.deleteEmail).toHaveBeenCalledWith('acc', 'm2');
    await vi.advanceTimersByTimeAsync(UNDO_WINDOW_MS);
    await second;
  });
});
