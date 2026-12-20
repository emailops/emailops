import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { hasTagCriterion, MAX_TAGS_PER_GROUP, TAG_FILTER_TYPE_ORDER, tagCriterionKey } from '@/lib/inboxCategories';
import type { SmartFilter, TagCriterion, TagFilterType } from '@/types';

const CHIP_LIMIT = 10;
const TAG_TYPE_SET = new Set<string>(TAG_FILTER_TYPE_ORDER);

interface InboxTagFilterBarProps {
  /** Ranked tag suggestions for the active account scope (from `useFilterStore`). */
  suggestions: SmartFilter[];
  selectedChips: TagCriterion[];
  disabled: boolean;
  onToggleChip: (tag: TagCriterion) => void;
  onClearChips: () => void;
  onSaveAsVirtualCategory?: (tags: TagCriterion[]) => void;
}

const TYPE_DOT_CLASS: Record<TagFilterType, string> = {
  priority: 'bg-rose-500',
  intent: 'bg-blue-500',
  topic: 'bg-emerald-500',
  company: 'bg-amber-500',
};

export function InboxTagFilterBar({
  suggestions,
  selectedChips,
  disabled,
  onToggleChip,
  onClearChips,
  onSaveAsVirtualCategory,
}: InboxTagFilterBarProps) {
  const { t } = useTranslation(['inbox', 'common']);
  const [dimension, setDimension] = useState<'all' | TagFilterType>('all');
  const [expanded, setExpanded] = useState(false);

  // Extract classified tag suggestions and merge in any selected chip that might
  // not be in the top suggestions (e.g. after switching accounts or custom tags).
  const allTagItems = useMemo(() => {
    const items: { tagType: TagFilterType; tagValue: string; count: number }[] = [];
    const seen = new Set<string>();
    for (const s of suggestions) {
      if (!TAG_TYPE_SET.has(s.type)) continue;
      const tagType = s.type as TagFilterType;
      const key = tagCriterionKey({ tagType, tagValue: s.value });
      if (seen.has(key)) continue;
      seen.add(key);
      items.push({ tagType, tagValue: s.value, count: s.count });
    }
    for (const sel of selectedChips) {
      const key = tagCriterionKey(sel);
      if (seen.has(key)) continue;
      seen.add(key);
      items.push({ tagType: sel.tagType, tagValue: sel.tagValue, count: 0 });
    }
    return items;
  }, [suggestions, selectedChips]);

  const availableDimensions = useMemo(() => {
    const present = new Set(allTagItems.map((i) => i.tagType));
    return TAG_FILTER_TYPE_ORDER.filter((type) => present.has(type));
  }, [allTagItems]);

  const activeDimension = dimension !== 'all' && !availableDimensions.includes(dimension) ? 'all' : dimension;

  // Keep selected chips pinned first so the user can always see and uncheck them.
  const filteredItems = useMemo(() => {
    const matching = activeDimension === 'all' ? allTagItems : allTagItems.filter((i) => i.tagType === activeDimension);
    const selected: typeof matching = [];
    const unselected: typeof matching = [];
    for (const item of matching) {
      if (hasTagCriterion(selectedChips, item)) selected.push(item);
      else unselected.push(item);
    }
    return [...selected, ...unselected];
  }, [allTagItems, activeDimension, selectedChips]);

  const visibleItems = expanded ? filteredItems : filteredItems.slice(0, CHIP_LIMIT);
  const hiddenCount = Math.max(0, filteredItems.length - visibleItems.length);

  if (allTagItems.length === 0) {
    return (
      <div
        data-testid="inbox-tag-filter-bar"
        className="px-4 py-2 border-b border-gray-200 bg-gray-50 text-xs text-gray-500"
      >
        {t('inbox:tagFilterBar.empty')}
      </div>
    );
  }

  return (
    <div
      data-testid="inbox-tag-filter-bar"
      className={`px-4 py-2 border-b border-gray-200 bg-gray-50 flex flex-col gap-1.5 ${disabled ? 'opacity-60' : ''}`}
      title={disabled ? t('inbox:searchAllCategories') : undefined}
    >
      {/* Dimension selector + actions row */}
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-1 flex-wrap" role="group" aria-label={t('inbox:tagFilterBar.groupAria')}>
          <button
            type="button"
            disabled={disabled}
            onClick={() => {
              setDimension('all');
              setExpanded(false);
            }}
            className={`px-2 py-0.5 rounded text-[11px] font-medium transition-colors disabled:cursor-default ${
              activeDimension === 'all'
                ? 'bg-gray-200 text-gray-900'
                : 'text-gray-500 hover:text-gray-800 hover:bg-gray-100'
            }`}
          >
            {t('inbox:tagFilterBar.allTypes')}
          </button>
          {availableDimensions.map((type) => (
            <button
              key={type}
              type="button"
              disabled={disabled}
              onClick={() => {
                setDimension(type);
                setExpanded(false);
              }}
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] font-medium transition-colors disabled:cursor-default ${
                activeDimension === type
                  ? 'bg-gray-200 text-gray-900'
                  : 'text-gray-500 hover:text-gray-800 hover:bg-gray-100'
              }`}
            >
              <span className={`w-1.5 h-1.5 rounded-full ${TYPE_DOT_CLASS[type]}`} />
              <span>{t(`inbox:tagFilterBar.types.${type}` as const)}</span>
            </button>
          ))}
        </div>

        {selectedChips.length > 0 && (
          <div className="flex items-center gap-2 flex-shrink-0">
            {onSaveAsVirtualCategory && (
              <button
                type="button"
                disabled={disabled}
                onClick={() => onSaveAsVirtualCategory(selectedChips)}
                data-testid="save-chips-as-tab-btn"
                className="text-[11px] font-medium text-primary-600 hover:text-primary-700 disabled:cursor-default"
              >
                {t('inbox:tagFilterBar.saveAsTab')}
              </button>
            )}
            <button
              type="button"
              disabled={disabled}
              onClick={onClearChips}
              data-testid="clear-tag-chips-btn"
              className="text-[11px] font-medium text-gray-500 hover:text-gray-800 disabled:cursor-default"
            >
              {t('common:actions.clear')}
            </button>
          </div>
        )}
      </div>

      {/* Toggleable tag chips */}
      <div className="flex items-center gap-1.5 flex-wrap">
        {visibleItems.map((item) => {
          const isSelected = hasTagCriterion(selectedChips, item);
          const typeAtLimit =
            !isSelected && selectedChips.filter((c) => c.tagType === item.tagType).length >= MAX_TAGS_PER_GROUP;
          const chipDisabled = disabled || typeAtLimit;
          const key = tagCriterionKey(item);
          return (
            <button
              key={key}
              type="button"
              aria-pressed={isSelected}
              disabled={chipDisabled}
              data-testid={`tag-chip-${item.tagType}-${item.tagValue}`}
              onClick={() => onToggleChip({ tagType: item.tagType, tagValue: item.tagValue })}
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-xs border transition-colors disabled:cursor-default disabled:opacity-50 ${
                isSelected
                  ? 'bg-primary-100 text-primary-700 border-primary-300 font-medium'
                  : 'bg-white text-gray-700 border-gray-200 hover:bg-gray-100 hover:border-gray-300'
              }`}
            >
              {isSelected ? (
                <svg
                  className="w-3 h-3 flex-shrink-0"
                  fill="none"
                  stroke="currentColor"
                  viewBox="0 0 24 24"
                  strokeWidth={2.5}
                >
                  <path strokeLinecap="round" strokeLinejoin="round" d="M5 13l4 4L19 7" />
                </svg>
              ) : (
                <span className={`w-1.5 h-1.5 rounded-full flex-shrink-0 ${TYPE_DOT_CLASS[item.tagType]}`} />
              )}
              <span className="truncate max-w-[140px]">{item.tagValue}</span>
            </button>
          );
        })}

        {hiddenCount > 0 && (
          <button
            type="button"
            disabled={disabled}
            onClick={() => setExpanded(true)}
            className="px-2 py-0.5 rounded-full text-xs text-gray-500 hover:text-gray-800 hover:bg-gray-100 disabled:cursor-default"
          >
            {t('inbox:tagFilterBar.more', { count: hiddenCount })}
          </button>
        )}
        {expanded && filteredItems.length > CHIP_LIMIT && (
          <button
            type="button"
            disabled={disabled}
            onClick={() => setExpanded(false)}
            className="px-2 py-0.5 rounded-full text-xs text-gray-500 hover:text-gray-800 hover:bg-gray-100 disabled:cursor-default"
          >
            {t('inbox:tagFilterBar.less')}
          </button>
        )}
      </div>
    </div>
  );
}
