import { describe, expect, it } from 'vitest';
import type { Email } from '@/types';
import {
  type ComposerRequest,
  type ComposerSession,
  canDeleteMessage,
  composerScopeKey,
  isOnlyMessage,
  planComposerOpen,
  resolveComposerTarget,
  targetForRestoredDraft,
} from './composerSession';

function email(overrides: Partial<Email>): Email {
  return {
    id: 'e1',
    accountId: 'acc',
    threadId: 't1',
    messageId: null,
    subject: 'Subject',
    sender: 'Someone',
    senderEmail: 'someone@example.test',
    recipients: [],
    cc: [],
    body: '',
    snippet: '',
    timestamp: 1000,
    isRead: true,
    triageStatus: null,
    category: 'primary',
    mailbox: 'inbox',
    isSent: false,
    isStarred: false,
    ...overrides,
  };
}

const thread = [
  email({ id: 'm1', timestamp: 1 }),
  email({ id: 'm2', timestamp: 2 }),
  email({ id: 'm3', timestamp: 3 }),
];

function request(overrides: Partial<ComposerRequest>): ComposerRequest {
  return { mode: 'reply', scope: 'message', targetId: 'm3', toggle: false, ...overrides };
}

describe('planComposerOpen', () => {
  it('opens a closed composer as asked, without the toggle flag', () => {
    expect(planComposerOpen(null, request({ targetId: 'm2', toggle: true }))).toEqual({
      mode: 'reply',
      scope: 'message',
      targetId: 'm2',
    });
  });

  it('closes when the toolbar asks again for the reply already open', () => {
    const current: ComposerSession = { mode: 'reply-all', scope: 'thread', targetId: 'm3' };
    expect(planComposerOpen(current, request({ mode: 'reply-all', scope: 'thread', toggle: true }))).toBeNull();
  });

  it('keeps the same session when a button or shortcut asks again for it', () => {
    const current: ComposerSession = { mode: 'reply', scope: 'message', targetId: 'm3' };
    expect(planComposerOpen(current, request({}))).toBe(current);
  });

  it('moves to another message, even from a toolbar button', () => {
    const current: ComposerSession = { mode: 'reply', scope: 'message', targetId: 'm2' };
    expect(planComposerOpen(current, request({ targetId: 'm3', toggle: true }))).toEqual({
      mode: 'reply',
      scope: 'message',
      targetId: 'm3',
    });
  });

  it('switches mode instead of closing when the toolbar asks for another one', () => {
    const current: ComposerSession = { mode: 'reply', scope: 'message', targetId: 'm3' };
    expect(planComposerOpen(current, request({ mode: 'reply-all', scope: 'thread', toggle: true }))).toEqual({
      mode: 'reply-all',
      scope: 'thread',
      targetId: 'm3',
    });
  });

  it('leaves an open forward as it is when the same forward is asked for, toggle or not', () => {
    const current: ComposerSession = { mode: 'forward', scope: 'thread', targetId: 'm3' };
    expect(planComposerOpen(current, request({ mode: 'forward', scope: 'thread', toggle: true }))).toBe(current);
    expect(planComposerOpen(current, request({ mode: 'forward', scope: 'thread' }))).toBe(current);
  });

  it('replaces a forward with the forward of another message', () => {
    const current: ComposerSession = { mode: 'forward', scope: 'message', targetId: 'm2' };
    expect(planComposerOpen(current, request({ mode: 'forward', targetId: 'm1' }))).toEqual({
      mode: 'forward',
      scope: 'message',
      targetId: 'm1',
    });
  });

  it('turns a reply into a forward and back', () => {
    const reply: ComposerSession = { mode: 'reply', scope: 'message', targetId: 'm3' };
    const forward = planComposerOpen(reply, request({ mode: 'forward', scope: 'thread' }));
    expect(forward).toEqual({ mode: 'forward', scope: 'thread', targetId: 'm3' });
    expect(planComposerOpen(forward, request({}))).toEqual(reply);
  });
});

