import { describe, expect, it } from 'vitest';

import type { LensChartBucket, LensColumn } from '@/types';

import { filterColumns, MAX_BARS, MAX_SERIES, periodDate, planChartBars, sumColumns } from './lensChart';

function bucket(period: string, value: number, currency: string | null = null, rows = value): LensChartBucket {
  return { period, currency, value, rows };
}

function column(key: string, type: LensColumn['type']): LensColumn {
  return { key, label: key, type, description: '', required: false };
}

describe('planChartBars', () => {
  it('draws every month between the first and the last with rows, empty months at zero', () => {
    const plan = planChartBars([bucket('2026-01-01', 2), bucket('2026-04-01', 1)], 'month');

    expect(plan.series).toEqual([null]);
    expect(plan.bars).toEqual([
      { period: '2026-01-01', values: [2], rows: [2] },
      { period: '2026-02-01', values: [0], rows: [0] },
      { period: '2026-03-01', values: [0], rows: [0] },
      { period: '2026-04-01', values: [1], rows: [1] },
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

  it('has no bars and no totals without data', () => {
    expect(planChartBars([], 'month')).toEqual({
      series: [null],
      bars: [],
      totals: [0],
      otherCurrencies: { codes: [], rows: 0 },
      withoutCurrency: 0,
      truncated: false,
    });
  });

  it('draws each currency as its own bar in every period, never adding them up', () => {
    const plan = planChartBars(
      [bucket('2026-01-01', 30, 'USD', 3), bucket('2026-01-01', 99, 'EUR', 1), bucket('2026-02-01', 10, 'USD', 1)],
      'month',
    );

    expect(plan.series).toEqual(['EUR', 'USD']);
    expect(plan.bars).toEqual([
      { period: '2026-01-01', values: [99, 30], rows: [1, 3] },
      { period: '2026-02-01', values: [0, 10], rows: [0, 1] },
    ]);
    expect(plan.totals).toEqual([99, 40]);
  });

  it('draws the three currencies with the most rows and reports the rows of the rest', () => {
    const plan = planChartBars(
      [
        bucket('2026-01-01', 1, 'USD', 5),
        bucket('2026-01-01', 1, 'EUR', 4),
        bucket('2026-01-01', 1, 'GBP', 3),
        bucket('2026-01-01', 1, 'CHF', 2),
        bucket('2026-01-01', 1, 'JPY', 1),
      ],
      'month',
    );

    expect(plan.series).toHaveLength(MAX_SERIES);
    expect(plan.series).toEqual(['EUR', 'GBP', 'USD']);
    expect(plan.otherCurrencies).toEqual({ codes: ['CHF', 'JPY'], rows: 3 });
  });

  it('breaks a tie for the last drawn currency alphabetically', () => {
    const plan = planChartBars(
      [
        bucket('2026-01-01', 1, 'USD', 2),
        bucket('2026-01-01', 1, 'EUR', 2),
        bucket('2026-01-01', 1, 'GBP', 2),
        bucket('2026-01-01', 1, 'AUD', 2),
      ],
      'month',
    );

    expect(plan.series).toEqual(['AUD', 'EUR', 'GBP']);
  });

  it('draws amounts without a currency as plain numbers when no row has one', () => {
    const plan = planChartBars([bucket('2026-01-01', 8, null, 2)], 'month');

    expect(plan.series).toEqual([null]);
    expect(plan.bars).toEqual([{ period: '2026-01-01', values: [8], rows: [2] }]);
    expect(plan.withoutCurrency).toBe(0);
  });

  it('counts amounts without a currency as left out when a currency is drawn', () => {
    const plan = planChartBars([bucket('2026-01-01', 8, 'EUR', 2), bucket('2026-01-01', 3, null, 1)], 'month');

    expect(plan.series).toEqual(['EUR']);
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
    expect(plan.totals).toEqual([12]);
  });
});

describe('planChartBars with dates far from today', () => {
  it('ends on the last period of year 9999 without stepping past it', () => {
    const plan = planChartBars([bucket('2026-01-01', 1), bucket('9999-12-01', 2)], 'month');
    expect(plan.bars).toHaveLength(MAX_BARS);
    expect(plan.bars[plan.bars.length - 1]).toEqual({ period: '9999-12-01', values: [2], rows: [2] });
    expect(plan.truncated).toBe(true);
  });

  it('keeps the recent bars when one row is dated before the year 1000', () => {
    const plan = planChartBars([bucket('0100-01-01', 1), bucket('2026-03-01', 4)], 'month');
    expect(plan.bars[plan.bars.length - 1]).toEqual({ period: '2026-03-01', values: [4], rows: [4] });
    expect(plan.truncated).toBe(true);
  });

  it('steps the years before 100 as themselves, not as 19xx', () => {
    const plan = planChartBars([bucket('0049-01-01', 1), bucket('0050-01-01', 2)], 'year');
    expect(plan.bars.map((b) => b.period)).toEqual(['0049-01-01', '0050-01-01']);
    expect(periodDate('0050-01-01').getFullYear()).toBe(50);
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
