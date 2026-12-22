// The lock check runs before anything else renders: if it cannot be answered
// the window must say so, not stay blank, and must not show the mailbox.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));
const events = vi.hoisted(() => new Map<string, () => void>());
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    events.set(name, handler);
    return () => events.delete(name);
  }),
}));
vi.mock('@/lib/api', () => ({
  hasMainPassword: vi.fn(),
  verifyMainPassword: vi.fn(),
  finishLocking: vi.fn(async () => {}),
}));

import * as api from '@/lib/api';
import { onBeforeLock } from '@/lib/beforeLock';
import { useLogStore } from '@/stores/logStore';
import { LockGate } from './LockGate';

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  useLogStore.setState({ entries: [] });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function mount() {
  await act(async () => {
    root.render(
      <LockGate>
        <p>mailbox</p>
      </LockGate>,
    );
  });
}

describe('LockGate', () => {
  it('shows the app when no password is set', async () => {
    vi.mocked(api.hasMainPassword).mockResolvedValue(false);
    await mount();
    expect(container.textContent).toBe('mailbox');
  });

  it('asks for the password again when the backend locks the app', async () => {
    vi.mocked(api.hasMainPassword).mockResolvedValue(false);
    await mount();
    await act(async () => events.get('app-locked')?.());
    expect(container.textContent).not.toContain('mailbox');
    expect(container.textContent).toContain('auth:lock.title');
  });

  it('saves unsaved work, covered, before letting the backend lock', async () => {
    vi.mocked(api.hasMainPassword).mockResolvedValue(false);
    await mount();
    let saved: () => void = () => {};
    const stop = onBeforeLock(() => new Promise<void>((resolve) => (saved = resolve)));

    await act(async () => events.get('app-locking')?.());
    expect(container.querySelector('[data-testid=locking-cover]')).not.toBeNull();
    expect(api.finishLocking).not.toHaveBeenCalled();

    await act(async () => saved());
    expect(api.finishLocking).toHaveBeenCalledTimes(1);
    stop();
  });

  it('asks for the password when one is set', async () => {
    vi.mocked(api.hasMainPassword).mockResolvedValue(true);
    await mount();
    expect(container.textContent).not.toContain('mailbox');
    expect(container.textContent).toContain('auth:lock.title');
  });

  it('says it could not check, without showing the app, and offers to retry', async () => {
    vi.mocked(api.hasMainPassword).mockRejectedValueOnce(new Error('db locked'));
    await mount();

    expect(container.textContent).not.toContain('mailbox');
    expect(container.textContent).toContain('auth:lock.checkFailed');
    expect(useLogStore.getState().entries.some((e) => e.level === 'error')).toBe(true);

    vi.mocked(api.hasMainPassword).mockResolvedValue(false);
    const retry = [...container.querySelectorAll('button')].find((b) => b.textContent === 'common:actions.retry');
    await act(async () => retry?.click());

    expect(container.textContent).toBe('mailbox');
  });
});
