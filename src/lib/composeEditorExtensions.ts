/**
 * The Tiptap extension list behind `RichTextEditor`, kept free of React so
 * the schema can be round-trip tested headlessly.
 *
 * Besides what the toolbar can produce, the schema has to REPRESENT what a
 * draft written in the provider's own web client carries — tables with their
 * sections, caption and column widths, inline styles, `<sub>` / `<sup>` /
 * `<small>` / `<center>` — or ProseMirror drops it the moment the draft is
 * opened here. The attribute lists follow what the backend keeps on send
 * (`sanitize_outgoing_html`); the editor only carries them, the backend
 * decides what is safe.
 */

import Image from '@tiptap/extension-image';
import Link from '@tiptap/extension-link';
import Paragraph from '@tiptap/extension-paragraph';
import { Table, TableCell, TableHeader, TableRow, TableView } from '@tiptap/extension-table';
import { TextStyle } from '@tiptap/extension-text-style';
import Underline from '@tiptap/extension-underline';
import {
  DOMSerializer,
  DOMParser as ProseMirrorDOMParser,
  type Node as ProseMirrorNode,
  type Schema,
} from '@tiptap/pm/model';
import { Plugin, PluginKey } from '@tiptap/pm/state';
import { Decoration, DecorationSet } from '@tiptap/pm/view';
import {
  type Attributes,
  type CommandProps,
  Extension,
  type Extensions,
  getSchema,
  Mark,
  mergeAttributes,
  Node,
  PasteRule,
} from '@tiptap/react';
import StarterKit from '@tiptap/starter-kit';
import { planEmailScheme } from './emailScheme';
import { dropUnreadableColors, parsePastedHtmlFragment } from './pastedColors';

/**
/** Attributes carried verbatim: parsed from and rendered to the same HTML attribute. */
function verbatim(...names: string[]): Attributes {
  return Object.fromEntries(names.map((name) => [name, { default: null }]));
}

const PreservedAttributes = Extension.create({
  name: 'preservedAttributes',
  addGlobalAttributes() {
    return [
      {
        types: [
          'paragraph',
          'heading',
          'blockquote',
          'bulletList',
          'orderedList',
          'listItem',
          'table',
          'tableRow',
          'horizontalRule',
          'codeBlock',
          'bold',
          'italic',
          'underline',
          'strike',
          'subscript',
          'superscript',
          'small',
        ],
        attributes: verbatim('style'),
      },
      {
        types: ['paragraph', 'heading', 'blockquote', 'bulletList', 'orderedList', 'listItem', 'table', 'tableRow'],
        attributes: verbatim('dir'),
      },
      { types: ['paragraph', 'heading'], attributes: verbatim('align') },
      { types: ['horizontalRule'], attributes: verbatim('width', 'size', 'color', 'align') },
      {
        types: ['table'],
        attributes: verbatim('width', 'height', 'align', 'bgcolor', 'border', 'cellpadding', 'cellspacing'),
      },
      { types: ['tableRow'], attributes: verbatim('height', 'align', 'valign', 'bgcolor') },
    ];
  },
});

/**
 * Cells replace two stock attributes: `align` (stock re-renders it as a
 * `text-align` style, which would duplicate the verbatim `style`) and
 * `colwidth` (stock renders a non-HTML `colwidth` attribute).
 */
function cellAttributes(stock: Attributes | undefined): Attributes {
  return {
    ...stock,
    colwidth: { default: null, rendered: false },
    ...verbatim('style', 'width', 'height', 'align', 'valign', 'bgcolor', 'dir'),
  };
}

/** The `<font size>` scale, 1–7, as CSS keywords. */
const FONT_SIZES = ['x-small', 'small', 'medium', 'large', 'x-large', 'xx-large', 'xxx-large'];

/** The inline style of a `<span>`, or the one a `<font>` tag's attributes stand for. */
function ownTextStyle(element: Element): string {
  if (element.tagName !== 'FONT') return (element.getAttribute('style') ?? '').trim().replace(/;$/, '');
  const color = element.getAttribute('color');
  const face = element.getAttribute('face');
  const size = FONT_SIZES[Number(element.getAttribute('size')) - 1];
  return [color && `color: ${color}`, face && `font-family: ${face}`, size && `font-size: ${size}`]
    .filter(Boolean)
    .join('; ');
}

/**
 * A mark cannot nest inside itself, so text inside nested styled spans gets
 * one mark carrying the outer styles followed by the inner ones.
 */
function inheritedTextStyle(element: HTMLElement): string | null {
  const styles: string[] = [];
  for (let el: Element | null = element; el; el = el.parentElement?.closest('span, font') ?? null) {
    styles.unshift(ownTextStyle(el));
  }
  return styles.filter(Boolean).join('; ') || null;
}

/** `thead` / `tfoot` a row was written in; `null` is the body. */
type RowSection = 'head' | 'foot' | null;

/** The caption of a table: its text and the two attributes the backend keeps. */
interface TableCaption {
  text: string;
  attrs: Record<string, string>;
}

