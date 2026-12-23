// Closing the window locks the app when a main password is set, which unmounts
// the compose tab. The tab used to come back with the text it had opened with,
// and the next keystroke saved that old text over the newer draft.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@/components/shared/TranslateComposeControl', () => ({ TranslateComposeControl: () => null }));
vi.mock('@/components/shared/Select', () => ({ Select: () => null }));
vi.mock('@/lib/api', () => ({
  currentPlatform: () => 'macos',
  getPref: vi.fn(async () => null),
  autocompleteRecipients: vi.fn(async () => []),
  saveDraft: vi.fn(async (req: { id?: string }) => ({ id: req.id ?? 'd-new' })),
  deleteDraft: vi.fn(async () => {}),
  sendNewEmail: vi.fn(async () => {}),
  queueOutgoingEmail: vi.fn(async () => ({ id: 'o1' })),
  generateNewDraft: vi.fn(async () => 'req'),
}));

import * as api from '@/lib/api';
import { saveBeforeLock } from '@/lib/beforeLock';
import { type ComposeTab, useEmailStore } from '@/stores/emailStore';
import type { Account } from '@/types';
import { ComposeTabView } from './ComposeTabView';

const account = {
  id: 'a1',
  provider: 'imap',
  email: 'me@example.test',
  name: 'Me',
  createdAt: 0,
  sortOrder: 0,
  enabled: true,
  syncFromTimestamp: null,
} as Account;

const openedTab: ComposeTab = {
  type: 'compose',
  id: 't1',
  accountId: 'a1',
  toAddresses: ['dest@example.test'],
  subject: 'Plan',
  bodyHtml: '<p>First version</p>',
};

let container: HTMLDivElement;
let root: Root;

const storedTab = () => useEmailStore.getState().tabs[0] as ComposeTab;
const subject = () => container.querySelector<HTMLInputElement>('input[placeholder="compose:subjectPlaceholderLong"]');

async function mountTab() {
  root = createRoot(container);
  await act(async () => {
    root.render(<ComposeTabView tab={storedTab()} accounts={[account]} onClose={() => {}} />);
  });
}

async function typeSubject(value: string) {
  const input = subject();
  if (!input) throw new Error(`no subject field in ${container.innerHTML.slice(0, 400)}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  useEmailStore.setState({ tabs: [openedTab], activeTabId: 't1' });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe('ComposeTabView when the app locks', () => {
  it('saves the last edit and comes back with it on the same draft', async () => {
    await mountTab();
    await typeSubject('Plan for May');

    await act(async () => saveBeforeLock());
    expect(vi.mocked(api.saveDraft).mock.lastCall?.[0].subject).toBe('Plan for May');

    act(() => root.unmount());
    await mountTab();
    expect(subject()?.value).toBe('Plan for May');
    expect(storedTab().draftId).toBe('d-new');
  });

  it('saves again after unlocking what a failed save left out', async () => {
    useEmailStore.setState({ tabs: [{ ...openedTab, draftId: 'd1' }] });
    vi.mocked(api.saveDraft).mockRejectedValueOnce(new Error('offline'));
    await mountTab();
    await typeSubject('Plan for July');
    await act(async () => saveBeforeLock());

    act(() => root.unmount());
    vi.mocked(api.saveDraft).mockClear();
    await mountTab();
    await vi.waitFor(() => expect(api.saveDraft).toHaveBeenCalled(), 2000);
    expect(vi.mocked(api.saveDraft).mock.lastCall?.[0]).toMatchObject({ id: 'd1', subject: 'Plan for July' });
  });

  it('does not let the app lock before a message being sent is handed over', async () => {
    let finishSave: () => void = () => {};
    vi.mocked(api.saveDraft).mockReturnValueOnce(
      new Promise((resolve) => {
        finishSave = () => resolve({ id: 'd-new' } as Awaited<ReturnType<typeof api.saveDraft>>);
      }),
    );
    await mountTab();
    await typeSubject('Plan for August');
    const send = container.querySelector<HTMLButtonElement>('[data-testid=compose-tab-send]');
    if (!send) throw new Error('no Send button');
    await act(async () => send.click());

    let locked = false;
    const locking = saveBeforeLock().then(() => {
      locked = true;
    });
    await act(async () => {});
    expect(locked).toBe(false);

    await act(async () => {
      finishSave();
      await locking;
    });
    expect(vi.mocked(api.queueOutgoingEmail)).toHaveBeenCalledTimes(1);
  });

  it('keeps the text even when the save does not finish in time', async () => {
    vi.mocked(api.saveDraft).mockReturnValueOnce(new Promise(() => {}));
    await mountTab();
    await typeSubject('Plan for June');

    await act(async () => {
      void saveBeforeLock();
    });

    expect(storedTab().subject).toBe('Plan for June');
  });
});
