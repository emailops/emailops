// The account step is the wizard's first: connecting an account, closing its
// settings dialog or skipping all move on to the next step. While the "AI
// undecided" setup writes have failed, no account can be connected.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Account } from '@/types';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, string>) => (params ? `${key}(${Object.values(params).join(',')})` : key),
  }),
}));
vi.mock('@/lib/api', () => ({}));
vi.mock('@/components/AddImapAccountModal', () => ({ AddImapAccountModal: () => null }));
vi.mock('@/components/Sidebar/AccountSettingsDialog', () => ({
  AccountSettingsDialog: ({ onSaved, onClose }: { onSaved: () => void; onClose: () => void }) => (
    <>
      <button type="button" data-testid="settings-save" onClick={onSaved} />
      <button type="button" data-testid="settings-close" onClick={onClose} />
    </>
  ),
}));

import { useAccountStore } from '@/stores/accountStore';
import { StepAddAccount } from './StepAddAccount';

const account = { id: 'acc-1', email: 'user@example.com' } as Account;

let container: HTMLDivElement;
let root: Root;
const onNext = vi.fn();
const onRetrySetup = vi.fn();
const syncAccount = vi.fn(async () => {});

beforeEach(() => {
  vi.clearAllMocks();
  useAccountStore.setState({
    addAccount: vi.fn(async () => account),
    syncAccount,
    fetchAccounts: vi.fn(async () => {}),
    clearSetupPending: vi.fn(),
    bumpAccountSettingsVersion: vi.fn(),
  } as never);
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render(setupError: string | null = null) {
  act(() => root.render(<StepAddAccount onNext={onNext} setupError={setupError} onRetrySetup={onRetrySetup} />));
}

function buttonWithText(text: string) {
  return [...container.querySelectorAll('button')].find((b) => b.textContent?.includes(text));
}

async function click(el: HTMLElement | null | undefined) {
  if (!el) throw new Error('not on screen');
  await act(async () => el.click());
}

describe('StepAddAccount', () => {
  it('syncs the account and moves on once its settings are saved', async () => {
    render();
    await click(buttonWithText('auth:onboarding.addAccount.gmailLabel'));

    await click(container.querySelector<HTMLElement>('[data-testid="settings-save"]'));

    expect(syncAccount).toHaveBeenCalledWith('acc-1');
    expect(onNext).toHaveBeenCalledTimes(1);
  });

  it('moves on without syncing when the settings dialog is closed', async () => {
    render();
    await click(buttonWithText('auth:onboarding.addAccount.gmailLabel'));

    await click(container.querySelector<HTMLElement>('[data-testid="settings-close"]'));

    expect(syncAccount).not.toHaveBeenCalled();
    expect(onNext).toHaveBeenCalledTimes(1);
  });

  it('moves on without an account when skipped', async () => {
    render();

    await click(buttonWithText('auth:onboarding.addAccount.skipForNow'));

    expect(onNext).toHaveBeenCalledTimes(1);
  });

  it('has no Back button: it is the first step', () => {
    render();
    expect(buttonWithText('common:actions.back')).toBeUndefined();
  });

  it('blocks every account while the setup writes failed, and retries them', async () => {
    render('disk full');

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('disk full');
    for (const label of ['gmailLabel', 'outlookLabel', 'imapLabel']) {
      expect(buttonWithText(`auth:onboarding.addAccount.${label}`)?.disabled, label).toBe(true);
    }

    await click(buttonWithText('auth:onboarding.addAccount.retrySetup'));
    expect(onRetrySetup).toHaveBeenCalledTimes(1);
  });
});