/** The attributes of each `<col>`, in order. */
type TableCols = Record<string, string>[];

function pickAttributes(element: Element, names: string[]): Record<string, string> {
  const picked: Record<string, string> = {};
  for (const name of names) {
    const value = element.getAttribute(name);
    if (value !== null) picked[name] = value;
  }
  return picked;
}

/** A direct child of the table: nested tables have their own. */
function ownChildren(table: Element, tag: string): Element[] {
  return Array.from(table.children).filter((child) => child.tagName === tag);
}

function parseCaption(table: HTMLElement): TableCaption | null {
  const caption = ownChildren(table, 'CAPTION')[0];
  if (!caption) return null;
  return { text: caption.textContent ?? '', attrs: pickAttributes(caption, ['style', 'align']) };
}

function parseCols(table: HTMLElement): TableCols | null {
  const cols = ownChildren(table, 'COLGROUP').flatMap((group) => {
    const own = Array.from(group.children).filter((child) => child.tagName === 'COL');
    // A colgroup without <col> stands for `span` columns itself.
    return (own.length > 0 ? own : [group]).map((col) => pickAttributes(col, ['span', 'width', 'style']));
  });
  return cols.length > 0 ? cols : null;
}

/** How many columns a table has, read off its first row. */
function columnCount(table: ProseMirrorNode): number {
  let count = 0;
  table.firstChild?.forEach((cell) => {
    count += Number(cell.attrs.colspan) || 1;
  });
  return count;
}

/**
 * Inert HTML document with no browsing context, used for serialization so
 * creating an `<img src="https://...">` outside the live view never triggers a
 * network request in WebKit/WKWebView.
 */
let cachedInertDocument: Document | null = null;
export function getInertDocument(): Document {
  if (!cachedInertDocument) {
    cachedInertDocument = document.implementation.createHTMLDocument('');
  }
  return cachedInertDocument;
}

function element(
  tag: string,
  attributes: Record<string, unknown> = {},
  doc: Document = getInertDocument(),
): HTMLElement {
  const el = doc.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (value !== null && value !== undefined) el.setAttribute(name, String(value));
  }
  return el;
}

/**
 * A table as HTML. ProseMirror's table model is a flat list of rows, so the
 * sections cannot be nodes: each row remembers the one it came from and the
 * rows are regrouped here, header first and footer last. The caption and the
 * column widths travel as attributes of the table. A `<colgroup>` that no
 * longer adds up to the table's columns (one was added or removed) is left
 * out rather than written wrong.
 */
function renderTable(node: ProseMirrorNode, attributes: Record<string, unknown>): HTMLElement {
  const doc = getInertDocument();
  const table = element('table', attributes, doc);

  const caption = node.attrs.caption as TableCaption | null;
  if (caption) {
    table.appendChild(element('caption', caption.attrs, doc)).textContent = caption.text;
  }

  const cols = node.attrs.cols as TableCols | null;
  if (cols && cols.reduce((sum, col) => sum + (Number(col.span) || 1), 0) === columnCount(node)) {
    const colgroup = table.appendChild(element('colgroup', {}, doc));
    for (const col of cols) colgroup.appendChild(element('col', col, doc));
  }

  const serializer = DOMSerializer.fromSchema(node.type.schema);
  const sections: [RowSection, string][] = [
    ['head', 'thead'],
    [null, 'tbody'],
    ['foot', 'tfoot'],
  ];
  for (const [section, tag] of sections) {
    const rows: ProseMirrorNode[] = [];
    node.forEach((row) => {
      if ((row.attrs.section as RowSection) === section) rows.push(row);
    });
    if (rows.length === 0) continue;
    const group = table.appendChild(element(tag, {}, doc));
    for (const row of rows) group.appendChild(serializer.serializeNode(row, { document: doc }));
  }
  return table;
}

/**
 * The stock editing view, plus the caption: it is not part of the document
 * (see `renderTable`), so it is shown above the rows, read-only.
 */
class ComposeTableView extends TableView {
  private caption: HTMLElement | null = null;

  constructor(...args: ConstructorParameters<typeof TableView>) {
    super(...args);
    this.showCaption(args[0]);
  }

  update(node: ProseMirrorNode): boolean {
    if (!super.update(node)) return false;
    this.showCaption(node);
    return true;
  }

  private showCaption(node: ProseMirrorNode): void {
    const caption = node.attrs.caption as TableCaption | null;
    this.caption?.remove();
    this.caption = null;
    if (!caption) return;
    this.caption = element('caption', { ...caption.attrs, contenteditable: 'false' }, this.table.ownerDocument);
    this.caption.textContent = caption.text;
    this.table.prepend(this.caption);
  }
}

/** A mark for an inline tag that carries nothing but itself. */
function inlineTagMark(name: string, tag: string): Mark {
  return Mark.create({
    name,
    parseHTML() {
      return [{ tag }];
    },
    renderHTML() {
      return [tag, 0];
    },
  });
}

