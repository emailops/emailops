// cmd+k is a search and a launcher: as you type, places the query names (a
// view, an account, a folder…) list above the mail results, and Enter opens
// the highlighted one. Search syntax keeps the plain mail search.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));

vi.mock('@/lib/api', () => ({
  getJunkVerdicts: vi.fn(async () => ({})),
  listThreads: vi.fn(async () => ({ emails: [], threadLatestAt: {}, nextCursor: null, parsedQuery: null })),
  autocompleteSenders: vi.fn(async () => []),
}));

import * as api from '@/lib/api';
import { accountColorSwatchClass } from '@/lib/colors';
import type { PaletteItem } from '@/lib/commandPalette';
import { SearchBar } from './SearchBar';

const ITEMS: PaletteItem[] = [
  {
    id: 'view:sent',
    kind: 'view',
    label: 'Sent',
    hint: 'View',
    keywords: ['sent'],
    target: { type: 'view', view: 'sent' },
  },
  {
    id: 'calendar',
    kind: 'view',
    label: 'Calendar',
    hint: 'View',
    keywords: ['calendar'],
    target: { type: 'calendar' },
  },
];

let container: HTMLDivElement;
let root: Root;
const onNavigate = vi.fn();
const onApplySearch = vi.fn();
const onClose = vi.fn();

beforeEach(() => {
  vi.useFakeTimers();
  onNavigate.mockClear();
  onApplySearch.mockClear();
  onClose.mockClear();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  render(ITEMS);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

function input() {
  return container.querySelector('input') as HTMLInputElement;
}

function type(query: string) {
  act(() => {
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    setValue?.call(input(), query);
    input().dispatchEvent(new Event('input', { bubbles: true }));
  });
}

function press(key: string, init: KeyboardEventInit = {}) {
  act(() => {
    input().dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init }));
  });
}

function render(items: PaletteItem[]) {
  act(() => {
    root.render(
      <SearchBar
        accountId="acct-1"
        view="inbox"
        paletteItems={items}
        onNavigate={onNavigate}
        onSelectEmail={() => {}}
        onApplySearch={onApplySearch}
        onClose={onClose}
      />,
    );
  });
}

function rows() {
  return Array.from(container.querySelectorAll('[data-testid="palette-row"]'));
}

describe('SearchBar navigation rows', () => {
  it('lists the matching places on the key press, before the mail search runs', () => {
    type('se');
    expect(rows().map((r) => r.textContent)).toEqual(['SentView', 'inbox:palette.searchMail']);
  });

  it('opens the highlighted place on Enter', () => {
    type('sen');
    press('Enter');
    expect(onNavigate).toHaveBeenCalledWith({ type: 'view', view: 'sent' });
    expect(onClose).toHaveBeenCalled();
    expect(onApplySearch).not.toHaveBeenCalled();
  });

  it('searches mail on Enter when no place matches', () => {
    type('invoice');
    press('Enter');
    expect(onApplySearch).toHaveBeenCalledWith('invoice');
    expect(onNavigate).not.toHaveBeenCalled();
  });

  it('moves the highlight with the arrow keys', () => {
    type('sen');
    press('ArrowDown');
    press('Enter');
    expect(onApplySearch).toHaveBeenCalledWith('sen');
    expect(onNavigate).not.toHaveBeenCalled();
  });

  it('wraps the highlight at both ends', () => {
    type('sen'); // rows: Sent, search
    press('ArrowUp'); // wraps to the last row
    expect(rows()[1].className).toContain('bg-primary-50');
    press('ArrowDown'); // wraps back to the first
    press('Enter');
    expect(onNavigate).toHaveBeenCalledWith({ type: 'view', view: 'sent' });
  });

  it('starts from the first row again when the query changes', () => {
    type('sen');
    press('ArrowDown');
    type('sent');
    press('Enter');
    expect(onNavigate).toHaveBeenCalledWith({ type: 'view', view: 'sent' });
  });

  it('opens a place on click, not on the press alone', () => {
    type('cal');
    act(() => {
      rows()[0].dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }));
    });
    // Dragging off before release cancels, as with any button.
    expect(onNavigate).not.toHaveBeenCalled();
    act(() => {
      rows()[0].dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
    });
    expect(onNavigate).toHaveBeenCalledWith({ type: 'calendar' });
    expect(onClose).toHaveBeenCalled();
  });

  it('leaves Enter and the arrows to the IME while composing', () => {
    type('se');
    press('ArrowDown', { isComposing: true });
    press('Enter', { isComposing: true });
    press('Enter', { keyCode: 229 });
    expect(onNavigate).not.toHaveBeenCalled();
    expect(onApplySearch).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    // The composing ArrowDown did not move the highlight: Enter opens row 0.
    press('Enter');
    expect(onNavigate).toHaveBeenCalledWith({ type: 'view', view: 'sent' });
  });

  it('keeps the places when a sender lookup answers after the query moved on', async () => {
    let answer: (s: api.SenderSuggestion[]) => void = () => {};
    vi.mocked(api.autocompleteSenders).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          answer = resolve;
        }),
    );
    type('from:a');
    type('sent');
    await act(async () => {
      answer([{ email: 'ana@acme.test', name: 'Ana' }]);
    });
    expect(rows().length).toBeGreaterThan(0);
    press('Enter');
    expect(onNavigate).toHaveBeenCalledWith({ type: 'view', view: 'sent' });
  });

  it('runs the row it shows highlighted when the places shrink while open', () => {
    type('se');
    press('ArrowDown'); // highlight the search row (index 1)
    render([]); // e.g. a refetch emptied the list: only the search row is left
    expect(rows()[0].className).toContain('bg-primary-50');
    press('Enter');
    expect(onApplySearch).toHaveBeenCalledWith('se');
  });

  it('shows an account in its colour, as the mail list does', () => {
    render([
      ...ITEMS,
      {
        id: 'account:acc-1',
        kind: 'account',
        label: 'ulises@example.com',
        hint: 'Account',
        keywords: [],
        color: 'emerald',
        target: { type: 'account', accountId: 'acc-1' },
      },
    ]);
    type('ulises');
    const dot = rows()[0].querySelector('[data-testid="palette-account-color"]');
    expect(dot?.className).toContain(accountColorSwatchClass('emerald'));
    type('sent');
    expect(rows()[0].querySelector('[data-testid="palette-account-color"]')).toBeNull();
  });

  it('shows no places for search syntax', () => {
    type('from:sent');
    expect(rows()).toEqual([]);
  });
});
