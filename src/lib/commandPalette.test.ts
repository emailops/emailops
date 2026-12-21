import { describe, expect, it } from 'vitest';
import { resources, SUPPORTED_LANGUAGES } from '@/i18n/resources';
import type { Folder } from '@/lib/api';
import { BUILTIN_NEWSLETTERS_ID } from '@/lib/inboxCategories';
import { ALL_ACCOUNTS_ID } from '@/stores/accountStore';
import type { Account, VirtualCategory } from '@/types';
import {
  buildPaletteItems,
  type PaletteContext,
  type PaletteItem,
  type PaletteRow,
  rankPalette,
} from './commandPalette';

// Spanish labels for the keys the planner reads; any other key gives its last
// segment (`settings:tabs.junk` → `junk`), so no label carries a namespace.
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
  'inbox:palette.kind.category': 'Categoría',
  'inbox:categoryFilter.primary': 'Principal',
  'inbox:categoryFilter.promotions': 'Promociones',
  'inbox:categoryFilter.updates': 'Actualizaciones',
  'inbox:virtualCategories.presets.newsletters': 'Boletines',
  'inbox:palette.kind.folder': 'Carpeta',
};
const lastSegment = (key: string) => key.split(/[:.]/).pop() ?? key;
const t = (key: string) => ES[key] ?? lastSegment(key);
// English labels, matched in any UI language.
const EN: Record<string, string> = {
  'sidebar:sent': 'Sent',
  'sidebar:allAccounts': 'All accounts',
  'settings:tabs.externalTools': 'External tools',
  'settings:tabs.aitranslation': 'AI Translation',
  'inbox:categoryFilter.updates': 'Updates',
};
const en = (key: string) => EN[key] ?? lastSegment(key);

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

const folder = (serverPath: string, accountId = 'acc-1'): Folder => ({
  id: `f-${serverPath}`,
  accountId,
  serverPath,
  displayName: serverPath,
  role: '',
  delimiter: '/',
});

const virtual = (over: Partial<VirtualCategory> = {}): VirtualCategory => ({
  id: 'vc-1',
  name: 'Clientes VIP',
  tags: [{ tagType: 'company', tagValue: 'acme' }],
  hideFromPrimary: false,
  color: 'cyan',
  enabled: true,
  accountIds: [],
  showInAllAccounts: true,
  ...over,
});

