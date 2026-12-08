// Regression: a pre-filled compose tab (e.g. "Give feedback") auto-saves under
// the initial From account after 0.8s. Switching the From account and sending
// with Undo Send on used to pass the old account's draft id to `queue_outgoing`,
// which rejected it with "Not found: Draft <uuid> not found".

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@/components/shared/RichTextEditor', () => ({
  RichTextEditor: ({ value, onChange }: { value: string; onChange: (html: string) => void }) => (
    <textarea data-testid="body" value={value} onChange={(e) => onChange(e.target.value)} />
  ),
}));
vi.mock('@/components/shared/TranslateComposeControl', () => ({ TranslateComposeControl: () => null }));
vi.mock('@/lib/api', () => ({
  currentPlatform: () => 'macos',
  getPref: vi.fn(async (key: string) => (key === 'compose.undo_send_delay_secs' ? '5' : null)),
  getSentCounts: vi.fn(async () => []),
  autocompleteRecipients: vi.fn(async () => []),
  saveDraft: vi.fn(),
  deleteDraft: vi.fn(async () => {}),
  queueOutgoingEmail: vi.fn(),
  sendNewEmail: vi.fn(async () => {}),
  generateNewDraft: vi.fn(async () => 'req'),
}));

import type { OutboxEntry } from '@/lib/api';
import * as api from '@/lib/api';
import type { ComposeTab } from '@/stores/emailStore';
import { useOutboxStore } from '@/stores/outboxStore';
import type { Account } from '@/types';
import { ComposeTabView } from './ComposeTabView';

const acc1 = { id: 'a1', email: 'first@example.test', name: 'First', enabled: true } as Account;
const acc2 = { id: 'a2', email: 'second@example.test', name: 'Second', enabled: true } as Account;

const feedbackTab: ComposeTab = {
  type: 'compose',
  id: 't-feedback',
  accountId: 'a1',
  toAddresses: ['feedback@emailops.test'],
  subject: 'EmailOps Feedback',
  bodyHtml: '<p>Great app!</p>',
};

const queuedEntry = (accountId: string): OutboxEntry => ({
  id: 'out-1',
  accountId,
  kind: 'new',
  replyToEmailId: null,
  origin: 'undo',
  toAddresses: ['feedback@emailops.test'],
  ccAddresses: [],
  subject: 'EmailOps Feedback',
  attachmentCount: 0,
  sendAt: 1_900_000_000,
  status: 'scheduled',
  attempts: 0,
  lastError: null,
  failureKind: null,
  createdAt: 1_899_999_995,
});

let container: HTMLDivElement;
let root: Root;
const onClose = vi.fn();

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  useOutboxStore.setState({ undoDelaySecs: 5, entries: [] });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

async function mount() {
  await act(async () => {
    root.render(<ComposeTabView tab={feedbackTab} accounts={[acc1, acc2]} onClose={onClose} />);
  });
}

async function switchFrom(accountId: string) {
  const select = container.querySelector<HTMLSelectElement>('select[aria-label="compose:from"]');
  if (!select) throw new Error('From select not rendered');
  const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')?.set;
  await act(async () => {
    setter?.call(select, accountId);
    select.dispatchEvent(new Event('change', { bubbles: true }));
  });
}

async function clickSend() {
  const btn = [...container.querySelectorAll('button')].find((b) => b.textContent?.includes('compose:send'));
  if (!btn) throw new Error('Send button not rendered');
  await act(async () => {
    btn.click();
  });
}

describe('ComposeTabView From account switch after autosave', () => {
  it('migrates the draft to the new From account and queues with the new draft id even if Send is clicked immediately', async () => {
    let seq = 0;
    vi.mocked(api.saveDraft).mockImplementation(async (req) => ({ id: req.id ?? `d-${++seq}` }) as never);
    vi.mocked(api.queueOutgoingEmail).mockResolvedValue(queuedEntry('a2'));

    await mount();
    // Initial autosave creates d-1 under a1.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(api.saveDraft).toHaveBeenCalledTimes(1);
    expect(vi.mocked(api.saveDraft).mock.calls[0][0]).toMatchObject({ id: undefined, accountId: 'a1' });

    // Switch From to a2 and click Send before the 0.8s debounce fires.
    await switchFrom('a2');
    await clickSend();

    expect(api.saveDraft).toHaveBeenCalledTimes(2);
    expect(vi.mocked(api.saveDraft).mock.calls[1][0]).toMatchObject({ id: undefined, accountId: 'a2' });
    expect(api.deleteDraft).toHaveBeenCalledWith('d-1', 'a1');
    expect(api.queueOutgoingEmail).toHaveBeenCalledWith(
      expect.objectContaining({ accountId: 'a2' }),
      { type: 'undo', delaySecs: 5 },
      'd-2',
    );
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('still sends without passing the old account draft id if saving under the new account fails', async () => {
    vi.mocked(api.saveDraft)
      .mockResolvedValueOnce({ id: 'd-1' } as never)
      .mockRejectedValueOnce(new Error('Drafts API offline'));
    vi.mocked(api.queueOutgoingEmail).mockResolvedValue(queuedEntry('a2'));

    await mount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });

    await switchFrom('a2');
    await clickSend();

    expect(api.queueOutgoingEmail).toHaveBeenCalledWith(
      expect.objectContaining({ accountId: 'a2' }),
      { type: 'undo', delaySecs: 5 },
      undefined,
    );
    expect(api.deleteDraft).toHaveBeenCalledWith('d-1', 'a1');
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
