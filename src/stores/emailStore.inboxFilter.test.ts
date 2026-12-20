import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { InboxQueryFilter } from '@/lib/inboxCategories';
import { selectHasMore } from '@/lib/listPaging';
import type { Email } from '@/types';

vi.mock('@/lib/api', () => ({
  getEmails: vi.fn(),
  getEmailCount: vi.fn(),
  getEmailById: vi.fn(),
  getEmailInboxPosition: vi.fn(),
  getThread: vi.fn(async () => []),
  getEmailBody: vi.fn(async () => ''),
  markAsRead: vi.fn(async () => {}),
  listThreadSnoozes: vi.fn(async () => []),
  getJunkVerdicts: vi.fn(async () => []),
  listThreads: vi.fn(),
}));

import * as api from '@/lib/api';
import { useAccountStore } from './accountStore';
import { useEmailStore } from './emailStore';

const makeEmail = (id: string): Email => ({
  id,
  accountId: 'acc-1',
  threadId: `t-${id}`,
  messageId: null,
  subject: `Sub ${id}`,
  sender: 'Alice',
  senderEmail: 'alice@example.com',
  recipients: [],
  cc: [],
  body: '',
  snippet: '',
  timestamp: 1000,
  isRead: true,
  triageStatus: null,
  category: 'primary',
  mailbox: 'inbox',
  isSent: false,
  isStarred: false,
});

