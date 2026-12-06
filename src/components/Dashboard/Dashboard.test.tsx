import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const apiMock = vi.hoisted(() => ({
  getDashboardStats: vi.fn(),
  getQueueState: vi.fn(),
  getStorageStats: vi.fn(),
}));
vi.mock('@/lib/api', () => apiMock);

const eventMock = vi.hoisted(() => ({
  listen: vi.fn(),
}));
vi.mock('@tauri-apps/api/event', () => eventMock);

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { language: 'en' },
  }),
}));

vi.mock('./AccountPanel', () => ({
  AccountPanel: () => null,
}));
vi.mock('./QueuePanel', () => ({
  QueuePanel: () => null,
}));
vi.mock('./StorageCard', () => ({
  StorageCard: () => null,
}));

import { Dashboard } from './Dashboard';

let container: HTMLDivElement;
let root: Root;

describe('Dashboard', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
    apiMock.getDashboardStats.mockReset().mockResolvedValue([]);
    apiMock.getQueueState.mockReset().mockResolvedValue({
      ai: { name: 'ai', running: [], pending: [], recent: [] },
      aiBackground: { name: 'ai_bg', running: [], pending: [], recent: [] },
      db: { name: 'db', running: [], pending: [], recent: [] },
      sync: { name: 'sync', running: [], pending: [], recent: [] },
    });
    apiMock.getStorageStats.mockReset().mockResolvedValue({
      totalBytes: 0,
      breakdown: [],
    });
    eventMock.listen.mockReset();
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it('throttles rapid app-log bursts instead of firing an IPC query per event', async () => {
    let handler: (() => void) | null = null;
    const unlisten = vi.fn();
    eventMock.listen.mockImplementation((_event: string, cb: () => void) => {
      handler = cb;
      return Promise.resolve(unlisten);
    });

    await act(async () => {
      root.render(<Dashboard accounts={[]} onOpenAccountSettings={vi.fn()} />);
      await Promise.resolve();
    });

    expect(apiMock.getDashboardStats).toHaveBeenCalledTimes(1);
    expect(handler).not.toBeNull();

    // Emit a burst of 15 app-log events within a few milliseconds.
    await act(async () => {
      for (let i = 0; i < 15; i += 1) {
        handler?.();
      }
      await Promise.resolve();
    });

    // At most 1 leading call during the burst window (total = initial + 1).
    expect(apiMock.getDashboardStats).toHaveBeenCalledTimes(2);

    // Advancing past the 1s throttle window triggers at most 1 trailing refresh.
    await act(async () => {
      vi.advanceTimersByTime(1_000);
      await Promise.resolve();
    });
    expect(apiMock.getDashboardStats).toHaveBeenCalledTimes(3);

    act(() => root.unmount());
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it('unsubscribes immediately when unmounted before listen() resolves', async () => {
    let resolveListen: ((fn: () => void) => void) | null = null;
    const unlisten = vi.fn();
    eventMock.listen.mockImplementation(
      () =>
        new Promise<() => void>((resolve) => {
          resolveListen = resolve;
        }),
    );

    await act(async () => {
      root.render(<Dashboard accounts={[]} onOpenAccountSettings={vi.fn()} />);
    });
    act(() => root.unmount());

    await act(async () => {
      resolveListen?.(unlisten);
      await Promise.resolve();
    });

    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
