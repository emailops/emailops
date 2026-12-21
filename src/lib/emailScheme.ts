// How an email body is shown under the app theme — the pure planner behind
// `EmailHtmlFrame`.
//
// On the light theme a message renders as its sender designed it. On the dark
// theme it is shown dark whenever it can be:
//
//   - a message that ships `@media (prefers-color-scheme: dark)` rules gets
//     them applied unconditionally (`darkRules: 'force'`) on a dark canvas;
//   - a plain message, or a light design (white and pale backgrounds), is
//     adapted: dark canvas plus a luminance inversion that keeps hues, with
//     images inverted back (`invert: true`) — the same trick Dark Reader uses;
//   - a design that is already dark is left alone on a dark canvas.
//
// "Light or dark design" is judged from the message's surface backgrounds
// (`bgcolor` attributes and `background(-color)` on non-button containers),
// its body text colours, and whether `<body>` itself paints a light canvas:
// a dark CTA button or dark header band does not stop a transparent-canvas
// or white newsletter with dark copy from being adapted.

import type { Scheme } from './theme';

export interface EmailSchemePlan {
  /** What the frame paints behind the message. */
  canvas: Scheme;
  /** Invert luminance (hue-preserving) and re-invert images. */
  invert: boolean;
  /** What the bridge does with the message's dark-scheme media rules. */
  darkRules: 'drop' | 'force';
}

/** The light theme's rendering: as the sender designed it. */
export const LIGHT_EMAIL_PLAN: EmailSchemePlan = { canvas: 'light', invert: false, darkRules: 'drop' };

function median(sorted: number[]): number {
  return sorted[Math.floor(sorted.length / 2)];
}

export function planEmailScheme(html: string, appScheme: Scheme): EmailSchemePlan {
  if (appScheme === 'light') return LIGHT_EMAIL_PLAN;
  if (hasDarkSchemeRules(html)) return { canvas: 'dark', invert: false, darkRules: 'force' };

  const bgLums = surfaceBackgrounds(html)
    .map(relativeLuminance)
    .filter((l): l is number => l !== null)
    .sort((a, b) => a - b);
  if (bgLums.length === 0) return { canvas: 'dark', invert: true, darkRules: 'drop' };

  const bodyBg = bodyBackgroundLuminance(html);
  const bgMedian = median(bgLums);
  const isDarkSurface = bodyBg !== null ? bodyBg < 0.5 : bgMedian < 0.5;
  // On a light or transparent canvas, white text inside a dark subtree
  // (`<td bgcolor="#1e3a8a"><span style="color:#fff">`) is a self-contained CTA
  // button or badge, not body copy. Symmetrically, on a dark surface, dark text
  // inside a white promo card (`<td bgcolor="#fff"><p style="color:#111">`) is
  // self-contained on that card.
  const { canvasColors, unpaintedColors } = declaredTextColors(html, isDarkSurface);
  // When `<body>` declares no background and dark text sits directly on the
  // unpainted transparent canvas (e.g. a dark header band with several white
  // nav items above a single dark-grey paragraph), leaving it un-inverted would
  // paint dark-grey text over our dark canvas regardless of nav-item count.
  if (bodyBg === null) {
    const unpaintedLums = unpaintedColors
      .map(relativeLuminance)
      .filter((l): l is number => l !== null)
      .sort((a, b) => a - b);
    if (unpaintedLums.length > 0 && median(unpaintedLums) < 0.25) {
      return { canvas: 'dark', invert: true, darkRules: 'drop' };
    }
  }
  const textLums = canvasColors
    .map(relativeLuminance)
    .filter((l): l is number => l !== null)
    .sort((a, b) => a - b);
  // Dark body text means the message was designed for a light canvas; leaving
  // it un-inverted over the dark canvas produces dark-on-dark unreadable text.
  // In WCAG linear luminance, sRGB mid-grey (#808080) is 0.216 and dark-mode
  // muted grey (#999999) is 0.32, so < 0.25 cleanly separates dark copy
  // (#000–#777) from light/muted dark-theme copy (#999–#fff).
  if (textLums.length > 0 && median(textLums) < 0.25) {
    return { canvas: 'dark', invert: true, darkRules: 'drop' };
  }

  // An explicit <body> background breaks ties (and overrides dark buttons or
  // light accent cards) when the body text agrees with it.
  if (bodyBg !== null) {
    if (bodyBg >= 0.5 && (textLums.length === 0 || median(textLums) < 0.5)) {
      return { canvas: 'dark', invert: true, darkRules: 'drop' };
    }
    if (bodyBg < 0.5 && textLums.length > 0 && median(textLums) >= 0.25) {
      return { canvas: 'dark', invert: false, darkRules: 'drop' };
    }
  }

  return { canvas: 'dark', invert: bgMedian >= 0.5, darkRules: 'drop' };
}

