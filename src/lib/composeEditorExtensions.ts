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
import { DOMSerializer, type Node as ProseMirrorNode } from '@tiptap/pm/model';
import { Plugin, PluginKey } from '@tiptap/pm/state';
import {
  type Attributes,
  type CommandProps,
  Extension,
  type Extensions,
  Mark,
  mergeAttributes,
  Node,
} from '@tiptap/react';
import StarterKit from '@tiptap/starter-kit';
import { dropUnreadableColors } from './pastedColors';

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
        types: ['paragraph', 'heading', 'blockquote', 'bulletList', 'orderedList', 'listItem', 'table', 'tableRow'],
        attributes: verbatim('style'),
      },
      { types: ['paragraph', 'heading'], attributes: verbatim('align') },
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
    ...verbatim('style', 'width', 'height', 'align', 'valign', 'bgcolor'),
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

function element(tag: string, attributes: Record<string, unknown> = {}): HTMLElement {
  const el = document.createElement(tag);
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
  const table = element('table', attributes);

  const caption = node.attrs.caption as TableCaption | null;
  if (caption) {
    table.appendChild(element('caption', caption.attrs)).textContent = caption.text;
  }

  const cols = node.attrs.cols as TableCols | null;
  if (cols && cols.reduce((sum, col) => sum + (Number(col.span) || 1), 0) === columnCount(node)) {
    const colgroup = table.appendChild(element('colgroup'));
    for (const col of cols) colgroup.appendChild(element('col', col));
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
    const group = table.appendChild(element(tag));
    for (const row of rows) group.appendChild(serializer.serializeNode(row));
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
    this.caption = element('caption', { ...caption.attrs, contenteditable: 'false' });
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

/**
 * Set (or with null, drop) one property of the text style over the selection,
 * or of the text about to be typed when nothing is selected. The text-style
 * mark keeps a draft's inline `style` verbatim, so the property is written
 * into that same string — a separate attribute would render the property
 * twice, and the draft's own value would win. Each styled run keeps its other
 * declarations.
 */
function setStyleProperty(property: string, value: string | null) {
  return ({ tr, state, dispatch }: CommandProps) => {
    const type = state.schema.marks.textStyle;
    const { from, to, empty } = tr.selection;
    if (empty) {
      const marks = state.storedMarks ?? tr.selection.$from.marks();
      const current = (type.isInSet(marks)?.attrs.style as string | null) ?? null;
      const style = withStyleProperty(current, property, value);
      tr.setStoredMarks(marks.filter((mark) => mark.type !== type).concat(style ? [type.create({ style })] : []));
    } else {
      tr.doc.nodesBetween(from, to, (node, pos) => {
        if (!node.isText) return;
        const start = Math.max(pos, from);
        const end = Math.min(pos + node.nodeSize, to);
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

/**
 * Pasted HTML passes through `dropUnreadableColors` before it is parsed: the
 * schema keeps inline styles (for webmail drafts), so a colour the source app's
 * theme put on copied text would otherwise be sent as it is.
 */
const ReadablePaste = Extension.create({
  name: 'readablePaste',
  addProseMirrorPlugins() {
    return [new Plugin({ key: new PluginKey('readablePaste'), props: { transformPastedHTML: dropUnreadableColors } })];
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
  // `<a target="_blank">` clicks directly without ExternalLinkDialog confirmation.
  Link.extend({
    addAttributes() {
      const { target: _target, ...attributes } = this.parent?.() ?? {};
      return attributes;
    },
  }).configure({
    openOnClick: false,
    autolink: true,
    HTMLAttributes: { rel: 'noopener noreferrer', target: null },
  }),
  // Inline images: keep `src` intact in the ProseMirror document so `getHTML()`
  // never destroys hosted signature logos or synced provider drafts, while
  // rendering remote URLs as a non-fetching placeholder in the live editor DOM.
  Image.extend({
    addNodeView() {
      return ({ node }) => {
        const src = typeof node.attrs.src === 'string' ? node.attrs.src : '';
        const isLocalInline = src.startsWith('data:image/') || src.startsWith('cid:');
        if (isLocalInline) {
          const img = document.createElement('img');
          img.className = 'max-w-full h-auto rounded';
          img.src = src;
          if (typeof node.attrs.alt === 'string') img.alt = node.attrs.alt;
          if (typeof node.attrs.title === 'string') img.title = node.attrs.title;
          if (node.attrs.width != null) img.setAttribute('width', String(node.attrs.width));
          if (node.attrs.height != null) img.setAttribute('height', String(node.attrs.height));
          return { dom: img };
        }
        const placeholder = document.createElement('span');
        placeholder.setAttribute('data-remote-image-placeholder', 'true');
        placeholder.className =
          'inline-flex items-center px-2 py-0.5 rounded border border-dashed border-gray-300 bg-gray-50 text-xs text-gray-500';
        placeholder.title = src;
        const alt = typeof node.attrs.alt === 'string' ? node.attrs.alt.trim() : '';
        let hostLabel = '';
        try {
          hostLabel = new URL(src).hostname;
        } catch {
          hostLabel = '';
        }
        placeholder.textContent = alt || hostLabel || 'IMG';
        return { dom: placeholder };
      };
    },
  }).configure({
    allowBase64: true,
    HTMLAttributes: { class: 'max-w-full h-auto rounded' },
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
  PreservedAttributes,
];