/**
 * `<center>` as a block around other blocks, written back as `<center>`:
 * newsletters centre whole tables with it. Text directly inside it becomes a
 * paragraph inside it, which looks the same.
 */
const Center = Node.create({
  name: 'center',
  group: 'block',
  content: 'block+',
  defining: true,
  parseHTML() {
    return [{ tag: 'center' }];
  },
  renderHTML() {
    return ['center', 0];
  },
});

/**
 * The account signature a composer inserted (`src/lib/signature.ts`), kept as
 * one block so it can be swapped when the From account changes and kept when
 * an AI draft replaces the text. Ranked above the paragraph rule, which would
 * otherwise read a text-only `<div>` as a plain paragraph.
 */
/**
 * Decorates `[data-emailops-signature]` nodes with `data-signature-dark` using
 * `planEmailScheme(..., 'dark')` so Compose's dark theme adapts styled HTML
 * signatures identically to `EmailHtmlFrame` (inverting light designs, leaving
 * already-dark and plain-text signatures alone). Using ProseMirror node
 * decorations avoids DOM mutations outside ProseMirror's own reconciliation
 * (which would trigger an infinite DOMObserver loop in WKWebView) and never
 * writes the attribute into the document or serialized email HTML.
 */
function buildSignatureDarkDecorations(doc: ProseMirrorNode, schema: Schema): DecorationSet {
  const decorations: Decoration[] = [];
  doc.descendants((node, pos) => {
    if (node.type.name !== 'signature') return true;
    const html = serializeDocHtml(node, schema);
    if (!/style\s*=|bgcolor\s*=|<table\b|<font\b/i.test(html)) return false;
    const mode = planEmailScheme(html, 'dark').invert ? 'invert' : 'native';
    decorations.push(Decoration.node(pos, pos + node.nodeSize, { 'data-signature-dark': mode }));
    return false;
  });
  return decorations.length > 0 ? DecorationSet.create(doc, decorations) : DecorationSet.empty;
}

const SignatureDarkScheme = Extension.create({
  name: 'signatureDarkScheme',
  addProseMirrorPlugins() {
    return [
      new Plugin<DecorationSet>({
        key: new PluginKey('signatureDarkScheme'),
        state: {
          init: (_, state) => buildSignatureDarkDecorations(state.doc, state.schema),
          apply: (tr, prev, _, newState) =>
            tr.docChanged ? buildSignatureDarkDecorations(newState.doc, newState.schema) : prev,
        },
        props: {
          decorations(state) {
            return this.getState(state) ?? DecorationSet.empty;
          },
        },
      }),
    ];
  },
});

const Signature = Node.create({
  name: 'signature',
  group: 'block',
  content: 'block+',
  defining: true,
  parseHTML() {
    return [{ tag: 'div[data-emailops-signature]', priority: 60 }];
  },
  renderHTML() {
    return ['div', { 'data-emailops-signature': '' }, 0];
  },
});

/** A text style with its `property` set to `value`, or dropped when `value` is null. */
function withStyleProperty(style: string | null, property: string, value: string | null): string | null {
  const kept = (style ?? '')
    .split(';')
    .map((declaration) => declaration.trim())
    .filter((declaration) => declaration !== '' && declaration.split(':')[0].trim().toLowerCase() !== property);
  if (value) kept.push(`${property}: ${value}`);
  return kept.join('; ') || null;
}

/** The value of `property` in a text style, or null when it has none. */
export function styleProperty(style: string | null, property: string): string | null {
  for (const declaration of (style ?? '').split(';')) {
    const colon = declaration.indexOf(':');
    if (colon !== -1 && declaration.slice(0, colon).trim().toLowerCase() === property) {
      return declaration.slice(colon + 1).trim();
    }
  }
  return null;
}

/** Inline formatting marks that can carry a preserved `style` attribute. */
const STYLED_INLINE_MARKS = new Set(['bold', 'italic', 'underline', 'strike', 'subscript', 'superscript', 'small']);

/**
 * Set (or with null, drop) one property of the text style over the selection,
 * or of the text about to be typed when nothing is selected. The text-style
 * mark keeps a draft's inline `style` verbatim, so the property is written
 * into that same string — a separate attribute would render the property
 * twice, and the draft's own value would win. Any conflicting declaration of
 * `property` on preserved-style inline marks (such as `<strong style="color:…">`)
 * is also stripped so the toolbar choice always wins visually.
 */
