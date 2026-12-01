// Issue #351: an IMAP account whose outgoing server is an ISP relay (port 25,
// no login) must be able to keep that SMTP security and login choice. The
// dialog shows what is stored and saves what the user picks.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Account } from '@/types';
import { AccountSettingsDialog } from './AccountSettingsDialog';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const api = vi.hoisted(() => ({
  getImapSettings: vi.fn(),
  updateImapCredentials: vi.fn(),
  updateAccountSyncFrom: vi.fn(),
  // The shared Select reads the platform at import; anything but macOS or
  // Windows renders its own popup, which these tests click through.
  currentPlatform: () => 'linux',
}));
vi.mock('@/lib/api', () => api);

const account: Account = {
  id: 'acct-relay',
  provider: 'imap',
  email: 'alex@example.org',
  name: 'Alex',
  createdAt: 0,
  sortOrder: 0,
  enabled: true,
  syncFromTimestamp: null,
  color: 'blue',
};

const stored = {
  host: 'imap.example.org',
  port: 993,
  username: 'alex@example.org',
  smtpHost: 'relay.example.net',
  smtpPort: 25,
  hasPassword: true,
  keychainError: null,
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  api.getImapSettings.mockReset();
  api.updateImapCredentials.mockReset().mockResolvedValue(undefined);
  api.updateAccountSyncFrom.mockReset().mockResolvedValue(account);
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function renderDialog() {
  await act(async () => {
    root.render(
      <AccountSettingsDialog
        account={account}
        onClose={() => {}}
        onSaved={() => {}}
        onToggleEnabled={async () => {}}
        onDelete={async () => {}}
      />,
    );
  });
}

function securitySelect(): HTMLButtonElement {
  const trigger = container.querySelector<HTMLButtonElement>('[data-testid="smtp-security"]');
  if (!trigger) throw new Error('SMTP security select not rendered');
  return trigger;
}

function authBox(): HTMLInputElement {
  const box = container.querySelector<HTMLInputElement>('#smtp-auth');
  if (!box) throw new Error('SMTP login checkbox not rendered');
  return box;
}

function chooseSecurity(label: string) {
  act(() => securitySelect().click());
  const option = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="option"]')).find(
    (o) => o.textContent === label,
  );
  if (!option) throw new Error(`SMTP security option "${label}" not rendered`);
  act(() => option.click());
}

async function save() {
  const button = Array.from(container.querySelectorAll('button')).find((b) => b.textContent === 'Save & Sync');
  if (!button) throw new Error('save button not rendered');
  await act(async () => {
    button.click();
  });
}

describe('AccountSettingsDialog SMTP security and login', () => {
  it('shows the stored SMTP security and login choice', async () => {
    api.getImapSettings.mockResolvedValue({ ...stored, smtpSecurity: 'starttls', smtpAuth: false });

    await renderDialog();

    expect(securitySelect().textContent).toContain('modal:imapAccount.smtpSecurityStartTls');
    expect(authBox().checked).toBe(false);
  });

  it('saves an unencrypted connection with the login turned off', async () => {
    api.getImapSettings.mockResolvedValue({ ...stored, smtpSecurity: 'auto', smtpAuth: true });
    await renderDialog();

    chooseSecurity('modal:imapAccount.smtpSecurityUnencrypted');

    expect(authBox().checked).toBe(false);
    expect(authBox().disabled).toBe(true);
    await save();
    expect(api.updateImapCredentials).toHaveBeenCalledWith(
      'acct-relay',
      expect.objectContaining({ smtpPort: 25, smtpSecurity: 'unencrypted', smtpAuth: false }),
    );
  });
});
