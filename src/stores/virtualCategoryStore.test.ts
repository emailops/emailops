import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { VirtualCategory } from '@/types';

vi.mock('@/lib/api', () => ({
  getVirtualCategories: vi.fn(),
  saveVirtualCategories: vi.fn(),
}));

import * as api from '@/lib/api';
import {
  initialVirtualCategoryState,
  selectEnabledVirtualCategories,
  selectHasActiveTagChips,
  useVirtualCategoryStore,
  virtualCategoryReducer,
} from './virtualCategoryStore';

const newsletters: VirtualCategory = {
  id: 'builtin-newsletters',
  name: 'Newsletters',
  tags: [{ tagType: 'intent', tagValue: 'newsletter' }],
  hideFromPrimary: true,
  color: 'cyan',
  enabled: true,
  accountIds: [],
  showInAllAccounts: true,
};

const disabled: VirtualCategory = {
  id: 'vc-off',
  name: 'Off',
  tags: [{ tagType: 'topic', tagValue: 'marketing' }],
  hideFromPrimary: false,
  color: 'amber',
  enabled: false,
  accountIds: [],
  showInAllAccounts: true,
};

describe('virtualCategoryReducer & selectors', () => {
  it('filters enabled categories and tracks tag chip toggle/clear', () => {
    let state = virtualCategoryReducer(initialVirtualCategoryState, {
      type: 'LOAD_SUCCESS',
      categories: [newsletters, disabled],
    });
    expect(selectEnabledVirtualCategories(state)).toEqual([newsletters]);
    expect(selectHasActiveTagChips(state)).toBe(false);

    state = virtualCategoryReducer(state, {
      type: 'TOGGLE_TAG_CHIP',
      tag: { tagType: 'intent', tagValue: 'bug' },
    });
    expect(selectHasActiveTagChips(state)).toBe(true);
    expect(state.selectedTagChips).toEqual([{ tagType: 'intent', tagValue: 'bug' }]);

    state = virtualCategoryReducer(state, { type: 'CLEAR_TAG_CHIPS' });
    expect(selectHasActiveTagChips(state)).toBe(false);
  });

  it('toggles tagBarOpen state', () => {
    const opened = virtualCategoryReducer(initialVirtualCategoryState, { type: 'TOGGLE_TAG_BAR' });
    expect(opened.tagBarOpen).toBe(true);
    const closed = virtualCategoryReducer(opened, { type: 'SET_TAG_BAR_OPEN', open: false });
    expect(closed.tagBarOpen).toBe(false);
  });
});

describe('useVirtualCategoryStore async lifecycle', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useVirtualCategoryStore.getState().reset();
  });

  it('loads categories from backend', async () => {
    vi.mocked(api.getVirtualCategories).mockResolvedValue([newsletters]);
    await useVirtualCategoryStore.getState().load();
    expect(useVirtualCategoryStore.getState().categories).toEqual([newsletters]);
    expect(useVirtualCategoryStore.getState().loaded).toBe(true);
  });

  it('surfaces save errors and releases isSaving lock', async () => {
    vi.mocked(api.saveVirtualCategories).mockRejectedValue(new Error('Name cannot be empty'));
    await expect(useVirtualCategoryStore.getState().saveCategories([newsletters])).rejects.toThrow();
    expect(useVirtualCategoryStore.getState().isSaving).toBe(false);
    expect(useVirtualCategoryStore.getState().error).toContain('Name cannot be empty');
  });

  it('prevents a stale in-flight load from overwriting a newer save', async () => {
    let resolveLoad!: (v: VirtualCategory[]) => void;
    vi.mocked(api.getVirtualCategories).mockReturnValue(
      new Promise<VirtualCategory[]>((r) => {
        resolveLoad = r;
      }),
    );
    const updated = [{ ...newsletters, name: 'Digests' }];
    vi.mocked(api.saveVirtualCategories).mockResolvedValue(updated);

    const loadPromise = useVirtualCategoryStore.getState().load();
    await useVirtualCategoryStore.getState().saveCategories(updated);
    resolveLoad([newsletters]);
    await loadPromise;

    expect(useVirtualCategoryStore.getState().categories).toEqual(updated);
  });
});
