// The navigation half of the cmd+k palette: what it can open (accounts, views,
// folders, smart filters, lenses, Settings tabs) and how a typed query ranks
// them. Pure: the palette filters on every key press, with no backend call.
//
// It offers what the sidebar and the Settings dialog show, under the same
// switches — a target the sidebar hides is not reachable from here either.

import { type SettingsTab, visibleSettingsTabs } from '@/components/Settings/settingsTabs';
import type { ViewMode } from '@/components/Sidebar/Sidebar';
import type { Folder } from '@/lib/api';
import { folderLabel } from '@/lib/folderDisplay';
import { BUILTIN_NEWSLETTERS_ID } from '@/lib/inboxCategories';
import { ALL_ACCOUNTS_ID } from '@/stores/accountStore';
import type {
  Account,
  AccountColor,
  ActiveFilter,
  EmailCategory,
  InboxTabKey,
  SmartFilter,
  VirtualCategory,
} from '@/types';

export type PaletteTarget =
  | { type: 'view'; view: ViewMode }
  /** The calendar opens as the right-docked panel, as from the sidebar. */
  | { type: 'calendar' }
  /** `ALL_ACCOUNTS_ID` selects the unified view. */
  | { type: 'account'; accountId: string }
  | { type: 'lens'; lensId: string }
  | { type: 'filter'; filter: ActiveFilter }
  | { type: 'settings'; tab: SettingsTab }
  /** A tab of the inbox: a provider category or a virtual one. */
  | { type: 'inboxTab'; tab: InboxTabKey };

export type PaletteKind = 'view' | 'category' | 'account' | 'folder' | 'lens' | 'filter' | 'settings';

export interface PaletteItem {
  id: string;
  kind: PaletteKind;
  label: string;
  /** Shown beside the label: the kind ("Account"), then any details after
   *  " · " (an account's name). Matched, but never enough alone: "account"
   *  names no one place. */
  hint: string;
  /** Matched like the label: the English name and id, so `sent` finds Sent in
   *  any language, and an account's name. */
  keywords: string[];
  /** An account's colour, shown as in the mail list and the sidebar. */
  color?: AccountColor;
  target: PaletteTarget;
}

export interface PaletteContext {
  t: (key: string) => string;
  /** The same keys in English. */
  en: (key: string) => string;
  accounts: Account[];
  activeAccount: Account | null;
  isUnified: boolean;
  aiEnabled: boolean;
  tasksEnabled: boolean;
  memoriesEnabled: boolean;
  lensesEnabled: boolean;
  skillsEnabled: boolean;
  sharedDocsEnabled: boolean;
  calendarEntry: boolean;
  /** Custom IMAP folders of the active account (`useFolderStore`). */
  folders: Folder[];
  smartFilters: SmartFilter[];
  lenses: { id: string; name: string }[];
  /** The provider category tabs the inbox shows for this account scope. */
  inboxCategories: EmailCategory[];
  /** The virtual categories of this account scope (`virtualCategoriesForScope`). */
  virtualCategories: VirtualCategory[];
}

/** A row of the palette: a target, or "search mail for the query". */
export type PaletteRow = { type: 'item'; item: PaletteItem } | { type: 'search' };

// Label key per sidebar view, in sidebar order.
const VIEW_LABELS: [ViewMode, string][] = [
  ['inbox', 'sidebar:inbox'],
  ['tagboard', 'tagboard:title'],
  ['attachments', 'sidebar:attachments'],
  ['drafts', 'sidebar:drafts'],
  ['scheduled', 'sidebar:scheduled'],
  ['sent', 'sidebar:sent'],
  ['starred', 'sidebar:starred'],
  ['snoozed', 'sidebar:snoozed'],
  ['archive', 'sidebar:archive'],
  ['documents', 'sidebar:documents'],
  ['spam', 'sidebar:spam'],
  ['deleted', 'sidebar:deleted'],
  ['contacts', 'sidebar:contacts'],
  ['dashboard', 'sidebar:dashboard'],
  ['chat', 'sidebar:chat'],
  ['tasks', 'sidebar:tasks'],
  ['memory', 'sidebar:memory'],
  ['skills', 'sidebar:skills'],
  ['lenses', 'sidebar:lenses'],
];

const TAG_FILTER_TYPES = new Set(['company', 'priority', 'intent', 'topic']);
const CONTACT_FILTER_LIMIT = 10;

/** Whether the sidebar shows this view (mirrors its conditions). */
function viewShown(view: ViewMode, ctx: PaletteContext): boolean {
  switch (view) {
    case 'tagboard':
    case 'chat':
      return ctx.aiEnabled;
    case 'archive':
      return ctx.isUnified || ctx.activeAccount?.provider !== 'imap';
    case 'documents':
      return ctx.sharedDocsEnabled;
    case 'tasks':
      return ctx.aiEnabled && ctx.tasksEnabled;
    case 'memory':
      return ctx.aiEnabled && ctx.memoriesEnabled;
    case 'skills':
      return ctx.aiEnabled && ctx.skillsEnabled;
    case 'lenses':
      return ctx.aiEnabled && ctx.lensesEnabled;
    default:
      return true;
  }
}

