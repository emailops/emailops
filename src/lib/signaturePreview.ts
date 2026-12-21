// Pure helpers for the Settings -> Signatures HTML editor, preview and
// diagnostics (issues #405 and #406). Kept free of React and Tauri IPC so
// every edge case can be exhaustively unit-tested.

import { getInertDocument } from './composeEditorExtensions';

/** Same 512 KB cap as `services/signatures.rs::MAX_SIGNATURE_BYTES`. */
export const MAX_SIGNATURE_BYTES = 512 * 1024;

const REMOTE_OR_RELATIVE_SRC_RE = /^(?:https?:)?\/\//i;
const SAFE_DATA_IMAGE_RE = /^data:image\/(?:png|jpeg|gif|webp);/i;
const BLOCK_CHILD_SELECTOR = 'div, p, table, ul, ol, blockquote, pre, hr, h1, h2, h3, h4, h5, h6';

const encoder = new TextEncoder();

/** UTF-8 byte length of a string (matches Rust `str::len()`). */
export function utf8ByteLength(text: string): number {
  return encoder.encode(text).length;
}

function parseInertBody(html: string): HTMLElement {
  const inert = getInertDocument();
  const container = inert.createElement('div');
  container.innerHTML = html;
  return container;
}

/**
 * Defense-in-depth for the signature preview when remote images are blocked:
 * strips `src` from any `<img>` pointing at `http://`, `https://`, `//`, or a
 * non-raster `data:` URL (such as `data:image/svg+xml`) so the preview iframe
 * never attempts to fetch or render them even before CSP applies.
 */
export function neutralizeRemotePreviewImages(html: string): string {
  if (!html.trim()) return html;
  const root = parseInertBody(html);
  for (const img of Array.from(root.querySelectorAll('img'))) {
    const src = (img.getAttribute('src') ?? '').trim();
    if (!src) continue;
    const isRemote = REMOTE_OR_RELATIVE_SRC_RE.test(src);
    const isUnsafeData = src.toLowerCase().startsWith('data:') && !SAFE_DATA_IMAGE_RE.test(src);
    if (isRemote || isUnsafeData) {
      img.removeAttribute('src');
    }
  }
  return root.innerHTML;
}

/**
 * Scoped only to signature previews: for an `<img>` that declares an HTML
 * `height` attribute without `width` or an inline CSS `height`, apply
 * `height: <N>px; width: auto; object-fit: contain;` so the shared
 * `EmailHtmlFrame` rule `img { max-width: 100%; height: auto }` does not
 * inflate a height-only signature logo while incoming mail stays untouched.
 */
export function honorHeightOnlyPreviewImages(html: string): string {
  if (!html.trim()) return html;
  const root = parseInertBody(html);
  for (const img of Array.from(root.querySelectorAll<HTMLImageElement>('img[height]'))) {
    if (img.hasAttribute('width') || img.style.height) continue;
    const raw = (img.getAttribute('height') ?? '').trim();
    const match = /^(\d+(?:\.\d+)?)\s*(?:px)?$/i.exec(raw);
    if (!match) continue;
    const px = Number(match[1]);
    if (!Number.isFinite(px) || px <= 0) continue;
    img.style.setProperty('height', `${px}px`);
    if (!img.style.width) img.style.setProperty('width', 'auto');
    img.style.setProperty('object-fit', 'contain');
  }
  return root.innerHTML;
}

const LAYOUT_ATTRIBUTES = [
  'align',
  'valign',
  'width',
  'height',
  'bgcolor',
  'border',
  'cellpadding',
  'cellspacing',
  'colspan',
  'rowspan',
  'span',
  'dir',
  'size',
  'color',
] as const;

/** True when `span` has no direct non-whitespace text and every child element
 *  is a styled `<span>` that overrides `prop` (so the outer `prop` is shadowed). */
function isShadowedSpanProperty(el: HTMLElement, prop: string): boolean {
  if (el.tagName !== 'SPAN') return false;
  let hasChildElement = false;
  for (const child of Array.from(el.childNodes)) {
    if (child.nodeType === Node.TEXT_NODE) {
      if ((child.textContent ?? '').trim() !== '') return false;
    } else if (child.nodeType === Node.ELEMENT_NODE) {
      hasChildElement = true;
      const childEl = child as HTMLElement;
      if (childEl.tagName !== 'SPAN' || !childEl.style.getPropertyValue(prop).trim()) {
        return false;
      }
    }
  }
  return hasChildElement;
}

