// A reading pane beside a list that is not the inbox (a Lens) can hand the
// open email to the inbox's own reader.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@/lib/api', () => ({
  getPref: vi.fn(async () => null),
  // No reply draft saved for the thread.
  listDrafts: vi.fn(async () => []),
  currentPlatform: () => 'macos',
  // No message of the thread names a Reply-To.
  getThreadReplyTo: vi.fn(async () => ({})),
}));
vi.mock('./ThreadEmailItem', () => ({ ThreadEmailItem: () => null }));
vi.mock('./ReplyCompose', () => ({ ReplyCompose: () => null }));

import { initI18n } from '@/i18n';
import { useEmailStore } from '@/stores/emailStore';
import { useShortcutStore } from '@/stores/shortcutStore';
import type { Email } from '@/types';
import { EmailView } from './EmailView';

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
  useShortcutStore.setState({ enabled: true, paneCommand: null });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function render(onExpand?: () => void) {
  await act(async () => {
    root.render(
      <EmailView
        threadEmails={[email]}
        isLoading={false}
        onClose={() => {}}
        accounts={[]}
        activeAccountId="a1"
        onExpand={onExpand}
      />,
    );
  });
}

const expandButton = () => container.querySelector('button[title="Open in the inbox"]') as HTMLButtonElement | null;

describe('EmailView expand to the inbox', () => {
  it('opens the email in the inbox from the toolbar', async () => {
    const onExpand = vi.fn();
    await render(onExpand);
    act(() => expandButton()?.click());
    expect(onExpand).toHaveBeenCalledTimes(1);
  });

  it('has no expand button where the pane is already the inbox reader', async () => {
    await render();
    expect(expandButton()).toBeNull();
  });
});