function setStyleProperty(property: string, value: string | null) {
  return ({ tr, state, dispatch }: CommandProps) => {
    const type = state.schema.marks.textStyle;
    const { from, to, empty } = tr.selection;
    if (empty) {
      const marks = state.storedMarks ?? tr.selection.$from.marks();
      const current = (type.isInSet(marks)?.attrs.style as string | null) ?? null;
      const style = withStyleProperty(current, property, value);
      const nextMarks = marks
        .filter((mark) => mark.type !== type)
        .map((mark) => {
          if (!STYLED_INLINE_MARKS.has(mark.type.name) || typeof mark.attrs.style !== 'string') return mark;
          const cleaned = withStyleProperty(mark.attrs.style, property, null);
          return mark.type.create({ ...mark.attrs, style: cleaned });
        })
        .concat(style ? [type.create({ style })] : []);
      tr.setStoredMarks(nextMarks);
    } else {
      tr.doc.nodesBetween(from, to, (node, pos) => {
        if (!node.isText) return;
        const start = Math.max(pos, from);
        const end = Math.min(pos + node.nodeSize, to);
        for (const mark of node.marks) {
          if (!STYLED_INLINE_MARKS.has(mark.type.name) || typeof mark.attrs.style !== 'string') continue;
          const cleaned = withStyleProperty(mark.attrs.style, property, null);
          if (cleaned !== mark.attrs.style) {
            tr.removeMark(start, end, mark);
            tr.addMark(start, end, mark.type.create({ ...mark.attrs, style: cleaned }));
          }
        }
        const current = (type.isInSet(node.marks)?.attrs.style as string | null) ?? null;
        const style = withStyleProperty(current, property, value);
        if (style) tr.addMark(start, end, type.create({ style }));
        else tr.removeMark(start, end, type);
      });
    }
    if (dispatch) dispatch(tr);
    return true;
  };
}

/** Outgoing-email-safe inline CSS properties (mirrors `STYLE_PROPERTIES` in
 *  `src-tauri/src/services/emails/html_sanitizer.rs`). Filtering pasted HTML
 *  to this allowlist drops browser computed-style clipboard noise (such as
 *  `-webkit-text-stroke-width`, `orphans`, `widows`, `cursor`, `filter`,
 *  `outline`) as well as unsafe `url()`/`expression()` values. */
const ALLOWED_PASTED_STYLE_PROPERTIES = new Set([
  'color',
  'background-color',
  'font-family',
  'font-size',
  'font-weight',
  'font-style',
  'text-align',
  'text-decoration',
  'text-indent',
  'text-transform',
  'line-height',
  'letter-spacing',
  'white-space',
  'vertical-align',
  'display',
  'width',
  'min-width',
  'max-width',
  'height',
  'min-height',
  'max-height',
  'padding',
  'padding-top',
  'padding-right',
  'padding-bottom',
  'padding-left',
  'margin',
  'margin-top',
  'margin-right',
  'margin-bottom',
  'margin-left',
  'border',
  'border-top',
  'border-right',
  'border-bottom',
  'border-left',
  'border-color',
  'border-style',
  'border-width',
  'border-radius',
  'border-collapse',
  'border-spacing',
  'list-style-type',
]);

const ALLOWED_PASTED_DISPLAY_VALUES = new Set(['block', 'inline', 'inline-block', 'table', 'table-row', 'table-cell']);

const SAFE_TEXT_DECORATION_LINES = new Set(['none', 'underline', 'line-through', 'overline']);

/** Filter pasted inline CSS to the backend's outgoing allowlist before
 *  ProseMirror parses it into the live DOM: strips remote `url()` / expression
 *  traps and drops WebKit/Blink computed-style clipboard noise while preserving
 *  shorthand `text-decoration` when WebKit expands it to `text-decoration-line`. */
function stripUnsafePastedCss(html: string): string {
  const doc = parsePastedHtmlFragment(html);
  for (const el of Array.from(doc.body.querySelectorAll('[style]'))) {
    const raw = el.getAttribute('style') ?? '';
    const uncommented = raw.replace(/\/\*[\s\S]*?(?:\*\/|$)/g, ' ');
    const kept: string[] = [];
    let hasTextDecoration = false;
    let fallbackTextDecoration: string | null = null;
    for (const rawDecl of uncommented.split(';')) {
      const colon = rawDecl.indexOf(':');
      if (colon === -1) continue;
      const prop = rawDecl.slice(0, colon).trim().toLowerCase();
      const val = rawDecl.slice(colon + 1).trim();
      if (!prop || !val) continue;
      const lowerVal = val.toLowerCase();
      if (['url(', 'expression(', '\\', '@', 'javascript:'].some((needle) => lowerVal.includes(needle))) continue;
      if (prop === 'text-decoration-line') {
        const normalized = lowerVal.replace(/\s*!important\s*$/, '').trim();
        if (SAFE_TEXT_DECORATION_LINES.has(normalized)) {
          fallbackTextDecoration = normalized;
        }
        continue;
      }
      if (!ALLOWED_PASTED_STYLE_PROPERTIES.has(prop)) continue;
      if (prop === 'display') {
        const normalized = lowerVal.replace(/\s*!important\s*$/, '').trim();
        if (!ALLOWED_PASTED_DISPLAY_VALUES.has(normalized)) continue;
      }
      if (prop === 'text-decoration') hasTextDecoration = true;
      kept.push(`${prop}: ${val}`);
    }
    if (!hasTextDecoration && fallbackTextDecoration) {
      kept.push(`text-decoration: ${fallbackTextDecoration}`);
    }
    if (kept.length > 0) el.setAttribute('style', kept.join('; '));
    else el.removeAttribute('style');
  }
  return doc.body.innerHTML;
}

