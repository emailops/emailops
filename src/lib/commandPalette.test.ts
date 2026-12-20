import { describe, expect, it } from 'vitest';
import type { Folder } from '@/lib/api';
import { ALL_ACCOUNTS_ID } from '@/stores/accountStore';
import type { Account } from '@/types';
import {
  buildPaletteItems,
  type PaletteContext,
  type PaletteItem,
  type PaletteRow,
  rankPalette,
} from './commandPalette';

// Spanish labels for the keys the planner reads; any other key echoes back.
const ES: Record<string, string> = {
  'sidebar:inbox': 'Bandeja de entrada',
  'sidebar:sent': 'Enviados',
  'sidebar:archive': 'Archivo',
  'sidebar:calendar': 'Calendario',
  'sidebar:settings': 'Ajustes',
  'sidebar:allAccounts': 'Todas las cuentas',
  'settings:tabs.appearance': 'Apariencia',
  'settings:tabs.classification': 'Clasificación',
  'inbox:palette.kind.account': 'Cuenta',
  'inbox:palette.kind.folder': 'Carpeta',
};
const t = (key: string) => ES[key] ?? key;

const account = (over: Partial<Account> = {}): Account => ({
  id: 'acc-1',
  provider: 'gmail',
  email: 'ulises@example.com',
  name: 'Ulises',
  createdAt: 0,
  sortOrder: 0,
  enabled: true,
  syncFromTimestamp: null,
  color: 'blue',
  ...over,
});

const folder = (serverPath: string): Folder => ({
  id: `f-${serverPath}`,
  accountId: 'acc-1',
  serverPath,
  displayName: serverPath,
  role: '',
  delimiter: '/',
});

const ctx = (over: Partial<PaletteContext> = {}): PaletteContext => ({
  t,
  accounts: [account()],
  activeAccount: account(),
  isUnified: false,
  aiEnabled: true,
  tasksEnabled: true,
  memoriesEnabled: true,
  lensesEnabled: true,
  skillsEnabled: true,
  sharedDocsEnabled: true,
  calendarEntry: true,
  folders: [],
  smartFilters: [],
  lenses: [],
  ...over,
});

const ids = (items: PaletteItem[]) => items.map((i) => i.id);
const rowIds = (rows: PaletteRow[]) => rows.map((r) => (r.type === 'search' ? 'search' : r.item.id));

describe('buildPaletteItems', () => {
  it('hides the AI views and the AI settings tabs while AI is off', () => {
    const items = ids(buildPaletteItems(ctx({ aiEnabled: false })));
    expect(items).not.toContain('view:chat');
    expect(items).not.toContain('view:tasks');
    expect(items).not.toContain('view:lenses');
    expect(items).not.toContain('view:tagboard');
    expect(items).not.toContain('settings:classification');
    expect(items).toContain('settings:junk');
    expect(items).toContain('view:inbox');
  });

  it('follows the per-feature switches', () => {
    const items = ids(
      buildPaletteItems(
        ctx({ tasksEnabled: false, memoriesEnabled: false, skillsEnabled: false, sharedDocsEnabled: false }),
      ),
    );
    expect(items).not.toContain('view:tasks');
    expect(items).not.toContain('view:memory');
    expect(items).not.toContain('view:skills');
    expect(items).not.toContain('view:documents');
    expect(items).toContain('view:chat');
  });

  it('offers Archive on Gmail but not on an IMAP account', () => {
    expect(ids(buildPaletteItems(ctx()))).toContain('view:archive');
    const imap = account({ provider: 'imap' });
    expect(ids(buildPaletteItems(ctx({ activeAccount: imap, accounts: [imap] })))).not.toContain('view:archive');
  });

  it('offers the calendar only when the sidebar does', () => {
    expect(buildPaletteItems(ctx()).find((i) => i.id === 'calendar')?.target).toEqual({ type: 'calendar' });
    expect(ids(buildPaletteItems(ctx({ calendarEntry: false })))).not.toContain('calendar');
  });

  it('lists the folders of the active account, never in the unified view', () => {
    const folders = [folder('Clients/Acme')];
    const single = buildPaletteItems(ctx({ folders }));
    expect(single.find((i) => i.kind === 'folder')?.target).toEqual({ type: 'view', view: 'folder:Clients/Acme' });
    expect(
      buildPaletteItems(ctx({ folders, isUnified: true, activeAccount: null })).some((i) => i.kind === 'folder'),
    ).toBe(false);
  });

  it('offers All accounts only with more than one account', () => {
    expect(ids(buildPaletteItems(ctx()))).not.toContain(`account:${ALL_ACCOUNTS_ID}`);
    const two = [account(), account({ id: 'acc-2', email: 'second@example.org', name: '' })];
    const items = buildPaletteItems(ctx({ accounts: two }));
    expect(ids(items)).toContain(`account:${ALL_ACCOUNTS_ID}`);
    // An account without a name is labelled by its address.
    expect(items.find((i) => i.id === 'account:acc-2')?.label).toBe('second@example.org');
  });

  it('lists lenses only when the lenses view is available', () => {
    const lenses = [{ id: 'l1', name: 'Facturas' }];
    expect(buildPaletteItems(ctx({ lenses })).find((i) => i.id === 'lens:l1')?.target).toEqual({
      type: 'lens',
      lensId: 'l1',
    });
    expect(ids(buildPaletteItems(ctx({ lenses, lensesEnabled: false })))).not.toContain('lens:l1');
  });

  it('turns a smart filter into a filter target', () => {
    const items = buildPaletteItems(ctx({ smartFilters: [{ type: 'domain', value: 'acme.test', count: 3 }] }));
    expect(items.find((i) => i.kind === 'filter')?.target).toEqual({
      type: 'filter',
      filter: { type: 'domain', value: 'acme.test' },
    });
  });
});

