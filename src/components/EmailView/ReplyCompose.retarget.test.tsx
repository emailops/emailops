// The reply panel answers one message of the thread, its target. Moving it to
// another message keeps what was written, readdresses it unless the user chose
// the recipients, and takes the saved draft along.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, unknown>) => (params ? `${key} ${JSON.stringify(params)}` : key),
    i18n: { language: 'en' },
  }),
}));
vi.mock('@/components/shared/RichTextEditor', () => ({
  RichTextEditor: ({ value, onChange }: { value: string; onChange: (html: string) => void }) => (
    <textarea data-testid="body" value={value} onChange={(e) => onChange(e.target.value)} />
  ),
}));
vi.mock('@/components/shared/TranslateComposeControl', () => ({ TranslateComposeControl: () => null }));
vi.mock('@/components/shared/Select', () => ({ Select: () => null }));

const api = vi.hoisted(() => ({
  currentPlatform: () => 'macos',
  autocompleteRecipients: vi.fn(async () => []),
  saveDraft: vi.fn(),
  deleteDraft: vi.fn(),
}));
vi.mock('@/lib/api', () => api);

import type { Account, Draft, Email } from '@/types';
import { ReplyCompose } from './ReplyCompose';

const account = { id: 'a1', email: 'me@example.com', name: 'Me', enabled: true } as Account;

function message(id: string, senderEmail: string, recipients: string[], cc: string[] = []): Email {
  return {
    id,
    accountId: 'a1',
    threadId: 't1',
    senderEmail,
    recipients,
    cc,
    subject: 'Plans',
    timestamp: Number(id.slice(1)),
  } as unknown as Email;
}

const m2 = message('m2', 'bob@example.com', ['me@example.com', 'alice@example.com']);
const m3 = message('m3', 'dave@example.com', ['alice@example.com', 'bob@example.com'], ['carol@example.com']);
const m4 = message('m4', 'alice@example.com', ['me@example.com', 'bob@example.com']);
const thread = [m2, m3, m4];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  api.saveDraft.mockReset().mockImplementation(async (req: { id?: string }) => ({ id: req.id ?? 'draft-new' }));
  api.deleteDraft.mockReset().mockResolvedValue(undefined);
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

async function render(props: Partial<Parameters<typeof ReplyCompose>[0]> = {}) {
  await act(async () => {
    root.render(
      <ReplyCompose
        email={m2}
        threadEmails={thread}
        accounts={[account]}
        defaultAccountId="a1"
        onSend={async () => {}}
        onCancel={() => {}}
        initialBody=""
        mode="reply"
        scope="message"
        {...props}
      />,
    );
  });
}

const chips = (field: 'to' | 'cc') =>
  [...container.querySelectorAll(`[data-testid="recipients-${field}"] span.rounded-full`)].map(
    (chip) => chip.firstChild?.textContent,
  );
const body = () => container.querySelector<HTMLTextAreaElement>('[data-testid="body"]')?.value;
const scopeLine = () => container.querySelector('[data-testid="reply-scope"]')?.textContent ?? '';

