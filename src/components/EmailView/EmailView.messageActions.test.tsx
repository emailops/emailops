// Each open message of a conversation can be answered, forwarded or deleted on
// its own. The one reply panel follows the message it answers: recipients,
// In-Reply-To, the saved draft and the AI draft all go with it.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

const listeners = vi.hoisted(() => new Map<string, (event: { payload: unknown }) => void>());
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    listeners.set(name, handler);
    return () => {};
  }),
}));
vi.mock('@/lib/api', () => ({
  getPref: vi.fn(async () => null),
  listDrafts: vi.fn(async () => []),
  currentPlatform: () => 'macos',
  getThreadReplyTo: vi.fn(async () => ({})),
  getThreadNewContent: vi.fn(async () => []),
  getEmailText: vi.fn(async () => 'Text of the third message'),
  getEmailAttachmentMetas: vi.fn(async () => []),
  fetchEmailAttachmentBytes: vi.fn(async () => 'aGVsbG8='),
  generateDraft: vi.fn(async () => 'request-1'),
  polishDraft: vi.fn(async () => 'request-2'),
}));
vi.mock('./ThreadEmailItem', () => ({
  ThreadEmailItem: ({
    email,
    onMessageAction,
  }: {
    email: { id: string };
    onMessageAction: (email: unknown, action: string) => void;
  }) => (
    <div>
      {['reply', 'replyAll', 'forward', 'delete'].map((action) => (
        <button
          key={action}
          type="button"
          data-testid={`act-${action}-${email.id}`}
          onClick={() => onMessageAction(email, action)}
        />
      ))}
    </div>
  ),
}));
// The real addressing rules decide how a saved draft reopens.
vi.mock('./ReplyCompose', async (importOriginal) => ({
  inferDraftAddressing: (await importOriginal<typeof import('./ReplyCompose')>()).inferDraftAddressing,
  ReplyCompose: ({
    email,
    mode,
    scope,
    targetMissing,
    initialBody,
    onSend,
    onGenerateDraft,
  }: {
    email: { id: string };
    mode: string;
    scope?: string;
    targetMissing?: boolean;
    initialBody: string;
    onSend: (params: unknown) => Promise<void>;
    onGenerateDraft?: (instructions: string) => void;
  }) => (
    <div
      data-testid="reply-compose"
      data-target={email.id}
      data-mode={mode}
      data-scope={scope}
      data-missing={String(targetMissing ?? false)}
      data-body={initialBody}
    >
      <button
        type="button"
        data-testid="send"
        onClick={() =>
          void onSend({
            fromAccountId: 'a1',
            toEmails: ['bob@example.com'],
            ccEmails: [],
            bccEmails: [],
            subject: 'Re: Plans',
            body: 'Thanks',
            draftHoldsFiles: false,
            scheduleAt: null,
          })
        }
      />
      <button type="button" data-testid="regenerate" onClick={() => onGenerateDraft?.('shorter')} />
    </div>
  ),
}));

import { initI18n } from '@/i18n';
import * as api from '@/lib/api';
import { useEmailStore } from '@/stores/emailStore';
import { useOutboxStore } from '@/stores/outboxStore';
import { useShortcutStore } from '@/stores/shortcutStore';
import type { Draft, Email } from '@/types';
import { EmailView } from './EmailView';

function message(id: string, timestamp: number, extra: Partial<Email> = {}): Email {
  return {
    id,
    accountId: 'a1',
    threadId: 't4',
    mailbox: 'inbox',
    senderEmail: 'bob@example.com',
    sender: 'Bob',
    recipients: ['me@example.com'],
    cc: [],
    subject: 'Plans',
    snippet: '',
    body: '',
    isRead: true,
    isStarred: false,
    timestamp,
    ...extra,
  } as unknown as Email;
}

const m1 = message('m1', 1);
const m2 = message('m2', 2);
const m3 = message('m3', 3, { senderEmail: 'dave@example.com', cc: ['carol@example.com'] });
const m4 = message('m4', 4, { senderEmail: 'alice@example.com' });
const T4 = [m1, m2, m3, m4];

let container: HTMLDivElement;
let root: Root;
const send = vi.fn();
const deleteThreads = vi.fn();
const deleteThreadMessage = vi.fn();

