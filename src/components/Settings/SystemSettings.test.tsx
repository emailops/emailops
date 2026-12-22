// Settings → System: background, sign-in and email links. What this system or
// package cannot do is not offered.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', () => ({
  getSystemIntegration: vi.fn(),
  setOpenAtLogin: vi.fn(async () => {}),
  requestDefaultMailApp: vi.fn(async () => {}),
  setPref: vi.fn(async () => {}),
}));

import { initI18n } from '@/i18n';
import * as api from '@/lib/api';
import { SystemSettings } from './SystemSettings';

let container: HTMLDivElement;
let root: Root;

beforeAll(async () => {
  await initI18n('en');
});

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(api.setPref).mockResolvedValue(undefined);
  vi.mocked(api.setOpenAtLogin).mockResolvedValue(undefined);
  vi.mocked(api.requestDefaultMailApp).mockResolvedValue(undefined);
  vi.mocked(api.getSystemIntegration).mockResolvedValue({
    keepRunning: true,
    openAtLogin: false,
    defaultMailApp: false,
  });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const mount = () => act(async () => root.render(<SystemSettings />));
const toggle = (label: string) => container.querySelector<HTMLButtonElement>(`[role="switch"][aria-label="${label}"]`);
const KEEP = 'Keep running when the window is closed';
const LOGIN = 'Open EmailOps when you sign in to your computer';
const linkButton = () => container.querySelector<HTMLButtonElement>('[data-testid="default-mail-app"]');

describe('SystemSettings', () => {
  it('shows the state the system reports', async () => {
    await mount();
    expect(toggle(KEEP)?.getAttribute('aria-checked')).toBe('true');
    expect(toggle(LOGIN)?.getAttribute('aria-checked')).toBe('false');
    expect(linkButton()).not.toBeNull();
  });

  it('stores the background choice', async () => {
    await mount();
    await act(async () => toggle(KEEP)?.click());
    expect(api.setPref).toHaveBeenCalledWith('keep_running_in_background', 'false');
    expect(toggle(KEEP)?.getAttribute('aria-checked')).toBe('false');
  });

  it('a refused sign-in entry says why and leaves the switch off', async () => {
    vi.mocked(api.setOpenAtLogin).mockRejectedValue(new Error('read-only disk'));
    await mount();
    await act(async () => toggle(LOGIN)?.click());
    expect(toggle(LOGIN)?.getAttribute('aria-checked')).toBe('false');
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('read-only disk');
  });

  it('hides what this system cannot do', async () => {
    vi.mocked(api.getSystemIntegration).mockResolvedValue({
      keepRunning: null,
      openAtLogin: true,
      defaultMailApp: null,
    });
    await mount();
    expect(toggle(KEEP)).toBeNull();
    expect(linkButton()).toBeNull();
    expect(toggle(LOGIN)?.getAttribute('aria-checked')).toBe('true');
  });

  it('shows the new default mail app at once when the system does not ask', async () => {
    await mount();
    vi.mocked(api.requestDefaultMailApp).mockImplementation(async () => {
      vi.mocked(api.getSystemIntegration).mockResolvedValue({
        keepRunning: true,
        openAtLogin: false,
        defaultMailApp: true,
      });
    });
    await act(async () => linkButton()?.click());
    expect(linkButton()).toBeNull();
    expect(container.textContent).toContain('EmailOps opens your email links');
  });

  it('reads the default mail app again when the window comes back', async () => {
    await mount();
    await act(async () => linkButton()?.click());
    expect(api.requestDefaultMailApp).toHaveBeenCalled();
    vi.mocked(api.getSystemIntegration).mockResolvedValue({
      keepRunning: true,
      openAtLogin: false,
      defaultMailApp: true,
    });
    await act(async () => window.dispatchEvent(new Event('focus')));
    expect(linkButton()).toBeNull();
    expect(container.textContent).toContain('EmailOps opens your email links');
  });
});
