// The bar chart above a Lens's table: fetches the bars of the Lens's saved
// chart, draws them, and holds the chart's settings and remove button.
//
// The data is asked for again whenever the table's rows change (a run ended,
// a row was excluded or edited), the chart's settings change, or the Lens's
// columns change (a column the chart uses may be gone: the backend then
// refuses, and the panel shows why).

import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { useFormatters } from '@/hooks/useFormatters';
import * as api from '@/lib/api';
import { errorText, isAppErrorPayload } from '@/lib/errors';
import { useLensStore } from '@/stores/lensStore';
import { useLogStore } from '@/stores/logStore';
import type { Lens, LensChart, LensChartBucket, LensColumnFilter, LensRow } from '@/types';

import { LensChartBars } from './LensChartBars';
import { LensChartEditor } from './LensChartEditor';
import { planChartBars } from './lensChart';
import { useColumnLabel } from './useColumnLabel';

interface LensChartPanelProps {
  lens: Lens;
  /** The Lens's saved chart (`lens.chart`, known to be set). */
  chart: LensChart;
  /** The table's rows: a new array means the Lens's rows changed. */
  rows: LensRow[];
  /** The table's column filters: the chart draws only the rows they keep. */
  filters: LensColumnFilter[];
  editing: boolean;
  onEditingChange: (editing: boolean) => void;
}

export function LensChartPanel({ lens, chart, rows, filters, editing, onEditingChange }: LensChartPanelProps) {
  const { t } = useTranslation(['common', 'lenses']);
  const fmt = useFormatters();
  const setLensChart = useLensStore((s) => s.setLensChart);
  const columnLabel = useColumnLabel();
  const columns = lens.schema.columns;
  const chartKey = JSON.stringify(chart);
  // The buckets remember the Lens and settings they were drawn for: new
  // settings draw nothing until their own bars arrive, while a reload of the
  // same chart (rows or filters changed) keeps the old bars on screen.
  const dataKey = `${lens.id}|${chartKey}`;
  const [data, setData] = useState<{ key: string; buckets: LensChartBucket[] } | null>(null);
  const buckets = data?.key === dataKey ? data.buckets : null;
  const [error, setError] = useState<string | null>(null);
  const fetchSeq = useRef(0);

  const columnsKey = JSON.stringify(columns);
  const filtersKey = JSON.stringify(filters);
  // biome-ignore lint/correctness/useExhaustiveDependencies: chartKey, columnsKey, filtersKey and rows are refetch triggers (filters is read through filtersKey) — the backend reads the saved chart and the rows itself.
  useEffect(() => {
    const seq = ++fetchSeq.current;
    api
      .getLensChartData(lens.id, filters)
      .then((data) => {
        if (seq !== fetchSeq.current) return;
        setData({ key: dataKey, buckets: data });
        setError(null);
      })
      .catch((err) => {
        if (seq !== fetchSeq.current) return;
        setData(null);
        setError(errorText(err));
        // A chart that no longer fits the Lens's columns is shown in the panel;
        // anything else is a failure worth the output panel too.
        if (!(isAppErrorPayload(err) && err.code === 'invalid_input')) {
          useLogStore.getState().addLog('error', 'system', `Lens chart failed: ${errorText(err)}`);
        }
      });
  }, [lens.id, chartKey, columnsKey, filtersKey, rows]);

  const plan = useMemo(() => planChartBars(buckets ?? [], chart.period), [buckets, chart.period]);
  const valueColumn = columns.find((c) => c.key === chart.valueKey);
  const filterColumn = chart.filter ? columns.find((c) => c.key === chart.filter?.key) : undefined;
  const uniqueColumn = columns.find((c) => c.isUniqueKey);

  const formatValue = (value: number, currency: string | null) => {
    if (chart.aggregate === 'count') return fmt.number(value);
    if (currency) {
      return `${fmt.number(value, { minimumFractionDigits: 2, maximumFractionDigits: 2 })} ${currency}`;
    }
    return fmt.number(value, { maximumFractionDigits: 2 });
  };
  // One total per currency drawn: amounts in different currencies are never added up.
  const totalText = plan.series.map((currency, i) => formatValue(plan.totals[i] ?? 0, currency)).join(' · ');

  const title =
    chart.aggregate === 'sum'
      ? t(`lenses:chart.titleSum_${chart.period}`, {
          column: valueColumn ? columnLabel(valueColumn) : (chart.valueKey ?? ''),
        })
      : t(`lenses:chart.titleCount_${chart.period}`);
  const filterText = chart.filter
    ? `${filterColumn ? columnLabel(filterColumn) : chart.filter.key} = ${chart.filter.values.join(', ')}`
    : null;

  const save = (next: LensChart | null) =>
    setLensChart(lens.id, next).catch((err) => {
      useLogStore.getState().addLog('error', 'system', `Could not save the Lens chart: ${errorText(err)}`);
    });

  const notes = [
    plan.otherCurrencies.rows > 0 &&
      t('lenses:chart.otherCurrencies', {
        count: plan.otherCurrencies.rows,
        codes: plan.otherCurrencies.codes.join(', '),
      }),
    plan.withoutCurrency > 0 && t('lenses:chart.withoutCurrency', { count: plan.withoutCurrency }),
    plan.truncated && t('lenses:chart.truncated', { count: plan.bars.length }),
    uniqueColumn && t('lenses:chart.uniqueKey', { column: columnLabel(uniqueColumn) }),
  ].filter((n): n is string => typeof n === 'string');

  return (
    <div className="border-b border-gray-200 px-5 py-3" data-testid="lens-chart-panel">
      <div className="mb-2 flex flex-wrap items-baseline justify-between gap-2">
        <div className="min-w-0 text-xs text-gray-700">
          <span className="font-medium text-gray-900">{title}</span>
          {filterText && <span className="ml-2 text-gray-500">· {filterText}</span>}
          {buckets && plan.bars.length > 0 && (
            <span className="ml-2 tabular-nums text-gray-500">· {t('lenses:chart.total', { value: totalText })}</span>
          )}
        </div>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => onEditingChange(!editing)}
            className="rounded border border-gray-300 px-2 py-0.5 text-[11px] text-gray-800 hover:bg-gray-100"
          >
            {editing ? t('lenses:chart.done') : t('lenses:chart.edit')}
          </button>
          <button
            type="button"
            onClick={() => {
              onEditingChange(false);
              void save(null);
            }}
            className="rounded border border-gray-300 px-2 py-0.5 text-[11px] text-gray-800 hover:bg-gray-100"
          >
            {t('lenses:chart.remove')}
          </button>
        </div>
      </div>

      {editing && (
        <div className="mb-3">
          <LensChartEditor lensId={lens.id} columns={columns} chart={chart} onChange={(next) => void save(next)} />
        </div>
      )}

      {error ? (
        <p className="text-xs text-red-700">{t('lenses:chart.error', { error })}</p>
      ) : buckets === null ? (
        <p className="text-xs text-gray-500">{t('lenses:chart.loading')}</p>
      ) : plan.bars.length === 0 ? (
        <p className="text-xs text-gray-500">{t('lenses:chart.empty')}</p>
      ) : (
        <LensChartBars
          bars={plan.bars}
          series={plan.series}
          period={chart.period}
          formatValue={formatValue}
          ariaLabel={title}
        />
      )}

      {notes.length > 0 && !error && (
        <ul className="mt-2 space-y-0.5 text-[11px] text-gray-500">
          {notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      )}
    </div>
  );
}
