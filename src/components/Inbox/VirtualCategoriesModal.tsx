import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/common/Modal';
import { Select, type SelectOption } from '@/components/shared/Select';
import * as api from '@/lib/api';
import { accountColorClass } from '@/lib/colors';
import { errorText } from '@/lib/errors';
import {
  BUILTIN_NEWSLETTERS_ID,
  hasTagCriterion,
  TAG_FILTER_TYPE_ORDER,
  tagCriterionKey,
  toggleTagCriterion,
  VIRTUAL_CATEGORY_COLORS,
  VIRTUAL_CATEGORY_DOT,
  VIRTUAL_CATEGORY_PRESETS,
  type VirtualCategoryPreset,
} from '@/lib/inboxCategories';
import { isUnifiedMode, useAccountStore } from '@/stores/accountStore';
import { useVirtualCategoryStore } from '@/stores/virtualCategoryStore';
import type { SmartFilter, TagCriterion, TagFilterType, VirtualCategory, VirtualCategoryColor } from '@/types';

const DEFAULT_PRIORITIES = ['urgent', 'normal', 'low'] as const;

interface DraftCategory {
  /** Existing category id when editing, or null when creating a new one. */
  editingId: string | null;
  name: string;
  tags: TagCriterion[];
  hideFromPrimary: boolean;
  color: VirtualCategoryColor;
  enabled: boolean;
  scopeMode: 'all' | 'selected';
  accountIds: string[];
  showInAllAccounts: boolean;
}

interface VirtualCategoriesModalProps {
  open: boolean;
  onClose: () => void;
  /** Optional tag chips passed when opening via "Save as tab" from the chip filter bar. */
  initialTags?: TagCriterion[];
  /** Ranked account tags (from `useFilterStore`) for one-click suggestions. */
  tagSuggestions: SmartFilter[];
  /** Called after creating a new virtual category so the caller can switch to it if desired. */
  onCreated?: (category: VirtualCategory) => void;
}