describe('rankPalette', () => {
  const items = buildPaletteItems(ctx({ folders: [folder('Proyectos')] }));

  it('returns nothing for an empty query or search syntax', () => {
    expect(rankPalette(items, '   ')).toEqual([]);
    expect(rankPalette(items, 'from:ana')).toEqual([]);
    expect(rankPalette(items, '"exact phrase"')).toEqual([]);
  });

  it('puts word-prefix matches before the search row', () => {
    const rows = rowIds(rankPalette(items, 'env'));
    expect(rows[0]).toBe('view:sent');
    expect(rows).toContain('search');
  });

  it('ignores case and accents', () => {
    expect(rowIds(rankPalette(items, 'ENVIA'))[0]).toBe('view:sent');
    expect(rowIds(rankPalette(items, 'clasificacion'))[0]).toBe('settings:classification');
  });

  it('matches the English keyword whatever the UI language', () => {
    expect(rowIds(rankPalette(items, 'sent'))[0]).toBe('view:sent');
  });

  it('needs every word of the query to match', () => {
    expect(rowIds(rankPalette(items, 'aju apa'))[0]).toBe('settings:appearance');
    expect(rowIds(rankPalette(items, 'settings apa'))[0]).toBe('settings:appearance');
  });

  it('keeps scattered letters from matching, so Enter still searches mail', () => {
    // a…n…a occurs in "Calendario", but not as a word start or substring.
    expect(rankPalette(items, 'ana')).toEqual([{ type: 'search' }]);
  });

  it('ranks a mid-word match after the search row', () => {
    const rows = rowIds(rankPalette(items, 'endario'));
    expect(rows).toEqual(['search', 'calendar']);
  });

  it('prefers an item whose label starts with the query', () => {
    // "Carpeta" (the folder's hint) and "Calendario" both start with "ca":
    // the label match wins.
    const rows = rowIds(rankPalette(items, 'ca'));
    expect(rows[0]).toBe('calendar');
  });

  it('caps the navigation rows', () => {
    const many = Array.from({ length: 20 }, (_, n) => folder(`Proyecto ${n}`));
    const rows = rankPalette(buildPaletteItems(ctx({ folders: many })), 'proyecto', 8);
    expect(rows.filter((r) => r.type === 'item')).toHaveLength(8);
    expect(rows[rows.length - 1]).toEqual({ type: 'search' });
  });
});
