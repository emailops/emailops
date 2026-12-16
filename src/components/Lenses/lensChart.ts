// Pure planning for a Lens's bar chart: which columns it can use, and which
// bars to draw from the buckets the backend aggregated (`get_lens_chart_data`).
// The backend only returns periods that have rows, one bucket per period and
// currency; this fills the gaps, picks one currency and caps the bar count.

import type { LensChart, LensChartBucket, LensChartPeriod, LensColumn } from '@/types';

/** The most bars drawn; older periods are left out (`truncated`). */
export const MAX_BARS = 60;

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

export interface ChartBar {
  /** First day of the period, `YYYY-MM-DD` in local time. */
  period: string;
  value: number;
  rows: number;
}

export interface ChartPlan {
  bars: ChartBar[];
  /** The currency the bars are in; null for counts and number sums. */
  currency: string | null;
  /** Rows in other named currencies, counted over every period. */
  otherCurrencies: { codes: string[]; rows: number };
  /** Rows without a currency left out because other rows have one. */
  withoutCurrency: number;
  /** True when periods older than the drawn bars were left out. */
  truncated: boolean;
  /** Sum of the drawn bars. */
  total: number;
}

export function planChartBars(buckets: LensChartBucket[], period: LensChartPeriod): ChartPlan {
  const currency = dominantCurrency(buckets);
  const drawn = buckets.filter((b) => b.currency === currency);
  const others = buckets.filter((b) => b.currency !== null && b.currency !== currency);
  const otherCurrencies = {
    codes: [...new Set(others.map((b) => b.currency as string))].sort(),
    rows: others.reduce((n, b) => n + b.rows, 0),
  };
  const withoutCurrency =
    currency === null ? 0 : buckets.filter((b) => b.currency === null).reduce((n, b) => n + b.rows, 0);

  const byPeriod = new Map(drawn.map((b) => [b.period, b]));
  const periods = [...byPeriod.keys()].sort();
  const bars: ChartBar[] = [];
  const first = periods[0];
  const last = periods[periods.length - 1];
  if (first && last) {
    for (let key = first; key <= last; key = nextPeriod(key, period)) {
      const b = byPeriod.get(key);
      bars.push({ period: key, value: b?.value ?? 0, rows: b?.rows ?? 0 });
    }
  }

  const truncated = bars.length > MAX_BARS;
  const shown = truncated ? bars.slice(-MAX_BARS) : bars;
  return {
    bars: shown,
    currency,
    otherCurrencies,
    withoutCurrency,
    truncated,
    total: shown.reduce((sum, b) => sum + b.value, 0),
  };
}

/** The currency with the most rows (ties: alphabetical); null when no bucket has one. */
function dominantCurrency(buckets: LensChartBucket[]): string | null {
  const rows = new Map<string, number>();
  for (const b of buckets) {
    if (b.currency) rows.set(b.currency, (rows.get(b.currency) ?? 0) + b.rows);
  }
  let best: string | null = null;
  for (const [code, n] of [...rows.entries()].sort(([a], [b]) => a.localeCompare(b))) {
    if (best === null || n > (rows.get(best) ?? 0)) best = code;
  }
  return best;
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
