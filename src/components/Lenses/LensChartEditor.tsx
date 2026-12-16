// The settings of a Lens's bar chart: what each bar measures, how long a
// period is, and an optional "column = value" filter. Every complete change
// goes to `onChange`, which saves it.

import { useEffect, useState } from 'react';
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
  // The filter column lives here until a value is picked: a filter without a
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
  const savedValue = chart.filter?.key === filterKey ? (chart.filter.values[0] ?? '') : '';
  const noValues = values !== null && values.length === 0;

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
        <label className="flex items-center gap-1">
          =
          <Select
            value={savedValue}
            placeholder={noValues ? t('lenses:chart.noValues') : t('lenses:chart.pickValue')}
            options={(values ?? []).map((v) => ({ value: v.value ?? '', label: `${v.value} (${v.count})` }))}
            onChange={(value) =>
              onChange({ ...chart, filter: { key: filterKey, values: [value], includeEmpty: false } })
            }
            ariaLabel={t('lenses:chart.filterValue')}
            disabled={values === null || noValues}
            size="xs"
          />
          {noValues && <span className="text-gray-500">{t('lenses:chart.noValues')}</span>}
        </label>
      )}
    </div>
  );
}