/**
 * Pasted HTML passes through `dropUnreadableColors` and `stripUnsafePastedCss`
 * before it is parsed: the schema keeps inline styles (for webmail drafts), so
 * a colour the source app's theme put on copied text would otherwise be sent as
 * it is, and a remote `url(...)` on a pasted link/cell would fetch in the live
 * WebView DOM.
 */
const ReadablePaste = Extension.create({
  name: 'readablePaste',
  addProseMirrorPlugins() {
    return [
      new Plugin({
        key: new PluginKey('readablePaste'),
        props: { transformPastedHTML: (html) => stripUnsafePastedCss(dropUnreadableColors(html)) },
      }),
    ];
  },
});

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    clearFormatting: {
      /** Clear the formatting of the selection: see `clearFormatting`. */
      clearFormatting: () => ReturnType;
    };
  }
}

/** Blocks around other blocks whose inline style clearing drops, keeping the block. */
const STYLED_WRAPPERS = new Set(['blockquote', 'bulletList', 'orderedList', 'listItem']);

/**
 * The selected text loses every mark but its link, the text blocks it touches
 * become plain paragraphs (a pasted heading too: the toolbar has no other way
 * back to body text), and the lists and quotes around it lose their inline
 * style but stay. Tables keep their layout. With nothing selected, the text
 * typed next is plain.
 */
function clearFormatting() {
  return ({ tr, state, dispatch }: CommandProps) => {
    const { schema } = state;
    const { from, to, empty } = tr.selection;
    for (const type of Object.values(schema.marks)) {
      if (type !== schema.marks.link) tr.removeMark(from, to, type);
    }
    tr.setBlockType(from, to, schema.nodes.paragraph);
    tr.doc.nodesBetween(from, to, (node, pos) => {
      if (STYLED_WRAPPERS.has(node.type.name) && node.attrs.style) {
        tr.setNodeMarkup(pos, undefined, { ...node.attrs, style: null });
      }
    });
    // Last: every step above resets the stored marks.
    if (empty) tr.setStoredMarks([]);
    if (dispatch) dispatch(tr);
    return true;
  };
}

declare module '@tiptap/core' {
  interface Commands<ReturnType> {
    indentation: {
      /** Indent the selected blocks one step: see `Indentation`. */
      indent: () => ReturnType;
      /** Undo one step of `indent`. */
      outdent: () => ReturnType;
    };
  }
}

/** One indentation step, as Gmail writes it. */
const INDENT_STEP_PX = 40;

/** Blocks that take a left margin. A list item nests instead. */
const INDENTABLE = new Set(['paragraph', 'heading']);

/** Lists: their paragraphs nest with the list, so a margin never goes inside. */
const LISTS = new Set(['bulletList', 'orderedList', 'listItem']);

/** Pixels per unit of the absolute CSS lengths, and of `em`/`rem` at the
 *  16px body size, for margins a draft brought from another mail client. */
const PX_PER_UNIT: Record<string, number> = {
  px: 1,
  pt: 4 / 3,
  pc: 16,
  in: 96,
  cm: 96 / 2.54,
  mm: 96 / 25.4,
  em: 16,
  rem: 16,
};

/** A `margin-left` in pixels: 0 when absent, null for a unit we cannot
 *  convert (a percentage), which is then left as it is. */
function marginPx(value: string | null): number | null {
  if (!value) return 0;
  const match = /^(-?\d*\.?\d+)\s*([a-z]*)$/i.exec(value.trim());
  if (!match) return null;
  const perUnit = PX_PER_UNIT[(match[2] || 'px').toLowerCase()];
  return perUnit === undefined ? null : Math.round(Number(match[1]) * perUnit);
}

/**
 * Move every paragraph and heading the selection touches one step right
 * (`step` 1) or left (-1), as a `margin-left` in its own inline style, which
 * the schema keeps and the outgoing sanitizer allows. False when nothing
 * moves (outdenting text already at the margin).
 */
function shiftIndent(step: 1 | -1) {
  return ({ tr, state, dispatch }: CommandProps) => {
    const { from, to } = tr.selection;
    let changed = false;
    state.doc.nodesBetween(from, to, (node, pos) => {
      if (LISTS.has(node.type.name)) return false;
      if (!INDENTABLE.has(node.type.name)) return true;
      const style = (node.attrs.style as string | null) ?? null;
      const current = marginPx(styleProperty(style, 'margin-left'));
      if (current === null) return false;
      const next = Math.max(0, current + step * INDENT_STEP_PX);
      if (next !== current) {
        const value = next > 0 ? `${next}px` : null;
        tr.setNodeMarkup(pos, undefined, { ...node.attrs, style: withStyleProperty(style, 'margin-left', value) });
        changed = true;
      }
      return false;
    });
    if (changed && dispatch) dispatch(tr);
    return changed;
  };
}

/**
 * Indent and outdent, from the toolbar or with Mod-] / Mod-[ (Gmail's
 * shortcuts). In a list they nest or un-nest the item, as Tab and Shift-Tab
 * already do there; elsewhere they shift the blocks' left margin.
 */