export function buildPaletteItems(ctx: PaletteContext): PaletteItem[] {
  const { t, en } = ctx;
  const kind = (k: PaletteKind) => t(`inbox:palette.kind.${k}`);
  const items: PaletteItem[] = [];

  const viewKind = kind('view');
  for (const [view, key] of VIEW_LABELS) {
    if (!viewShown(view, ctx)) continue;
    items.push({
      id: `view:${view}`,
      kind: 'view',
      label: t(key),
      hint: viewKind,
      keywords: [view, en(key)],
      target: { type: 'view', view },
    });
  }
  if (ctx.calendarEntry) {
    items.push({
      id: 'calendar',
      kind: 'view',
      label: t('sidebar:calendar'),
      hint: viewKind,
      keywords: [en('sidebar:calendar')],
      target: { type: 'calendar' },
    });
  }

  // The inbox's tabs, as its tab strip shows them: provider categories, then
  // the enabled virtual ones.
  const categoryKind = kind('category');
  for (const category of ctx.inboxCategories) {
    const key = `inbox:categoryFilter.${category}`;
    items.push({
      id: `category:${category}`,
      kind: 'category',
      label: t(key),
      hint: categoryKind,
      keywords: [category, en(key)],
      target: { type: 'inboxTab', tab: { kind: 'category', category } },
    });
  }
  for (const vc of ctx.virtualCategories.filter((v) => v.enabled)) {
    // The built-in tab keeps a translated name until the user renames it.
    const builtin = vc.id === BUILTIN_NEWSLETTERS_ID && vc.name === 'Newsletters';
    const key = 'inbox:virtualCategories.presets.newsletters';
    items.push({
      id: `virtual:${vc.id}`,
      kind: 'category',
      label: builtin ? t(key) : vc.name,
      hint: categoryKind,
      keywords: builtin ? [en(key)] : [],
      target: { type: 'inboxTab', tab: { kind: 'virtual', id: vc.id } },
    });
  }

  const accountKind = kind('account');
  if (ctx.accounts.length > 1) {
    items.push({
      id: `account:${ALL_ACCOUNTS_ID}`,
      kind: 'account',
      label: t('sidebar:allAccounts'),
      hint: accountKind,
      keywords: [en('sidebar:allAccounts')],
      target: { type: 'account', accountId: ALL_ACCOUNTS_ID },
    });
  }
  // Labelled by address, as the sidebar lists them: a person's accounts often
  // share one name.
  for (const a of ctx.accounts) {
    const named = a.name && a.name !== a.email;
    const hint = [accountKind, named ? a.name : '', a.enabled ? '' : t('sidebar:accountDisabledSuffix')];
    items.push({
      id: `account:${a.id}`,
      kind: 'account',
      label: a.email,
      hint: hint.filter(Boolean).join(' · '),
      keywords: named ? [a.name] : [],
      color: a.color,
      target: { type: 'account', accountId: a.id },
    });
  }

  // Folders belong to one account: the sidebar lists them only for a concrete
  // one. The folder store keeps the previous account's list until the new
  // fetch lands, so check whose they are.
  const active = ctx.activeAccount;
  if (active && !ctx.isUnified) {
    const folderKind = kind('folder');
    for (const f of ctx.folders.filter((folder) => folder.accountId === active.id)) {
      items.push({
        id: `folder:${f.serverPath}`,
        kind: 'folder',
        label: folderLabel(f.displayName, f.delimiter),
        hint: folderKind,
        keywords: [],
        target: { type: 'view', view: `folder:${f.serverPath}` },
      });
    }
  }

  // Same cut as SmartFilters.tsx: the first 10 contact filters (no "show
  // more"), every tag filter (their groups expand).
  const filterKind = kind('filter');
  const contactFilters = ctx.smartFilters.filter((f) => !TAG_FILTER_TYPES.has(f.type)).slice(0, CONTACT_FILTER_LIMIT);
  const tagFilters = ctx.smartFilters.filter((f) => TAG_FILTER_TYPES.has(f.type));
  // Tag filters carry their group heading, as in the sidebar: one value can
  // sit under two groups.
  const groupLabel = (type: string) => (type === 'company' ? t('sidebar:smartFilters.companies') : type);
  for (const f of [...contactFilters, ...tagFilters]) {
    items.push({
      id: `filter:${f.type}:${f.value}`,
      kind: 'filter',
      label: f.value,
      hint: TAG_FILTER_TYPES.has(f.type) ? `${filterKind} · ${groupLabel(f.type)}` : filterKind,
      keywords: [],
      target: { type: 'filter', filter: { type: f.type, value: f.value } },
    });
  }

  if (viewShown('lenses', ctx)) {
    const lensKind = kind('lens');
    for (const l of ctx.lenses) {
      items.push({
        id: `lens:${l.id}`,
        kind: 'lens',
        label: l.name,
        hint: lensKind,
        keywords: [],
        target: { type: 'lens', lensId: l.id },
      });
    }
  }

  const settings = t('sidebar:settings');
  for (const tab of visibleSettingsTabs(ctx.aiEnabled)) {
    const key = `settings:tabs.${tab.id}`;
    items.push({
      id: `settings:${tab.id}`,
      kind: 'settings',
      label: t(key),
      hint: settings,
      keywords: [tab.id, en(key)],
      target: { type: 'settings', tab: tab.id },
    });
  }

  return items;
}

