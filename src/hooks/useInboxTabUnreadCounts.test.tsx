import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', () => ({
  getInboxTabUnreadCounts: vi.fn(async () => ({})),
}));

import * as api from '@/lib/api';
import type { EmailCategory, VirtualCategory } from '@/types';
import { type UseInboxTabUnreadCountsOptions, useInboxTabUnreadCounts } from './useInboxTabUnreadCounts';

const newsletters: VirtualCategory = {
  id: 'builtin-newsletters',
  name: 'Newsletters',
  tags: [{ tagType: 'intent', tagValue: 'newsletter' }],
  hideFromPrimary: true,
  color: 'cyan',
  enabled: true,
  accountIds: [],
  showInAllAccounts: true,
};

const PROVIDER_KEYS: EmailCategory[] = ['primary', 'updates'];
const VIRTUALS: VirtualCategory[] = [newsletters];

let container: HTMLDivElement;
let root: Root;
let latest: Record<string, number> = {};

function Harness(props: UseInboxTabUnreadCountsOptions) {
  latest = useInboxTabUnreadCounts(props);
  return null;
}

beforeEach(() => {
  vi.clearAllMocks();
  latest = {};
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe('useInboxTabUnreadCounts', () => {
  it('fetches immediately on initial load and debounces rapid activity bursts into one call', async () => {
    vi.useFakeTimers();
    try {
      vi.mocked(api.getInboxTabUnreadCounts).mockResolvedValue({
        all: 100,
        'category:primary': 12,
        'category:updates': 0,
        'virtual:builtin-newsletters': 88,
      });

      const base: UseInboxTabUnreadCountsOptions = {
        accountId: 'acc-1',
        hasAccount: true,
        isUnified: false,
        visibleProviderKeys: PROVIDER_KEYS,
        scopedVirtualCategories: VIRTUALS,
        enabled: true,
        activityKey: 'e1:0,e2:0',
        refreshNonce: 0,
      };

      await act(async () => {
        root.render(<Harness {...base} />);
      });

      expect(api.getInboxTabUnreadCounts).toHaveBeenCalledTimes(1);
      expect(latest).toEqual({
        all: 100,
        'category:primary': 12,
        'category:updates': 0,
        'virtual:builtin-newsletters': 88,
      });

      // Rapid activity updates (mark read, archive, classification) coalesce into a single debounced call.
      await act(async () => {
        root.render(<Harness {...base} activityKey="e1:1,e2:0" />);
      });
      await act(async () => {
        root.render(<Harness {...base} activityKey="e1:1,e2:1" refreshNonce={1} />);
      });
      expect(api.getInboxTabUnreadCounts).toHaveBeenCalledTimes(1);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(360);
      });
      expect(api.getInboxTabUnreadCounts).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('drops stale responses when account switches mid-flight', async () => {
    vi.useFakeTimers();
    try {
      let resolveFirst!: (v: Record<string, number>) => void;
      vi.mocked(api.getInboxTabUnreadCounts)
        .mockReturnValueOnce(
          new Promise<Record<string, number>>((r) => {
            resolveFirst = r;
          }),
        )
        .mockResolvedValueOnce({ all: 3, 'category:primary': 3 });

      const base: UseInboxTabUnreadCountsOptions = {
        accountId: 'acc-1',
        hasAccount: true,
        isUnified: false,
        visibleProviderKeys: PROVIDER_KEYS,
        scopedVirtualCategories: VIRTUALS,
        enabled: true,
        activityKey: '',
        refreshNonce: 0,
      };

      await act(async () => {
        root.render(<Harness {...base} />);
      });
      await act(async () => {
        root.render(<Harness {...base} accountId="acc-2" />);
      });

      // Stale response for acc-1 resolves after acc-2 and must be ignored.
      await act(async () => {
        resolveFirst({ all: 99, 'category:primary': 99 });
      });
      expect(latest).toEqual({ all: 3, 'category:primary': 3 });
    } finally {
      vi.useRealTimers();
    }
  });

  it('recounts when refreshNonce bumps after sync even if the visible list activityKey did not change', async () => {
    vi.useFakeTimers();
    try {
      vi.mocked(api.getInboxTabUnreadCounts)
        .mockResolvedValueOnce({ all: 5, 'category:primary': 5, 'category:updates': 0 })
        .mockResolvedValueOnce({ all: 8, 'category:primary': 5, 'category:updates': 3 });

      const base: UseInboxTabUnreadCountsOptions = {
        accountId: 'acc-1',
        hasAccount: true,
        isUnified: false,
        visibleProviderKeys: PROVIDER_KEYS,
        scopedVirtualCategories: VIRTUALS,
        enabled: true,
        activityKey: 'e1:0,e2:0',
        refreshNonce: 0,
      };

      await act(async () => {
        root.render(<Harness {...base} />);
      });
      expect(latest['category:updates']).toBe(0);

      // Sync brings 3 unread messages to Updates while Primary's visible rows stay identical.
      await act(async () => {
        root.render(<Harness {...base} refreshNonce={1} />);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(360);
      });
      expect(api.getInboxTabUnreadCounts).toHaveBeenCalledTimes(2);
      expect(latest['category:updates']).toBe(3);
    } finally {
      vi.useRealTimers();
    }
  });
});
