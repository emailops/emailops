import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock('@/lib/api', () => ({
  currentPlatform: () => 'macos',
  getClassificationConfig: vi.fn(async () => ({
    enabled: true,
    classifyPrevious: false,
    intents: ['newsletter', 'feedback', 'question', 'bug'],
    topics: ['billing', 'support'],
    categories: ['primary'],
  })),
  getVirtualCategories: vi.fn(async () => []),
  saveVirtualCategories: vi.fn(async (list) => list),
  resetVirtualCategories: vi.fn(async () => []),
  autocompleteTagValues: vi.fn(async () => []),
}));

import * as api from '@/lib/api';
import { useAccountStore } from '@/stores/accountStore';
import { useVirtualCategoryStore } from '@/stores/virtualCategoryStore';
import type { Account, VirtualCategory } from '@/types';
import { VirtualCategoriesModal } from './VirtualCategoriesModal';

let container: HTMLDivElement;
let root: Root;

const testAccounts: Account[] = [
  {
    id: 'acc-1',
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
    id: 'acc-2',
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

beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  useAccountStore.setState({ accounts: testAccounts, activeAccountId: 'acc-1' });
  useVirtualCategoryStore.getState().reset();
  useVirtualCategoryStore.setState({ categories: [newsletters], loaded: true });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event('input', { bubbles: true }));
  input.dispatchEvent(new Event('change', { bubbles: true }));
}