beforeAll(async () => {
  await initI18n('en');
});

beforeEach(() => {
  vi.clearAllMocks();
  listeners.clear();
  send.mockResolvedValue(undefined);
  deleteThreads.mockResolvedValue(undefined);
  deleteThreadMessage.mockResolvedValue(undefined);
  useEmailStore.setState({
    snoozes: new Map(),
    pendingChatDraft: null,
    pendingMessageRemovals: new Set(),
    deleteThreads,
    deleteThreadMessage,
  });
  useOutboxStore.setState({ send } as never);
  useShortcutStore.setState({ paneCommand: null, listEmails: [] });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function show(thread: Email[]) {
  await act(async () => {
    root.render(
      <EmailView threadEmails={thread} isLoading={false} onClose={() => {}} accounts={[]} activeAccountId="a1" />,
    );
  });
  // The messages between the first and the latest start folded away.
  const more = [...container.querySelectorAll('button')].find((b) => b.textContent?.startsWith('Show '));
  await act(async () => more?.click());
}

async function click(testId: string) {
  await act(async () => {
    container.querySelector<HTMLButtonElement>(`[data-testid="${testId}"]`)?.click();
  });
}

async function toolbar(label: string) {
  const button = [...container.querySelectorAll('button')].find((b) => b.textContent === label);
  if (!button) throw new Error(`${label} not rendered`);
  await act(async () => button.click());
}

const composer = () => container.querySelector('[data-testid="reply-compose"]');
const attr = (name: string) => composer()?.getAttribute(`data-${name}`);

describe('answering one message of the conversation', () => {
  it('sends the reply as an answer to that message', async () => {
    await show(T4);
    await click('act-reply-m2');
    expect(attr('target')).toBe('m2');
    expect(attr('scope')).toBe('message');

    await click('send');

    expect(send).toHaveBeenCalledWith(expect.objectContaining({ replyToEmailId: 'm2' }), expect.anything());
  });

  it('moves the one reply panel to another message, keeping its text', async () => {
    await show(T4);
    await click('act-reply-m2');
    await click('regenerate');
    await act(async () => {
      listeners.get('draft-generated')?.({
        payload: { requestId: 'request-1', emailId: 'm2', body: 'Draft for two', sources: [] },
      });
    });
    expect(attr('body')).toBe('Draft for two');

    await click('act-reply-m4');

    expect(container.querySelectorAll('[data-testid="reply-compose"]')).toHaveLength(1);
    expect(attr('target')).toBe('m4');
    expect(attr('body')).toBe('Draft for two');
  });

  it('Reply all of one message is scoped to that message', async () => {
    await show(T4);
    await click('act-replyAll-m3');
    expect(attr('mode')).toBe('reply-all');
    expect(attr('scope')).toBe('message');
    expect(attr('target')).toBe('m3');
  });

  it('the toolbar Reply moves the panel to the latest message, and closes it when asked again', async () => {
    await show(T4);
    await click('act-reply-m2');

    await toolbar('Reply');
    expect(attr('target')).toBe('m4');

    await toolbar('Reply');
    expect(composer()).toBeNull();
  });

  it('the toolbar Forward never closes the forward it opened', async () => {
    await show(T4);
    await toolbar('Forward');
    await toolbar('Forward');

    expect(attr('mode')).toBe('forward');
    expect(attr('scope')).toBe('thread');
  });

  it('forwards one message with its own text and files only', async () => {
    await show(T4);
    await click('act-forward-m3');

    expect(attr('mode')).toBe('forward');
    expect(attr('scope')).toBe('message');
    expect(attr('target')).toBe('m3');
    expect(api.getEmailText).toHaveBeenCalledWith('a1', 'm3');
    expect(attr('body')).toContain('Text of the third message');
    expect(attr('body')).toContain('dave@example.com');
    expect(api.getThreadNewContent).not.toHaveBeenCalled();
    expect(vi.mocked(api.getEmailAttachmentMetas).mock.calls).toEqual([['a1', 'm3']]);
  });

  it('asks the AI for a reply to the message it answers', async () => {
    await show(T4);
    await click('act-reply-m2');
    await click('regenerate');

    expect(api.generateDraft).toHaveBeenCalledWith('a1', 'm2', 'shorter');
  });

  it('drops an AI draft that arrives after the panel moved to another message', async () => {
    await show(T4);
    await click('act-reply-m2');
    await click('regenerate');
    await click('act-reply-m4');

    await act(async () => {
      listeners.get('draft-generated')?.({
        payload: { requestId: 'request-1', emailId: 'm2', body: 'Late draft', sources: [] },
      });
    });

    expect(attr('body')).toBe('');
  });

  it('says so, and answers the latest, when the message it answered is being deleted', async () => {
    await show(T4);
    await click('act-reply-m2');

    await act(async () => {
      useEmailStore.setState({ pendingMessageRemovals: new Set(['m2']) });
    });

    expect(attr('target')).toBe('m4');
    expect(attr('missing')).toBe('true');
  });
});

describe('a forward whose message leaves the thread', () => {
  it('stays on the message it forwards', async () => {
    await show(T4);
    await click('act-forward-m2');

    await act(async () => {
      useEmailStore.setState({ pendingMessageRemovals: new Set(['m2']) });
    });

    expect(attr('mode')).toBe('forward');
    expect(attr('target')).toBe('m2');
    expect(attr('missing')).toBe('false');
  });
});

describe('reopening a saved reply', () => {
  it('reads the thread Reply-To before telling how a draft was written', async () => {
    const { defaultAddressing } = await vi.importActual<typeof import('./ReplyCompose')>('./ReplyCompose');
    const replyTo = { m3: ['help@shop.test'] };
    const all = defaultAddressing(m3, T4, [], replyTo, 'reply-all', 'message');
    vi.mocked(api.listDrafts).mockResolvedValue([
      {
        id: 'd1',
        emailId: 'm3',
        accountId: 'a1',
        toAddresses: all.to,
        ccAddresses: all.cc,
        bccAddresses: [],
        subject: 'Re: Plans',
        body: 'Hi',
      } as unknown as Draft,
    ]);
    let answerReplyTo: (map: Record<string, string[]>) => void = () => {};
    vi.mocked(api.getThreadReplyTo).mockReturnValue(
      new Promise((resolve) => {
        answerReplyTo = resolve;
      }),
    );
    await show(T4);
    await act(async () => {});

    await act(async () => answerReplyTo(replyTo));

    expect(attr('target')).toBe('m3');
    expect(attr('mode')).toBe('reply-all');
    expect(attr('scope')).toBe('message');
  });

  it('reopens a saved draft on the message it answers', async () => {
    vi.mocked(api.listDrafts).mockResolvedValue([
      {
        id: 'd1',
        emailId: 'm2',
        accountId: 'a1',
        toAddresses: ['bob@example.com'],
        ccAddresses: [],
        bccAddresses: [],
        subject: 'Re: Plans',
        body: 'Hi',
      } as unknown as Draft,
    ]);
    await show(T4);
    await act(async () => {});

    expect(attr('target')).toBe('m2');
    expect(attr('mode')).toBe('reply');
  });

  it('opens a chat draft on the message it was written for', async () => {
    useEmailStore.setState({ pendingChatDraft: { emailId: 'm2', body: 'From the chat', draftId: 'd9' } as never });
    await show(T4);

    expect(attr('target')).toBe('m2');
    expect(attr('body')).toBe('From the chat');
  });
});

describe('deleting one message', () => {
  it('deletes the conversation when it is the only message', async () => {
    await show([m1]);
    await click('act-delete-m1');

    expect(deleteThreads).toHaveBeenCalledWith([{ accountId: 'a1', threadId: 't4' }]);
    expect(deleteThreadMessage).not.toHaveBeenCalled();
  });

  it('deletes only that message when others stay', async () => {
    await show(T4);
    await click('act-delete-m2');

    expect(deleteThreadMessage).toHaveBeenCalledWith(m2);
    expect(deleteThreads).not.toHaveBeenCalled();
  });

  it('hides a message waiting out its undo window', async () => {
    useEmailStore.setState({ pendingMessageRemovals: new Set(['m2']) });
    await show(T4);

    expect(container.querySelector('[data-testid="act-reply-m2"]')).toBeNull();
    expect(container.querySelector('[data-testid="act-reply-m1"]')).not.toBeNull();
  });
});
