import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts?.column ? `${key}:${opts.column}` : key),
    i18n: { language: 'en', getFixedT: () => (key: string) => key },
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
const valueButton = () => container.querySelector('button[aria-label="lenses:chart.filterValue"]') as HTMLButtonElement;
async function openValues() {
  await act(async () => valueButton().click());
}
const valueBoxes = () =>
  [...container.querySelectorAll('[data-testid="lens-chart-filter-values"] label')].map(
    (l) => [l.textContent, (l.querySelector('input') as HTMLInputElement).checked] as const,
  );
async function tick(value: string) {
  const box = [...container.querySelectorAll('[data-testid="lens-chart-filter-values"] label')]
    .find((l) => l.textContent?.startsWith(`${value} (`))
    ?.querySelector('input') as HTMLInputElement;
  await act(async () => box.click());
}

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

  it('asks for the values of a filter column and saves nothing until one is ticked', async () => {
    const onChange = await render(COUNT);
    await choose('lenses:chart.filter', 'kind');
    expect(api.getLensColumnValues).toHaveBeenCalledWith('lens-1', 'kind');
    expect(onChange).not.toHaveBeenCalled();
    await openValues();
    expect(valueBoxes().map(([label]) => label)).toEqual(['new_invoice (3)', 'reminder (2)']);

    await tick('new_invoice');
    expect(onChange).toHaveBeenCalledWith({
      aggregate: 'count',
      period: 'month',
      filter: { key: 'kind', values: ['new_invoice'], includeEmpty: false },
    });
  });

  it('keeps every ticked value, in the order of the list', async () => {
    const onChange = await render({ ...COUNT, filter: { key: 'kind', values: ['reminder'], includeEmpty: false } });
    await openValues();
    expect(valueBoxes()).toEqual([
      ['new_invoice (3)', false],
      ['reminder (2)', true],
    ]);

    await tick('new_invoice');
    expect(onChange).toHaveBeenCalledWith({
      ...COUNT,
      filter: { key: 'kind', values: ['new_invoice', 'reminder'], includeEmpty: false },
    });
  });

  it('removes the filter when its last value is unticked', async () => {
    const onChange = await render({ ...COUNT, filter: { key: 'kind', values: ['reminder'], includeEmpty: false } });
    await openValues();
    await tick('reminder');
    expect(onChange).toHaveBeenCalledWith({ ...COUNT, filter: null });
  });

  it('names the ticked values on the button', async () => {
    await render({ ...COUNT, filter: { key: 'kind', values: ['new_invoice', 'reminder'], includeEmpty: false } });
    expect(valueButton().textContent).toBe('new_invoice, reminder');
  });

  it('disables the value list of a column without values', async () => {
    vi.mocked(api.getLensColumnValues).mockResolvedValueOnce([{ value: null, count: 4 }]);
    await render(COUNT);
    await choose('lenses:chart.filter', 'vendor');
    expect(valueButton().disabled).toBe(true);
    expect(container.textContent).toContain('lenses:chart.noValues');
  });

  it('offers the summed column the Lens no longer has, so counting rows can replace it', async () => {
    const onChange = await render({ aggregate: 'sum', valueKey: 'gone', period: 'month' });
    expect(select('lenses:chart.measure').value).toBe('sum:gone');
    await choose('lenses:chart.measure', 'count');
    expect(onChange).toHaveBeenCalledWith({ aggregate: 'count', valueKey: null, period: 'month' });
  });

  it('offers the filter column the Lens no longer has, so "No filter" can replace it', async () => {
    const onChange = await render({ ...COUNT, filter: { key: 'gone', values: ['x'], includeEmpty: false } });
    expect(select('lenses:chart.filter').value).toBe('gone');
    await choose('lenses:chart.filter', '');
    expect(onChange).toHaveBeenCalledWith({ ...COUNT, filter: null });
  });

  it('drops the saved filter when another filter column is chosen', async () => {
    const onChange = await render({ ...COUNT, filter: { key: 'kind', values: ['reminder'], includeEmpty: false } });
    await choose('lenses:chart.filter', 'vendor');
    expect(onChange).toHaveBeenCalledWith({ ...COUNT, filter: null });
  });

  it('keeps a ticked value that no row has any more, so it can be unticked', async () => {
    const onChange = await render({
      ...COUNT,
      filter: { key: 'kind', values: ['retired'], includeEmpty: false },
    });
    await openValues();
    expect(valueBoxes()).toEqual([
      ['new_invoice (3)', false],
      ['reminder (2)', false],
      ['retired (0)', true],
    ]);
    await tick('reminder');
    expect(onChange).toHaveBeenCalledWith({
      ...COUNT,
      filter: { key: 'kind', values: ['reminder', 'retired'], includeEmpty: false },
    });
  });

  it('removes the filter with "No filter"', async () => {
    const onChange = await render({ ...COUNT, filter: { key: 'kind', values: ['reminder'], includeEmpty: false } });
    await choose('lenses:chart.filter', '');
    expect(onChange).toHaveBeenCalledWith({ ...COUNT, filter: null });
  });
});