describe('VirtualCategoriesModal', () => {
  it('creates a multi-tag OR virtual category with hideFromPrimary enabled by default', async () => {
    const onCreated = vi.fn();
    await act(async () => {
      root.render(<VirtualCategoriesModal open onClose={vi.fn()} tagSuggestions={[]} onCreated={onCreated} />);
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-new-btn"]')?.click();
    });

    const nameInput = container.querySelector<HTMLInputElement>('[data-testid="vc-name-input"]');
    const tagInput = container.querySelector<HTMLInputElement>('[data-testid="vc-tag-value-input"]');
    const addBtn = container.querySelector<HTMLButtonElement>('[data-testid="vc-add-tag-btn"]');
    const hideBox = container.querySelector<HTMLInputElement>('[data-testid="vc-hide-from-primary-checkbox"]');

    expect(hideBox?.checked).toBe(true);

    await act(async () => {
      if (nameInput) setInputValue(nameInput, 'Product');
      if (tagInput) setInputValue(tagInput, 'feedback');
    });
    await act(async () => addBtn?.click());

    await act(async () => {
      if (tagInput) setInputValue(tagInput, 'bug');
    });
    await act(async () => addBtn?.click());

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-save-btn"]')?.click();
    });

    expect(api.saveVirtualCategories).toHaveBeenCalledTimes(1);
    const saved = vi.mocked(api.saveVirtualCategories).mock.calls[0][0];
    expect(saved).toHaveLength(2);
    expect(saved[1]).toMatchObject({
      name: 'Product',
      hideFromPrimary: true,
      tags: [
        { tagType: 'intent', tagValue: 'feedback' },
        { tagType: 'intent', tagValue: 'bug' },
      ],
    });
    expect(onCreated).toHaveBeenCalledWith(saved[1]);
  });

  it('shows a validation error banner when trying to save without a name', async () => {
    await act(async () => {
      root.render(
        <VirtualCategoriesModal
          open
          onClose={vi.fn()}
          initialTags={[{ tagType: 'intent', tagValue: 'bug' }]}
          tagSuggestions={[]}
        />,
      );
    });

    // Opened straight in editor mode with pre-filled tag chip
    expect(container.querySelector('[data-testid="vc-selected-tags"]')?.textContent).toContain('bug');

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-save-btn"]')?.click();
    });

    expect(container.querySelector('[data-testid="vc-error-banner"]')?.textContent).toBe(
      'inbox:virtualCategories.errors.nameRequired',
    );
    expect(api.saveVirtualCategories).not.toHaveBeenCalled();
  });

  it('deletes an existing virtual category', async () => {
    await act(async () => {
      root.render(<VirtualCategoriesModal open onClose={vi.fn()} tagSuggestions={[]} />);
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-delete-builtin-newsletters"]')?.click();
    });

    expect(api.saveVirtualCategories).toHaveBeenCalledWith([]);
  });

  it('blocks mutations when load failed so stored categories cannot be overwritten, and allows retry', async () => {
    useVirtualCategoryStore.setState({
      categories: [],
      loaded: true,
      isLoading: false,
      loadError: 'Stored virtual categories are corrupt',
      error: 'Stored virtual categories are corrupt',
    });

    await act(async () => {
      root.render(<VirtualCategoriesModal open onClose={vi.fn()} tagSuggestions={[]} />);
    });

    expect(container.querySelector('[data-testid="vc-error-banner"]')?.textContent).toContain(
      'Stored virtual categories are corrupt',
    );
    expect(container.querySelector<HTMLButtonElement>('[data-testid="vc-new-btn"]')?.disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>('[data-testid="vc-preset-newsletters"]')?.disabled).toBe(true);
    expect(api.saveVirtualCategories).not.toHaveBeenCalled();

    // Retrying a successful load restores the categories and re-enables actions.
    vi.mocked(api.getVirtualCategories).mockResolvedValueOnce([newsletters]);
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-retry-load-btn"]')?.click();
    });
    expect(container.querySelector('[data-testid="vc-error-banner"]')).toBeNull();
    expect(container.querySelector<HTMLButtonElement>('[data-testid="vc-new-btn"]')?.disabled).toBe(false);
  });

  it('offers explicit Reset to defaults recovery when stored JSON is permanently corrupt', async () => {
    useVirtualCategoryStore.setState({
      categories: [],
      loaded: true,
      isLoading: false,
      loadError: 'Stored virtual categories are corrupt',
      error: 'Stored virtual categories are corrupt',
    });
    vi.mocked(api.resetVirtualCategories).mockResolvedValueOnce([newsletters]);

    await act(async () => {
      root.render(<VirtualCategoriesModal open onClose={vi.fn()} tagSuggestions={[]} />);
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-reset-defaults-btn"]')?.click();
    });

    expect(api.resetVirtualCategories).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-testid="vc-error-banner"]')).toBeNull();
    expect(useVirtualCategoryStore.getState().categories).toEqual([newsletters]);
  });

  it('allows scoping a virtual category to selected account(s) and rejects empty selection', async () => {
    await act(async () => {
      root.render(<VirtualCategoriesModal open onClose={vi.fn()} tagSuggestions={[]} />);
    });

    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-new-btn"]')?.click();
    });

    const nameInput = container.querySelector<HTMLInputElement>('[data-testid="vc-name-input"]');
    const tagInput = container.querySelector<HTMLInputElement>('[data-testid="vc-tag-value-input"]');
    const addBtn = container.querySelector<HTMLButtonElement>('[data-testid="vc-add-tag-btn"]');

    await act(async () => {
      if (nameInput) setInputValue(nameInput, 'Work Support');
      if (tagInput) setInputValue(tagInput, 'feedback');
    });
    await act(async () => addBtn?.click());

    // Switch to Selected accounts — active account `acc-1` is pre-checked.
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-scope-selected-btn"]')?.click();
    });
    const cb1 = container.querySelector<HTMLInputElement>('[data-testid="vc-account-checkbox-acc-1"]');
    const cb2 = container.querySelector<HTMLInputElement>('[data-testid="vc-account-checkbox-acc-2"]');
    const showInAllBox = container.querySelector<HTMLInputElement>('[data-testid="vc-show-in-all-accounts-checkbox"]');
    expect(cb1?.checked).toBe(true);
    expect(cb2?.checked).toBe(false);
    // "Show in All accounts" defaults to checked.
    expect(showInAllBox?.checked).toBe(true);

    // Unchecking all accounts must block save with validation error.
    await act(async () => cb1?.click());
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-save-btn"]')?.click();
    });
    expect(container.querySelector('[data-testid="vc-error-banner"]')?.textContent).toBe(
      'inbox:virtualCategories.errors.accountsRequired',
    );
    expect(api.saveVirtualCategories).not.toHaveBeenCalled();

    // Check acc-2, uncheck showInAllAccounts, and save.
    await act(async () => cb2?.click());
    await act(async () => showInAllBox?.click());
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-testid="vc-save-btn"]')?.click();
    });

    expect(api.saveVirtualCategories).toHaveBeenCalledTimes(1);
    const saved = vi.mocked(api.saveVirtualCategories).mock.calls[0][0];
    expect(saved[1].accountIds).toEqual(['acc-2']);
    expect(saved[1].showInAllAccounts).toBe(false);
  });

  it('autocompletes company tags with debounce when Company type is selected and supports keyboard/click selection', async () => {
    vi.useFakeTimers();
    try {
      vi.mocked(api.autocompleteTagValues).mockResolvedValue(['github', 'gitlab', 'mygithub']);

      await act(async () => {
        root.render(<VirtualCategoriesModal open onClose={vi.fn()} tagSuggestions={[]} />);
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>('[data-testid="vc-new-btn"]')?.click();
      });

      // Pick Company in the tag type Select (native <select> on macOS).
      const typeSelect = container.querySelector<HTMLSelectElement>('[data-testid="vc-tag-type-select"]');
      expect(typeSelect).not.toBeNull();
      await act(async () => {
        if (typeSelect) {
          const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')?.set;
          setter?.call(typeSelect, 'company');
          typeSelect.dispatchEvent(new Event('change', { bubbles: true }));
        }
      });

      const tagInput = container.querySelector<HTMLInputElement>('[data-testid="vc-tag-value-input"]');
      expect(tagInput?.placeholder).toBe('inbox:virtualCategories.companyValuePlaceholder');

      // Rapid keystrokes coalesce into a single debounced backend call.
      await act(async () => {
        tagInput?.focus();
        if (tagInput) setInputValue(tagInput, 'g');
      });
      await act(async () => {
        if (tagInput) setInputValue(tagInput, 'gi');
      });
      await act(async () => {
        if (tagInput) setInputValue(tagInput, 'git');
      });
      expect(api.autocompleteTagValues).not.toHaveBeenCalled();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(160);
      });

      expect(api.autocompleteTagValues).toHaveBeenCalledTimes(1);
      expect(api.autocompleteTagValues).toHaveBeenCalledWith('company', 'git', [], 12);
      const listbox = document.querySelector('[data-testid="vc-company-autocomplete"]');
      expect(listbox).not.toBeNull();
      expect(document.querySelector('[data-testid="vc-company-option-github"]')).not.toBeNull();
      expect(document.querySelector('[data-testid="vc-company-option-gitlab"]')).not.toBeNull();

      // ArrowDown -> highlights second item ("gitlab") -> Enter picks it and closes dropdown.
      await act(async () => {
        tagInput?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }));
      });
      await act(async () => {
        tagInput?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
      });

      expect(container.querySelector('[data-testid="vc-selected-tags"]')?.textContent).toContain('gitlab');
      expect(document.querySelector('[data-testid="vc-company-autocomplete"]')).toBeNull();

      // Typing again excludes already-selected "gitlab" from the autocomplete options.
      await act(async () => {
        if (tagInput) setInputValue(tagInput, 'git');
        await vi.advanceTimersByTimeAsync(160);
      });
      expect(document.querySelector('[data-testid="vc-company-option-gitlab"]')).toBeNull();
      expect(document.querySelector('[data-testid="vc-company-option-github"]')).not.toBeNull();

      // MouseDown on "github" adds it cleanly.
      await act(async () => {
        document
          .querySelector<HTMLButtonElement>('[data-testid="vc-company-option-github"]')
          ?.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true }));
      });
      expect(container.querySelector('[data-testid="vc-selected-tags"]')?.textContent).toContain('github');
    } finally {
      vi.useRealTimers();
    }
  });
});
