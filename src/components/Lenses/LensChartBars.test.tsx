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

function render(bars: ChartBar[]) {
  act(() => {
    root.render(<LensChartBars bars={bars} period="month" formatValue={(v) => `v${v}`} ariaLabel="chart" />);
  });
}

const totals = () => [...container.querySelectorAll('[data-testid="lens-chart-bar-total"]')].map((e) => e.textContent);

describe('LensChartBars', () => {
  it('writes the total of each period on top of its bar', () => {
    render([
      { period: '2026-11-01', value: 1, rows: 1 },
      { period: '2026-12-01', value: 0, rows: 0 },
      { period: '2027-01-01', value: 2, rows: 2 },
    ]);

    expect(totals()).toEqual(['v1', '', 'v2']);
  });

  it('leaves the totals to the hover readout when the bars are too many to label', () => {
    const bars = Array.from({ length: 30 }, (_, i) => ({
      period: `2026-${String((i % 12) + 1).padStart(2, '0')}-0${(i % 9) + 1}`,
      value: i + 1,
      rows: 1,
    }));
    render(bars);

    expect(totals()).toEqual([]);
  });
});