describe('resolveComposerTarget', () => {
  it('finds the target in the thread', () => {
    const result = resolveComposerTarget({ mode: 'reply', scope: 'message', targetId: 'm2' }, thread);
    expect(result).toEqual({ target: thread[1], missing: false });
  });

  it('falls back to the latest message, and says so, when the target is gone', () => {
    const result = resolveComposerTarget({ mode: 'reply', scope: 'message', targetId: 'gone' }, thread);
    expect(result).toEqual({ target: thread[2], missing: true });
  });

  it('keeps a forward on the message it carries once that message is gone', () => {
    const gone = email({ id: 'gone' });
    const result = resolveComposerTarget({ mode: 'forward', scope: 'message', targetId: 'gone' }, thread, gone);
    expect(result).toEqual({ target: gone, missing: false });
  });

  it('does not keep a reply on a message that is gone', () => {
    const gone = email({ id: 'gone' });
    const result = resolveComposerTarget({ mode: 'reply', scope: 'message', targetId: 'gone' }, thread, gone);
    expect(result).toEqual({ target: thread[2], missing: true });
  });

  it('has nothing to answer in an empty thread', () => {
    expect(resolveComposerTarget({ mode: 'reply', scope: 'message', targetId: 'm1' }, [])).toBeNull();
  });
});

describe('targetForRestoredDraft', () => {
  it('reopens the draft on the message it answers', () => {
    expect(targetForRestoredDraft('m1', thread)).toBe('m1');
  });

  it('uses the latest message when the draft answers one no longer in the thread', () => {
    expect(targetForRestoredDraft('gone', thread)).toBe('m3');
  });

  it('uses the latest message when the draft names none', () => {
    expect(targetForRestoredDraft(null, thread)).toBe('m3');
  });

  it('has no target in an empty thread', () => {
    expect(targetForRestoredDraft('m1', [])).toBeNull();
  });
});

describe('canDeleteMessage', () => {
  it('refuses a sent copy the provider does not have yet', () => {
    expect(canDeleteMessage(email({ id: 'local-sent-123' }))).toBe(false);
  });

  it('refuses a message already in the Trash', () => {
    expect(canDeleteMessage(email({ mailbox: 'trash' }))).toBe(false);
  });

  it('allows any other message', () => {
    expect(canDeleteMessage(email({ mailbox: 'inbox' }))).toBe(true);
  });
});

describe('isOnlyMessage', () => {
  it('is true for the single message of a thread', () => {
    const only = email({ id: 'm1' });
    expect(isOnlyMessage(only, [only])).toBe(true);
  });

  it('ignores the thread messages already in the Trash', () => {
    const live = email({ id: 'm1' });
    expect(isOnlyMessage(live, [live, email({ id: 'm0', mailbox: 'trash' })])).toBe(true);
  });

  it('is false when another message stays', () => {
    expect(isOnlyMessage(thread[0], thread)).toBe(false);
  });
});

describe('composerScopeKey', () => {
  it.each([
    [{ mode: 'reply', scope: 'message' }, 'reply'],
    [{ mode: 'reply', scope: 'thread' }, 'reply'],
    [{ mode: 'reply-all', scope: 'message' }, 'replyAllMessage'],
    [{ mode: 'reply-all', scope: 'thread' }, 'replyAllThread'],
    [{ mode: 'forward', scope: 'message' }, 'forwardMessage'],
    [{ mode: 'forward', scope: 'thread' }, 'forwardThread'],
  ] as const)('%o says %s', (session, key) => {
    expect(composerScopeKey({ ...session, restoredUnmatched: false })).toBe(key);
  });

  it('names a restored draft that matches no mode neutrally', () => {
    expect(composerScopeKey({ mode: 'reply', scope: 'message', restoredUnmatched: true })).toBe('draft');
  });
});
