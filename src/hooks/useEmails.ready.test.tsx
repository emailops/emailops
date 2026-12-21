import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { InboxQueryFilter } from '@/lib/inboxCategories';

vi.mock('@/lib/api', () => ({
  getEmails: vi.fn(async () => []),
  getEmailCount: vi.fn(async () => 0),
  listThreadSnoozes: vi.fn(async () => []),
  getJunkVerdicts: vi.fn(async () => []),
}));

import * as api from '@/lib/api';
import { useAccountStore } from '@/stores/accountStore';
import { useEmailStore } from '@/stores/emailStore';
import type { EmailCategory } from '@/types';
import { useEmails } from './useEmails';

const NO_CATEGORIES: EmailCategory[] = [];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  useAccountStore.setState({ activeAccountId: 'acc-1' });
  useEmailStore.getState().reset();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function Harness({ filter, ready }: { filter: InboxQueryFilter | null; ready: boolean }) {
  useEmails(NO_CATEGORIES, 'inbox', filter, ready);
  return null;
}

describe('useEmails ready gate', () => {
  it('waits until ready=true before issuing a single fetch with the settled filter', async () => {
    await act(async () => {
      root.render(<Harness filter={null} ready={false} />);
    });
    expect(api.getEmails).not.toHaveBeenCalled();

    // Even if the filter changes while still bootstrapping, no premature fetch runs.
    const settled: InboxQueryFilter = {
      category: 'primary',
      tagFilter: { includeGroups: [], excludeTags: [{ tagType: 'intent', tagValue: 'newsletter' }] },
    };
    await act(async () => {
      root.render(<Harness filter={settled} ready={false} />);
    });
    expect(api.getEmails).not.toHaveBeenCalled();

    // Once ready becomes true, exactly one fetch fires with the final filter.
    await act(async () => {
      root.render(<Harness filter={settled} ready={true} />);
    });
    expect(api.getEmails).toHaveBeenCalledTimes(1);
    expect(api.getEmails).toHaveBeenCalledWith(
      'acc-1',
      51,
      0,
      'inbox',
      false,
      expect.anything(),
      'primary',
      settled.tagFilter,
    );
  });
});
