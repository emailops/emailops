import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { language: 'en', getFixedT: () => (key: string) => key },
  }),
}));

import type { LensColumn, LensRow } from '@/types';
import { LensTable } from './LensTable';

const columns: LensColumn[] = [{ key: 'vendor', label: 'Vendor', type: 'string', description: '', required: false }];

function row(emailId: string, subject: string): LensRow {
  return {
    lensId: 'lens-1',
    emailId,
    accountId: 'acc-1',
    emailSubject: subject,
    emailSender: 'Sender',
    emailTimestamp: 1_700_000_000,
    data: { vendor: 'Acme' },
    hasOverrides: false,
    promptVersion: 1,
    extractedAt: 0,
    status: 'ok',
    errorMessage: null,
  } as LensRow;
}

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

function render(onOpenRow: (r: LensRow) => void, selectedEmailId: string | null) {
  act(() => {
    root.render(
      <LensTable
        columns={columns}
        rows={[row('e1', 'First invoice'), row('e2', 'Second invoice')]}
        sort={null}
        onSortChange={() => {}}
        onOverride={() => {}}
        onReextract={() => {}}
        onExclude={() => {}}
        onInclude={() => {}}
        isExcludedView={false}
        onOpenRow={onOpenRow}
        selectedEmailId={selectedEmailId}
        lensId="lens-1"
        columnFilters={[]}
        onColumnFilter={() => {}}
      />,
    );
  });
}

const bodyRow = (subject: string) =>
  [...container.querySelectorAll('tbody tr')].find((tr) => tr.textContent?.includes(subject)) as HTMLTableRowElement;

describe('LensTable row selection', () => {
  it('opens the email of the row whose subject is clicked', () => {
    const onOpenRow = vi.fn();
    render(onOpenRow, null);
    const subject = [...container.querySelectorAll('button')].find((b) => b.textContent?.includes('Second invoice'));
    act(() => subject?.click());
    expect(onOpenRow).toHaveBeenCalledWith(expect.objectContaining({ emailId: 'e2' }));
  });

  it('marks the row whose email is open', () => {
    render(() => {}, 'e2');
    expect(bodyRow('Second invoice').getAttribute('aria-selected')).toBe('true');
    expect(bodyRow('First invoice').getAttribute('aria-selected')).toBe('false');
  });
});
