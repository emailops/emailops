import { create } from 'zustand';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { toggleTagCriterion } from '@/lib/inboxCategories';
import { useLogStore } from '@/stores/logStore';
import type { TagCriterion, VirtualCategory } from '@/types';

export interface VirtualCategoryState {
  categories: VirtualCategory[];
  loaded: boolean;
  isLoading: boolean;
  isSaving: boolean;
  /** Set when the initial or retried load failed; blocks mutating saves until load succeeds. */
  loadError: string | null;
  error: string | null;
  /** Session-only secondary tag filter chips active on the Inbox list. */
  selectedTagChips: TagCriterion[];
  /** Whether the collapsible tag-chip filter bar below category tabs is expanded. */
  tagBarOpen: boolean;
}

export const initialVirtualCategoryState: VirtualCategoryState = {
  categories: [],
  loaded: false,
  isLoading: false,
  isSaving: false,
  loadError: null,
  error: null,
  selectedTagChips: [],
  tagBarOpen: false,
};

export type VirtualCategoryAction =
  | { type: 'LOAD_START' }
  | { type: 'LOAD_SUCCESS'; categories: VirtualCategory[] }
  | { type: 'LOAD_ERROR'; error: string }
  | { type: 'SAVE_START' }
  | { type: 'SAVE_SUCCESS'; categories: VirtualCategory[] }
  | { type: 'SAVE_ERROR'; error: string }
  | { type: 'CLEAR_ERROR' }
  | { type: 'TOGGLE_TAG_CHIP'; tag: TagCriterion }
  | { type: 'CLEAR_TAG_CHIPS' }
  | { type: 'SET_TAG_BAR_OPEN'; open: boolean }
  | { type: 'TOGGLE_TAG_BAR' }
  | { type: 'RESET' };

export function virtualCategoryReducer(
  state: VirtualCategoryState,
  action: VirtualCategoryAction,
): VirtualCategoryState {
  switch (action.type) {
    case 'LOAD_START':
      return { ...state, isLoading: true, loadError: null, error: null };
    case 'LOAD_SUCCESS':
      return { ...state, categories: action.categories, loaded: true, isLoading: false, loadError: null, error: null };
    case 'LOAD_ERROR':
      return { ...state, loaded: true, isLoading: false, loadError: action.error, error: action.error };
    case 'SAVE_START':
      return { ...state, isSaving: true, error: null };
    case 'SAVE_SUCCESS':
      return { ...state, categories: action.categories, loaded: true, isSaving: false, loadError: null, error: null };
    case 'SAVE_ERROR':
      return { ...state, isSaving: false, error: action.error };
    case 'CLEAR_ERROR':
      return { ...state, error: null };
    case 'TOGGLE_TAG_CHIP':
      return { ...state, selectedTagChips: toggleTagCriterion(state.selectedTagChips, action.tag) };
    case 'CLEAR_TAG_CHIPS':
      return { ...state, selectedTagChips: [] };
    case 'SET_TAG_BAR_OPEN':
      return { ...state, tagBarOpen: action.open };
    case 'TOGGLE_TAG_BAR':
      return { ...state, tagBarOpen: !state.tagBarOpen };
    case 'RESET':
      return initialVirtualCategoryState;
    default:
      return state;
  }
}

export function selectEnabledVirtualCategories(state: VirtualCategoryState): VirtualCategory[] {
  return state.categories.filter((c) => c.enabled);
}

export function selectHasActiveTagChips(state: VirtualCategoryState): boolean {
  return state.selectedTagChips.length > 0;
}

interface VirtualCategoryStore extends VirtualCategoryState {
  load: () => Promise<void>;
  saveCategories: (categories: VirtualCategory[]) => Promise<VirtualCategory[]>;
  resetToDefaults: () => Promise<VirtualCategory[]>;
  clearError: () => void;
  toggleTagChip: (tag: TagCriterion) => void;
  clearTagChips: () => void;
  setTagBarOpen: (open: boolean) => void;
  toggleTagBar: () => void;
  reset: () => void;
}

let loadSeq = 0;

function dispatch(set: (fn: (s: VirtualCategoryState) => VirtualCategoryState) => void, action: VirtualCategoryAction) {
  set((s) => virtualCategoryReducer(s, action));
}

export const useVirtualCategoryStore = create<VirtualCategoryStore>((set) => ({
  ...initialVirtualCategoryState,

  load: async () => {
    const seq = ++loadSeq;
    dispatch(set, { type: 'LOAD_START' });
    try {
      const categories = await api.getVirtualCategories();
      if (seq !== loadSeq) return;
      dispatch(set, { type: 'LOAD_SUCCESS', categories });
    } catch (err) {
      if (seq !== loadSeq) return;
      const msg = errorText(err);
      useLogStore.getState().addLog('error', 'system', `Failed to load virtual categories: ${msg}`);
      dispatch(set, { type: 'LOAD_ERROR', error: msg });
    }
  },

  saveCategories: async (categories) => {
    // Supersede any in-flight initial load so a slow load cannot overwrite the save.
    loadSeq++;
    dispatch(set, { type: 'SAVE_START' });
    try {
      const saved = await api.saveVirtualCategories(categories);
      dispatch(set, { type: 'SAVE_SUCCESS', categories: saved });
      useLogStore.getState().addLog('success', 'system', `Saved ${saved.length} virtual categories`);
      return saved;
    } catch (err) {
      const msg = errorText(err);
      useLogStore.getState().addLog('error', 'system', `Failed to save virtual categories: ${msg}`);
      dispatch(set, { type: 'SAVE_ERROR', error: msg });
      throw err;
    }
  },

  resetToDefaults: async () => {
    loadSeq++;
    dispatch(set, { type: 'SAVE_START' });
    try {
      const defaults = await api.resetVirtualCategories();
      dispatch(set, { type: 'SAVE_SUCCESS', categories: defaults });
      useLogStore.getState().addLog('success', 'system', 'Reset virtual categories to defaults');
      return defaults;
    } catch (err) {
      const msg = errorText(err);
      useLogStore.getState().addLog('error', 'system', `Failed to reset virtual categories: ${msg}`);
      dispatch(set, { type: 'SAVE_ERROR', error: msg });
      throw err;
    }
  },

  clearError: () => dispatch(set, { type: 'CLEAR_ERROR' }),
  toggleTagChip: (tag) => dispatch(set, { type: 'TOGGLE_TAG_CHIP', tag }),
  clearTagChips: () => dispatch(set, { type: 'CLEAR_TAG_CHIPS' }),
  setTagBarOpen: (open) => dispatch(set, { type: 'SET_TAG_BAR_OPEN', open }),
  toggleTagBar: () => dispatch(set, { type: 'TOGGLE_TAG_BAR' }),
  reset: () => {
    loadSeq++;
    dispatch(set, { type: 'RESET' });
  },
}));
