/**
 * Pasted rich text keeps its text colours only where they can be read.
 *
 * A browser copy carries the source page's computed styles, so text copied
 * from a dark-themed app arrives with that theme's foreground colour (white
 * or near-white) set on it. On the composer's dark surface it looks like any
 * other text; on a recipient's white page it is invisible, and the dark
 * reader's inversion turns it black. A colour is judged against the
 * background it will be shown on — the nearest one the pasted HTML declares,
 * else the white page a message renders on — and dropped below WCAG's 3:1,
 * the floor for large text. Readable colours (the red a sender chose) stay.
 */

import { relativeLuminance } from './emailScheme';

/** WCAG 2 minimum contrast for large text; anything below is not legible as text. */
const MIN_CONTRAST = 3;

/** The page a message renders on when nothing declares a background. */
const PAGE_LUMINANCE = 1;

/**
 * Parse a clipboard HTML fragment without letting the HTML5 parser discard
 * leading table-internal elements (`<td>`, `<tr>`, `<tbody>`, etc.) that
 * WebKit/Blink/Windows CF_HTML place on the clipboard when a user drags a
 * selection inside a rendered table.
 */
export function parsePastedHtmlFragment(html: string): Document {
  // Windows CF_HTML and some browsers wrap fragments in `<html><body>...</body></html>`;
  // unwrap that outer shell first so leading `<td>`/`<tr>`/`<tbody>` tags are detected.
  let inner = html;
  const bodyOpen = /<body\b[^>]*>/i.exec(inner);
  if (bodyOpen) {
    const start = bodyOpen.index + bodyOpen[0].length;
    const bodyClose = inner.toLowerCase().lastIndexOf('</body>');
    inner = bodyClose > start ? inner.slice(start, bodyClose) : inner.slice(start);
  } else {
    inner = inner
      .replace(/^\s*(?:<!doctype\b[^>]*>\s*)?(?:<html\b[^>]*>\s*)?(?:<head\b[^>]*>[\s\S]*?<\/head>\s*)?/i, '')
      .replace(/\s*<\/html>\s*$/i, '');
  }

  const leading = inner.replace(
    /^(?:\s|<!--[\s\S]*?-->|<meta\b[^>]*>|<link\b[^>]*>|<style\b[\s\S]*?<\/style>|<span\b[^>]*class=["']?Apple-interchange-newline["']?[^>]*><\/span>|<br\b[^>]*class=["']?Apple-interchange-newline["']?[^>]*>)+/i,
    '',
  );
  const firstTag = /^<([a-z0-9]+)/i.exec(leading)?.[1]?.toLowerCase() ?? '';
  let wrapped = `<body>${inner}</body>`;
  if (firstTag === 'td' || firstTag === 'th') {
    wrapped = `<body><table><tbody><tr>${inner}</tr></tbody></table></body>`;
  } else if (firstTag === 'tr') {
    wrapped = `<body><table><tbody>${inner}</tbody></table></body>`;
  } else if (
    firstTag === 'tbody' ||
    firstTag === 'thead' ||
    firstTag === 'tfoot' ||
    firstTag === 'colgroup' ||
    firstTag === 'caption'
  ) {
    wrapped = `<body><table>${inner}</table></body>`;
  }
  return new DOMParser().parseFromString(wrapped, 'text/html');
}

export function dropUnreadableColors(html: string): string {
  const doc = parsePastedHtmlFragment(html);
  for (const el of Array.from(doc.body.querySelectorAll<HTMLElement>('[style], font[color]'))) {
    const color = el.tagName === 'FONT' && el.hasAttribute('color') ? el.getAttribute('color') : el.style.color;
    const text = color ? relativeLuminance(color) : null;
    if (text === null || contrast(text, backgroundLuminance(el)) >= MIN_CONTRAST) continue;
    if (el.tagName === 'FONT') el.removeAttribute('color');
    el.style.removeProperty('color');
    if (el.style.length === 0) el.removeAttribute('style');
  }
  return doc.body.innerHTML;
}

/** Luminance of the nearest background the element or an ancestor declares. */
function backgroundLuminance(el: HTMLElement): number {
  for (let node: HTMLElement | null = el; node; node = node.parentElement) {
    const declared = node.style.backgroundColor || node.getAttribute('bgcolor');
    const luminance = declared ? relativeLuminance(declared) : null;
    if (luminance !== null) return luminance;
  }
  return PAGE_LUMINANCE;
}

function contrast(a: number, b: number): number {
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}
