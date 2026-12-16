// One bar per period, scaled to the tallest, with its total on top. Plain
// HTML/CSS columns: each column is the hover target (wider than its bar), and
// the readout line above the bars names the period and value under the
// pointer.

import { useState } from 'react';

import { useFormatters } from '@/hooks/useFormatters';
import type { LensChartPeriod } from '@/types';

import { type ChartBar, periodDate } from './lensChart';

/** Period labels shown on the x axis at most; the rest are skipped. */
const MAX_LABELS = 12;

/** Beyond this many bars a total on each one would overlap its neighbours:
 *  the hover readout and the scale give the values instead. */
const MAX_TOTALS = 24;

const LABEL_FORMAT: Record<LensChartPeriod, Intl.DateTimeFormatOptions> = {
  week: { day: 'numeric', month: 'short' },
  month: { month: 'short', year: '2-digit' },
  year: { year: 'numeric' },
};

interface LensChartBarsProps {
  bars: ChartBar[];
  period: LensChartPeriod;
  formatValue: (value: number) => string;
  ariaLabel: string;
}

export function LensChartBars({ bars, period, formatValue, ariaLabel }: LensChartBarsProps) {
  const fmt = useFormatters();
  const [hovered, setHovered] = useState<number | null>(null);
  const max = Math.max(0, ...bars.map((b) => b.value));
  const labelEvery = Math.max(1, Math.ceil(bars.length / MAX_LABELS));
  const label = (key: string) => fmt.date(periodDate(key).getTime() / 1000, LABEL_FORMAT[period]);
  const hoveredBar = hovered === null ? undefined : bars[hovered];
  const showTotals = bars.length <= MAX_TOTALS;

  return (
    <div>
      <div className="flex h-4 items-baseline justify-between text-[11px] tabular-nums text-gray-500">
        <span>{hoveredBar ? `${label(hoveredBar.period)} · ${formatValue(hoveredBar.value)}` : ''}</span>
        {!showTotals && <span>{formatValue(max)}</span>}
      </div>
      <div
        role="img"
        aria-label={ariaLabel}
        className="flex h-32 items-end gap-0.5 border-b border-gray-300 pt-4"
        onMouseLeave={() => setHovered(null)}
      >
        {bars.map((b, i) => (
          <div
            key={b.period}
            data-testid="lens-chart-bar"
            className="flex h-full min-w-0 flex-1 items-end justify-center"
            title={`${label(b.period)}: ${formatValue(b.value)}`}
            onMouseEnter={() => setHovered(i)}
          >
            <div
              // Capped so a chart with few periods keeps thin bars.
              className={`relative w-full max-w-10 rounded-t ${
                b.value > 0 ? (hovered === i ? 'bg-blue-600' : 'bg-blue-500') : ''
              }`}
              // At least 1% so a small non-zero value stays visible next to a large one.
              style={{ height: b.value > 0 && max > 0 ? `${Math.max(1, (b.value / max) * 100)}%` : 0 }}
            >
              {showTotals && (
                <span
                  data-testid="lens-chart-bar-total"
                  className="absolute bottom-full left-1/2 mb-0.5 -translate-x-1/2 whitespace-nowrap text-[10px] tabular-nums text-gray-600"
                >
                  {b.value > 0 ? formatValue(b.value) : ''}
                </span>
              )}
            </div>
          </div>
        ))}
      </div>
      <div className="mt-1 flex gap-0.5 text-[10px] text-gray-500">
        {bars.map((b, i) => (
          <div key={b.period} className="min-w-0 flex-1 overflow-visible whitespace-nowrap text-center">
            {i % labelEvery === 0 ? label(b.period) : ''}
          </div>
        ))}
      </div>
    </div>
  );
}
