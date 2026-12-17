import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => {
      const args = Object.entries(opts ?? {})
        .map(([k, v]) => `${k}=${v}`)
        .join(',');
      return args ? `${key}(${args})` : key;
    },
    i18n: { language: 'en', getFixedT: () => (key: string) => key },
  }),
}));

vi.mock('@/hooks/useFormatters', () => ({
  useFormatters: () => ({
    number: (n: number) => String(n),
    date: (ts: number) => `date:${ts}`,
  }),
}));

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

// The real errorText needs an initialised i18n; the backend's English message stands in.
vi.mock('@/lib/errors', () => ({
  errorText: (e: unknown) => (e as { message: string }).message,
  isAppErrorPayload: (e: unknown) => typeof e === 'object' && e !== null && 'code' in e,
}));

vi.mock('@/lib/api', () => ({
  getLensChartData: vi.fn(),
  setLensChart: vi.fn(),
  getLensColumnValues: vi.fn(() => Promise.resolve([])),
  currentPlatform: () => 'macos',
}));

import * as api from '@/lib/api';
import { useLogStore } from '@/stores/logStore';
import type { Lens, LensChart, LensChartBucket, LensColumnFilter, LensRow } from '@/types';
import { LensChartPanel } from './LensChartPanel';

const COUNT: LensChart = { aggregate: 'count', period: 'month' };

function lens(chart: LensChart, uniqueKey = false): Lens {
  return {
    id: 'lens-1',
    name: 'Contacts',
    icon: null,
    templateKey: null,
    accountId: null,
    scope: {},
    schema: {
      columns: [
        { key: 'email', label: 'Email', type: 'string', description: '', required: false, isUniqueKey: uniqueKey },
        { key: 'amount', label: 'Amount', type: 'currency', description: '', required: false },
      ],
    },
    promptText: '',
    promptVersion: 1,
    modelProvider: null,
    modelName: null,
    isEnabled: true,
    sortOrder: 0,
    createdAt: 0,
    updatedAt: 0,
    chart,
  };
}

function bucket(period: string, value: number, currency: string | null = null): LensChartBucket {
  return { period, currency, value, rows: 1 };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.mocked(api.getLensChartData).mockResolvedValue([bucket('2026-01-01', 2), bucket('2026-03-01', 3)]);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.clearAllMocks();
});

async function render(l: Lens, rows: LensRow[] = [], filters: LensColumnFilter[] = []) {
  await act(async () => {
    root.render(
      <LensChartPanel
        lens={l}
        chart={l.chart as LensChart}
        rows={rows}
        filters={filters}
        editing={false}
        onEditingChange={() => {}}
      />,
    );
  });
}

const bars = () => container.querySelectorAll('[data-testid="lens-chart-bar"]');

