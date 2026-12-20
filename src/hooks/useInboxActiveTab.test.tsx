import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', () => ({
  getPref: vi.fn(),
  setPref: vi.fn(async () => {}),
}));

import * as api from '@/lib/api';
import type { InboxTabKey } from '@/types';
import { useInboxActiveTab } from './useInboxActiveTab';

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function Harness({
  onState,
}: {
  onState: (tab: InboxTabKey, loaded: boolean, setTab: (next: InboxTabKey) => void) => void;
}) {
  const [tab, setTab, loaded] = useInboxActiveTab();
  onState(tab, loaded, setTab);
  return null;
}

describe('useInboxActiveTab', () => {
  it('stays on All for upgrading users whose legacy inbox_categories held all 5 categories', async () => {
    vi.mocked(api.getPref).mockImplementation(async (key) => {
      if (key === 'inbox_active_tab') return null;
      if (key === 'inbox_categories') return JSON.stringify(['primary', 'social', 'updates', 'forums', 'promotions']);
      return null;
    });
    const states: { tab: InboxTabKey; loaded: boolean }[] = [];
    await act(async () => {
      root.render(<Harness onState={(tab, loaded) => states.push({ tab, loaded })} />);
    });
    expect(states[states.length - 1]).toEqual({ tab: { kind: 'all' }, loaded: true });
  });

  it('migrates an explicit legacy single-category choice (e.g. Updates)', async () => {
    vi.mocked(api.getPref).mockImplementation(async (key) => {
      if (key === 'inbox_active_tab') return null;
      if (key === 'inbox_categories') return JSON.stringify(['updates']);
      return null;
    });
    const states: { tab: InboxTabKey; loaded: boolean }[] = [];
    await act(async () => {
      root.render(<Harness onState={(tab, loaded) => states.push({ tab, loaded })} />);
    });
    expect(states[states.length - 1]).toEqual({
      tab: { kind: 'category', category: 'updates' },
      loaded: true,
    });
  });

  it('prefers inbox_active_tab when already saved (e.g. a virtual category)', async () => {
    vi.mocked(api.getPref).mockImplementation(async (key) => {
      if (key === 'inbox_active_tab') return 'virtual:builtin-newsletters';
      if (key === 'inbox_categories') return JSON.stringify(['updates']);
      return null;
    });
    const states: { tab: InboxTabKey; loaded: boolean }[] = [];
    await act(async () => {
      root.render(<Harness onState={(tab, loaded) => states.push({ tab, loaded })} />);
    });
    expect(states[states.length - 1]).toEqual({
      tab: { kind: 'virtual', id: 'builtin-newsletters' },
      loaded: true,
    });
    expect(api.getPref).toHaveBeenCalledTimes(1);
  });

  it('preserves an explicit user tab click made before the initial preference load finishes', async () => {
    let resolvePref!: (value: string | null) => void;
    vi.mocked(api.getPref).mockReturnValue(
      new Promise<string | null>((r) => {
        resolvePref = r;
      }),
    );

    let latestTab: InboxTabKey = { kind: 'all' };
    let setter!: (next: InboxTabKey) => void;
    await act(async () => {
      root.render(
        <Harness
          onState={(tab, _loaded, setTab) => {
            latestTab = tab;
            setter = setTab;
          }}
        />,
      );
    });

    // User clicks Newsletters before getPref resolves.
    await act(async () => {
      setter({ kind: 'virtual', id: 'builtin-newsletters' });
    });
    expect(latestTab).toEqual({ kind: 'virtual', id: 'builtin-newsletters' });
    expect(api.setPref).toHaveBeenCalledWith('inbox_active_tab', 'virtual:builtin-newsletters');

    // Stale load resolves with Updates — must NOT clobber the user's pick.
    await act(async () => {
      resolvePref('category:updates');
    });
    expect(latestTab).toEqual({ kind: 'virtual', id: 'builtin-newsletters' });
  });
});
