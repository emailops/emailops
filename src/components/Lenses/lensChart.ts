// Pure planning for a Lens's bar chart: which columns it can use, and which
// bars to draw from the buckets the backend aggregated (`get_lens_chart_data`).
// The backend only returns periods that have rows, one bucket per period and
// currency; this fills the gaps, picks the currencies drawn side by side and
// caps the bar count. Amounts in different currencies are never added up.

import type { LensChart, LensChartBucket, LensChartPeriod, LensColumn } from '@/types';

/** The most bars drawn; older periods are left out (`truncated`). */
export const MAX_BARS = 60;

/** The most currencies drawn side by side: the three series colours stay
 *  apart for every kind of colour vision. Rows in further currencies are
 *  left out and named under the chart. */
export const MAX_SERIES = 3;

/** The chart a Lens gets from the Chart button: rows per month. */
export const DEFAULT_CHART: LensChart = { aggregate: 'count', period: 'month' };

/** Columns a chart can add up. */
export function sumColumns(columns: LensColumn[]): LensColumn[] {
  return columns.filter((c) => c.type === 'number' || c.type === 'currency');
}

/** Columns a chart can filter on, and the table can group by. */
export function filterColumns(columns: LensColumn[]): LensColumn[] {
  return columns.filter((c) => c.type === 'enum' || c.type === 'string');
}

/** One period: a value per series, in `ChartPlan.series` order. */
export interface ChartBar {
  /** First day of the period, `YYYY-MM-DD` in local time. */
  period: string;
  values: number[];
  rows: number[];
}

export interface ChartPlan {
  /** The currencies drawn, one series each, alphabetical so a series keeps
   *  its colour while filters change; `[null]` for counts and number sums. */
  series: (string | null)[];
  bars: ChartBar[];
  /** Each series' total over the drawn bars, in `series` order. */
  totals: number[];
  /** Rows in named currencies beyond the drawn ones, counted over every period. */
  otherCurrencies: { codes: string[]; rows: number };
  /** Rows without a currency left out because other rows have one. */
  withoutCurrency: number;
  /** True when periods older than the drawn bars were left out. */
  truncated: boolean;
}

export function planChartBars(buckets: LensChartBucket[], period: LensChartPeriod): ChartPlan {
  const currencies = drawnCurrencies(buckets);
  const series: (string | null)[] = currencies.length > 0 ? currencies : [null];
  const drawn = buckets.filter((b) => series.includes(b.currency));
  const others = buckets.filter((b) => b.currency !== null && !series.includes(b.currency));
  const otherCurrencies = {
    codes: [...new Set(others.map((b) => b.currency as string))].sort(),
    rows: others.reduce((n, b) => n + b.rows, 0),
  };
  const withoutCurrency =
    currencies.length === 0 ? 0 : buckets.filter((b) => b.currency === null).reduce((n, b) => n + b.rows, 0);

  const periods = [...new Set(drawn.map((b) => b.period))].sort();
  const bars: ChartBar[] = [];
  const first = periods[0];
  const last = periods[periods.length - 1];
  if (first && last) {
    for (let key = first; key <= last; key = nextPeriod(key, period)) {
      const inPeriod = series.map((c) => drawn.find((b) => b.period === key && b.currency === c));
      bars.push({
        period: key,
        values: inPeriod.map((b) => b?.value ?? 0),
        rows: inPeriod.map((b) => b?.rows ?? 0),
      });
    }
  }

  const truncated = bars.length > MAX_BARS;
  const shown = truncated ? bars.slice(-MAX_BARS) : bars;
  return {
    series,
    bars: shown,
    totals: series.map((_, i) => shown.reduce((sum, b) => sum + (b.values[i] ?? 0), 0)),
    otherCurrencies,
    withoutCurrency,
    truncated,
  };
}

/** The currencies with the most rows (ties: alphabetical), at most
 *  `MAX_SERIES`, in alphabetical order; empty when no bucket has one. */
function drawnCurrencies(buckets: LensChartBucket[]): string[] {
  const rows = new Map<string, number>();
  for (const b of buckets) {
    if (b.currency) rows.set(b.currency, (rows.get(b.currency) ?? 0) + b.rows);
  }
  return [...rows.entries()]
    .sort(([a, na], [b, nb]) => nb - na || a.localeCompare(b))
    .slice(0, MAX_SERIES)
    .map(([code]) => code)
    .sort();
}

/** The key of the period after `key`. Calendar arithmetic on local dates, so a
 *  week stays seven days across a daylight-saving change. */
function nextPeriod(key: string, period: LensChartPeriod): string {
  const [y, m, d] = key.split('-').map(Number) as [number, number, number];
  const next =
    period === 'week' ? new Date(y, m - 1, d + 7) : period === 'month' ? new Date(y, m, 1) : new Date(y + 1, 0, 1);
  return periodKey(next);
}

/** `YYYY-MM-DD` of a local date. */
function periodKey(date: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** The local date a period key names (never `new Date(key)`, which reads it as UTC). */
export function periodDate(key: string): Date {
  const [y, m, d] = key.split('-').map(Number) as [number, number, number];
  return new Date(y, m - 1, d);
}
