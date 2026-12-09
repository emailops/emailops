// The open email offers the same \u22ee menu as its row in the list, so a thread
// can be copied (or filed) without going back to the inbox.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@/lib/api', () => ({
  getPref: vi.fn(async () => null),
  listDrafts: vi.fn(async () => []),
  currentPlatform: () => 'macos',
  getThreadReplyTo: vi.fn(async () => ({})),
  getThreadMarkdown: vi.fn(async () => '# Quarterly plan\n\n1 message\n'),
}));
vi.mock('./ThreadEmailItem', () => ({ ThreadEmailItem: () => null }));
vi.mock('./ReplyCompose', () => ({ ReplyCompose: () => null }));

import { initI18n } from '@/i18n';
import * as api from '@/lib/api';
import { useEmailStore } from '@/stores/emailStore';
import type { Email } from '@/types';
import { EmailView } from './EmailView';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const email = {
  id: 'e1',
  accountId: 'a1',
  threadId: 't1',
  mailbox: 'inbox',
  senderEmail: 'bea@example.com',
  senderName: 'Bea',
  recipients: ['me@example.com'],
  cc: [],
  subject: 'Quarterly plan',
  snippet: '',
  isRead: true,
  isStarred: false,
  timestamp: 1,
} as unknown as Email;

let container: HTMLDivElement;
let root: Root;

beforeAll(async () => {
  await initI18n('en');
});

beforeEach(() => {
  useEmailStore.setState({ snoozes: new Map() });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.stubGlobal(
    'ClipboardItem',
    class {
      constructor(readonly data: Record<string, Promise<Blob>>) {}
    },
  );
  Object.defineProperty(navigator, 'clipboard', {
    value: {
      write: vi.fn(
        async (items: { data: Record<string, Promise<Blob>> }[]) => void (await items[0].data['text/plain']),
      ),
    },
    configurable: true,
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  act(() => root.unmount());
  container.remove();
});

async function openMenu() {
  await act(async () => {
    root.render(
      <EmailView threadEmails={[email]} isLoading={false} onClose={() => {}} accounts={[]} activeAccountId="a1" />,
    );
  });
  const more = container.querySelector<HTMLButtonElement>('header [aria-label="More actions"]');
  if (!more) throw new Error('the open email has no "More actions" button');
  act(() => more.click());
}

const menuItem = (label: string) =>
  Array.from(document.querySelectorAll('button')).find((b) => b.textContent === label);

describe('EmailView actions menu', () => {
  it('offers the thread copy from the open email', async () => {
    await openMenu();
    expect(menuItem('Copy to Markdown')).toBeTruthy();
    expect(menuItem('Copy to Markdown without names')).toBeTruthy();
  });

  it('says next to the toolbar that the thread was copied', async () => {
    await openMenu();
    await act(async () => menuItem('Copy to Markdown')?.click());
    expect(api.getThreadMarkdown).toHaveBeenCalledWith('a1', 't1', false);
    expect(container.querySelector('header')?.textContent).toContain('Thread copied');
  });
});