function collectStyleDeclarations(root: HTMLElement): Set<string> {
  const declarations = new Set<string>();
  for (const el of Array.from(root.querySelectorAll<HTMLElement>('[style]'))) {
    for (let i = 0; i < el.style.length; i += 1) {
      const prop = el.style[i].toLowerCase();
      const value = el.style.getPropertyValue(prop).trim().toLowerCase();
      if (!prop || !value) continue;
      // Google Docs wraps normal text in `<b style="font-weight:normal">`,
      // which Tiptap's Bold extension intentionally unwraps with no visual change.
      if (el.tagName === 'B' && prop === 'font-weight' && (value === 'normal' || value === '400')) {
        continue;
      }
      if (isShadowedSpanProperty(el, prop)) {
        continue;
      }
      declarations.add(`${prop}:${value}`);
    }
  }
  return declarations;
}

function collectLayoutAttributes(root: HTMLElement): Set<string> {
  const attrs = new Set<string>();
  for (const el of Array.from(root.querySelectorAll('*'))) {
    // `<font color/size/face>` is converted into equivalent inline `style` by ProseMirror.
    if (el.tagName === 'FONT') continue;
    for (const name of LAYOUT_ATTRIBUTES) {
      const val = el.getAttribute(name);
      if (val !== null && val.trim() !== '') {
        attrs.add(`${name}=${val.trim().toLowerCase()}`);
      }
    }
  }
  return attrs;
}

/**
 * Compares the backend-sanitized HTML against the ProseMirror-normalized HTML
 * to detect any real style, attribute, or structure loss when edited visually
 * or inserted into a composer. Ignores harmless normalizations such as `<p>`
 * wrapping in cells, attribute order, or CSSOM color formatting.
 */
export function detectComposerNormalization(sanitizedHtml: string, normalizedHtml: string): boolean {
  if (!sanitizedHtml.trim()) return false;
  const before = parseInertBody(sanitizedHtml);
  const after = parseInertBody(normalizedHtml);

  // Any CSS declaration present in sanitizedHtml that vanished after ProseMirror normalization.
  const beforeStyles = collectStyleDeclarations(before);
  const afterStyles = collectStyleDeclarations(after);
  for (const decl of beforeStyles) {
    if (!afterStyles.has(decl)) {
      return true;
    }
  }

  // Any HTML layout attribute present in sanitizedHtml that vanished after normalization.
  const beforeAttrs = collectLayoutAttributes(before);
  const afterAttrs = collectLayoutAttributes(after);
  for (const attr of beforeAttrs) {
    if (!afterAttrs.has(attr)) {
      return true;
    }
  }

  // Styled wrapper <div> around block elements loses its wrapper box even if a
  // descendant happened to share the same CSS property:value pair.
  for (const div of Array.from(before.querySelectorAll('div[style]'))) {
    if (div.querySelector(BLOCK_CHILD_SELECTOR)) {
      return true;
    }
  }

  // Attributes directly on <thead>, <tbody>, <tfoot> are not preserved by ProseMirror's table model.
  for (const section of Array.from(before.querySelectorAll('thead, tbody, tfoot'))) {
    if (section.attributes.length > 0) {
      return true;
    }
  }

  // StarterKit only enables heading levels 1-3.
  if (before.querySelector('h4, h5, h6')) {
    return true;
  }

  // Any structural loss of links, images, tables, rules, or preformatted blocks.
  if (
    before.querySelectorAll('a[href]').length > after.querySelectorAll('a[href]').length ||
    before.querySelectorAll('img').length > after.querySelectorAll('img').length ||
    before.querySelectorAll('table').length > after.querySelectorAll('table').length ||
    before.querySelectorAll('hr').length > after.querySelectorAll('hr').length ||
    before.querySelectorAll('pre').length > after.querySelectorAll('pre').length
  ) {
    return true;
  }

  return false;
}

/**
 * True when `currentUrls` introduces a remote image URL that was not in the
 * list the user explicitly approved for the current preview session.
 */
export function shouldResetRemotePreview(approvedUrls: readonly string[], currentUrls: readonly string[]): boolean {
  if (currentUrls.length === 0) return false;
  const approved = new Set(approvedUrls);
  return currentUrls.some((url) => !approved.has(url));
}

/** Insert `snippet` into `source` replacing `start..end`, returning the updated
 *  string and the caret offset right after the inserted snippet. */
export function insertAtRange(
  source: string,
  start: number,
  end: number,
  snippet: string,
): { next: string; caret: number } {
  const safeStart = Math.max(0, Math.min(start, source.length));
  const safeEnd = Math.max(safeStart, Math.min(end, source.length));
  const next = source.slice(0, safeStart) + snippet + source.slice(safeEnd);
  return { next, caret: safeStart + snippet.length };
}
