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
 * Whether ProseMirror normalization (`normalizeComposeHtml`) dropped structure
 * or styling that the backend sanitizer allowed (for example a styled `<div>`
 * wrapping multiple blocks, attributes on `<thead>`/`<tbody>`/`<tfoot>`, or
 * `<h4>`–`<h6>` headings). Ignores harmless normalizations such as `<p>` inside
 * `<td>`, attribute order, or CSSOM color formatting.
 */
export function detectComposerNormalization(sanitizedHtml: string, normalizedHtml: string): boolean {
  if (!sanitizedHtml.trim()) return false;
  const before = parseInertBody(sanitizedHtml);
  const after = parseInertBody(normalizedHtml);

  // Styled wrapper <div> around block elements loses its wrapper style in ProseMirror.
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

  // Any structural loss of links, images, or tables.
  if (
    before.querySelectorAll('a[href]').length > after.querySelectorAll('a[href]').length ||
    before.querySelectorAll('img').length > after.querySelectorAll('img').length ||
    before.querySelectorAll('table').length > after.querySelectorAll('table').length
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
