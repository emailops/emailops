// "Copy thread as Markdown" hands the row's whole thread to the clipboard so
// it can be pasted into another app, and says so only when the copy happened.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));
vi.mock('@/lib/api', () => ({ getThreadMarkdown: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}), emit: vi.fn(async () => {}) }));

import * as api from '@/lib/api';
import { useLogStore } from '@/stores/logStore';
import type { Email } from '@/types';
import { EmailActionsMenu } from './EmailActionsMenu';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const feedback = {
  id: 'e1',
  accountId: 'acc-2',
  threadId: 't1',
  mailbox: 'inbox',
  isRead: true,
  isStarred: false,
  subject: 'Feedback on search',
  sender: 'Ada Example',
  senderEmail: 'ada@example.com',
  recipients: ['me@example.com'],
  timestamp: 1_700_000_000,
} as unknown as Email;

const MARKDOWN = '# Feedback on search\n\n1 message\n';

let container: HTMLDivElement;
let root: Root;
let writeText: ReturnType<typeof vi.fn<(text: string) => Promise<void>>>;
let onStatus: ReturnType<typeof vi.fn<(message: string | null) => void>>;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  writeText = vi.fn(async () => {});
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
  onStatus = vi.fn();
  vi.mocked(api.getThreadMarkdown).mockReset();
  useLogStore.setState({ entries: [] });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function copyThread() {
  act(() => root.render(<EmailActionsMenu email={feedback} onStatus={onStatus} />));
  act(() => container.querySelector<HTMLButtonElement>('[aria-label="inbox:emailRow.moreActions"]')?.click());
  // The open menu is portalled to the document body.
  const item = Array.from(document.querySelectorAll('button')).find((b) =>
    b.textContent?.includes('inbox:emailRow.copyThreadMarkdown'),
  );
  if (!item) throw new Error('menu item "copyThreadMarkdown" not found');
  await act(async () => item.click());
}

describe('EmailActionsMenu copy thread as Markdown', () => {
  it('copies the whole thread of the row account', async () => {
    vi.mocked(api.getThreadMarkdown).mockResolvedValue(MARKDOWN);
    await copyThread();
    expect(api.getThreadMarkdown).toHaveBeenCalledWith('acc-2', 't1');
    expect(writeText).toHaveBeenCalledWith(MARKDOWN);
    expect(onStatus).toHaveBeenLastCalledWith('inbox:emailRow.threadCopied');
  });

  it('reports a failed copy', async () => {
    vi.mocked(api.getThreadMarkdown).mockResolvedValue(MARKDOWN);
    writeText.mockRejectedValue(new Error('NotAllowedError'));
    await copyThread();
    expect(onStatus).toHaveBeenCalledWith('inbox:emailRow.threadCopyFailed');
    expect(onStatus).not.toHaveBeenCalledWith('inbox:emailRow.threadCopied');
  });

  it('reports a backend failure and logs it', async () => {
    vi.mocked(api.getThreadMarkdown).mockRejectedValue(new Error('not found'));
    await copyThread();
    expect(writeText).not.toHaveBeenCalled();
    expect(onStatus).toHaveBeenCalledWith('inbox:emailRow.threadCopyFailed');
    const errors = useLogStore.getState().entries.filter((l) => l.level === 'error');
    expect(errors).toHaveLength(1);
    expect(errors[0].source).toBe('system');
  });
});