describe('emailStore inboxFilter integration', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useEmailStore.getState().reset();
    useEmailStore.setState({ lastInboxFilter: null });
  });

  it('passes category and tagFilter to getEmails using limit+1 without calling getEmailCount', async () => {
    const fiftyOne = Array.from({ length: 51 }, (_, i) => makeEmail(`e-${i}`));
    vi.mocked(api.getEmails).mockResolvedValue(fiftyOne);

    const filter: InboxQueryFilter = {
      category: null,
      tagFilter: {
        includeGroups: [[{ tagType: 'intent', tagValue: 'newsletter' }]],
        excludeTags: [],
      },
    };

    await useEmailStore.getState().fetchEmails('acc-1', null, [], false, 'inbox', filter);

    expect(api.getEmailCount).not.toHaveBeenCalled();
    expect(api.getEmails).toHaveBeenCalledWith(
      'acc-1',
      51,
      0,
      'inbox',
      false,
      expect.anything(),
      null,
      filter.tagFilter,
    );
    expect(useEmailStore.getState().emails).toHaveLength(50);
    expect(selectHasMore(useEmailStore.getState().paging)).toBe(true);
  });

  it('sets hasMore=false when filtered page returns <= limit rows and preserves filter on retryList', async () => {
    const filter: InboxQueryFilter = {
      category: 'primary',
      tagFilter: {
        includeGroups: [],
        excludeTags: [{ tagType: 'intent', tagValue: 'newsletter' }],
      },
    };

    vi.mocked(api.getEmails).mockRejectedValueOnce(new Error('DB busy'));
    await useEmailStore.getState().fetchEmails('acc-1', null, [], false, 'inbox', filter);
    expect(useEmailStore.getState().listError).toContain('DB busy');

    vi.mocked(api.getEmails).mockResolvedValueOnce([makeEmail('p-1'), makeEmail('p-2')]);
    await useEmailStore.getState().retryList('acc-1', 'inbox');

    expect(api.getEmails).toHaveBeenLastCalledWith(
      'acc-1',
      51,
      0,
      'inbox',
      false,
      expect.anything(),
      'primary',
      filter.tagFilter,
    );
    expect(useEmailStore.getState().emails.map((e) => e.id)).toEqual(['p-1', 'p-2']);
    expect(selectHasMore(useEmailStore.getState().paging)).toBe(false);
  });

  it('ignores inboxFilter on non-inbox views such as sent', async () => {
    vi.mocked(api.getEmails).mockResolvedValue([makeEmail('s-1')]);
    vi.mocked(api.getEmailCount).mockResolvedValue(1);

    const filter: InboxQueryFilter = {
      category: 'primary',
      tagFilter: {
        includeGroups: [[{ tagType: 'intent', tagValue: 'newsletter' }]],
        excludeTags: [],
      },
    };

    await useEmailStore.getState().fetchEmails('acc-1', null, [], false, 'sent', filter);

    expect(api.getEmailCount).toHaveBeenCalledWith('acc-1', 'sent', false);
    expect(api.getEmails).toHaveBeenCalledWith('acc-1', 50, 0, 'sent', false, expect.anything());
  });

  it('pages loadMoreEmails with PAGE_SIZE+1, advances offset, and tracks exact hasMore', async () => {
    const filter: InboxQueryFilter = {
      category: null,
      tagFilter: {
        includeGroups: [[{ tagType: 'intent', tagValue: 'newsletter' }]],
        excludeTags: [],
      },
    };
    const page1 = Array.from({ length: 51 }, (_, i) => makeEmail(`p1-${i}`));
    const page2 = Array.from({ length: 12 }, (_, i) => makeEmail(`p2-${i}`));
    vi.mocked(api.getEmails).mockResolvedValueOnce(page1).mockResolvedValueOnce(page2);

    await useEmailStore.getState().fetchEmails('acc-1', null, [], false, 'inbox', filter);
    expect(useEmailStore.getState().emails).toHaveLength(50);
    expect(selectHasMore(useEmailStore.getState().paging)).toBe(true);

    await useEmailStore.getState().loadMoreEmails('acc-1', null, [], 'inbox', filter);
    expect(api.getEmails).toHaveBeenLastCalledWith(
      'acc-1',
      51,
      50,
      'inbox',
      false,
      expect.anything(),
      null,
      filter.tagFilter,
    );
    expect(useEmailStore.getState().emails).toHaveLength(62);
    expect(selectHasMore(useEmailStore.getState().paging)).toBe(false);
  });

  it('keeps navigateToEmail pagination and silent sync refresh unfiltered while navigationMode is active', async () => {
    useAccountStore.setState({ activeAccountId: 'acc-1' });
    const focused = { ...makeEmail('u-5'), category: 'updates' as const };
    const initialList = Array.from({ length: 50 }, (_, i) => (i === 5 ? focused : makeEmail(`e-${i}`)));
    const nextPage = [makeEmail('e-50'), makeEmail('e-51')];

    vi.mocked(api.getEmailById).mockResolvedValue(focused);
    vi.mocked(api.getEmailInboxPosition).mockResolvedValue(0);
    vi.mocked(api.getEmailCount).mockResolvedValue(120);
    vi.mocked(api.getEmails)
      .mockResolvedValueOnce(initialList) // navigateToEmail
      .mockResolvedValueOnce(nextPage) // loadMoreEmails in navigationMode
      .mockResolvedValueOnce([...initialList, ...nextPage]); // silent sync refresh in navigationMode

    await useEmailStore.getState().navigateToEmail('acc-1', focused.id);
    expect(useEmailStore.getState().navigationMode).toBe(true);

    const primaryFilter: InboxQueryFilter = {
      category: 'primary',
      tagFilter: { includeGroups: [], excludeTags: [{ tagType: 'intent', tagValue: 'newsletter' }] },
    };

    // Scrolling past the navigated slice must continue unfiltered at offset 50.
    await useEmailStore.getState().loadMoreEmails('acc-1', null, [], 'inbox', primaryFilter);
    expect(api.getEmails).toHaveBeenNthCalledWith(2, 'acc-1', 50, 50, 'inbox', false, expect.anything());
    expect(useEmailStore.getState().emails.map((e) => e.id)).toContain(focused.id);

    // Background sync silent refresh must stay unfiltered so the focused Updates email stays listed.
    await useEmailStore.getState().fetchEmails('acc-1', null, [], true, 'inbox', primaryFilter);
    expect(api.getEmails).toHaveBeenNthCalledWith(3, 'acc-1', 52, 0, 'inbox', false, expect.anything());
    expect(useEmailStore.getState().emails.map((e) => e.id)).toContain(focused.id);
  });
});