const ctx = (over: Partial<PaletteContext> = {}): PaletteContext => ({
  t,
  en,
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
  inboxCategories: ['primary', 'updates', 'promotions'],
  virtualCategories: [],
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

  it('leaves out folders the store still holds for another account', () => {
    // folderStore keeps the previous account's list until the new fetch lands.
    const items = buildPaletteItems(ctx({ folders: [folder('Old', 'acc-other')] }));
    expect(items.some((i) => i.kind === 'folder')).toBe(false);
  });

  it('offers All accounts only with more than one account', () => {
    expect(ids(buildPaletteItems(ctx()))).not.toContain(`account:${ALL_ACCOUNTS_ID}`);
    const two = [account(), account({ id: 'acc-2', email: 'second@example.org', name: '' })];
    const items = buildPaletteItems(ctx({ accounts: two }));
    expect(ids(items)).toContain(`account:${ALL_ACCOUNTS_ID}`);
    // Labelled by address, as the sidebar lists them: names repeat across a
    // person's accounts.
    expect(items.find((i) => i.id === 'account:acc-1')?.label).toBe('ulises@example.com');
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

  it('offers the contact filters the sidebar shows, and every tag filter', () => {
    const contacts = Array.from({ length: 12 }, (_, n) => ({ type: 'domain' as const, value: `d${n}.test`, count: 1 }));
    const tags = Array.from({ length: 12 }, (_, n) => ({ type: 'topic' as const, value: `topic${n}`, count: 1 }));
    const items = buildPaletteItems(ctx({ smartFilters: [...contacts, ...tags] }));
    expect(items.filter((i) => i.id.startsWith('filter:domain:'))).toHaveLength(10);
    expect(items.filter((i) => i.id.startsWith('filter:topic:'))).toHaveLength(12);
  });

  it('turns a smart filter into a filter target', () => {
    const items = buildPaletteItems(ctx({ smartFilters: [{ type: 'domain', value: 'acme.test', count: 3 }] }));
    expect(items.find((i) => i.kind === 'filter')?.target).toEqual({
      type: 'filter',
      filter: { type: 'domain', value: 'acme.test' },
    });
  });
});

describe('buildPaletteItems inbox tabs', () => {
  it('offers the category tabs the inbox shows, opening that tab', () => {
    const items = buildPaletteItems(ctx({ inboxCategories: ['primary', 'promotions'] }));
    expect(ids(items).filter((id) => id.startsWith('category:'))).toEqual(['category:primary', 'category:promotions']);
    expect(items.find((i) => i.id === 'category:promotions')).toMatchObject({
      label: 'Promociones',
      target: { type: 'inboxTab', tab: { kind: 'category', category: 'promotions' } },
    });
  });

  it('offers no category tab when the inbox shows none (an IMAP account)', () => {
    const items = buildPaletteItems(ctx({ inboxCategories: [] }));
    expect(ids(items).some((id) => id.startsWith('category:'))).toBe(false);
  });

  it('offers the enabled virtual categories, opening their tab', () => {
    const items = buildPaletteItems(
      ctx({ virtualCategories: [virtual(), virtual({ id: 'vc-2', name: 'Off', enabled: false })] }),
    );
    expect(ids(items)).toContain('virtual:vc-1');
    expect(ids(items)).not.toContain('virtual:vc-2');
    expect(items.find((i) => i.id === 'virtual:vc-1')).toMatchObject({
      label: 'Clientes VIP',
      target: { type: 'inboxTab', tab: { kind: 'virtual', id: 'vc-1' } },
    });
  });

  it('names the built-in newsletters tab as the inbox does', () => {
    const builtin = virtual({ id: BUILTIN_NEWSLETTERS_ID, name: 'Newsletters' });
    const renamed = virtual({ id: BUILTIN_NEWSLETTERS_ID, name: 'Mis boletines' });
    expect(
      buildPaletteItems(ctx({ virtualCategories: [builtin] })).find(
        (i) => i.kind === 'category' && i.id.startsWith('virtual:'),
      )?.label,
    ).toBe('Boletines');
    expect(
      buildPaletteItems(ctx({ virtualCategories: [renamed] })).find((i) => i.id.startsWith('virtual:'))?.label,
    ).toBe('Mis boletines');
  });
});

describe('buildPaletteItems labels', () => {
  it('names the filter type of a tag filter, as the sidebar heading does', () => {
    const items = buildPaletteItems(
      ctx({
        smartFilters: [
          { type: 'company', value: 'billing', count: 5 },
          { type: 'topic', value: 'billing', count: 2 },
        ],
      }),
    );
    const hints = items.filter((i) => i.kind === 'filter').map((i) => i.hint);
    expect(new Set(hints).size).toBe(2);
    expect(hints[1]).toContain('topic');
  });

  it('carries each account colour, and none for All accounts', () => {
    const two = [account({ color: 'emerald' }), account({ id: 'acc-2', email: 'second@example.org', color: 'orange' })];
    const items = buildPaletteItems(ctx({ accounts: two }));
    expect(items.find((i) => i.id === 'account:acc-1')?.color).toBe('emerald');
    expect(items.find((i) => i.id === 'account:acc-2')?.color).toBe('orange');
    expect(items.find((i) => i.id === `account:${ALL_ACCOUNTS_ID}`)?.color).toBeUndefined();
    expect(items.find((i) => i.id === 'view:sent')?.color).toBeUndefined();
  });

  it('marks a disabled account, as the sidebar does', () => {
    const items = buildPaletteItems(ctx({ accounts: [account({ enabled: false })] }));
    expect(items.find((i) => i.id === 'account:acc-1')?.hint).toContain('accountDisabledSuffix');
  });

  it('resolves every label it reads in every UI language', () => {
    for (const lng of SUPPORTED_LANGUAGES) {
      const lookup = (key: string) => {
        const [ns, path] = key.split(':');
        const tree = (resources as Record<string, Record<string, unknown>>)[lng][ns];
        const value = path.split('.').reduce<unknown>((node, k) => (node as Record<string, unknown>)?.[k], tree);
        return typeof value === 'string' ? value : `MISSING ${key}`;
      };
      const two = [account(), account({ id: 'acc-2', email: 'second@example.org', enabled: false })];
      const items = buildPaletteItems(
        ctx({
          t: lookup,
          en: lookup,
          accounts: two,
          folders: [folder('Proyectos')],
          smartFilters: [
            { type: 'domain', value: 'acme.test', count: 1 },
            { type: 'company', value: 'Acme', count: 1 },
          ],
          lenses: [{ id: 'l', name: 'L' }],
          inboxCategories: ['primary', 'social', 'updates', 'forums', 'promotions'],
          virtualCategories: [virtual({ id: BUILTIN_NEWSLETTERS_ID, name: 'Newsletters' })],
        }),
      );
      const missing = items.flatMap((i) => [i.label, i.hint, ...i.keywords]).filter((s) => s.includes('MISSING'));
      expect({ lng, missing }).toEqual({ lng, missing: [] });
    }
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

  it('keeps a kind word alone below the search row', () => {
    // "cuenta" names every account, "carpeta" every folder: neither names one
    // place, so Enter must still search mail.
    expect(rankPalette(items, 'cuenta')[0]).toEqual({ type: 'search' });
    expect(rankPalette(items, 'carpeta')[0]).toEqual({ type: 'search' });
    expect(rowIds(rankPalette(items, 'cuenta uli'))[0]).toBe('account:acc-1');
  });

  it('keeps a kind word below the search row when a label is made of it', () => {
    // "Todas las cuentas" / "All accounts": only "todas" / "all" names it.
    const two = [account(), account({ id: 'acc-2', email: 'second@example.org' })];
    const multi = buildPaletteItems(ctx({ accounts: two }));
    for (const q of ['cuenta', 'cuentas', 'account', 'acc']) {
      expect(rankPalette(multi, q)[0]).toEqual({ type: 'search' });
    }
    expect(rowIds(rankPalette(multi, 'todas'))[0]).toBe(`account:${ALL_ACCOUNTS_ID}`);
    expect(rowIds(rankPalette(multi, 'all accounts'))[0]).toBe(`account:${ALL_ACCOUNTS_ID}`);

    const ZH: Record<string, string> = { 'sidebar:allAccounts': '全部账户', 'inbox:palette.kind.account': '账户' };
    const zh = buildPaletteItems(ctx({ t: (key) => ZH[key] ?? lastSegment(key), accounts: two }));
    expect(rankPalette(zh, '账户')[0]).toEqual({ type: 'search' });
    expect(rowIds(rankPalette(zh, '全部'))[0]).toBe(`account:${ALL_ACCOUNTS_ID}`);
  });

  it('finds an inbox category, also by its English name, and a virtual one', () => {
    const tabs = buildPaletteItems(ctx({ virtualCategories: [virtual()] }));
    expect(rowIds(rankPalette(tabs, 'promo'))[0]).toBe('category:promotions');
    expect(rowIds(rankPalette(tabs, 'updates'))[0]).toBe('category:updates');
    expect(rowIds(rankPalette(tabs, 'vip'))[0]).toBe('virtual:vc-1');
    // The kind word alone names every tab: Enter still searches mail.
    expect(rankPalette(tabs, 'categoria')[0]).toEqual({ type: 'search' });
  });

  it('finds a dot-delimited IMAP subfolder by its last name', () => {
    const dotted: Folder = { ...folder('INBOX.Clients.Acme'), delimiter: '.' };
    const withFolder = buildPaletteItems(ctx({ folders: [dotted] }));
    expect(rowIds(rankPalette(withFolder, 'acme'))[0]).toBe('folder:INBOX.Clients.Acme');
  });

  it('finds an account by the address the sidebar shows', () => {
    expect(rowIds(rankPalette(items, 'example'))[0]).toBe('account:acc-1');
  });

  it('keeps the English settings word alone below the search row', () => {
    // It names every tab, as "ajustes" does: Enter must still search mail.
    expect(rankPalette(items, 'set')[0]).toEqual({ type: 'search' });
    expect(rankPalette(items, 'settings')[0]).toEqual({ type: 'search' });
  });

  it('keeps a top-level domain from naming an account or a filter', () => {
    const withDomain = buildPaletteItems(
      ctx({
        smartFilters: [
          { type: 'domain', value: 'empresa.es', count: 5 },
          // Company tags can hold an address too.
          { type: 'company', value: 'billing@acme.com', count: 2 },
        ],
      }),
    );
    expect(rankPalette(withDomain, 'com')[0]).toEqual({ type: 'search' });
    expect(rankPalette(withDomain, 'es')[0]).toEqual({ type: 'search' });
    expect(rowIds(rankPalette(withDomain, 'empresa'))[0]).toBe('filter:domain:empresa.es');
  });

  it('finds an account by its name', () => {
    const named = buildPaletteItems(ctx({ accounts: [account({ name: 'Personal' })] }));
    expect(rowIds(rankPalette(named, 'personal'))[0]).toBe('account:acc-1');
  });

  it('matches every word of the English name whatever the UI language', () => {
    const two = [account(), account({ id: 'acc-2', email: 'second@example.org' })];
    const es = buildPaletteItems(ctx({ accounts: two }));
    expect(rowIds(rankPalette(es, 'tools'))[0]).toBe('settings:externalTools');
    expect(rowIds(rankPalette(es, 'translation'))[0]).toBe('settings:aitranslation');
    expect(rowIds(rankPalette(es, 'all accounts'))[0]).toBe(`account:${ALL_ACCOUNTS_ID}`);
  });

  it('finds a word inside a Chinese label, which has no spaces', () => {
    const ZH: Record<string, string> = { 'sidebar:sent': '已发送', 'settings:tabs.data': '数据与备份' };
    const zh = buildPaletteItems(ctx({ t: (key) => ZH[key] ?? lastSegment(key) }));
    expect(rowIds(rankPalette(zh, '发送'))[0]).toBe('view:sent');
    expect(rowIds(rankPalette(zh, '备份'))[0]).toBe('settings:data');
  });

  it('treats negation and grouping as search syntax', () => {
    expect(rankPalette(items, '-spam')).toEqual([]);
    expect(rankPalette(items, 'sent -draft')).toEqual([]);
    expect(rankPalette(items, '(sent)')).toEqual([]);
  });

  it('caps the navigation rows', () => {
    const many = Array.from({ length: 20 }, (_, n) => folder(`Proyecto ${n}`));
    const rows = rankPalette(buildPaletteItems(ctx({ folders: many })), 'proyecto', 8);
    expect(rows.filter((r) => r.type === 'item')).toHaveLength(8);
    expect(rows[rows.length - 1]).toEqual({ type: 'search' });
  });
});
