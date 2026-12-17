import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/hooks/useFormatters', () => ({
  useFormatters: () => ({ date: (ts: number) => `date:${ts}` }),
}));

import { LensChartBars } from './LensChartBars';
import type { ChartBar } from './lensChart';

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

function render(bars: ChartBar[], series: (string | null)[] = [null]) {
  act(() => {
    root.render(
      <LensChartBars
        bars={bars}
        series={series}
        period="month"
        formatValue={(v, currency) => `v${v}${currency ? ` ${currency}` : ''}`}
        ariaLabel="chart"
      />,
    );
  });
}

const totals = () => [...container.querySelectorAll('[data-testid="lens-chart-bar-total"]')].map((e) => e.textContent);

describe('LensChartBars', () => {
  it('writes the total of each period on top of its bar', () => {
    render([
      { period: '2026-11-01', values: [1], rows: [1] },
      { period: '2026-12-01', values: [0], rows: [0] },
      { period: '2027-01-01', values: [2], rows: [2] },
    ]);

    expect(totals()).toEqual(['v1', '', 'v2']);
  });

  it('draws a negative period below a zero line, with its figure', () => {
    render([
      { period: '2026-01-01', values: [100], rows: [1] },
      { period: '2026-02-01', values: [-50], rows: [1] },
    ]);

    expect(totals()).toEqual(['v100', 'v-50']);
    const fills = [...container.querySelectorAll<HTMLElement>('[data-testid="lens-chart-bar-fill"]')];
    // 150 between the highest and the lowest value: the zero line sits a third up.
    expect(fills.map((f) => [f.style.bottom, f.style.top, f.style.height])).toEqual([
      ['33.3333%', '', '66.6667%'],
      ['', '66.6667%', '33.3333%'],
    ]);
    expect(container.querySelector<HTMLElement>('[data-testid="lens-chart-zero"]')?.style.bottom).toBe('33.3333%');
  });

  it('leaves the totals to the hover readout when the bars are too many to label', () => {
    const bars = Array.from({ length: 30 }, (_, i) => ({
      period: `2026-${String((i % 12) + 1).padStart(2, '0')}-0${(i % 9) + 1}`,
      values: [i + 1],
      rows: [1],
    }));
    render(bars);

    expect(totals()).toEqual([]);
  });

  it('draws one bar per currency side by side in each period, each with its own figure', () => {
    render(
      [
        { period: '2026-11-01', values: [10, 20], rows: [1, 2] },
        { period: '2026-12-01', values: [0, 5], rows: [0, 1] },
      ],
      ['EUR', 'USD'],
    );

    expect(container.querySelectorAll('[data-testid="lens-chart-bar"]')).toHaveLength(4);
    // The legend names the currency; the figure alone fits over a bar of the group.
    expect(totals()).toEqual(['v10', 'v20', '', 'v5']);
    const titles = [...container.querySelectorAll('[data-testid="lens-chart-bar"]')].map((e) =>
      e.getAttribute('title'),
    );
    expect(titles[1]).toMatch(/: v20 USD$/);
  });

  it('names each currency in a legend beside its colour', () => {
    render([{ period: '2026-11-01', values: [10, 20], rows: [1, 2] }], ['EUR', 'USD']);

    const legend = [...container.querySelectorAll('[data-testid="lens-chart-legend"] li')].map((li) => li.textContent);
    expect(legend).toEqual(['EUR', 'USD']);
  });

  it('has no legend for a single series', () => {
    render([{ period: '2026-11-01', values: [10], rows: [1] }], ['EUR']);

    expect(container.querySelector('[data-testid="lens-chart-legend"]')).toBeNull();
  });
});