function makeVirtualCategoryId(): string {
  return `vc-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
}

export function VirtualCategoriesModal({
  open,
  onClose,
  initialTags,
  tagSuggestions,
  onCreated,
}: VirtualCategoriesModalProps) {
  const { t } = useTranslation(['inbox', 'common']);
  const categories = useVirtualCategoryStore((s) => s.categories);
  const isLoading = useVirtualCategoryStore((s) => s.isLoading);
  const isSaving = useVirtualCategoryStore((s) => s.isSaving);
  const loadError = useVirtualCategoryStore((s) => s.loadError);
  const loadCategories = useVirtualCategoryStore((s) => s.load);
  const saveCategories = useVirtualCategoryStore((s) => s.saveCategories);
  const resetToDefaults = useVirtualCategoryStore((s) => s.resetToDefaults);
  const mutationsBlocked = isSaving || isLoading || Boolean(loadError);
  const accounts = useAccountStore((s) => s.accounts);
  const activeAccountId = useAccountStore((s) => s.activeAccountId);
  const accountById = useMemo(() => new Map(accounts.map((a) => [a.id, a])), [accounts]);

  const [draft, setDraft] = useState<DraftCategory | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [selectedTagType, setSelectedTagType] = useState<TagFilterType>('intent');
  const [customTagValue, setCustomTagValue] = useState('');
  const [configTags, setConfigTags] = useState<{ intents: string[]; topics: string[] }>({
    intents: [],
    topics: [],
  });
  const tagInputRef = useRef<HTMLInputElement>(null);
  const companyReqRef = useRef(0);
  const [companyDropdownOpen, setCompanyDropdownOpen] = useState(false);
  const [companySuggestions, setCompanySuggestions] = useState<string[]>([]);
  const [companySelectedIndex, setCompanySelectedIndex] = useState(0);
  const [dropdownPos, setDropdownPos] = useState<{ top: number; left: number; width: number } | null>(null);

  const updateDropdownPos = useCallback(() => {
    const rect = tagInputRef.current?.getBoundingClientRect();
    if (!rect) return;
    setDropdownPos({ top: rect.bottom + 4, left: rect.left, width: rect.width });
  }, []);

  // Load classification vocabulary when modal opens so users see all configured
  // intents & topics even before every tag has appeared in the mailbox.
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    api
      .getClassificationConfig()
      .then((cfg) => {
        if (!cancelled) setConfigTags({ intents: cfg.intents, topics: cfg.topics });
      })
      .catch(() => {
        // Non-critical: fall back to observed suggestions + custom input.
      });
    return () => {
      cancelled = true;
    };
  }, [open]);

  // Reset editor state whenever modal opens or initialTags changes.
  useEffect(() => {
    if (!open) {
      setDraft(null);
      setFormError(null);
      setCustomTagValue('');
      setCompanyDropdownOpen(false);
      setCompanySuggestions([]);
      return;
    }
    setFormError(null);
    setCompanyDropdownOpen(false);
    setCompanySuggestions([]);
    if (initialTags && initialTags.length > 0) {
      setDraft({
        editingId: null,
        name: '',
        tags: [...initialTags],
        hideFromPrimary: true,
        color: 'purple',
        enabled: true,
        scopeMode: 'all',
        accountIds: [],
        showInAllAccounts: true,
      });
      setSelectedTagType(initialTags[0].tagType);
    } else {
      setDraft(null);
    }
  }, [open, initialTags]);

  // Live company autocomplete against `email_tags` while Company type is active.
  // Debounce typed queries by 150ms so rapid keystrokes coalesce into a single DB query;
  // initial focus on an empty field fetches immediately.
  const hasDraft = Boolean(draft);
  const companyScopeKey = draft?.scopeMode === 'selected' ? draft.accountIds.join(',') : '';
  useEffect(() => {
    if (!open || !hasDraft || selectedTagType !== 'company' || !companyDropdownOpen) {
      return;
    }
    updateDropdownPos();
    const scopedIds = companyScopeKey ? companyScopeKey.split(',') : [];
    const delayMs = customTagValue.trim().length > 0 ? 150 : 0;
    const timer = window.setTimeout(() => {
      const reqId = companyReqRef.current + 1;
      companyReqRef.current = reqId;
      api
        .autocompleteTagValues('company', customTagValue, scopedIds, 12)
        .then((results) => {
          if (companyReqRef.current !== reqId) return;
          setCompanySuggestions(results);
          setCompanySelectedIndex(0);
        })
        .catch(() => {
          if (companyReqRef.current === reqId) setCompanySuggestions([]);
        });
    }, delayMs);
    return () => window.clearTimeout(timer);
  }, [open, hasDraft, selectedTagType, companyDropdownOpen, customTagValue, companyScopeKey, updateDropdownPos]);

  // Keep autocomplete popover anchored if the modal body scrolls or window resizes.
  useEffect(() => {
    if (!companyDropdownOpen) return;
    window.addEventListener('scroll', updateDropdownPos, true);
    window.addEventListener('resize', updateDropdownPos);
    return () => {
      window.removeEventListener('scroll', updateDropdownPos, true);
      window.removeEventListener('resize', updateDropdownPos);
    };
  }, [companyDropdownOpen, updateDropdownPos]);

  const visibleCompanySuggestions = useMemo(() => {
    if (!draft || selectedTagType !== 'company') return [];
    return companySuggestions.filter((value) => !hasTagCriterion(draft.tags, { tagType: 'company', tagValue: value }));
  }, [draft, selectedTagType, companySuggestions]);

  const activeCompanyIndex =
    visibleCompanySuggestions.length > 0 ? Math.min(companySelectedIndex, visibleCompanySuggestions.length - 1) : 0;
  const showCompanyAutocomplete = Boolean(
    open &&
      draft &&
      selectedTagType === 'company' &&
      companyDropdownOpen &&
      visibleCompanySuggestions.length > 0 &&
      dropdownPos,
  );

  const tagTypeOptions: SelectOption<TagFilterType>[] = useMemo(
    () =>
      TAG_FILTER_TYPE_ORDER.map((type) => ({
        value: type,
        label: t(`inbox:tagFilterBar.types.${type}` as const),
      })),
    [t],
  );

  // Merge configured vocabulary + observed account tags for the chosen tag type.
  const suggestedValues = useMemo(() => {
    const values: string[] = [];
    const seen = new Set<string>();
    const add = (raw: string) => {
      const clean = raw.trim();
      if (!clean) return;
      const key = clean.toLowerCase();
      if (seen.has(key)) return;
      seen.add(key);
      values.push(clean);
    };

    if (selectedTagType === 'priority') {
      for (const p of DEFAULT_PRIORITIES) add(p);
    } else if (selectedTagType === 'intent') {
      for (const v of configTags.intents) add(v);
    } else if (selectedTagType === 'topic') {
      for (const v of configTags.topics) add(v);
    }

    for (const s of tagSuggestions) {
      if (s.type === selectedTagType) add(s.value);
    }
    return values;
  }, [selectedTagType, configTags, tagSuggestions]);

  const displayName = (vc: VirtualCategory) =>
    vc.id === BUILTIN_NEWSLETTERS_ID && vc.name === 'Newsletters'
      ? t('inbox:virtualCategories.presets.newsletters')
      : vc.name;

  const startNew = () => {
    setFormError(null);
    setCustomTagValue('');
    setSelectedTagType('intent');
    setDraft({
      editingId: null,
      name: '',
      tags: [],
      hideFromPrimary: true,
      color: 'cyan',
      enabled: true,
      scopeMode: 'all',
      accountIds: [],
      showInAllAccounts: true,
    });
  };

  const startFromPreset = (preset: VirtualCategoryPreset) => {
    setFormError(null);
    setCustomTagValue('');
    setSelectedTagType(preset.tags[0]?.tagType ?? 'intent');
    setDraft({
      editingId: null,
      name: t(`inbox:virtualCategories.presets.${preset.key}` as const),
      tags: [...preset.tags],
      hideFromPrimary: preset.hideFromPrimary,
      color: preset.color,
      enabled: true,
      scopeMode: 'all',
      accountIds: [],
      showInAllAccounts: true,
    });
  };

  const startEdit = (vc: VirtualCategory) => {
    setFormError(null);
    setCustomTagValue('');
    setSelectedTagType(vc.tags[0]?.tagType ?? 'intent');
    const existingIds = (vc.accountIds ?? []).filter((id) => accountById.has(id));
    setDraft({
      editingId: vc.id,
      name: displayName(vc),
      tags: [...vc.tags],
      hideFromPrimary: vc.hideFromPrimary,
      color: vc.color,
      enabled: vc.enabled,
      scopeMode: (vc.accountIds ?? []).length === 0 ? 'all' : 'selected',
      accountIds: existingIds,
      showInAllAccounts: vc.showInAllAccounts ?? true,
    });
  };

  const switchScopeMode = (mode: 'all' | 'selected') => {
    if (!draft) return;
    if (mode === 'all') {
      setDraft({ ...draft, scopeMode: 'all', accountIds: [] });
      return;
    }
    const defaultIds =
      draft.accountIds.length > 0
        ? draft.accountIds
        : activeAccountId && !isUnifiedMode(activeAccountId) && accountById.has(activeAccountId)
          ? [activeAccountId]
          : accounts[0]
            ? [accounts[0].id]
            : [];
    setDraft({ ...draft, scopeMode: 'selected', accountIds: defaultIds });
  };

  const toggleDraftAccount = (accountId: string) => {
    if (!draft) return;
    const nextIds = draft.accountIds.includes(accountId)
      ? draft.accountIds.filter((id) => id !== accountId)
      : [...draft.accountIds, accountId];
    setDraft({ ...draft, accountIds: nextIds });
  };

  const persistList = async (next: VirtualCategory[], created?: VirtualCategory) => {
    // Never write over stored categories when the last load failed — the in-memory
    // list would be empty and would wipe existing user configuration.
    if (loadError) return false;
    setFormError(null);
    try {
      await saveCategories(next);
      if (created) onCreated?.(created);
      return true;
    } catch (err) {
      setFormError(errorText(err));
      return false;
    }
  };

  const handleToggleEnabled = async (id: string) => {
    const next = categories.map((c) => (c.id === id ? { ...c, enabled: !c.enabled } : c));
    await persistList(next);
  };

  const handleMove = async (index: number, delta: -1 | 1) => {
    const target = index + delta;
    if (target < 0 || target >= categories.length) return;
    const next = [...categories];
    const [moved] = next.splice(index, 1);
    next.splice(target, 0, moved);
    await persistList(next);
  };

  const handleDelete = async (id: string) => {
    const next = categories.filter((c) => c.id !== id);
    await persistList(next);
  };

  const handleAddCustomTag = () => {
    if (!draft) return;
    const clean = customTagValue.trim();
    if (!clean) return;
    const candidate: TagCriterion = { tagType: selectedTagType, tagValue: clean };
    if (!hasTagCriterion(draft.tags, candidate)) {
      setDraft({ ...draft, tags: [...draft.tags, candidate] });
    }
    setCustomTagValue('');
    setCompanyDropdownOpen(false);
  };

  const handlePickCompanySuggestion = (value: string) => {
    if (!draft) return;
    const candidate: TagCriterion = { tagType: 'company', tagValue: value };
    if (!hasTagCriterion(draft.tags, candidate)) {
      setDraft({ ...draft, tags: [...draft.tags, candidate] });
    }
    setCustomTagValue('');
    setCompanySelectedIndex(0);
    setCompanyDropdownOpen(false);
  };

  const handleSaveDraft = async () => {
    if (!draft) return;
    const trimmedName = draft.name.trim();
    if (!trimmedName) {
      setFormError(t('inbox:virtualCategories.errors.nameRequired'));
      return;
    }
    if (draft.tags.length === 0) {
      setFormError(t('inbox:virtualCategories.errors.tagsRequired'));
      return;
    }
    if (draft.scopeMode === 'selected' && draft.accountIds.length === 0) {
      setFormError(t('inbox:virtualCategories.errors.accountsRequired'));
      return;
    }

    const resolvedAccountIds = draft.scopeMode === 'all' ? [] : draft.accountIds;
    const resolvedShowInAllAccounts = draft.scopeMode === 'all' ? true : draft.showInAllAccounts;

    if (draft.editingId) {
      const next = categories.map((c) =>
        c.id === draft.editingId
          ? {
              ...c,
              name: trimmedName,
              tags: draft.tags,
              hideFromPrimary: draft.hideFromPrimary,
              color: draft.color,
              enabled: draft.enabled,
              accountIds: resolvedAccountIds,
              showInAllAccounts: resolvedShowInAllAccounts,
            }
          : c,
      );
      if (await persistList(next)) setDraft(null);
    } else {
      const created: VirtualCategory = {
        id: makeVirtualCategoryId(),
        name: trimmedName,
        tags: draft.tags,
        hideFromPrimary: draft.hideFromPrimary,
        color: draft.color,
        enabled: true,
        accountIds: resolvedAccountIds,
        showInAllAccounts: resolvedShowInAllAccounts,
      };
      if (await persistList([...categories, created], created)) {
        setDraft(null);
        // If opened directly from "Save as tab", close once saved.
        if (initialTags && initialTags.length > 0) onClose();
      }
    }
  };

  const footer = draft ? (
    <div className="flex items-center justify-end gap-2">
      <button
        type="button"
        onClick={() => {
          setFormError(null);
          if (initialTags && initialTags.length > 0 && !draft.editingId) {
            onClose();
          } else {
            setDraft(null);
          }
        }}
        disabled={isSaving}
        className="px-3 py-1.5 text-sm font-medium text-gray-700 hover:bg-gray-100 rounded-lg transition-colors"
      >
        {t('common:actions.cancel')}
      </button>
      <button
        type="button"
        onClick={() => void handleSaveDraft()}
        disabled={mutationsBlocked}
        data-testid="vc-save-btn"
        className="px-4 py-1.5 text-sm font-medium text-white bg-primary-600 hover:bg-primary-700 disabled:opacity-50 rounded-lg transition-colors"
      >
        {t('common:actions.save')}
      </button>
    </div>
  ) : (
    <div className="flex items-center justify-between gap-2">
      <button
        type="button"
        onClick={startNew}
        disabled={mutationsBlocked}
        data-testid="vc-new-btn"
        className="inline-flex items-center gap-1.5 px-3 py-1.5 text-sm font-medium text-white bg-primary-600 hover:bg-primary-700 disabled:opacity-50 rounded-lg transition-colors"
      >
        <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
          <path strokeLinecap="round" strokeLinejoin="round" d="M12 4v16m8-8H4" />
        </svg>
        <span>{t('inbox:virtualCategories.add')}</span>
      </button>
      <button
        type="button"
        onClick={onClose}
        className="px-3 py-1.5 text-sm font-medium text-gray-700 hover:bg-gray-100 rounded-lg transition-colors"
      >
        {t('common:actions.close')}
      </button>
    </div>
  );

  return (
    <Modal
      open={open}
      onClose={onClose}
      size="lg"
      unstyledBody
      title={
        draft
          ? draft.editingId
            ? t('inbox:virtualCategories.editTitle')
            : t('inbox:virtualCategories.createTitle')
          : t('inbox:virtualCategories.title')
      }
      subtitle={draft ? undefined : t('inbox:virtualCategories.subtitle')}
      footer={footer}
    >
      <div className="flex flex-col flex-1 min-h-0">
        {/* Error banner pinned above scroll container so load/validation/save errors are always visible. */}
        {(loadError || formError) && (
          <div
            role="alert"
            data-testid="vc-error-banner"
            className="mx-6 mt-4 px-3 py-2 rounded-lg bg-red-50 border border-red-200 text-xs text-red-700 flex items-center justify-between gap-2 flex-shrink-0"
          >
            <span>{loadError ?? formError}</span>
            {loadError && (
              <div className="flex items-center gap-1.5 flex-shrink-0">
                <button
                  type="button"
                  onClick={() => void loadCategories()}
                  disabled={isLoading || isSaving}
                  data-testid="vc-retry-load-btn"
                  className="px-2 py-0.5 rounded bg-red-100 hover:bg-red-200 text-red-800 font-medium"
                >
                  {t('common:actions.retry')}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    void resetToDefaults().catch((err) => setFormError(errorText(err)));
                  }}
                  disabled={isLoading || isSaving}
                  data-testid="vc-reset-defaults-btn"
                  className="px-2 py-0.5 rounded bg-white border border-red-200 hover:bg-red-50 text-red-700 font-medium"
                >
                  {t('inbox:virtualCategories.resetDefaults')}
                </button>
              </div>
            )}
          </div>
        )}

        <div className="flex-1 overflow-y-auto px-6 py-4 space-y-4">
          {draft ? (
            <div className="space-y-4">
              {/* Name */}
              <div>
                <label htmlFor="vc-name-input" className="block text-xs font-medium text-gray-700 mb-1">
                  {t('inbox:virtualCategories.nameLabel')}
                </label>
                <input
                  id="vc-name-input"
                  data-testid="vc-name-input"
                  type="text"
                  maxLength={40}
                  value={draft.name}
                  onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                  placeholder={t('inbox:virtualCategories.namePlaceholder')}
                  className="w-full px-3 py-2 text-sm rounded-lg border border-gray-300 bg-white text-gray-900 focus:outline-none focus:border-primary-500 focus:ring-2 focus:ring-primary-100"
                />
              </div>

              {/* Color palette */}
              <div>
                <span className="block text-xs font-medium text-gray-700 mb-1.5">
                  {t('inbox:virtualCategories.colorLabel')}
                </span>
                <div className="flex items-center gap-2">
                  {VIRTUAL_CATEGORY_COLORS.map((color) => {
                    const selected = draft.color === color;
                    return (
                      <button
                        key={color}
                        type="button"
                        aria-label={color}
                        aria-pressed={selected}
                        onClick={() => setDraft({ ...draft, color })}
                        className={`w-6 h-6 rounded-full flex items-center justify-center transition-transform ${
                          VIRTUAL_CATEGORY_DOT[color]
                        } ${selected ? 'ring-2 ring-offset-2 ring-primary-500 scale-110' : 'opacity-80 hover:opacity-100'}`}
                      >
                        {selected && (
                          <svg
                            className="w-3.5 h-3.5 text-white"
                            fill="none"
                            stroke="currentColor"
                            viewBox="0 0 24 24"
                            strokeWidth={3}
                          >
                            <path strokeLinecap="round" strokeLinejoin="round" d="M5 13l4 4L19 7" />
                          </svg>
                        )}
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Hide from Primary toggle */}
              <label className="flex items-start gap-2.5 p-3 rounded-lg border border-gray-200 bg-gray-50 cursor-pointer">
                <input
                  type="checkbox"
                  data-testid="vc-hide-from-primary-checkbox"
                  checked={draft.hideFromPrimary}
                  onChange={(e) => setDraft({ ...draft, hideFromPrimary: e.target.checked })}
                  className="mt-0.5 rounded border-gray-300"
                />
                <span className="text-xs">
                  <span className="block font-medium text-gray-900">
                    {t('inbox:virtualCategories.hideFromPrimaryLabel')}
                  </span>
                  <span className="block text-gray-500 mt-0.5">{t('inbox:virtualCategories.hideFromPrimaryHint')}</span>
                </span>
              </label>

              {/* Account scope selector */}
              {accounts.length > 0 && (
                <div className="space-y-2 p-3 rounded-lg border border-gray-200 bg-gray-50">
                  <div className="flex items-center justify-between gap-2 flex-wrap">
                    <span className="text-xs font-medium text-gray-900">
                      {t('inbox:virtualCategories.accountsLabel')}
                    </span>
                    <div
                      className="inline-flex rounded-lg border border-gray-200 bg-white p-0.5"
                      role="group"
                      aria-label={t('inbox:virtualCategories.accountsLabel')}
                    >
                      <button
                        type="button"
                        aria-pressed={draft.scopeMode === 'all'}
                        data-testid="vc-scope-all-btn"
                        onClick={() => switchScopeMode('all')}
                        className={`px-2.5 py-1 text-xs font-medium rounded-md transition-colors ${
                          draft.scopeMode === 'all'
                            ? 'bg-primary-100 text-primary-700'
                            : 'text-gray-600 hover:text-gray-900'
                        }`}
                      >
                        {t('inbox:virtualCategories.scopeAllAccounts')}
                      </button>
                      <button
                        type="button"
                        aria-pressed={draft.scopeMode === 'selected'}
                        data-testid="vc-scope-selected-btn"
                        onClick={() => switchScopeMode('selected')}
                        className={`px-2.5 py-1 text-xs font-medium rounded-md transition-colors ${
                          draft.scopeMode === 'selected'
                            ? 'bg-primary-100 text-primary-700'
                            : 'text-gray-600 hover:text-gray-900'
                        }`}
                      >
                        {t('inbox:virtualCategories.scopeSelectedAccounts')}
                      </button>
                    </div>
                  </div>
                  <p className="text-xs text-gray-500">
                    {draft.scopeMode === 'all'
                      ? t('inbox:virtualCategories.scopeAllHint')
                      : t('inbox:virtualCategories.scopeSelectedHint')}
                  </p>
                  {draft.scopeMode === 'selected' && (
                    <>
                      <div className="space-y-1.5 pt-1" data-testid="vc-account-checklist">
                        {accounts.map((acc) => {
                          const checked = draft.accountIds.includes(acc.id);
                          return (
                            <label
                              key={acc.id}
                              className="flex items-center gap-2 px-2.5 py-1.5 rounded-md border border-gray-200 bg-white cursor-pointer hover:bg-gray-50"
                            >
                              <input
                                type="checkbox"
                                checked={checked}
                                data-testid={`vc-account-checkbox-${acc.id}`}
                                onChange={() => toggleDraftAccount(acc.id)}
                                className="rounded border-gray-300"
                              />
                              <span
                                className={`w-2 h-2 rounded-full flex-shrink-0 ${accountColorClass(accounts, acc.id)}`}
                              />
                              <span className="text-xs font-medium text-gray-900 truncate">
                                {acc.name || acc.email}
                              </span>
                              {acc.name && acc.name !== acc.email && (
                                <span className="text-xs text-gray-500 truncate">{acc.email}</span>
                              )}
                            </label>
                          );
                        })}
                      </div>
                      <label className="flex items-start gap-2 pt-2 mt-1 border-t border-gray-200 cursor-pointer">
                        <input
                          type="checkbox"
                          data-testid="vc-show-in-all-accounts-checkbox"
                          checked={draft.showInAllAccounts}
                          onChange={(e) => setDraft({ ...draft, showInAllAccounts: e.target.checked })}
                          className="mt-0.5 rounded border-gray-300"
                        />
                        <span className="text-xs">
                          <span className="block font-medium text-gray-900">
                            {t('inbox:virtualCategories.showInAllAccountsLabel')}
                          </span>
                          <span className="block text-gray-500 mt-0.5">
                            {t('inbox:virtualCategories.showInAllAccountsHint')}
                          </span>
                        </span>
                      </label>
                    </>
                  )}
                </div>
              )}

              {/* Tags (OR group) */}
              <div className="space-y-2.5">
                <div>
                  <span className="block text-xs font-medium text-gray-700">
                    {t('inbox:virtualCategories.tagsLabel')}
                  </span>
                  <p className="text-xs text-gray-500 mt-0.5">{t('inbox:virtualCategories.tagsHint')}</p>
                </div>

                {/* Selected tags */}
                {draft.tags.length > 0 && (
                  <div className="flex flex-wrap gap-1.5" data-testid="vc-selected-tags">
                    {draft.tags.map((tag) => (
                      <span
                        key={tagCriterionKey(tag)}
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-xs bg-primary-100 text-primary-700 border border-primary-300"
                      >
                        <span className="opacity-75">{t(`inbox:tagFilterBar.types.${tag.tagType}` as const)}:</span>
                        <span className="font-medium">{tag.tagValue}</span>
                        <button
                          type="button"
                          aria-label={t('common:actions.remove')}
                          onClick={() => setDraft({ ...draft, tags: toggleTagCriterion(draft.tags, tag) })}
                          className="ml-0.5 hover:text-primary-900"
                        >
                          ×
                        </button>
                      </span>
                    ))}
                  </div>
                )}

                {/* Add custom or typed tag */}
                <div className="flex items-center gap-2">
                  <div className="w-32 flex-shrink-0">
                    <Select
                      value={selectedTagType}
                      options={tagTypeOptions}
                      onChange={(nextType) => {
                        setSelectedTagType(nextType);
                        setCompanySelectedIndex(0);
                        if (nextType !== 'company') {
                          setCompanyDropdownOpen(false);
                          setCompanySuggestions([]);
                        }
                      }}
                      ariaLabel={t('inbox:virtualCategories.tagTypeAria')}
                      size="sm"
                      fullWidth
                      testId="vc-tag-type-select"
                    />
                  </div>
                  <input
                    ref={tagInputRef}
                    type="text"
                    value={customTagValue}
                    autoComplete="off"
                    aria-autocomplete={selectedTagType === 'company' ? 'list' : undefined}
                    onFocus={() => {
                      if (selectedTagType === 'company') {
                        updateDropdownPos();
                        setCompanyDropdownOpen(true);
                      }
                    }}
                    onBlur={() => {
                      setCompanyDropdownOpen(false);
                    }}
                    onChange={(e) => {
                      setCustomTagValue(e.target.value);
                      if (selectedTagType === 'company') {
                        updateDropdownPos();
                        setCompanyDropdownOpen(true);
                      }
                    }}
                    onKeyDown={(e) => {
                      if (showCompanyAutocomplete) {
                        if (e.key === 'ArrowDown') {
                          e.preventDefault();
                          setCompanySelectedIndex((i) => (i + 1) % visibleCompanySuggestions.length);
                          return;
                        }
                        if (e.key === 'ArrowUp') {
                          e.preventDefault();
                          setCompanySelectedIndex(
                            (i) => (i - 1 + visibleCompanySuggestions.length) % visibleCompanySuggestions.length,
                          );
                          return;
                        }
                        if (e.key === 'Tab' || e.key === 'Enter') {
                          e.preventDefault();
                          e.stopPropagation();
                          handlePickCompanySuggestion(visibleCompanySuggestions[activeCompanyIndex]);
                          return;
                        }
                        if (e.key === 'Escape') {
                          e.preventDefault();
                          e.stopPropagation();
                          setCompanyDropdownOpen(false);
                          return;
                        }
                      }
                      if (e.key === 'Enter') {
                        e.preventDefault();
                        handleAddCustomTag();
                      }
                    }}
                    placeholder={
                      selectedTagType === 'company'
                        ? t('inbox:virtualCategories.companyValuePlaceholder')
                        : t('inbox:virtualCategories.tagValuePlaceholder')
                    }
                    data-testid="vc-tag-value-input"
                    className="flex-1 min-w-0 px-3 py-2 text-sm rounded-lg border border-gray-300 bg-white text-gray-900 focus:outline-none focus:border-primary-500 focus:ring-2 focus:ring-primary-100"
                  />
                  <button
                    type="button"
                    onClick={handleAddCustomTag}
                    disabled={!customTagValue.trim()}
                    data-testid="vc-add-tag-btn"
                    className="px-3 py-2 text-xs font-medium text-gray-700 bg-gray-100 hover:bg-gray-200 disabled:opacity-50 rounded-lg transition-colors flex-shrink-0"
                  >
                    {t('common:actions.add')}
                  </button>
                </div>
                {showCompanyAutocomplete &&
                  dropdownPos &&
                  createPortal(
                    <div
                      role="listbox"
                      data-testid="vc-company-autocomplete"
                      className="fixed z-[200] bg-white rounded-lg shadow-lg border border-gray-200 overflow-hidden"
                      style={{ top: dropdownPos.top, left: dropdownPos.left, width: dropdownPos.width }}
                    >
                      <div className="max-h-48 overflow-y-auto">
                        {visibleCompanySuggestions.map((company, idx) => (
                          <button
                            key={company}
                            type="button"
                            role="option"
                            aria-selected={idx === activeCompanyIndex}
                            data-testid={`vc-company-option-${company}`}
                            onMouseDown={(e) => {
                              e.preventDefault();
                              handlePickCompanySuggestion(company);
                            }}
                            onMouseEnter={() => setCompanySelectedIndex(idx)}
                            className={`w-full text-left px-3 py-1.5 text-sm truncate transition-colors ${
                              idx === activeCompanyIndex
                                ? 'bg-primary-50 text-primary-700 font-medium'
                                : 'text-gray-900 hover:bg-gray-50'
                            }`}
                          >
                            {company}
                          </button>
                        ))}
                      </div>
                      <div className="px-3 py-1 text-[10px] text-gray-400 border-t border-gray-100 bg-gray-50">
                        {t('inbox:searchBox.autocompleteHint')}
                      </div>
                    </div>,
                    document.body,
                  )}

                {/* Quick-pick suggestions for the chosen tag type */}
                {suggestedValues.length > 0 && (
                  <div className="flex flex-wrap gap-1.5 pt-1">
                    {suggestedValues.map((value) => {
                      const candidate: TagCriterion = { tagType: selectedTagType, tagValue: value };
                      const picked = hasTagCriterion(draft.tags, candidate);
                      return (
                        <button
                          key={`${selectedTagType}:${value.toLowerCase()}`}
                          type="button"
                          aria-pressed={picked}
                          onClick={() => setDraft({ ...draft, tags: toggleTagCriterion(draft.tags, candidate) })}
                          className={`px-2 py-0.5 rounded-full text-xs border transition-colors ${
                            picked
                              ? 'bg-primary-100 text-primary-700 border-primary-300 font-medium'
                              : 'bg-gray-50 text-gray-700 border-gray-200 hover:bg-gray-100'
                          }`}
                        >
                          {picked ? '✓ ' : '+ '}
                          {value}
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
            </div>
          ) : (
            <>
              {/* Existing virtual categories list */}
              {categories.length === 0 ? (
                <p className="text-sm text-gray-500 py-4 text-center">{t('inbox:virtualCategories.empty')}</p>
              ) : (
                <ul className="space-y-2" data-testid="vc-list">
                  {categories.map((vc, index) => (
                    <li
                      key={vc.id}
                      className="flex items-start justify-between gap-3 p-3 rounded-lg border border-gray-200 bg-gray-50"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2 flex-wrap">
                          <span
                            className={`w-2.5 h-2.5 rounded-full flex-shrink-0 ${VIRTUAL_CATEGORY_DOT[vc.color]}`}
                          />
                          <span
                            className={`text-sm font-medium ${vc.enabled ? 'text-gray-900' : 'text-gray-400 line-through'}`}
                          >
                            {displayName(vc)}
                          </span>
                          {vc.hideFromPrimary && (
                            <span className="px-1.5 py-0.5 text-[10px] font-medium rounded bg-amber-100 text-amber-800">
                              {t('inbox:virtualCategories.hiddenFromPrimaryBadge')}
                            </span>
                          )}
                          {(vc.accountIds ?? []).length === 0 ? (
                            <span className="px-1.5 py-0.5 text-[10px] font-medium rounded bg-gray-200 text-gray-700">
                              {t('inbox:virtualCategories.scopeAllAccounts')}
                            </span>
                          ) : (
                            (vc.accountIds ?? []).map((accId) => {
                              const acc = accountById.get(accId);
                              return (
                                <span
                                  key={accId}
                                  className="inline-flex items-center gap-1 px-1.5 py-0.5 text-[10px] font-medium rounded bg-gray-200 text-gray-700"
                                >
                                  {acc && (
                                    <span
                                      className={`w-1.5 h-1.5 rounded-full flex-shrink-0 ${accountColorClass(accounts, acc.id)}`}
                                    />
                                  )}
                                  <span className="truncate max-w-[140px]">{acc ? acc.name || acc.email : accId}</span>
                                </span>
                              );
                            })
                          )}
                        </div>
                        <div className="flex flex-wrap gap-1 mt-1.5">
                          {vc.tags.map((tag) => (
                            <span
                              key={tagCriterionKey(tag)}
                              className="px-2 py-0.5 rounded text-[11px] bg-white border border-gray-200 text-gray-600"
                            >
                              {tag.tagValue}
                            </span>
                          ))}
                        </div>
                      </div>

                      <div className="flex items-center gap-1 flex-shrink-0">
                        <button
                          type="button"
                          onClick={() => void handleMove(index, -1)}
                          disabled={isSaving || index === 0}
                          title={t('inbox:virtualCategories.moveUp')}
                          aria-label={t('inbox:virtualCategories.moveUp')}
                          className="p-1 text-gray-400 hover:text-gray-700 disabled:opacity-30 rounded"
                        >
                          ↑
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleMove(index, 1)}
                          disabled={isSaving || index === categories.length - 1}
                          title={t('inbox:virtualCategories.moveDown')}
                          aria-label={t('inbox:virtualCategories.moveDown')}
                          className="p-1 text-gray-400 hover:text-gray-700 disabled:opacity-30 rounded"
                        >
                          ↓
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleToggleEnabled(vc.id)}
                          disabled={isSaving}
                          aria-pressed={vc.enabled}
                          data-testid={`vc-toggle-${vc.id}`}
                          className={`px-2 py-1 text-xs font-medium rounded transition-colors ${
                            vc.enabled
                              ? 'bg-emerald-100 text-emerald-700 hover:bg-emerald-200'
                              : 'bg-gray-200 text-gray-600 hover:bg-gray-300'
                          }`}
                        >
                          {vc.enabled ? t('inbox:virtualCategories.on') : t('inbox:virtualCategories.off')}
                        </button>
                        <button
                          type="button"
                          onClick={() => startEdit(vc)}
                          disabled={isSaving}
                          data-testid={`vc-edit-${vc.id}`}
                          className="px-2 py-1 text-xs font-medium text-gray-600 hover:text-gray-900 hover:bg-gray-200 rounded transition-colors"
                        >
                          {t('common:actions.edit')}
                        </button>
                        <button
                          type="button"
                          onClick={() => void handleDelete(vc.id)}
                          disabled={isSaving}
                          data-testid={`vc-delete-${vc.id}`}
                          className="px-2 py-1 text-xs font-medium text-red-600 hover:text-red-700 hover:bg-red-50 rounded transition-colors"
                        >
                          {t('common:actions.delete')}
                        </button>
                      </div>
                    </li>
                  ))}
                </ul>
              )}

              {/* Starter templates */}
              <div className="pt-2 border-t border-gray-200">
                <span className="block text-xs font-medium text-gray-500 mb-2">
                  {t('inbox:virtualCategories.templatesTitle')}
                </span>
                <div className="flex flex-wrap gap-1.5">
                  {VIRTUAL_CATEGORY_PRESETS.map((preset) => (
                    <button
                      key={preset.key}
                      type="button"
                      disabled={mutationsBlocked}
                      onClick={() => startFromPreset(preset)}
                      data-testid={`vc-preset-${preset.key}`}
                      className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs bg-white border border-gray-200 text-gray-700 hover:bg-gray-100 hover:border-gray-300 disabled:opacity-50 transition-colors"
                    >
                      <span className={`w-2 h-2 rounded-full ${VIRTUAL_CATEGORY_DOT[preset.color]}`} />
                      <span>{t(`inbox:virtualCategories.presets.${preset.key}` as const)}</span>
                    </button>
                  ))}
                </div>
              </div>
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}
