// Lenses view — table of AI-extracted rows for the currently selected Lens.
// Sidebar lists Lenses; this view shows the active one. Cells render based on
// the per-column type (currency, date, boolean, enum, etc.).

import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Select } from '@/components/shared/Select';
import { errorText } from '@/lib/errors';
import { useChatFilledForm } from '@/stores/formFillStore';
import { useLensStore } from '@/stores/lensStore';
import { useLogStore } from '@/stores/logStore';
import type { LensColumn, LensRow } from '@/types';

import { LensChartPanel } from './LensChartPanel';
import { LensConfigModal } from './LensConfigModal';
import { LensCreateChooser } from './LensCreateChooser';
import { LensCreateModal } from './LensCreateModal';
import { LensRunHistoryDialog } from './LensRunHistoryDialog';
import { EmptyState, LensTable, NoRowsState } from './LensTable';
import { DEFAULT_CHART, filterColumns } from './lensChart';

interface LensesViewProps {
  /** When non-null, focus this Lens on mount. */
  initialLensId?: string | null;
  /** "New Lens → with the chat": open the chat panel on a new conversation
   *  with `prompt` in its input. */
  onCreateWithChat?: (prompt: string) => void;
  /** A row's email was clicked: open it in the reading pane beside the table. */
  onOpenRow: (row: LensRow) => void;
  /** The email open in the reading pane; its row is marked. */
  selectedEmailId: string | null;
}

