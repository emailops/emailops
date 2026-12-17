import type { Email } from '@/types';

/**
 * The reply panel of a conversation and the message it answers.
 *
 * One panel per conversation, at the top of the reading pane. It answers one
 * message, its target: the latest by default (toolbar, shortcuts), or any
 * message of the thread through that message's own Reply button and ⋮ menu.
 * Recipients, In-Reply-To, the saved draft, the AI draft and the scope line
 * all follow the target. `scope: 'thread'` is Reply all / Forward of the
 * whole conversation (toolbar and shortcuts); Reply always answers a message.
 */
export type ComposerMode = 'reply' | 'reply-all' | 'forward';
export type ComposerScope = 'message' | 'thread';
export interface ComposerSession {
  mode: ComposerMode;
  scope: ComposerScope;
  targetId: string;
}
/** `toggle`: a toolbar button, which closes the panel it would open again. */
export type ComposerRequest = ComposerSession & { toggle: boolean };

/** Id prefix of a sent message's local copy until the provider's arrives
 *  (`LOCAL_SENT_ID_PREFIX` in src-tauri/src/services/emails/optimistic.rs). */
export const LOCAL_SENT_ID_PREFIX = 'local-sent-';

function sameSession(a: ComposerSession, b: ComposerSession): boolean {
  return a.mode === b.mode && a.scope === b.scope && a.targetId === b.targetId;
}

/**
 * What the panel becomes when Reply, Reply all or Forward is asked for.
 *
 * A forward asked for again stays as it is, toggle or not: its files are in,
 * or on their way. The same reply asked for again by a toolbar button closes
 * the panel; anything else opens it, or moves it to the new target or mode.
 */
export function planComposerOpen(current: ComposerSession | null, request: ComposerRequest): ComposerSession | null {
  const { toggle, ...next } = request;
  if (current && sameSession(current, next)) {
    if (current.mode === 'forward' || !toggle) return current;
    return null;
  }
  return next;
}

/** The message the panel answers. A target no longer in the thread (deleted,
 *  or gone after a sync) gives way to the latest message, flagged `missing`
 *  so the panel says so. */
export function resolveComposerTarget(
  session: ComposerSession,
  threadEmails: Email[],
  forwarded: Email | null = null,
): { target: Email; missing: boolean } | null {
  // A forward already carries its message: it stays on it, in the thread or not.
  if (session.mode === 'forward' && forwarded?.id === session.targetId) return { target: forwarded, missing: false };
  const latest = threadEmails[threadEmails.length - 1];
  if (!latest) return null;
  const target = threadEmails.find((e) => e.id === session.targetId);
  return target ? { target, missing: false } : { target: latest, missing: true };
}

/** The message a restored reply draft reopens on: the one it answers, or the
 *  latest when that one left the thread. */
export function targetForRestoredDraft(draftEmailId: string | null, threadEmails: Email[]): string | null {
  const latest = threadEmails[threadEmails.length - 1];
  if (!latest) return null;
  return draftEmailId && threadEmails.some((e) => e.id === draftEmailId) ? draftEmailId : latest.id;
}

/** Delete is offered on a message the provider holds and that is not in the
 *  Trash already: deleting forever is not this action. */
export function canDeleteMessage(email: Pick<Email, 'id' | 'mailbox'>): boolean {
  return !email.id.startsWith(LOCAL_SENT_ID_PREFIX) && email.mailbox !== 'trash';
}

/** Whether `email` is the conversation's only message outside the Trash:
 *  deleting it deletes the conversation. */
export function isOnlyMessage(email: Email, threadEmails: Email[]): boolean {
  return threadEmails.filter((e) => e.mailbox !== 'trash' && e.id !== email.id).length === 0;
}

export type ComposerScopeKey =
  | 'reply'
  | 'replyAllMessage'
  | 'replyAllThread'
  | 'forwardMessage'
  | 'forwardThread'
  | 'draft';

/** Which scope line the panel shows (`compose:scope.<key>`). A restored draft
 *  whose recipients match no mode is named neutrally. */
export function composerScopeKey(input: {
  mode: ComposerMode;
  scope: ComposerScope;
  restoredUnmatched: boolean;
}): ComposerScopeKey {
  if (input.restoredUnmatched) return 'draft';
  if (input.mode === 'reply') return 'reply';
  if (input.mode === 'reply-all') return input.scope === 'thread' ? 'replyAllThread' : 'replyAllMessage';
  return input.scope === 'thread' ? 'forwardThread' : 'forwardMessage';
}
