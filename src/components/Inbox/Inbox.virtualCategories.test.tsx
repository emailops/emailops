import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));
vi.mock('@/lib/api', () => ({
  getEmailTagsBatch: vi.fn(async () => []),
  getJunkConfig: vi.fn(async () => null),
  getPref: vi.fn(async () => null),
  setPref: vi.fn(async () => {}),
  getJunkVerdicts: vi.fn(async () => []),
  setJunkConfig: vi.fn(async () => {}),
  setJunkFeedback: vi.fn(async () => {}),
}));
vi.mock('./VirtualEmailList', () => ({
  VirtualEmailList: ({
    emails,
    emptyStateAction,
  }: {
    emails: { id: string }[];
    emptyStateAction?: { label: string; onClick: () => void };
  }) => (
    <div>
      <ul>
        {emails.map((e) => (
          <li key={e.id} data-testid="row">
            {e.id}
          </li>
        ))}
      </ul>
      {emails.length === 0 && emptyStateAction && (
        <button type="button" data-testid="empty-action" onClick={emptyStateAction.onClick}>
          {emptyStateAction.label}
        </button>
      )}
    </div>
  ),
}));
vi.mock('./InboxSearchBox', () => ({ InboxSearchBox: () => null }));

import { useEmailStore } from '@/stores/emailStore';
import type { Email, EmailCategory, VirtualCategory } from '@/types';
import { Inbox } from './Inbox';

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  useEmailStore.getState().reset();
});

const email = (id: string, category: EmailCategory) => ({ id, accountId: 'acct-1', threadId: id, category }) as Email;

const newsletters: VirtualCategory = {
  id: 'builtin-newsletters',
  name: 'Newsletters',
  tags: [{ tagType: 'intent', tagValue: 'newsletter' }],
  hideFromPrimary: true,
  color: 'cyan',
  enabled: true,
  accountIds: [],
};

const product: VirtualCategory = {
  id: 'vc-product',
  name: 'Product',
  tags: [
    { tagType: 'intent', tagValue: 'feedback' },
    { tagType: 'intent', tagValue: 'bug' },
    { tagType: 'intent', tagValue: 'question' },
  ],
  hideFromPrimary: true,
  color: 'purple',
  enabled: true,
  accountIds: [],
};

async function mount(props: Partial<Parameters<typeof Inbox>[0]> = {}) {
  await act(async () => {
    root.render(
      <Inbox
        emails={[]}
        isLoading={false}
        isSyncing={false}
        syncProgress={null}
        isLoadingMore={false}
        hasMore={false}
        selectedEmailId={null}
        onSelectEmail={() => {}}
        onLoadMore={() => {}}
        accountId="acct-1"
        selectedCategories={new Set<EmailCategory>(['primary'])}
        onSelectCategories={() => {}}
        availableCategories={['primary', 'updates']}
        virtualCategories={[newsletters, product]}
        showTagFilterControls
        disableAutoSelect
        {...props}
      />,
    );
  });
}

const tabs = () => [...container.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
const rows = () => [...container.querySelectorAll('[data-testid="row"]')].map((r) => r.textContent);

describe('Inbox virtual category tabs & tag filter bar', () => {
  it('renders virtual categories alongside provider tabs and selects them', async () => {
    const onSelectTab = vi.fn();
    await mount({
      activeTab: { kind: 'category', category: 'primary' },
      onSelectTab,
    });

    const labels = tabs().map((t) => t.textContent);
    expect(labels).toEqual([
      'inbox:allCategories',
      'inbox:categoryFilter.primary',
      'inbox:categoryFilter.updates',
      'inbox:virtualCategories.presets.newsletters',
      'Product',
    ]);

    await act(async () => tabs()[4].click());
    expect(onSelectTab).toHaveBeenCalledWith({ kind: 'virtual', id: 'vc-product' });
  });

  it('keeps rows from every provider category visible when a virtual category tab is active', async () => {
    await mount({
      emails: [email('p1', 'primary'), email('u1', 'updates'), email('pr1', 'promotions')],
      activeTab: { kind: 'virtual', id: 'builtin-newsletters' },
    });

    expect(rows()).toEqual(['p1', 'u1', 'pr1']);
  });

  it('gives IMAP accounts (no provider categories) All | Primary | virtual tabs', async () => {
    await mount({
      showCategoryFilter: false,
      availableCategories: undefined,
      activeTab: { kind: 'category', category: 'primary' },
    });

    expect(tabs().map((t) => t.textContent)).toEqual([
      'inbox:allCategories',
      'inbox:categoryFilter.primary',
      'inbox:virtualCategories.presets.newsletters',
      'Product',
    ]);
  });

  it('toggles the collapsible tag filter bar and offers Clear tag filters in empty state', async () => {
    const onToggleTagBar = vi.fn();
    const onClearTagChips = vi.fn();
    await mount({
      emails: [],
      activeTab: { kind: 'category', category: 'primary' },
      tagBarOpen: false,
      onToggleTagBar,
      tagSuggestions: [{ type: 'intent', value: 'bug', count: 3 }],
      selectedTagChips: [{ tagType: 'intent', tagValue: 'bug' }],
      onToggleTagChip: vi.fn(),
      onClearTagChips,
    });

    // Bar stays visible when at least one chip is active, even if tagBarOpen=false
    expect(container.querySelector('[data-testid="inbox-tag-filter-bar"]')).not.toBeNull();

    const toggle = container.querySelector<HTMLButtonElement>('[data-testid="inbox-tag-filter-toggle"]');
    expect(toggle?.textContent).toContain('1');
    await act(async () => toggle?.click());
    expect(onToggleTagBar).toHaveBeenCalled();

    const emptyAction = container.querySelector<HTMLButtonElement>('[data-testid="empty-action"]');
    expect(emptyAction?.textContent).toBe('inbox:tagFilterBar.clearFilters');
    await act(async () => emptyAction?.click());
    expect(onClearTagChips).toHaveBeenCalled();
  });
});
