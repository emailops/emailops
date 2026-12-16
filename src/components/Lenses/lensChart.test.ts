import { describe, expect, it } from 'vitest';

import type { LensChartBucket, LensColumn } from '@/types';

import { filterColumns, MAX_BARS, planChartBars, sumColumns } from './lensChart';

function bucket(period: string, value: number, currency: string | null = null, rows = value): LensChartBucket {
  return { period, currency, value, rows };
}

function column(key: string, type: LensColumn['type']): LensColumn {
  return { key, label: key, type, description: '', required: false };
}

describe('planChartBars', () => {
  it('draws every month between the first and the last with rows, empty months at zero', () => {
    const plan = planChartBars([bucket('2026-01-01', 2), bucket('2026-04-01', 1)], 'month');

    expect(plan.bars).toEqual([
      { period: '2026-01-01', value: 2, rows: 2 },
      { period: '2026-02-01', value: 0, rows: 0 },
      { period: '2026-03-01', value: 0, rows: 0 },
      { period: '2026-04-01', value: 1, rows: 1 },
    ]);
  });

  it('steps weeks by seven calendar days, also across a daylight-saving change', () => {
    const plan = planChartBars([bucket('2026-03-23', 1), bucket('2026-04-06', 1)], 'week');

    expect(plan.bars.map((b) => b.period)).toEqual(['2026-03-23', '2026-03-30', '2026-04-06']);
  });

  it('steps years and months across the turn of the year', () => {
    expect(planChartBars([bucket('2025-01-01', 1), bucket('2027-01-01', 1)], 'year').bars.map((b) => b.period)).toEqual(
      ['2025-01-01', '2026-01-01', '2027-01-01'],
    );
    expect(
      planChartBars([bucket('2025-12-01', 1), bucket('2026-01-01', 1)], 'month').bars.map((b) => b.period),
    ).toEqual(['2025-12-01', '2026-01-01']);
  });

  it('has no bars and a zero total without data', () => {
    expect(planChartBars([], 'month')).toEqual({
      bars: [],
      currency: null,
      otherCurrencies: { codes: [], rows: 0 },
      withoutCurrency: 0,
      truncated: false,
      total: 0,
    });
  });

  it('draws the currency with the most rows and reports the rows left out', () => {
    const plan = planChartBars(
      [
        bucket('2026-01-01', 30, 'EUR', 3),
        bucket('2026-01-01', 99, 'USD', 1),
        bucket('2026-02-01', 10, 'EUR', 1),
        bucket('2026-02-01', 5, 'GBP', 1),
      ],
      'month',
    );

    expect(plan.currency).toBe('EUR');
    expect(plan.bars).toEqual([
      { period: '2026-01-01', value: 30, rows: 3 },
      { period: '2026-02-01', value: 10, rows: 1 },
    ]);
    expect(plan.otherCurrencies).toEqual({ codes: ['GBP', 'USD'], rows: 2 });
    expect(plan.total).toBe(40);
  });

  it('draws amounts without a currency as plain numbers when no row has one', () => {
    const plan = planChartBars([bucket('2026-01-01', 8, null, 2)], 'month');

    expect(plan.currency).toBeNull();
    expect(plan.bars).toEqual([{ period: '2026-01-01', value: 8, rows: 2 }]);
    expect(plan.withoutCurrency).toBe(0);
  });

  it('breaks a tie between currencies alphabetically', () => {
    const plan = planChartBars([bucket('2026-01-01', 1, 'USD', 2), bucket('2026-01-01', 1, 'EUR', 2)], 'month');

    expect(plan.currency).toBe('EUR');
  });

  it('counts amounts without a currency as left out when another currency is drawn', () => {
    const plan = planChartBars([bucket('2026-01-01', 8, 'EUR', 2), bucket('2026-01-01', 3, null, 1)], 'month');

    expect(plan.currency).toBe('EUR');
    expect(plan.otherCurrencies).toEqual({ codes: [], rows: 0 });
    expect(plan.withoutCurrency).toBe(1);
  });

  it('keeps only the most recent bars and totals what is drawn', () => {
    const buckets = [bucket('2020-01-01', 100)];
    for (let m = 1; m <= 12; m++) {
      buckets.push(bucket(`2026-${String(m).padStart(2, '0')}-01`, 1));
    }

    const plan = planChartBars(buckets, 'month');

    expect(plan.bars).toHaveLength(MAX_BARS);
    expect(plan.truncated).toBe(true);
    expect(plan.bars[plan.bars.length - 1]?.period).toBe('2026-12-01');
    expect(plan.total).toBe(12);
  });
});

describe('eligible columns', () => {
  const columns = [
    column('vendor', 'string'),
    column('kind', 'enum'),
    column('amount', 'currency'),
    column('qty', 'number'),
    column('notes', 'text'),
    column('due', 'date'),
  ];

  it('sums only number and currency columns', () => {
    expect(sumColumns(columns).map((c) => c.key)).toEqual(['amount', 'qty']);
  });

  it('filters and groups by enum and string columns', () => {
    expect(filterColumns(columns).map((c) => c.key)).toEqual(['vendor', 'kind']);
  });
});
