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

import { ALL_ACCOUNTS_ID, useAccountStore } from '@/stores/accountStore';
import { useEmailStore } from '@/stores/emailStore';
import type { Account, Email, EmailCategory, VirtualCategory } from '@/types';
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
  useAccountStore.setState({ accounts: [], activeAccountId: null });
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
  showInAllAccounts: true,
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
  showInAllAccounts: true,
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

    const renderedTabs = tabs();
    const labels = renderedTabs.map((t) => t.textContent);
    expect(labels).toEqual([
      'inbox:allCategories',
      'inbox:categoryFilter.primary',
      'inbox:categoryFilter.updates',
      'inbox:virtualCategories.presets.newsletters',
      'Product',
    ]);

    // Inactive tabs keep their own category text color; active tab adds its bottom border.
    expect(renderedTabs[1].className).toContain('text-blue-600');
    expect(renderedTabs[1].className).toContain('border-blue-600');
    expect(renderedTabs[2].className).toContain('text-amber-600');
    expect(renderedTabs[3].className).toContain('text-cyan-600');
    expect(renderedTabs[4].className).toContain('text-purple-600');

    await act(async () => renderedTabs[4].click());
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

  it('shows the top accounts banner in unified All-accounts mode for an account-scoped virtual tab only', async () => {
    const accounts: Account[] = [
      {
        id: 'acct-1',
        provider: 'gmail',
        email: 'work@example.com',
        name: 'Work',
        createdAt: 0,
        sortOrder: 0,
        enabled: true,
        syncFromTimestamp: null,
        color: 'blue',
      },
      {
        id: 'acct-2',
        provider: 'imap',
        email: 'personal@example.com',
        name: 'Personal',
        createdAt: 0,
        sortOrder: 1,
        enabled: true,
        syncFromTimestamp: null,
        color: 'emerald',
      },
    ];
    const workOnly: VirtualCategory = {
      ...product,
      id: 'vc-work',
      accountIds: ['acct-1'],
      showInAllAccounts: true,
    };

    // Unified mode + account-scoped tab -> banner appears naming "Work".
    useAccountStore.setState({ accounts, activeAccountId: ALL_ACCOUNTS_ID });
    await mount({
      accountId: ALL_ACCOUNTS_ID,
      virtualCategories: [newsletters, workOnly],
      activeTab: { kind: 'virtual', id: 'vc-work' },
    });
    const banner = container.querySelector('[data-testid="virtual-category-accounts-banner"]');
    expect(banner).not.toBeNull();
    expect(banner?.textContent).toContain('inbox:virtualCategories.appliesToAccounts');
    expect(banner?.textContent).toContain('Work');
    expect(banner?.textContent).not.toContain('Personal');

    // Unified mode + global tab -> no banner.
    await mount({
      accountId: ALL_ACCOUNTS_ID,
      virtualCategories: [newsletters, workOnly],
      activeTab: { kind: 'virtual', id: newsletters.id },
    });
    expect(container.querySelector('[data-testid="virtual-category-accounts-banner"]')).toBeNull();

    // Single-account mode + account-scoped tab -> no banner.
    useAccountStore.setState({ accounts, activeAccountId: 'acct-1' });
    await mount({
      accountId: 'acct-1',
      virtualCategories: [newsletters, workOnly],
      activeTab: { kind: 'virtual', id: 'vc-work' },
    });
    expect(container.querySelector('[data-testid="virtual-category-accounts-banner"]')).toBeNull();
  });

  it('renders capped unread badges (1..99 and 99+) on category and virtual tabs and omits zero counts', async () => {
    await mount({
      activeTab: { kind: 'category', category: 'primary' },
      tabUnreadCounts: {
        all: 100,
        'category:primary': 7,
        'category:updates': 0,
        'virtual:builtin-newsletters': 100,
        'virtual:vc-product': 3,
      },
    });

    const renderedTabs = tabs();
    expect(renderedTabs[0].querySelector('[data-testid="category-tab-unread-badge"]')?.textContent).toBe('99+');
    expect(renderedTabs[1].querySelector('[data-testid="category-tab-unread-badge"]')?.textContent).toBe('7');
    expect(renderedTabs[2].querySelector('[data-testid="category-tab-unread-badge"]')).toBeNull();
    expect(renderedTabs[3].querySelector('[data-testid="category-tab-unread-badge"]')?.textContent).toBe('99+');
    expect(renderedTabs[4].querySelector('[data-testid="category-tab-unread-badge"]')?.textContent).toBe('3');
  });
});
