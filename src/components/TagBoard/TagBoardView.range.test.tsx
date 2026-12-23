// The board's time slice: a fixed range goes to the caller to be remembered, a
// custom one stays in the open board, and the board reads the range it is given.

import { act, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock('@/lib/api', () => ({
  getPref: vi.fn(async () => null),
  setPref: vi.fn(async () => {}),
  getTagBoardStats: vi.fn(async () => []),
  getAvailableCategories: vi.fn(async () => []),
  getFilterPrefs: vi.fn(async () => []),
}));

import * as api from '@/lib/api';
import type { TagBoardSavedRange } from '@/lib/tagBoard';
import { TagBoardView } from './TagBoardView';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class NoopResizeObserver {
  observe() {}
  disconnect() {}
}

const onChangeSavedRange = vi.fn();

/** Holds the saved range the way `App` does, outside the board. */
function Host({ initial, open }: { initial: TagBoardSavedRange; open: boolean }) {
  const [savedRange, setSavedRange] = useState(initial);
  if (!open) return null;
  return (
    <TagBoardView
      accountId="acct-1"
      selectedEmailId={null}
      onSelectEmail={() => {}}
      onOpenTagInInbox={() => {}}
      onOpenClassificationSettings={() => {}}
      tagType="company"
      onChangeTagType={() => {}}
      density="granular"
      onChangeDensity={() => {}}
      savedRange={savedRange}
      onChangeSavedRange={(range) => {
        onChangeSavedRange(range);
        setSavedRange(range);
      }}
    />
  );
}

let container: HTMLDivElement;
let root: Root;

async function show(open: boolean, initial: TagBoardSavedRange = 'all') {
  await act(async () => {
    root.render(<Host initial={initial} open={open} />);
  });
}

function rangeButton(range: string): HTMLButtonElement {
  const found = Array.from(container.querySelectorAll('button')).find(
    (b) => b.textContent === `tagboard:range.${range}`,
  );
  if (!found) throw new Error(`no button for ${range}`);
  return found;
}

async function choose(range: string) {
  await act(async () => rangeButton(range).click());
}

const isChosen = (range: string) => rangeButton(range).getAttribute('aria-pressed') === 'true';

beforeEach(() => {
  onChangeSavedRange.mockReset();
  vi.mocked(api.getTagBoardStats).mockClear();
  vi.stubGlobal('ResizeObserver', NoopResizeObserver);
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe('TagBoardView range', () => {
  it('opens on the saved range and asks for that slice only', async () => {
    await show(true, 'last7');

    expect(isChosen('last7')).toBe(true);
    for (const [, , window] of vi.mocked(api.getTagBoardStats).mock.calls) {
      expect(window?.since).toBeTypeOf('number');
    }
    expect(api.getTagBoardStats).toHaveBeenCalled();
  });

  it('keeps a chosen range after leaving the board and coming back', async () => {
    await show(true);
    await choose('last7');
    expect(onChangeSavedRange).toHaveBeenCalledWith('last7');

    await show(false);
    await show(true);

    expect(isChosen('last7')).toBe(true);
  });

  it('does not save a custom range', async () => {
    await show(true, 'last7');
    await choose('custom');

    expect(isChosen('custom')).toBe(true);
    expect(onChangeSavedRange).not.toHaveBeenCalled();

    await show(false);
    await show(true);

    expect(isChosen('custom')).toBe(false);
    expect(isChosen('last7')).toBe(true);
  });

  it('leaves custom for the range that was saved before it', async () => {
    await show(true, 'last7');
    await choose('custom');
    await choose('last7');

    expect(isChosen('last7')).toBe(true);
  });
});
