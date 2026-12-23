// `mailto:` links the system hands to EmailOps open as new messages.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const listeners = vi.hoisted(() => new Map<string, () => void>());
const unlisten = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    listeners.set(name, handler);
    return unlisten;
  }),
}));
vi.mock('@/lib/api', () => ({ takeMailtoRequests: vi.fn(async () => []) }));

import * as api from '@/lib/api';
import { useLogStore } from '@/stores/logStore';
import { useMailtoRequests } from './useMailtoRequests';

let container: HTMLDivElement;
let root: Root;
const open = vi.fn();

function Probe({ accountId }: { accountId: string | null }) {
  useMailtoRequests(accountId, open);
  return null;
}

const render = (accountId: string | null) => act(async () => root.render(<Probe accountId={accountId} />));

beforeEach(() => {
  vi.clearAllMocks();
  listeners.clear();
  vi.mocked(api.takeMailtoRequests).mockReset().mockResolvedValue([]);
  useLogStore.setState({ entries: [] });
  container = document.createElement('div');
  root = createRoot(container);
});

afterEach(() => act(() => root.unmount()));

describe('useMailtoRequests', () => {
  it('opens the links that were waiting when the app started', async () => {
    vi.mocked(api.takeMailtoRequests).mockResolvedValueOnce(['mailto:a@example.com', 'mailto:?subject=Hi']);
    await render('acc-1');
    expect(open.mock.calls).toEqual([
      ['acc-1', { to: ['a@example.com'], subject: '', body: '' }],
      ['acc-1', { to: [], subject: 'Hi', body: '' }],
    ]);
  });

  it('opens a link that arrives later, from the account selected then', async () => {
    await render('acc-1');
    await render('acc-2');
    vi.mocked(api.takeMailtoRequests).mockResolvedValueOnce(['mailto:a@example.com']);
    await act(async () => listeners.get('mailto-requested')?.());
    expect(open).toHaveBeenCalledExactlyOnceWith('acc-2', { to: ['a@example.com'], subject: '', body: '' });
  });

  it('leaves links waiting until there is an account to write from', async () => {
    await render(null);
    expect(api.takeMailtoRequests).not.toHaveBeenCalled();
    vi.mocked(api.takeMailtoRequests).mockResolvedValueOnce(['mailto:a@example.com']);
    await render('acc-1');
    expect(open).toHaveBeenCalledTimes(1);
  });

  it('logs a failure without naming the link', async () => {
    vi.mocked(api.takeMailtoRequests).mockRejectedValueOnce(new Error('locked'));
    await render('acc-1');
    expect(open).not.toHaveBeenCalled();
    expect(useLogStore.getState().entries[0]?.message).toContain('locked');
  });

  it('stops listening when unmounted', async () => {
    await render('acc-1');
    await act(async () => root.render(null));
    expect(unlisten).toHaveBeenCalled();
  });
});