async function typeBody(text: string) {
  const area = container.querySelector<HTMLTextAreaElement>('[data-testid="body"]');
  if (!area) throw new Error('editor not rendered');
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
  await act(async () => {
    setter?.call(area, text);
    area.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

async function removeChip(address: string) {
  const remove = [...container.querySelectorAll('span.rounded-full')]
    .find((chip) => chip.textContent?.includes(address))
    ?.querySelector('button');
  await act(async () => remove?.click());
}

describe('moving the reply to another message', () => {
  it('keeps the text and answers the new message', async () => {
    await render({ email: m2 });
    await typeBody('<p>Sounds good</p>');

    await render({ email: m4 });

    expect(body()).toBe('<p>Sounds good</p>');
    expect(chips('to')).toEqual(['alice@example.com']);
  });

  it('keeps recipients the user chose', async () => {
    await render({ email: m3, mode: 'reply-all' });
    await removeChip('bob@example.com');

    await render({ email: m4, mode: 'reply-all' });

    expect(chips('to')).toEqual(['dave@example.com', 'alice@example.com']);
  });

  it('takes a restored draft along to the new message', async () => {
    const draft = {
      id: 'draft-1',
      emailId: 'm2',
      accountId: 'a1',
      toAddresses: ['bob@example.com'],
      ccAddresses: [],
      bccAddresses: [],
      subject: 'Re: Plans',
      body: 'Hi',
      bodyHtml: '<p>Hi</p>',
    } as unknown as Draft;
    await render({ email: m2, restoredDraft: draft });

    await render({ email: m4, restoredDraft: draft });
    expect(chips('to')).toEqual(['alice@example.com']);

    await act(async () => root.unmount());
    expect(api.saveDraft).toHaveBeenCalledWith(expect.objectContaining({ id: 'draft-1', emailId: 'm4' }));
  });

  it('names a restored draft that matches no mode neutrally, and leaves its recipients alone', async () => {
    const draft = {
      id: 'draft-1',
      emailId: 'm2',
      accountId: 'a1',
      toAddresses: ['someone@example.com'],
      ccAddresses: [],
      bccAddresses: [],
      subject: 'Re: Plans',
      body: 'Hi',
      bodyHtml: '<p>Hi</p>',
    } as unknown as Draft;
    await render({ email: m2, restoredDraft: draft });
    expect(scopeLine()).toContain('compose:scope.draft');

    await render({ email: m4, restoredDraft: draft });

    expect(chips('to')).toEqual(['someone@example.com']);
  });

  it('readdresses a draft restored onto another message, and moves the draft there', async () => {
    // Written as a Reply to m4 (Alice), reopened on m2 (Bob).
    const draft = {
      id: 'draft-1',
      emailId: 'm4',
      accountId: 'a1',
      toAddresses: ['alice@example.com'],
      ccAddresses: [],
      bccAddresses: [],
      subject: 'Re: Plans',
      body: 'Hi',
      bodyHtml: '<p>Hi</p>',
    } as unknown as Draft;
    await render({ email: m2, restoredDraft: draft });

    expect(chips('to')).toEqual(['bob@example.com']);
    expect(scopeLine()).toContain('compose:scope.reply');
    expect(scopeLine()).not.toContain('compose:scope.draft');

    await render({ email: m3, restoredDraft: draft });
    expect(chips('to')).toEqual(['dave@example.com']);

    await act(async () => root.unmount());
    expect(api.saveDraft).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'draft-1', emailId: 'm3', toAddresses: ['dave@example.com'] }),
    );
  });

  it('saves the new recipients when a saved draft switches to Reply all on the same message', async () => {
    const draft = {
      id: 'draft-1',
      emailId: 'm3',
      accountId: 'a1',
      toAddresses: ['dave@example.com'],
      ccAddresses: [],
      bccAddresses: [],
      subject: 'Re: Plans',
      body: 'Hi',
      bodyHtml: '<p>Hi</p>',
    } as unknown as Draft;
    await render({ email: m3, restoredDraft: draft });

    await render({ email: m3, mode: 'reply-all', restoredDraft: draft });

    await act(async () => root.unmount());
    expect(api.saveDraft).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'draft-1', emailId: 'm3', ccAddresses: ['carol@example.com'] }),
    );
  });

  it('says which message it answers, and follows the target', async () => {
    await render({ email: m2 });
    expect(scopeLine()).toContain('compose:scope.reply');

    await render({ email: m3, mode: 'reply-all' });
    expect(scopeLine()).toContain('compose:scope.replyAllMessage');
  });

  it('warns when the message it answered is gone', async () => {
    await render({ email: m4, targetMissing: true });
    expect(scopeLine()).toContain('compose:scope.targetGone');
  });
});

describe('the scope line', () => {
  it('names the sender of the message it answers', async () => {
    await render({ email: m3 });
    expect(scopeLine()).toContain('"sender":"dave@example.com"');
  });

  it('counts who a Reply all of the conversation reaches, after an edit too', async () => {
    await render({ email: m4, mode: 'reply-all', scope: 'thread' });
    const reached = chips('to').length + chips('cc').length;
    expect(reached).toBeGreaterThan(1);
    expect(scopeLine()).toContain(`"count":${reached}`);

    await removeChip(chips('to')[0] ?? '');

    expect(scopeLine()).toContain(`"count":${reached - 1}`);
  });

  it('counts the messages a conversation forward opened with, when one leaves the thread', async () => {
    await render({ email: m4, mode: 'forward', scope: 'thread' });
    expect(scopeLine()).toContain('"count":3');

    await render({ email: m4, mode: 'forward', scope: 'thread', threadEmails: [m2, m4] });

    expect(scopeLine()).toContain('"count":3');
  });
});

describe('Reply all from one message', () => {
  it('shows the Cc row with that message’s Cc', async () => {
    await render({ email: m3, mode: 'reply-all' });

    expect(chips('to')).toEqual(['dave@example.com', 'alice@example.com', 'bob@example.com']);
    expect(chips('cc')).toEqual(['carol@example.com']);
  });

  it('shows the Cc row when moving there from a Reply', async () => {
    await render({ email: m2 });
    await render({ email: m3, mode: 'reply-all' });

    expect(chips('cc')).toEqual(['carol@example.com']);
  });
});