const Indentation = Extension.create({
  name: 'indentation',
  addCommands() {
    return {
      indent:
        () =>
        ({ commands, editor }) =>
          editor.isActive('listItem') ? commands.sinkListItem('listItem') : commands.command(shiftIndent(1)),
      outdent:
        () =>
        ({ commands, editor }) =>
          editor.isActive('listItem') ? commands.liftListItem('listItem') : commands.command(shiftIndent(-1)),
    };
  },
  addKeyboardShortcuts() {
    return {
      'Mod-]': () => this.editor.commands.indent(),
      'Mod-[': () => this.editor.commands.outdent(),
    };
  },
});

/** The toolbar's font, size and colour pickers and its Clear formatting button. */
const FontControls = Extension.create({
  name: 'fontControls',
  addCommands() {
    return {
      clearFormatting,
      setFontFamily: (font: string) => setStyleProperty('font-family', font),
      unsetFontFamily: () => setStyleProperty('font-family', null),
      setFontSize: (size: string) => setStyleProperty('font-size', size),
      unsetFontSize: () => setStyleProperty('font-size', null),
      setColor: (color: string) => setStyleProperty('color', color),
      unsetColor: () => setStyleProperty('color', null),
    };
  },
});

/** Safe inline raster image sources rendered directly in the live editor DOM.
 *  SVG is intentionally excluded (`image/svg+xml` can carry script/references). */
const LOCAL_INLINE_IMAGE_RE = /^data:image\/(?:png|jpeg|gif|webp);/i;

function isLocalInlineImageSrc(src: string): boolean {
  return src.startsWith('cid:') || LOCAL_INLINE_IMAGE_RE.test(src);
}

/** Safe CSS presentation properties applied to a live `<img>` inside the
 *  ProseMirror NodeView (never `url()`, `position`, `z-index`, or `display`). */
const SAFE_LIVE_IMAGE_STYLE_PROPS = new Set([
  'width',
  'height',
  'max-width',
  'max-height',
  'min-width',
  'min-height',
  'border',
  'border-top',
  'border-right',
  'border-bottom',
  'border-left',
  'border-color',
  'border-style',
  'border-width',
  'border-radius',
  'padding',
  'padding-top',
  'padding-right',
  'padding-bottom',
  'padding-left',
  'margin',
  'margin-top',
  'margin-right',
  'margin-bottom',
  'margin-left',
  'vertical-align',
  'background-color',
]);

function safeLiveImageStyleEntries(style: string | null): [string, string][] {
  if (!style) return [];
  const uncommented = style.replace(/\/\*[\s\S]*?(?:\*\/|$)/g, ' ');
  const entries: [string, string][] = [];
  for (const rawDecl of uncommented.split(';')) {
    const colon = rawDecl.indexOf(':');
    if (colon === -1) continue;
    const prop = rawDecl.slice(0, colon).trim().toLowerCase();
    const val = rawDecl.slice(colon + 1).trim();
    if (!prop || !val || !SAFE_LIVE_IMAGE_STYLE_PROPS.has(prop)) continue;
    const lower = val.toLowerCase();
    if (['url(', 'expression(', '\\', '@', 'javascript:'].some((needle) => lower.includes(needle))) continue;
    entries.push([prop, val]);
  }
  return entries;
}

function numericDimension(raw: unknown): number | null {
  if (typeof raw === 'number' && Number.isFinite(raw)) return raw;
  if (typeof raw !== 'string') return null;
  const match = /^(\d+(?:\.\d+)?)\s*(?:px)?$/i.exec(raw.trim());
  return match ? Number(match[1]) : null;
}

function applyLocalImageAttrs(img: HTMLImageElement, node: ProseMirrorNode): void {
  const src = typeof node.attrs.src === 'string' ? node.attrs.src : '';
  img.src = src;
  if (typeof node.attrs.alt === 'string') img.alt = node.attrs.alt;
  else img.removeAttribute('alt');
  if (typeof node.attrs.title === 'string') img.title = node.attrs.title;
  else img.removeAttribute('title');
  if (node.attrs.width != null && String(node.attrs.width).trim() !== '') {
    img.setAttribute('width', String(node.attrs.width));
  } else {
    img.removeAttribute('width');
  }
  if (node.attrs.height != null && String(node.attrs.height).trim() !== '') {
    img.setAttribute('height', String(node.attrs.height));
  } else {
    img.removeAttribute('height');
  }
  img.removeAttribute('style');
  const styleEntries = safeLiveImageStyleEntries(typeof node.attrs.style === 'string' ? node.attrs.style : null);
  for (const [prop, val] of styleEntries) {
    img.style.setProperty(prop, val);
  }
  const attrHeight = numericDimension(node.attrs.height);
  const hasExplicitWidth = img.hasAttribute('width') || styleEntries.some(([prop]) => prop === 'width');
  const hasInlineHeight = styleEntries.some(([prop]) => prop === 'height');
  if (attrHeight !== null && attrHeight > 0 && !hasExplicitWidth && !hasInlineHeight) {
    img.style.setProperty('height', `${attrHeight}px`);
    img.style.setProperty('width', 'auto');
    img.style.setProperty('object-fit', 'contain');
  }
  img.className = 'inline-block align-middle max-w-full h-auto my-0';
}