export function LensesView({ initialLensId, onCreateWithChat, onOpenRow, selectedEmailId }: LensesViewProps) {
  const { t } = useTranslation(['common', 'lenses']);
  const {
    lenses,
    activeLensId,
    activeLens,
    rows,
    totalRows,
    isLoadingRows,
    sort,
    error,
    runStatus,
    initialize,
    selectLens,
    setSort,
    deleteLens,
    updateLens,
    runLens,
    cancelRun,
    startStatusListener,
    showExcluded,
    setShowExcluded,
    createOpen,
    setCreateOpen,
    createChooserOpen,
    setCreateChooserOpen,
    columnFilters,
    setColumnFilter,
    setLensChart,
  } = useLensStore();

  // A chat fill addressed to `lens.create` opens the dialog. The modal itself
  // consumes the values; this only decides that it should be on screen, so the
  // user sees the form appear with the fields already in it.
  const pendingLensFill = useChatFilledForm('lens.create');
  useEffect(() => {
    if (pendingLensFill) setCreateOpen(true);
  }, [pendingLensFill, setCreateOpen]);
  // "quarter" is a synthetic group derived from the email timestamp; the rest
  // are schema column keys. Default to quarter so the table opens with a
  // useful chronological breakdown.
  const [groupBy, setGroupBy] = useState<string | null>('quarter');

  // Columns that make sense to group by — the ones the chart can filter on.
  const groupableColumns = useMemo(() => filterColumns(activeLens?.schema.columns ?? []), [activeLens]);

  // Reset group-by to the quarter default when the active lens changes —
  // schema column keys differ between lenses but "quarter" is always valid.
  useEffect(() => {
    setGroupBy('quarter');
  }, [activeLensId]);

  useEffect(() => {
    void initialize();
  }, [initialize]);

  // Auto-select the first Lens (or the requested one) once the list loads.
  useEffect(() => {
    if (activeLensId || lenses.length === 0) return;
    const target = initialLensId && lenses.some((l) => l.id === initialLensId) ? initialLensId : lenses[0]?.id;
    if (target) void selectLens(target);
  }, [activeLensId, lenses, initialLensId, selectLens]);

  // Subscribe to backend run events for live progress badges.
  useEffect(() => {
    let disposed = false;
    let unlisten: undefined | (() => void);
    void startStatusListener().then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [startStatusListener]);

  const status = activeLensId ? runStatus[activeLensId] : null;
  const isRunning = status?.state === 'running';
  const [showHistory, setShowHistory] = useState(false);
  const [showConfig, setShowConfig] = useState(false);
  const [editingChart, setEditingChart] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);

  // Auto-cancel a pending delete confirmation if the user switches Lenses or
  // doesn't follow through within a few seconds.
  useEffect(() => {
    if (!confirmDelete) return;
    const t = setTimeout(() => setConfirmDelete(false), 4000);
    return () => clearTimeout(t);
  }, [confirmDelete, activeLensId]);

  useEffect(() => {
    setConfirmDelete(false);
    setEditingChart(false);
  }, [activeLensId]);

  const openChart = () => {
    if (!activeLens) return;
    // The chart draws above the Lens's rows, not the excluded ones: show them.
    if (showExcluded) void setShowExcluded(false);
    setEditingChart(true);
    if (activeLens.chart) return;
    setLensChart(activeLens.id, DEFAULT_CHART).catch((err) => {
      useLogStore.getState().addLog('error', 'system', `Could not add the Lens chart: ${errorText(err)}`);
    });
  };

  // Inline rename state — click the header title to enter edit mode.
  const [renaming, setRenaming] = useState(false);
  const [renameValue, setRenameValue] = useState('');
  const renameInputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (renaming) renameInputRef.current?.focus();
  }, [renaming]);
  const commitRename = async () => {
    if (!activeLens) return;
    const next = renameValue.trim();
    setRenaming(false);
    if (!next || next === activeLens.name) return;
    try {
      await updateLens(activeLens.id, { name: next });
      useLogStore.getState().addLog('success', 'system', `Renamed Lens to "${next}"`);
    } catch (e) {
      useLogStore.getState().addLog('error', 'system', `Rename failed: ${errorText(e)}`);
    }
  };

  return (
    <div className="flex h-full min-w-0 flex-1 flex-col overflow-hidden bg-white text-gray-800">
      {/* Header */}
      <div className="flex items-center justify-between gap-3 border-b border-gray-200 px-5 py-3">
        <div className="min-w-40 flex-1">
          {activeLens && renaming ? (
            <input
              ref={renameInputRef}
              type="text"
              value={renameValue}
              onChange={(e) => setRenameValue(e.currentTarget.value)}
              onBlur={() => void commitRename()}
              onKeyDown={(e) => {
                if (e.key === 'Enter') void commitRename();
                else if (e.key === 'Escape') setRenaming(false);
              }}
              className="w-full max-w-md rounded border border-blue-500 bg-white px-2 py-0.5 text-sm font-semibold text-gray-900 focus:outline-none"
            />
          ) : (
            <h1
              className={`truncate text-sm font-semibold text-gray-900 ${activeLens ? 'cursor-text hover:text-gray-900' : ''}`}
              title={activeLens ? t('lenses:view.renameTooltip') : undefined}
              onClick={() => {
                if (!activeLens) return;
                setRenameValue(activeLens.name);
                setRenaming(true);
              }}
            >
              {activeLens ? activeLens.name : t('lenses:title')}
            </h1>
          )}
          {activeLens && (
            <p className="mt-0.5 truncate text-xs text-gray-500">
              {/* Backend returns total = -1 when COUNT is skipped (infinite scroll); */}
              {/* in that case fall back to the count of rows currently loaded. */}
              {t('lenses:view.rowCount', { count: totalRows >= 0 ? totalRows : rows.length })}
              {isRunning && (
                <span className="ml-2 text-blue-600">
                  {t('lenses:view.running')}{' '}
                  {(status?.total ?? 0) > 0
                    ? `${status?.processed ?? 0}/${status?.total ?? 0} (${Math.min(
                        100,
                        Math.round(((status?.processed ?? 0) / Math.max(1, status?.total ?? 1)) * 100),
                      )}%)`
                    : t('lenses:view.processedCount', { count: status?.processed ?? 0 })}
                  {(status?.failed ?? 0) > 0 && (
                    <span className="ml-1 text-red-600">
                      {t('lenses:view.failedCount', { count: status?.failed ?? 0 })}
                    </span>
                  )}
                </span>
              )}
              {status?.state === 'error' && (
                <span className="ml-2 text-red-600" title={status.lastError ?? undefined}>
                  {t('lenses:view.lastRunFailed')}
                  {status.lastError ? `: ${status.lastError}` : ''}
                </span>
              )}
              {!isRunning && status && status.failed > 0 && (
                <span className="ml-2 text-yellow-600">
                  {t('lenses:view.rowsFailedRetry', { count: status.failed, action: t('lenses:runBackfill') })}
                </span>
              )}
            </p>
          )}
        </div>
        <div className="flex flex-wrap items-center justify-end gap-2">
          {activeLens && (
            <label className="flex items-center gap-1 text-[11px] text-gray-500">
              {t('lenses:groupBy')}
              <Select
                value={groupBy ?? ''}
                options={[
                  { value: '', label: t('lenses:dashes') },
                  { value: 'quarter', label: t('lenses:quarter') },
                  ...groupableColumns.map((c) => ({ value: c.key, label: c.label })),
                ]}
                onChange={(value) => setGroupBy(value || null)}
                ariaLabel={t('lenses:groupBy')}
                size="xs"
              />
            </label>
          )}
          {activeLens && (
            <>
              {isRunning ? (
                <button
                  type="button"
                  onClick={() => void cancelRun(activeLens.id)}
                  className="rounded border border-yellow-300 whitespace-nowrap px-3 py-1 text-xs text-yellow-700 hover:bg-yellow-50"
                >
                  {t('lenses:cancelRun')}
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => void runLens(activeLens.id, 'backfill')}
                  className="rounded border border-gray-300 whitespace-nowrap px-3 py-1 text-xs text-gray-800 hover:bg-gray-100"
                >
                  {t('lenses:runBackfill')}
                </button>
              )}
              <button
                type="button"
                onClick={openChart}
                className="rounded border border-gray-300 whitespace-nowrap px-3 py-1 text-xs text-gray-800 hover:bg-gray-100"
                title={t('lenses:chart.buttonTooltip')}
                data-testid="lens-chart-button"
              >
                {t('lenses:chart.button')}
              </button>
              <button
                type="button"
                onClick={() => setShowConfig(true)}
                className="rounded border border-gray-300 whitespace-nowrap px-3 py-1 text-xs text-gray-800 hover:bg-gray-100"
                title={t('lenses:configTooltip')}
              >
                {t('lenses:view.config')}
              </button>
              <button
                type="button"
                onClick={() => setShowHistory(true)}
                className="rounded border border-gray-300 whitespace-nowrap px-3 py-1 text-xs text-gray-800 hover:bg-gray-100"
                title={t('lenses:historyTooltip')}
              >
                {t('lenses:view.history')}
              </button>
              {confirmDelete ? (
                <button
                  type="button"
                  onClick={() => {
                    const name = activeLens.name;
                    const id = activeLens.id;
                    setConfirmDelete(false);
                    void deleteLens(id)
                      .then(() => {
                        useLogStore.getState().addLog('success', 'system', `Deleted Lens "${name}"`);
                      })
                      .catch((e) => {
                        useLogStore
                          .getState()
                          .addLog('error', 'system', `Failed to delete Lens "${name}": ${errorText(e)}`);
                      });
                  }}
                  className="rounded border border-red-500 bg-red-50 whitespace-nowrap px-3 py-1 text-xs font-medium text-red-800 hover:bg-red-100"
                  title={t('lenses:deleteConfirmTooltip')}
                >
                  {t('lenses:deleteConfirm')}
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => setConfirmDelete(true)}
                  className="rounded border border-red-200 whitespace-nowrap px-3 py-1 text-xs text-red-700 hover:bg-red-100"
                >
                  {t('common:actions.delete')}
                </button>
              )}
            </>
          )}
          <button
            type="button"
            onClick={() => setCreateChooserOpen(true)}
            className="rounded bg-blue-600 whitespace-nowrap px-3 py-1 text-xs font-medium text-white hover:bg-blue-500"
          >
            {t('lenses:view.newLens')}
          </button>
        </div>
      </div>

      {isRunning && (status?.total ?? 0) > 0 && (
        <div className="border-b border-gray-200 bg-gray-50 px-5 py-1.5">
          <div className="h-1 w-full overflow-hidden rounded bg-gray-200">
            <div
              className="h-full bg-blue-500 transition-all"
              style={{
                width: `${Math.min(
                  100,
                  Math.round(((status?.processed ?? 0) / Math.max(1, status?.total ?? 1)) * 100),
                )}%`,
              }}
            />
          </div>
        </div>
      )}

      {error && <div className="border-b border-red-200 bg-red-50 px-5 py-2 text-xs text-red-700">{error}</div>}

      {/* Excluded rows are hidden from every listing, so without this switch a
          row excluded by accident could never be found again — the undo command
          existed but had no screen on which to name a row. */}
      {activeLens && (
        <div className="flex items-center justify-end border-b border-gray-200 px-5 py-1.5">
          <button
            type="button"
            onClick={() => void setShowExcluded(!showExcluded)}
            className="text-[11px] text-gray-500 hover:text-gray-800 transition-colors"
          >
            {showExcluded ? t('lenses:showLensRows') : t('lenses:showExcludedRows')}
          </button>
        </div>
      )}

      {activeLens?.chart && !showExcluded && (
        <LensChartPanel
          lens={activeLens}
          chart={activeLens.chart}
          rows={rows}
          filters={columnFilters}
          editing={editingChart}
          onEditingChange={setEditingChart}
        />
      )}

      {/* Body */}
      <div className="min-h-0 flex-1 overflow-auto">
        {!activeLens ? (
          <EmptyState onCreate={() => setCreateChooserOpen(true)} />
        ) : isLoadingRows ? (
          <div className="p-8 text-center text-xs text-gray-500">{t('lenses:loadingRows')}</div>
        ) : rows.length === 0 && columnFilters.length === 0 ? (
          <NoRowsState
            onRun={() => void runLens(activeLens.id, 'backfill')}
            isRunning={isRunning}
            processed={status?.processed ?? 0}
            total={status?.total ?? 0}
          />
        ) : (
          <LensTable
            columns={activeLens.schema.columns}
            rows={rows}
            sort={sort}
            onSortChange={(s) => void setSort(s)}
            onOverride={(emailId, key, value) =>
              void useLensStore.getState().updateRowOverride(emailId, { [key]: value })
            }
            onReextract={(emailId) => void useLensStore.getState().reextractRow(emailId)}
            onExclude={(emailId) => void useLensStore.getState().excludeRow(emailId)}
            onInclude={(emailId) => void useLensStore.getState().includeRow(emailId)}
            isExcludedView={showExcluded}
            onOpenRow={onOpenRow}
            selectedEmailId={selectedEmailId}
            groupBy={groupBy}
            lensId={activeLens.id}
            columnFilters={columnFilters}
            onColumnFilter={(key, filter) => void setColumnFilter(key, filter)}
          />
        )}
      </div>

      <LensRunHistoryDialog
        lensId={activeLensId}
        lensName={activeLens?.name ?? ''}
        open={showHistory}
        onClose={() => setShowHistory(false)}
      />

      <LensConfigModal lens={activeLens} open={showConfig} onClose={() => setShowConfig(false)} />

      <LensCreateChooser
        open={createChooserOpen}
        onClose={() => setCreateChooserOpen(false)}
        onManual={() => {
          setCreateChooserOpen(false);
          setCreateOpen(true);
        }}
        onChat={(prompt) => {
          setCreateChooserOpen(false);
          onCreateWithChat?.(prompt);
        }}
      />

      <LensCreateModal
        open={createOpen}
        onClose={() => setCreateOpen(false)}
        onCreated={(lens) => {
          setCreateOpen(false);
          void selectLens(lens.id);
        }}
      />
    </div>
  );
}

// Memo helper so consumers can use the columns without re-rendering on
// every store tick — exported for tests/storybook ergonomics.
export function useLensColumns(): LensColumn[] {
  const lens = useLensStore((s) => s.activeLens);
  return useMemo(() => lens?.schema.columns ?? [], [lens]);
}