const DARK_MEDIA_START = /@media[^{]*prefers-color-scheme\s*:\s*dark[^{]*\{/gi;
const DARK_THEME_COLOR_DECL = /(?:^|[;\s{])(?:background(?:-color)?|color)\s*:\s*([^;}]+)/gi;

interface DarkMediaBlock {
  start: number;
  end: number;
  body: string;
}

/** Extract brace-balanced spans of every `@media (...prefers-color-scheme: dark...) { ... }` block. */
function extractDarkMediaBlocks(css: string): DarkMediaBlock[] {
  const blocks: DarkMediaBlock[] = [];
  DARK_MEDIA_START.lastIndex = 0;
  let match = DARK_MEDIA_START.exec(css);
  while (match !== null) {
    const bodyStart = match.index + match[0].length;
    let depth = 1;
    let i = bodyStart;
    while (i < css.length && depth > 0) {
      const ch = css[i];
      if (ch === '{') depth++;
      else if (ch === '}') depth--;
      i++;
    }
    blocks.push({
      start: match.index,
      end: i,
      body: css.slice(bodyStart, depth === 0 ? i - 1 : i),
    });
    DARK_MEDIA_START.lastIndex = i;
    match = DARK_MEDIA_START.exec(css);
  }
  return blocks;
}

function rawStyleBlocks(html: string): string[] {
  const withoutComments = html.replace(HTML_COMMENT_RE, '');
  const out: string[] = [];
  for (const m of withoutComments.matchAll(STYLE_BLOCK_RE)) {
    out.push(m[1].replace(/\/\*[\s\S]*?\*\//g, ''));
  }
  return out;
}

/**
 * Whether the message ships genuine dark-mode colour/background styles under
 * `@media (prefers-color-scheme: dark)` inside `<style>` blocks (outside HTML
 * comments). Tracking pixels (`content: url(...)`), `url(...)`-only rules and
 * logo swaps (`display: none/inline`) do not style the email for dark mode.
 */
export function hasDarkSchemeRules(html: string): boolean {
  for (const css of rawStyleBlocks(html)) {
    for (const block of extractDarkMediaBlocks(css)) {
      DARK_THEME_COLOR_DECL.lastIndex = 0;
      let decl = DARK_THEME_COLOR_DECL.exec(block.body);
      while (decl !== null) {
        const val = decl[1];
        if (firstColorToken(val) !== null || /\bvar\(/i.test(val)) return true;
        decl = DARK_THEME_COLOR_DECL.exec(block.body);
      }
    }
  }
  return false;
}

const BGCOLOR_ATTR = /\bbgcolor\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi;
const BACKGROUND_DECL = /(?:^|[;\s{"'])background(?:-color)?\s*:\s*([^;}"']+)/gi;
const CSS_BACKGROUND_DECL = /(?:^|[;\s{])background(?:-color)?\s*:\s*([^;}]+)/gi;
const CSS_TEXT_COLOR_DECL = /(?:^|[;\s{])color\s*:\s*([^;}]+)/gi;
const CSS_BODY_RULE = /(?:^|[}\s,])(?:html|body)\s*\{([^}]*)\}/gi;
const STYLE_ATTR = /\bstyle\s*=\s*(?:"([^"]*)"|'([^']*)')/i;
const BODY_TEXT_ATTR = /\btext\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i;
const FONT_COLOR_ATTR = /\bcolor\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i;
const HIDDEN_STYLE = /\bdisplay\s*:\s*none\b|\bopacity\s*:\s*0(?:\.0+)?(?:\s|;|$)/i;
const STYLE_BLOCK_RE = /<style\b[^>]*>([\s\S]*?)<\/style>/gi;
const HTML_COMMENT_RE = /<!--[\s\S]*?-->/g;
const START_TAG_RE = /<([a-z][a-z0-9-]*)\b([^>]*)>/gi;
const TAG_TOKEN_RE = /<(\/?)([a-z][a-z0-9-]*)\b([^>]*)>/gi;
const CSS_RULE_RE = /([^{}]+)\{([^{}]*)\}/g;
const LINK_SELECTOR_RE = /(?:^|[\s,+>~])(?:a|button)(?:[:.#[\s,+>~]|$)/i;
const VOID_TAGS = new Set([
  'area',
  'base',
  'br',
  'col',
  'embed',
  'hr',
  'img',
  'input',
  'link',
  'meta',
  'param',
  'source',
  'track',
  'wbr',
]);
const CSS_URL_RE = /url\([^)]*\)/gi;
const COLOR_TOKEN = /#[0-9a-f]{3,8}\b|rgba?\([^)]*\)|hsla?\([^)]*\)|\b[a-z]+\b/gi;

// Inline/interactive elements whose background is a button, badge or highlight
// rather than the email's page surface.
const INLINE_ACCENT_TAGS = new Set(['a', 'button', 'span', 'code', 'mark', 'label']);
// Interactive button/link tags whose foreground colour (e.g. white text on a
// blue CTA button) does not represent the email's body copy.
const BUTTON_TEXT_TAGS = new Set(['a', 'button']);

function stripStyleAndComments(html: string): string {
  return html.replace(HTML_COMMENT_RE, '').replace(STYLE_BLOCK_RE, '');
}

function styleBlocksWithoutDarkMedia(html: string): string {
  const parts: string[] = [];
  for (const css of rawStyleBlocks(html)) {
    const blocks = extractDarkMediaBlocks(css);
    if (blocks.length === 0) {
      parts.push(css);
      continue;
    }
    let out = '';
    let cursor = 0;
    for (const block of blocks) {
      out += css.slice(cursor, block.start);
      cursor = block.end;
    }
    out += css.slice(cursor);
    parts.push(out);
  }
  return parts.join('\n');
}

function extractInlineStyle(attrs: string): string {
  const m = attrs.match(STYLE_ATTR);
  return m ? (m[1] ?? m[2] ?? '') : '';
}

function backgroundColorsFromCss(css: string): string[] {
  const out: string[] = [];
  for (const m of css.matchAll(CSS_BACKGROUND_DECL)) {
    const token = firstColorToken(m[1]);
    if (token) out.push(token);
  }
  return out;
}

function textColorsFromCss(css: string): string[] {
  const out: string[] = [];
  for (const m of css.matchAll(CSS_TEXT_COLOR_DECL)) {
    const token = firstColorToken(m[1]);
    if (token) out.push(token);
  }
  return out;
}

/** Background colours the message declares, in document order. */
export function declaredBackgrounds(html: string): string[] {
  const found: { at: number; color: string }[] = [];
  for (const m of html.matchAll(BGCOLOR_ATTR)) found.push({ at: m.index, color: (m[1] ?? m[2] ?? m[3]).trim() });
  for (const m of html.matchAll(BACKGROUND_DECL)) {
    const token = firstColorToken(m[1]);
    if (token) found.push({ at: m.index, color: token });
  }
  return found.sort((a, b) => a.at - b.at).map((f) => f.color);
}

/** Container/surface background colours, ignoring inline buttons/badges and hidden elements. */
function surfaceBackgrounds(html: string): string[] {
  const found: string[] = [];
  const markup = stripStyleAndComments(html);
  for (const m of markup.matchAll(START_TAG_RE)) {
    const tag = m[1].toLowerCase();
    if (INLINE_ACCENT_TAGS.has(tag)) continue;
    const attrs = m[2];
    const style = extractInlineStyle(attrs);
    if (style && HIDDEN_STYLE.test(style)) continue;
    for (const bg of attrs.matchAll(BGCOLOR_ATTR)) {
      found.push((bg[1] ?? bg[2] ?? bg[3]).trim());
    }
    if (style) found.push(...backgroundColorsFromCss(style));
  }
  const styles = styleBlocksWithoutDarkMedia(html);
  if (styles) found.push(...backgroundColorsFromCss(styles));
  return found;
}

function tagOwnBackgroundLuminance(attrs: string, style: string): number | null {
  const colors: string[] = [];
  if (style) colors.push(...backgroundColorsFromCss(style));
  for (const bg of attrs.matchAll(BGCOLOR_ATTR)) {
    colors.push((bg[1] ?? bg[2] ?? bg[3]).trim());
  }
  for (const color of colors) {
    const lum = relativeLuminance(color);
    if (lum !== null) return lum;
  }
  return null;
}

/** Luminance of the `<body>` (or CSS `body`/`html` rule) declared background, or null when absent/transparent. */
function bodyBackgroundLuminance(html: string): number | null {
  const markup = stripStyleAndComments(html);
  const m = markup.match(/<body\b([^>]*)>/i);
  if (m) {
    const attrs = m[1];
    const inlineLum = tagOwnBackgroundLuminance(attrs, extractInlineStyle(attrs));
    if (inlineLum !== null) return inlineLum;
  }
  const styles = styleBlocksWithoutDarkMedia(html);
  if (styles) {
    for (const rule of styles.matchAll(CSS_BODY_RULE)) {
      for (const color of backgroundColorsFromCss(rule[1])) {
        const lum = relativeLuminance(color);
        if (lum !== null) return lum;
      }
    }
  }
  return null;
}

/** Non-link text colours declared in `<style>` blocks (ignoring `a`/`button` rules). */
function styleBodyTextColors(html: string): string[] {
  const styles = styleBlocksWithoutDarkMedia(html);
  if (!styles) return [];
  const out: string[] = [];
  for (const m of styles.matchAll(CSS_RULE_RE)) {
    const selector = m[1].trim();
    if (!selector || selector.startsWith('@')) continue;
    // Skip rules that exclusively target links or buttons (e.g. `p a { color: #2f00e4 }`).
    const parts = selector.split(',').map((s) => s.trim());
    if (parts.every((p) => LINK_SELECTOR_RE.test(p))) continue;
    out.push(...textColorsFromCss(m[2]));
  }
  return out;
}

/**
 * Foreground body-text colours that sit on the page canvas (ignoring links,
 * buttons, hidden preheader subtrees, and text inside contrasting accent
 * subtrees — e.g. white text in a dark CTA cell on a light email, or dark text
 * in a white promo card on a dark email).
 */
function declaredTextColors(
  html: string,
  isDarkSurface: boolean,
): { canvasColors: string[]; unpaintedColors: string[] } {
  const canvasInline: string[] = [];
  const unpaintedInline: string[] = [];
  const allInline: string[] = [];
  const markup = stripStyleAndComments(html);

  interface Frame {
    tag: string;
    /** Nearest non-`body` background luminance in scope, or null. */
    bgLum: number | null;
    hidden: boolean;
  }
  const stack: Frame[] = [];

  for (const m of markup.matchAll(TAG_TOKEN_RE)) {
    const isClose = m[1] === '/';
    const tag = m[2].toLowerCase();
    const attrs = m[3];

    if (isClose) {
      for (let i = stack.length - 1; i >= 0; i--) {
        if (stack[i].tag === tag) {
          stack.length = i;
          break;
        }
      }
      continue;
    }

    const parent = stack[stack.length - 1];
    const style = extractInlineStyle(attrs);
    const hidden = Boolean(parent?.hidden || (style && HIDDEN_STYLE.test(style)));
    const ownBg = tag === 'body' ? null : tagOwnBackgroundLuminance(attrs, style);
    const effectiveBg = ownBg ?? parent?.bgLum ?? null;

    const selfClosing = VOID_TAGS.has(tag) || /\/\s*$/.test(attrs);
    if (!selfClosing) {
      stack.push({ tag, bgLum: effectiveBg, hidden });
    }

    if (hidden || BUTTON_TEXT_TAGS.has(tag)) continue;

    const tagColors: string[] = [];
    if (style) tagColors.push(...textColorsFromCss(style));
    if (tag === 'body') {
      const textAttr = attrs.match(BODY_TEXT_ATTR);
      if (textAttr) tagColors.push((textAttr[1] ?? textAttr[2] ?? textAttr[3]).trim());
    } else if (tag === 'font') {
      const colorAttr = attrs.match(FONT_COLOR_ATTR);
      if (colorAttr) tagColors.push((colorAttr[1] ?? colorAttr[2] ?? colorAttr[3]).trim());
    }
    if (tagColors.length === 0) continue;

    allInline.push(...tagColors);
    if (effectiveBg === null) {
      unpaintedInline.push(...tagColors);
    }
    const inContrastingSubtree = effectiveBg !== null && (isDarkSurface ? effectiveBg >= 0.5 : effectiveBg < 0.5);
    if (!inContrastingSubtree) {
      canvasInline.push(...tagColors);
    }
  }

  const styleColors = styleBodyTextColors(html);
  const canvasMerged = [...canvasInline, ...styleColors];
  return {
    canvasColors: canvasMerged.length > 0 ? canvasMerged : allInline,
    unpaintedColors: unpaintedInline,
  };
}

function firstColorToken(value: string): string | null {
  // Strip `url(...)` before scanning so path segments like `/black-friday/` or
  // `/white-logo.png` never match named colours.
  const withoutUrls = value.replace(CSS_URL_RE, ' ');
  for (const m of withoutUrls.matchAll(COLOR_TOKEN)) {
    const token = m[0];
    if (token.startsWith('#') || /^(rgb|hsl)a?\(/i.test(token)) return token;
    if (NAMED_COLORS[token.toLowerCase()] !== undefined) return token;
  }
  return null;
}

/**
 * WCAG relative luminance (0 black … 1 white), or null when unreadable or
 * fully transparent. A translucent colour counts as what it shows over the
 * white page behind it: `rgba(0,0,0,.1)` is a light grey tint, not black.
 */
export function relativeLuminance(color: string): number | null {
  const parsed = parseColor(color.trim());
  if (!parsed) return null;
  const [rgb, alpha] = parsed;
  if (alpha === 0) return null;
  const [r, g, b] = rgb.map((c) => {
    c = c * alpha + 255 * (1 - alpha);
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

type Rgb = [number, number, number];

/** The colour's channels and its alpha (0 … 1), or null when unreadable. */
function parseColor(color: string): [Rgb, number] | null {
  const short = color.match(/^#([0-9a-f]{3,4})$/i)?.[1];
  const hex = short ? [...short].map((d) => d + d).join('') : color.match(/^#([0-9a-f]{6}|[0-9a-f]{8})$/i)?.[1];
  if (hex) {
    const [r, g, b, a = 255] = (hex.match(/../g) ?? []).map((pair) => Number.parseInt(pair, 16));
    return [[r, g, b], a / 255];
  }
  const rgb = color.match(/^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)\s*(?:[,/]\s*([\d.]+)(%?))?/i);
  if (rgb) {
    const alpha = rgb[4] === undefined ? 1 : Number(rgb[4]) / (rgb[5] ? 100 : 1);
    return [[Number(rgb[1]), Number(rgb[2]), Number(rgb[3])], Math.min(1, alpha)];
  }
  const named = NAMED_COLORS[color.toLowerCase()];
  return named ? [named, 1] : null;
}

// The named colours that show up as email backgrounds. Anything else (and
// `transparent`, `inherit`, `var(…)`) reads as "no colour declared".
const NAMED_COLORS: Record<string, Rgb> = {
  white: [255, 255, 255],
  black: [0, 0, 0],
  gray: [128, 128, 128],
  grey: [128, 128, 128],
  silver: [192, 192, 192],
  whitesmoke: [245, 245, 245],
  gainsboro: [220, 220, 220],
  lightgray: [211, 211, 211],
  lightgrey: [211, 211, 211],
  darkgray: [169, 169, 169],
  dimgray: [105, 105, 105],
  ivory: [255, 255, 240],
  beige: [245, 245, 220],
  linen: [250, 240, 230],
  snow: [255, 250, 250],
  aliceblue: [240, 248, 255],
  ghostwhite: [248, 248, 255],
  navy: [0, 0, 128],
  maroon: [128, 0, 0],
  red: [255, 0, 0],
  blue: [0, 0, 255],
  green: [0, 128, 0],
  yellow: [255, 255, 0],
  orange: [255, 165, 0],
};
