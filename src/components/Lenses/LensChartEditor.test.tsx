import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts?.column ? `${key}:${opts.column}` : key),
    i18n: { language: 'en' },
  }),
}));

vi.mock('@/lib/api', () => ({
  getLensColumnValues: vi.fn(),
  // Native <select> controls, which the tests can drive.
  currentPlatform: () => 'macos',
}));

import * as api from '@/lib/api';
import type { LensChart, LensColumn } from '@/types';
import { LensChartEditor } from './LensChartEditor';

function column(key: string, type: LensColumn['type']): LensColumn {
  return { key, label: key.toUpperCase(), type, description: '', required: false };
}

const columns = [
  column('vendor', 'string'),
  column('kind', 'enum'),
  column('amount', 'currency'),
  column('qty', 'number'),
  column('notes', 'text'),
];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.mocked(api.getLensColumnValues).mockResolvedValue([
    { value: null, count: 1 },
    { value: 'new_invoice', count: 3 },
    { value: 'reminder', count: 2 },
  ]);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.clearAllMocks();
});

async function render(chart: LensChart, onChange = vi.fn()) {
  await act(async () => {
    root.render(<LensChartEditor lensId="lens-1" columns={columns} chart={chart} onChange={onChange} />);
  });
  return onChange;
}

const select = (label: string) => container.querySelector(`select[aria-label="${label}"]`) as HTMLSelectElement;

async function choose(label: string, value: string) {
  await act(async () => {
    const el = select(label);
    el.value = value;
    el.dispatchEvent(new Event('change', { bubbles: true }));
  });
}

const optionValues = (label: string) => [...select(label).querySelectorAll('option')].map((o) => o.value);

const COUNT: LensChart = { aggregate: 'count', period: 'month' };

describe('LensChartEditor', () => {
  it('offers counting, or summing a number or currency column', async () => {
    await render(COUNT);
    expect(optionValues('lenses:chart.measure')).toEqual(['count', 'sum:amount', 'sum:qty']);
  });

  it('saves a sum of the chosen column', async () => {
    const onChange = await render(COUNT);
    await choose('lenses:chart.measure', 'sum:amount');
    expect(onChange).toHaveBeenCalledWith({ aggregate: 'sum', valueKey: 'amount', period: 'month' });
  });

  it('saves the chosen period', async () => {
    const onChange = await render(COUNT);
    await choose('lenses:chart.period', 'week');
    expect(onChange).toHaveBeenCalledWith({ aggregate: 'count', period: 'week' });
  });

  it('filters on text and choice columns only', async () => {
    await render(COUNT);
    expect(optionValues('lenses:chart.filter')).toEqual(['', 'vendor', 'kind']);
  });

  it('asks for the values of a filter column and saves nothing until one is picked', async () => {
    const onChange = await render(COUNT);
    await choose('lenses:chart.filter', 'kind');
    expect(api.getLensColumnValues).toHaveBeenCalledWith('lens-1', 'kind');
    expect(onChange).not.toHaveBeenCalled();
    expect(optionValues('lenses:chart.filterValue')).toEqual(['', 'new_invoice', 'reminder']);

    await choose('lenses:chart.filterValue', 'new_invoice');
    expect(onChange).toHaveBeenCalledWith({
      aggregate: 'count',
      period: 'month',
      filter: { key: 'kind', values: ['new_invoice'], includeEmpty: false },
    });
  });

  it('disables the value list of a column without values', async () => {
    vi.mocked(api.getLensColumnValues).mockResolvedValueOnce([{ value: null, count: 4 }]);
    await render(COUNT);
    await choose('lenses:chart.filter', 'vendor');
    expect(select('lenses:chart.filterValue').disabled).toBe(true);
    expect(container.textContent).toContain('lenses:chart.noValues');
  });

  it('removes the filter with "No filter"', async () => {
    const onChange = await render({ ...COUNT, filter: { key: 'kind', values: ['reminder'], includeEmpty: false } });
    expect(select('lenses:chart.filterValue').value).toBe('reminder');
    await choose('lenses:chart.filter', '');
    expect(onChange).toHaveBeenCalledWith({ ...COUNT, filter: null });
  });
});
