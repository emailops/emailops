import { beforeEach, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', () => ({}));

import { useEmailStore } from './emailStore';

beforeEach(() => useEmailStore.setState({ tabs: [], activeTabId: null }));

it('gives messages opened in the same millisecond their own tab', () => {
  vi.spyOn(Date, 'now').mockReturnValue(1);
  useEmailStore.getState().openComposeTab('acc-1', ['a@example.com']);
  useEmailStore.getState().openComposeTab('acc-1', ['b@example.com']);
  const ids = useEmailStore.getState().tabs.map((tab) => tab.id);
  expect(new Set(ids).size).toBe(2);
});