function applyRemotePlaceholderAttrs(placeholder: HTMLSpanElement, node: ProseMirrorNode): void {
  const src = typeof node.attrs.src === 'string' ? node.attrs.src : '';
  placeholder.setAttribute('data-remote-image-placeholder', 'true');
  placeholder.setAttribute('contenteditable', 'false');
  const w = numericDimension(node.attrs.width);
  const h = numericDimension(node.attrs.height);
  const compact = (w !== null && w <= 48) || (h !== null && h <= 48);
  placeholder.className = compact
    ? 'inline-flex items-center align-middle px-1 py-0 rounded border border-dashed border-gray-300 bg-gray-50 text-[10px] leading-tight text-gray-500 select-none'
    : 'inline-flex items-center align-middle px-2 py-0.5 rounded border border-dashed border-gray-300 bg-gray-50 text-xs text-gray-500 select-none';
  placeholder.title = src;
  const alt = typeof node.attrs.alt === 'string' ? node.attrs.alt.trim() : '';
  let hostLabel = '';
  try {
    hostLabel = new URL(src).hostname;
  } catch {
    hostLabel = '';
  }
  placeholder.textContent = alt || hostLabel || 'IMG';
}

export const composeEditorExtensions: Extensions = [
  StarterKit.configure({
    // We want StarterKit defaults but explicit about a few things.
    heading: { levels: [1, 2, 3] },
    // StarterKit 3 bundles these; we register our own configured copies below.
    link: false,
    underline: false,
    paragraph: false,
  }),
  // Webmail clients write lines as `<div>`s. ProseMirror already turns a
  // text-only `<div>` into a paragraph; matching it explicitly lets the
  // paragraph keep that div's `style` (alignment, mostly).
  Paragraph.extend({
    parseHTML() {
      return [
        { tag: 'p' },
        {
          tag: 'div',
          getAttrs: (element) =>
            element.querySelector('div, p, table, ul, ol, blockquote, pre, hr, h1, h2, h3, h4, h5, h6') ? false : null,
        },
      ];
    },
  }),
  Underline,
  Indentation,
  // Align with docSchema.ts: strip `target` so tauri-plugin-shell cannot open
  // `<a target="_blank">` clicks directly without ExternalLinkDialog confirmation,
  // while preserving inline `style` (signature/CTA link styling).
  // Also guard Tiptap's stock link paste rules so HTML pastes never clobber
  // existing styled `<a>` marks or auto-link plain brand names (e.g. "Acme.ai").
  Link.extend({
    addAttributes() {
      const { target: _target, ...attributes } = this.parent?.() ?? {};
      return {
        ...attributes,
        ...verbatim('style'),
      };
    },
    addPasteRules() {
      const rules = this.parent?.() ?? [];
      const linkType = this.type;
      return rules.map((rule) => {
        const origFind = rule.find;
        return new PasteRule({
          find:
            typeof origFind === 'function'
              ? (text, event) => {
                  const matches = origFind(text, event);
                  if (!matches) return matches;
                  const isHtmlPaste = Boolean(event?.clipboardData?.getData('text/html'));
                  if (!isHtmlPaste) return matches;
                  // On HTML pastes, link explicit unlinked schemes (https://, http://, mailto:)
                  // without turning plain brand names like "Acme.ai" into links.
                  return matches.filter((m) => /^(?:https?:\/\/|mailto:)/i.test(m.text.trim()));
                }
              : origFind,
          handler(props) {
            // Skip individual ranges that already carry a styled `<a>` mark without
            // returning `null` (which Tiptap's PasteRule runner treats as aborting the
            // entire paste rule for all other matches in the same paste).
            if (props.state.doc.rangeHasMark(props.range.from, props.range.to, linkType)) return;
            return rule.handler(props);
          },
        });
      });
    },
    addProseMirrorPlugins() {
      const plugins = this.parent?.() ?? [];
      return plugins.map((plugin) => {
        const origAppend = plugin.spec.appendTransaction;
        if (!origAppend) return plugin;
        return new Plugin({
          ...plugin.spec,
          appendTransaction(transactions, oldState, newState) {
            if (transactions.some((tr) => tr.getMeta('paste') || tr.getMeta('uiEvent') === 'paste')) {
              return null;
            }
            return origAppend(transactions, oldState, newState);
          },
        });
      });
    },
  }).configure({
    openOnClick: false,
    autolink: true,
    HTMLAttributes: { rel: 'noopener noreferrer', target: null },
  }),
  // Inline images (`inline: true`) so `Link` marks can wrap `<img>` (#406) and
  // multiple icons can sit side by side (#405). Keep `src` intact in the
  // ProseMirror document so serialized HTML never destroys hosted signature
  // logos or synced drafts, while rendering remote/SVG URLs as a non-fetching
  // placeholder in the live editor DOM.
  Image.extend({
    addAttributes() {
      return {
        ...this.parent?.(),
        ...verbatim('width', 'height', 'style', 'border', 'align'),
      };
    },
    addNodeView() {
      return ({ node: initialNode }) => {
        let currentNode = initialNode;
        const initialSrc = typeof initialNode.attrs.src === 'string' ? initialNode.attrs.src : '';
        const isLocal = isLocalInlineImageSrc(initialSrc);
        if (isLocal) {
          const img = document.createElement('img');
          applyLocalImageAttrs(img, initialNode);
          return {
            dom: img,
            update(updatedNode) {
              if (updatedNode.type !== currentNode.type) return false;
              const nextSrc = typeof updatedNode.attrs.src === 'string' ? updatedNode.attrs.src : '';
              if (!isLocalInlineImageSrc(nextSrc)) return false;
              currentNode = updatedNode;
              applyLocalImageAttrs(img, updatedNode);
              return true;
            },
          };
        }
        const placeholder = document.createElement('span');
        applyRemotePlaceholderAttrs(placeholder, initialNode);
        return {
          dom: placeholder,
          update(updatedNode) {
            if (updatedNode.type !== currentNode.type) return false;
            const nextSrc = typeof updatedNode.attrs.src === 'string' ? updatedNode.attrs.src : '';
            if (isLocalInlineImageSrc(nextSrc)) return false;
            currentNode = updatedNode;
            applyRemotePlaceholderAttrs(placeholder, updatedNode);
            return true;
          },
        };
      };
    },
  }).configure({
    inline: true,
    allowBase64: true,
    HTMLAttributes: {},
  }),
  // Stock rendering adds a `<colgroup>` of `min-width` columns and a
  // `min-width` style for its resize UI; none of that belongs in an email.
  // What the table was written with does: see `renderTable`.
  Table.extend({
    addAttributes() {
      return {
        ...this.parent?.(),
        caption: { default: null, rendered: false, parseHTML: parseCaption },
        cols: { default: null, rendered: false, parseHTML: parseCols },
      };
    },
    parseHTML() {
      // The caption is read into an attribute; as content it would become a row.
      return [{ tag: 'table' }, { tag: 'caption', ignore: true }];
    },
    renderHTML({ node, HTMLAttributes }) {
      return renderTable(node, mergeAttributes(this.options.HTMLAttributes, HTMLAttributes));
    },
  }).configure({ View: ComposeTableView }),
  TableRow.extend({
    addAttributes() {
      return {
        ...this.parent?.(),
        section: {
          default: null,
          rendered: false,
          parseHTML: (row): RowSection =>
            row.parentElement?.tagName === 'THEAD' ? 'head' : row.parentElement?.tagName === 'TFOOT' ? 'foot' : null,
        },
      };
    },
  }),
  TableCell.extend({
    addAttributes() {
      return cellAttributes(this.parent?.());
    },
  }),
  TableHeader.extend({
    addAttributes() {
      return cellAttributes(this.parent?.());
    },
  }),
  TextStyle.extend({
    addAttributes() {
      return {
        style: {
          default: null,
          parseHTML: (el: HTMLElement) => inheritedTextStyle(el),
          renderHTML: (attrs: Record<string, unknown>) =>
            typeof attrs.style === 'string' && attrs.style ? { style: attrs.style } : {},
        },
      };
    },
    parseHTML() {
      return [{ tag: 'span', getAttrs: (element) => (element.hasAttribute('style') ? null : false) }, { tag: 'font' }];
    },
  }),
  FontControls,
  ReadablePaste,
  inlineTagMark('subscript', 'sub'),
  inlineTagMark('superscript', 'sup'),
  inlineTagMark('small', 'small'),
  Center,
  Signature,
  SignatureDarkScheme,
  PreservedAttributes,
];

let cachedComposeSchema: Schema | null = null;
function getComposeSchema(): Schema {
  if (!cachedComposeSchema) {
    cachedComposeSchema = getSchema(composeEditorExtensions);
  }
  return cachedComposeSchema;
}

/** Serialize a ProseMirror document to HTML over an inert document so WebKit
 *  never fetches remote `<img src="https://...">` URLs during serialization. */
export function serializeDocHtml(doc: ProseMirrorNode, schema: Schema): string {
  const inert = getInertDocument();
  const container = inert.createElement('div');
  container.appendChild(DOMSerializer.fromSchema(schema).serializeFragment(doc.content, { document: inert }));
  return container.innerHTML;
}

/** Parse and re-serialize `html` through the compose ProseMirror schema over
 *  an inert document (no React mount, no live DOM, no remote image fetches). */
export function normalizeComposeHtml(html: string): string {
  if (!html.trim()) return '';
  const schema = getComposeSchema();
  const inert = getInertDocument();
  const container = inert.createElement('div');
  container.innerHTML = html;
  const doc = ProseMirrorDOMParser.fromSchema(schema).parse(container);
  return serializeDocHtml(doc, schema);
}
