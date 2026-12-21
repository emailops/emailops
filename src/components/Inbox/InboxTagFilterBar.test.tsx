import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import type { SmartFilter, TagCriterion } from '@/types';
import { InboxTagFilterBar } from './InboxTagFilterBar';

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
});

const suggestions: SmartFilter[] = [
  { type: 'sender', value: 'alice@example.com', count: 10 }, // ignored (not a tag)
  { type: 'priority', value: 'urgent', count: 5 },
  { type: 'intent', value: 'feedback', count: 8 },
  { type: 'intent', value: 'bug', count: 4 },
  { type: 'topic', value: 'billing', count: 6 },
];

async function mount(props: Partial<Parameters<typeof InboxTagFilterBar>[0]> = {}) {
  await act(async () => {
    root.render(
      <InboxTagFilterBar
        suggestions={suggestions}
        selectedChips={[]}
        disabled={false}
        onToggleChip={vi.fn()}
        onClearChips={vi.fn()}
        {...props}
      />,
    );
  });
}

describe('InboxTagFilterBar', () => {
  it('renders only classified tag chips (excludes sender/domain suggestions) and toggles them', async () => {
    const onToggleChip = vi.fn();
    await mount({ onToggleChip });

    expect(container.querySelector('[data-testid="tag-chip-sender-alice@example.com"]')).toBeNull();
    const feedbackChip = container.querySelector<HTMLButtonElement>('[data-testid="tag-chip-intent-feedback"]');
    expect(feedbackChip).not.toBeNull();
    expect(feedbackChip?.getAttribute('aria-pressed')).toBe('false');

    await act(async () => feedbackChip?.click());
    expect(onToggleChip).toHaveBeenCalledWith({ tagType: 'intent', tagValue: 'feedback' });
  });

  it('shows Save as tab and Clear buttons when chips are selected', async () => {
    const onClearChips = vi.fn();
    const onSaveAsVirtualCategory = vi.fn();
    const selected: TagCriterion[] = [
      { tagType: 'intent', tagValue: 'feedback' },
      { tagType: 'intent', tagValue: 'bug' },
    ];
    await mount({ selectedChips: selected, onClearChips, onSaveAsVirtualCategory });

    const feedbackChip = container.querySelector<HTMLButtonElement>('[data-testid="tag-chip-intent-feedback"]');
    expect(feedbackChip?.getAttribute('aria-pressed')).toBe('true');

    const saveBtn = container.querySelector<HTMLButtonElement>('[data-testid="save-chips-as-tab-btn"]');
    expect(saveBtn).not.toBeNull();
    await act(async () => saveBtn?.click());
    expect(onSaveAsVirtualCategory).toHaveBeenCalledWith(selected);

    const clearBtn = container.querySelector<HTMLButtonElement>('[data-testid="clear-tag-chips-btn"]');
    await act(async () => clearBtn?.click());
    expect(onClearChips).toHaveBeenCalled();
  });

  it('shows empty hint when no tag suggestions exist', async () => {
    await mount({ suggestions: [] });
    expect(container.textContent).toContain('inbox:tagFilterBar.empty');
  });
});
