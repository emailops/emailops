// The settings of a Lens's bar chart: what each bar measures, how long a
// period is, and an optional filter keeping the rows where a column has one of
// the ticked values. Every complete change goes to `onChange`, which saves it.

import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Select } from '@/components/shared/Select';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { useLogStore } from '@/stores/logStore';
import type { LensChart, LensChartPeriod, LensColumn, LensColumnValueCount } from '@/types';

import { filterColumns, sumColumns } from './lensChart';

interface LensChartEditorProps {
  lensId: string;
  columns: LensColumn[];
  chart: LensChart;
  onChange: (chart: LensChart) => void;
}

const PERIODS: LensChartPeriod[] = ['week', 'month', 'year'];

export function LensChartEditor({ lensId, columns, chart, onChange }: LensChartEditorProps) {
  const { t } = useTranslation(['common', 'lenses']);
  // The filter column lives here until a value is ticked: a filter without a
  // value would keep no rows, so it is never saved.
  const [filterKey, setFilterKey] = useState(chart.filter?.key ?? '');
  const [values, setValues] = useState<LensColumnValueCount[] | null>(null);

  useEffect(() => {
    setFilterKey(chart.filter?.key ?? '');
  }, [chart.filter?.key]);

  useEffect(() => {
    if (!filterKey) {
      setValues(null);
      return;
    }
    let stale = false;
    setValues(null);
    api
      .getLensColumnValues(lensId, filterKey)
      .then((list) => {
        if (!stale) setValues(list.filter((v) => v.value !== null));
      })
      .catch((err) => {
        if (stale) return;
        setValues([]);
        useLogStore
          .getState()
          .addLog('error', 'system', `Could not list the values of "${filterKey}": ${errorText(err)}`);
      });
    return () => {
      stale = true;
    };
  }, [lensId, filterKey]);

  const measure = chart.aggregate === 'sum' && chart.valueKey ? `sum:${chart.valueKey}` : 'count';
  const ticked = chart.filter?.key === filterKey ? chart.filter.values : [];
  const noValues = values !== null && values.length === 0;
  const [valuesOpen, setValuesOpen] = useState(false);
  const valuesRef = useRef<HTMLDivElement>(null);

  // Escape or a click outside closes the value list; each tick is already saved.
  useEffect(() => {
    if (!valuesOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setValuesOpen(false);
    };
    const onDown = (e: MouseEvent) => {
      if (valuesRef.current && !valuesRef.current.contains(e.target as Node)) setValuesOpen(false);
    };
    window.addEventListener('keydown', onKey);
    document.addEventListener('mousedown', onDown);
    return () => {
      window.removeEventListener('keydown', onKey);
      document.removeEventListener('mousedown', onDown);
    };
  }, [valuesOpen]);

  // Ticking keeps the list's order; unticking the last value removes the
  // filter, which would otherwise keep no rows.
  const toggleValue = (value: string) => {
    const next = (values ?? [])
      .map((v) => v.value ?? '')
      .filter((v) => (v === value ? !ticked.includes(v) : ticked.includes(v)));
    onChange({
      ...chart,
      filter: next.length > 0 ? { key: filterKey, values: next, includeEmpty: false } : null,
    });
  };

  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-[11px] text-gray-600">
      <label className="flex items-center gap-1">
        {t('lenses:chart.measure')}
        <Select
          value={measure}
          options={[
            { value: 'count', label: t('lenses:chart.countRows') },
            ...sumColumns(columns).map((c) => ({
              value: `sum:${c.key}`,
              label: t('lenses:chart.sumOf', { column: c.label }),
            })),
          ]}
          onChange={(value) =>
            onChange(
              value === 'count'
                ? { ...chart, aggregate: 'count', valueKey: null }
                : { ...chart, aggregate: 'sum', valueKey: value.slice('sum:'.length) },
            )
          }
          ariaLabel={t('lenses:chart.measure')}
          size="xs"
        />
      </label>
      <label className="flex items-center gap-1">
        {t('lenses:chart.period')}
        <Select
          value={chart.period}
          options={PERIODS.map((p) => ({ value: p, label: t(`lenses:chart.${p}`) }))}
          onChange={(period) => onChange({ ...chart, period })}
          ariaLabel={t('lenses:chart.period')}
          size="xs"
        />
      </label>
      <label className="flex items-center gap-1">
        {t('lenses:chart.filter')}
        <Select
          value={filterKey}
          options={[
            { value: '', label: t('lenses:chart.noFilter') },
            ...filterColumns(columns).map((c) => ({ value: c.key, label: c.label })),
          ]}
          onChange={(key) => {
            setFilterKey(key);
            if (!key && chart.filter) onChange({ ...chart, filter: null });
          }}
          ariaLabel={t('lenses:chart.filter')}
          size="xs"
        />
      </label>
      {filterKey && (
        <div ref={valuesRef} className="relative flex items-center gap-1">
          =
          <button
            type="button"
            aria-label={t('lenses:chart.filterValue')}
            aria-expanded={valuesOpen}
            disabled={values === null || noValues}
            onClick={() => setValuesOpen((o) => !o)}
            className="max-w-[16rem] truncate rounded border border-gray-300 px-2 py-0.5 text-left text-[11px] text-gray-800 hover:bg-gray-100 disabled:opacity-50"
          >
            {ticked.length > 0 ? ticked.join(', ') : t('lenses:chart.pickValue')}
          </button>
          {noValues && <span className="text-gray-500">{t('lenses:chart.noValues')}</span>}
          {valuesOpen && values && (
            <div
              data-testid="lens-chart-filter-values"
              className="absolute top-full left-3 z-30 mt-1 max-h-64 min-w-[12rem] overflow-auto rounded border border-gray-300 bg-white p-1 shadow-xl"
            >
              {values.map((v) => (
                <label
                  key={v.value}
                  className="flex cursor-pointer items-center gap-2 rounded px-2 py-1 text-[11px] text-gray-800 hover:bg-gray-100"
                >
                  <input
                    type="checkbox"
                    checked={ticked.includes(v.value ?? '')}
                    onChange={() => toggleValue(v.value ?? '')}
                  />
                  {`${v.value} (${v.count})`}
                </label>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
