// One bar per period and series (a currency each, side by side; amounts in
// different currencies are never stacked or added), scaled between the
// highest and the lowest value, with its total at its end. A negative period
// (refunds, credit notes) hangs below a zero line. Plain HTML/CSS columns: each column is the hover
// target (wider than its bar), and the readout line above the bars names the
// period and value under the pointer.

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

/** Series colours in fixed order, checked with the dataviz palette
 *  validator on the light and the dark surface (all pairs apart for every
 *  kind of colour vision). The bars carry their totals and a legend names
 *  each colour, so identity never rests on colour alone. */
const SERIES_COLOURS = ['bg-blue-500', 'bg-orange-600', 'bg-emerald-500'];

interface LensChartBarsProps {
  bars: ChartBar[];
  /** One entry per series (currency, or null for counts and numbers), in
   *  the order of each bar's `values`. */
  series: (string | null)[];
  period: LensChartPeriod;
  formatValue: (value: number, currency: string | null) => string;
  ariaLabel: string;
}

export function LensChartBars({ bars, series, period, formatValue, ariaLabel }: LensChartBarsProps) {
  const fmt = useFormatters();
  const [hovered, setHovered] = useState<{ bar: number; series: number } | null>(null);
  const max = Math.max(0, ...bars.flatMap((b) => b.values));
  const min = Math.min(0, ...bars.flatMap((b) => b.values));
  const span = max - min;
  // Where zero sits, as a share of the plot height from the bottom.
  const zero = span > 0 ? (-min / span) * 100 : 0;
  const labelEvery = Math.max(1, Math.ceil(bars.length / MAX_LABELS));
  const label = (key: string) => fmt.date(periodDate(key).getTime() / 1000, LABEL_FORMAT[period]);
  const hoveredBar = hovered === null ? undefined : bars[hovered.bar];
  const hoveredValue = hovered === null ? undefined : hoveredBar?.values[hovered.series];
  const hoveredCurrency = hovered === null ? null : (series[hovered.series] ?? null);
  const showTotals = bars.length * series.length <= MAX_TOTALS;
  const maxCurrency = series.length === 1 ? (series[0] ?? null) : null;

  return (
    <div>
      <div className="flex h-4 items-baseline justify-between text-[11px] tabular-nums text-gray-500">
        <span>
          {hoveredBar && hoveredValue !== undefined
            ? `${label(hoveredBar.period)} · ${formatValue(hoveredValue, hoveredCurrency)}`
            : ''}
        </span>
        {!showTotals && <span>{formatValue(max, maxCurrency)}</span>}
      </div>
      <div
        role="img"
        aria-label={ariaLabel}
        // Room under the plot for the figures of negative bars.
        className={`h-32 pt-4 ${min < 0 ? 'pb-4' : 'border-b border-gray-300'}`}
        onMouseLeave={() => setHovered(null)}
      >
        <div className="relative flex h-full items-end gap-1">
          {bars.map((b, i) => (
            <div key={b.period} className="flex h-full min-w-0 flex-1 items-end justify-center gap-0.5">
              {series.map((currency, j) => {
                const value = b.values[j] ?? 0;
                const isHovered = hovered?.bar === i && hovered.series === j;
                return (
                  <div
                    key={currency ?? 'value'}
                    data-testid="lens-chart-bar"
                    // Several currencies sit together as one group; a single
                    // series keeps the whole column as its hover target.
                    className={`flex h-full min-w-0 flex-1 items-end justify-center ${series.length > 1 ? 'max-w-10' : ''}`}
                    title={`${label(b.period)}: ${formatValue(value, currency)}`}
                    onMouseEnter={() => setHovered({ bar: i, series: j })}
                  >
                    <div className="relative h-full w-full max-w-10">
                      <div
                        data-testid="lens-chart-bar-fill"
                        // Capped so a chart with few periods keeps thin bars;
                        // its rounded end points away from the zero line.
                        className={`absolute inset-x-0 ${value < 0 ? 'rounded-b' : 'rounded-t'} ${
                          value !== 0
                            ? `${SERIES_COLOURS[j] ?? SERIES_COLOURS[0]} ${isHovered ? '' : 'opacity-90'}`
                            : ''
                        }`}
                        style={
                          value < 0
                            ? { top: `${100 - zero}%`, height: `${Math.max(1, (-value / span) * 100)}%` }
                            : // At least 1% so a small non-zero value stays visible next to a large one.
                              { bottom: `${zero}%`, height: value > 0 ? `${Math.max(1, (value / span) * 100)}%` : 0 }
                        }
                      >
                        {/* Several currencies: the figure alone fits over a bar of the
                          group; the legend, the colour and the hover name the currency. */}
                        {showTotals && (
                          <span
                            data-testid="lens-chart-bar-total"
                            className={`absolute left-1/2 -translate-x-1/2 whitespace-nowrap text-[10px] tabular-nums text-gray-600 ${
                              value < 0 ? 'top-full mt-0.5' : 'bottom-full mb-0.5'
                            }`}
                          >
                            {value !== 0 ? formatValue(value, series.length > 1 ? null : currency) : ''}
                          </span>
                        )}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          ))}
          {min < 0 && (
            <div
              data-testid="lens-chart-zero"
              aria-hidden="true"
              className="pointer-events-none absolute inset-x-0 border-t border-gray-300"
              style={{ bottom: `${zero}%` }}
            />
          )}
        </div>
      </div>
      <div className="mt-1 flex gap-1 text-[10px] text-gray-500">
        {bars.map((b, i) => (
          <div key={b.period} className="min-w-0 flex-1 overflow-visible whitespace-nowrap text-center">
            {i % labelEvery === 0 ? label(b.period) : ''}
          </div>
        ))}
      </div>
      {series.length > 1 && (
        <ul data-testid="lens-chart-legend" className="mt-2 flex flex-wrap gap-3 text-[11px] text-gray-600">
          {series.map((currency, j) => (
            <li key={currency ?? 'value'} className="flex items-center gap-1">
              <span aria-hidden="true" className={`inline-block h-2 w-2 rounded-sm ${SERIES_COLOURS[j]}`} />
              {currency}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
