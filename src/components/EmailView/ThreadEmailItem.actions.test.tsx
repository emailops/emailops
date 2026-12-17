// Every open message of the conversation has its own Reply button and ⋮ menu;
// folded messages have none.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, unknown>) => (params ? `${key} ${JSON.stringify(params)}` : key),
    i18n: { language: 'en' },
  }),
}));
vi.mock('@/lib/api', () => ({ getEmailBody: vi.fn(async () => '') }));
vi.mock('./AiMarkupBanner', () => ({ AiMarkupBanner: () => null }));
vi.mock('./CalendarInviteCard', () => ({ CalendarInviteCard: () => null }));
vi.mock('./EmailAttachments', () => ({ EmailAttachments: () => null }));
vi.mock('./EmailBody', () => ({ EmailBody: () => null }));
vi.mock('./JunkBanner', () => ({ JunkBanner: () => null }));
vi.mock('./SenderControls', () => ({ SenderBanner: () => null, UnsubscribeButton: () => null }));
vi.mock('./TranslationControls', () => ({ TranslatedEmailBody: () => null, TranslationControls: () => null }));

import type { Email } from '@/types';
import { ThreadEmailItem } from './ThreadEmailItem';

function message(extra: Partial<Email> = {}): Email {
  return {
    id: 'm2',
    accountId: 'a1',
    threadId: 't1',
    sender: 'Bob',
    senderEmail: 'bob@example.com',
    recipients: ['me@example.com'],
    cc: [],
    snippet: '',
    body: 'body',
    isSent: false,
    mailbox: 'inbox',
    timestamp: 1_700_000_000,
    ...extra,
  } as unknown as Email;
}

let container: HTMLDivElement;
let root: Root;
const onToggle = vi.fn();
const onMessageAction = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  Element.prototype.scrollIntoView = () => {};
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function mount(email: Email, isExpanded: boolean, pinnedOpen = false) {
  await act(async () => {
    root.render(
      <ThreadEmailItem
        email={email}
        isExpanded={isExpanded}
        pinnedOpen={pinnedOpen}
        highlightQuery={null}
        onToggle={onToggle}
        onOpenAttachment={() => {}}
        onMessageAction={onMessageAction}
      />,
    );
  });
}

const replyButton = (id = 'm2') =>
  container.querySelector<HTMLButtonElement>(`[data-testid="thread-message-reply-${id}"]`);
const menuButton = (id = 'm2') =>
  container.querySelector<HTMLButtonElement>(`[data-testid="thread-message-menu-${id}"]`);
const menuItem = (action: string) =>
  document.body.querySelector<HTMLButtonElement>(`[data-testid="thread-message-action-${action}"]`);

describe('the buttons of one message', () => {
  it('are on every open message, the latest included', async () => {
    await mount(message(), true, true);
    expect(replyButton()).not.toBeNull();
    expect(menuButton()).not.toBeNull();
  });

  it('are not on a folded message', async () => {
    await mount(message(), false);
    expect(replyButton()).toBeNull();
    expect(menuButton()).toBeNull();
  });

  it('name the message they answer', async () => {
    await mount(message(), true);
    const reply = replyButton()?.getAttribute('aria-label') ?? '';
    const more = menuButton()?.getAttribute('aria-label') ?? '';
    expect(reply).toMatch(/^inbox:messageActions\.replyAria /);
    expect(reply).toContain('"sender":"Bob"');
    expect(reply).toContain('"date":');
    expect(more).toMatch(/^inbox:messageActions\.moreAria /);
    expect(more).toContain('"sender":"Bob"');
  });

  it('Reply answers this message without folding it', async () => {
    const email = message();
    await mount(email, true);

    await act(async () => replyButton()?.click());

    expect(onMessageAction).toHaveBeenCalledWith(email, 'reply');
    expect(onToggle).not.toHaveBeenCalled();
  });

  it('the menu runs its action on this message', async () => {
    const email = message();
    await mount(email, true);

    await act(async () => menuButton()?.click());
    await act(async () => menuItem('replyAll')?.click());

    expect(onMessageAction).toHaveBeenCalledWith(email, 'replyAll');
    expect(onToggle).not.toHaveBeenCalled();
  });

  it('offers no Delete on a message already in the Trash', async () => {
    await mount(message({ mailbox: 'trash' }), true);
    await act(async () => menuButton()?.click());
    expect(menuItem('delete')).toBeNull();
  });

  it('offers no Delete on a sent copy the provider does not have yet', async () => {
    await mount(message({ id: 'local-sent-1' }), true);
    await act(async () => menuButton('local-sent-1')?.click());
    expect(menuItem('delete')).toBeNull();
  });
});