describe('LensChartPanel', () => {
  it("draws the saved chart's bars with the empty months at zero, and the total", async () => {
    await render(lens(COUNT));
    expect(api.getLensChartData).toHaveBeenCalledWith('lens-1', []);
    expect(bars()).toHaveLength(3);
    expect(container.textContent).toContain('lenses:chart.titleCount_month');
    expect(container.textContent).toContain('lenses:chart.total(value=5)');
  });

  it('draws nothing of the old chart while the bars of new settings load', async () => {
    await render(lens(COUNT));
    expect(bars()).toHaveLength(3);
    vi.mocked(api.getLensChartData).mockReturnValueOnce(new Promise(() => {}));

    await render(lens({ ...COUNT, period: 'week' }));

    expect(bars()).toHaveLength(0);
  });

  it('keeps the bars on screen while the same chart reloads its rows', async () => {
    await render(lens(COUNT));
    vi.mocked(api.getLensChartData).mockReturnValueOnce(new Promise(() => {}));

    await render(lens(COUNT), []);

    expect(bars()).toHaveLength(3);
  });

  it("draws only the rows the table's column filters keep", async () => {
    const filters: LensColumnFilter[] = [{ key: 'kind', values: ['new_invoice'], includeEmpty: false }];
    await render(lens(COUNT), [], filters);
    expect(api.getLensChartData).toHaveBeenCalledWith('lens-1', filters);
  });

  it('asks again when the rows of the table change', async () => {
    const l = lens(COUNT);
    await render(l, []);
    await render(l, []);
    expect(api.getLensChartData).toHaveBeenCalledTimes(2);
  });

  it('drops an answer overtaken by a newer one', async () => {
    let resolveOld!: (b: LensChartBucket[]) => void;
    vi.mocked(api.getLensChartData)
      .mockReturnValueOnce(
        new Promise((r) => {
          resolveOld = r;
        }),
      )
      .mockResolvedValueOnce([bucket('2026-01-01', 7)]);
    const l = lens(COUNT);
    await render(l, []);
    await render(l, []);
    await act(async () => resolveOld([bucket('2026-01-01', 1), bucket('2026-02-01', 1)]));
    expect(bars()).toHaveLength(1);
    expect(container.textContent).toContain('lenses:chart.total(value=7)');
  });

  it('totals each currency on its own, never adding them up', async () => {
    vi.mocked(api.getLensChartData).mockResolvedValue([
      bucket('2026-01-01', 10, 'EUR'),
      bucket('2026-01-01', 99, 'USD'),
      bucket('2026-02-01', 5, 'USD'),
    ]);
    await render(lens({ aggregate: 'sum', valueKey: 'amount', period: 'month' }));
    expect(container.textContent).toContain('lenses:chart.total(value=10 EUR · 104 USD)');
    expect(bars()).toHaveLength(4);
  });

  it('names the rows in currencies beyond the three drawn', async () => {
    vi.mocked(api.getLensChartData).mockResolvedValue([
      { period: '2026-01-01', currency: 'EUR', value: 5, rows: 4 },
      { period: '2026-01-01', currency: 'USD', value: 5, rows: 3 },
      { period: '2026-01-01', currency: 'GBP', value: 5, rows: 2 },
      bucket('2026-01-01', 99, 'CHF'),
    ]);
    await render(lens({ aggregate: 'sum', valueKey: 'amount', period: 'month' }));
    expect(container.textContent).toContain('lenses:chart.otherCurrencies(count=1,codes=CHF)');
  });

  it('says a Lens with a unique key counts one row per value', async () => {
    await render(lens(COUNT, true));
    expect(container.textContent).toContain('lenses:chart.uniqueKey(column=Email)');
  });

  it('shows why a chart cannot be drawn instead of bars', async () => {
    vi.mocked(api.getLensChartData).mockRejectedValue({
      code: 'invalid_input',
      params: { detail: 'The chart adds up the column "amount", which this Lens does not have' },
      message: 'Invalid input: The chart adds up the column "amount", which this Lens does not have',
    });
    await render(lens({ aggregate: 'sum', valueKey: 'amount', period: 'month' }));
    expect(bars()).toHaveLength(0);
    expect(container.textContent).toContain('which this Lens does not have');
  });

  it('logs a save the backend refused', async () => {
    const addLog = vi.spyOn(useLogStore.getState(), 'addLog');
    vi.mocked(api.setLensChart).mockRejectedValue({ code: 'database', message: 'disk full' });
    await render(lens(COUNT));
    const remove = [...container.querySelectorAll('button')].find(
      (b) => b.textContent === 'lenses:chart.remove',
    ) as HTMLButtonElement;
    await act(async () => remove.click());
    expect(addLog).toHaveBeenCalledWith('error', 'system', expect.stringContaining('disk full'));
  });

  it('removes the chart', async () => {
    vi.mocked(api.setLensChart).mockResolvedValue({ ...lens(COUNT), chart: null });
    await render(lens(COUNT));
    const remove = [...container.querySelectorAll('button')].find(
      (b) => b.textContent === 'lenses:chart.remove',
    ) as HTMLButtonElement;
    await act(async () => remove.click());
    expect(api.setLensChart).toHaveBeenCalledWith('lens-1', null);
  });
});