const KIND_ORDER: PaletteKind[] = ['view', 'category', 'account', 'folder', 'lens', 'filter', 'settings'];

/** Lower-case, accents stripped: `Clasificación` → `clasificacion`. */
function fold(s: string): string {
  return s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

// Chinese writes words without spaces: split those runs into words too, so
// "发送" finds "已发送". Elsewhere a word is a run of letters and digits (the
// ICU word rules would keep "fastmail.com" whole).
const hanSegmenter = typeof Intl.Segmenter === 'function' ? new Intl.Segmenter('zh', { granularity: 'word' }) : null;

function words(s: string): string[] {
  return fold(s)
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean)
    .flatMap((w) =>
      hanSegmenter && /\p{Script=Han}/u.test(w)
        ? [...hanSegmenter.segment(w)].filter((g) => g.isWordLike).map((g) => g.segment)
        : [w],
    );
}

/** Words of an account's or filter's label, without the top-level domain of
 *  an address or domain: "com" or "es" names no one place. Folders keep
 *  theirs, since "Clients.Acme" is a path. */
function labelAnchorWords(item: PaletteItem): string[] {
  const ws = words(item.label);
  const addressLike = item.kind === 'account' || item.kind === 'filter';
  return addressLike && /^\S+\.\p{L}{2,}$/u.test(item.label) ? ws.slice(0, -1) : ws;
}

// How well an item matches, lower is better; null for no match. 0–2 are strong:
// every query word starts a word of the item, and one of them a word of its
// label or keywords (a hint or the English kind alone, like "account" or
// "settings", names no one place; nor does a top-level domain).
// 3 is weak: listed below the search row. Scattered letters never match: "ana"
// must not open Calendario when the user meant to search mail.
function matchTier(item: PaletteItem, query: string, tokens: string[]): number | null {
  const labelWords = words(item.label);
  const keywordWords = item.keywords.flatMap(words);
  // The kind, in English and as shown, names no one place even inside a label
  // ("Todas las cuentas" is named by "todas").
  const kindWords = [item.kind, ...words(item.hint.split(' · ')[0])];
  const anchorWords = [...labelAnchorWords(item), ...keywordWords].filter(
    (w) => !kindWords.some((k) => w.startsWith(k)),
  );
  const allWords = [...labelWords, ...keywordWords, ...words(item.hint), item.kind];
  const startsAny = (ws: string[], tok: string) => ws.some((w) => w.startsWith(tok));
  if (tokens.every((tok) => startsAny(allWords, tok)) && tokens.some((tok) => startsAny(anchorWords, tok))) {
    if (fold(item.label).startsWith(query)) return 0;
    if (tokens.every((tok) => labelWords.some((w) => w.startsWith(tok)))) return 1;
    return 2;
  }
  const text = allWords.join(' ');
  return tokens.every((tok) => text.includes(tok)) ? 3 : null;
}

/** True when the query is search syntax (`from:`, a quoted phrase, `-word`,
 *  grouping), not a place. */
function isSearchSyntax(query: string): boolean {
  return /[:"()]/.test(query) || query.split(/\s+/).some((tok) => tok.startsWith('-'));
}

/**
 * The palette's rows for `query`: strong matches, then the search row, then
 * weak matches — so Enter opens a place the query names and searches mail
 * otherwise. At most `limit` targets. Empty for an empty query or search
 * syntax, where the palette is the plain mail search.
 */
export function rankPalette(items: PaletteItem[], query: string, limit = 8): PaletteRow[] {
  const folded = fold(query.trim());
  if (!folded || isSearchSyntax(folded)) return [];
  const tokens = words(folded);
  if (tokens.length === 0) return [];

  const scored = items
    .map((item) => ({ item, tier: matchTier(item, folded, tokens) }))
    .filter((s): s is { item: PaletteItem; tier: number } => s.tier !== null)
    .sort(
      (a, b) =>
        a.tier - b.tier ||
        KIND_ORDER.indexOf(a.item.kind) - KIND_ORDER.indexOf(b.item.kind) ||
        a.item.label.length - b.item.label.length,
    )
    .slice(0, limit);

  const toRow = (s: { item: PaletteItem }): PaletteRow => ({ type: 'item', item: s.item });
  return [
    ...scored.filter((s) => s.tier < 3).map(toRow),
    { type: 'search' },
    ...scored.filter((s) => s.tier === 3).map(toRow),
  ];
}
