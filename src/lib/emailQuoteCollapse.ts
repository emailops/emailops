// Collapse quoted thread history included inside an email body, Gmail-style.
//
// Operates on already-DOMPurify-sanitized HTML via an inert `<template>` DOM
// fragment (no regex HTML rewriting, no remote fetches) and wraps the outermost
// quoted reply block in a closed `<details class="eo-quoted-thread">` with a
// compact `···` `<summary class="eo-quoted-toggle">`.
//
// Invariants:
//   - Never collapses the entire message when there is no own content before
//     the quote.
//   - Never collapses standalone forwarded messages (when `!inThread`).
//   - Never collapses mid-message pull-quote `<blockquote>` elements, nor
//     bare `<blockquote>` elements outside a multi-message thread.
//   - Always wraps only the outermost quoted block (one `···` per message).

export interface CollapseQuotesOptions {
  /** Whether the email belongs to a multi-message thread (`threadEmails.length > 1`). */
  inThread: boolean;
  /** Tooltip and accessible label for the collapsed toggle pill. */
  toggleLabel: string;
}

export interface CollapseQuotesResult {
  html: string;
  hasCollapsedQuotes: boolean;
}

const EXPLICIT_QUOTE_SELECTOR = [
  '.gmail_quote',
  '.gmail_quote_container',
  '.ecxgmail_quote',
  '.protonmail_quote',
  '.yahoo_quoted',
  '#appendonsend',
  '#divRplyFwdMsg',
  '#OLK_SRC_BODY_SECTION',
  '#stopSpelling',
  '#htc_header',
  '.zmail_extra',
  '#isReplyContent',
  'blockquote[type="cite"]',
  '.moz-cite-prefix',
].join(', ');

const ORIGINAL_MARKERS = [
  'original message',
  'mensaje original',
  "message d'origine",
  'ursprüngliche nachricht',
  'ursprungliche nachricht',
];

const FORWARDED_MARKERS = [
  'forwarded message',
  'mensaje reenviado',
  'message transféré',
  'message transfere',
  'weitergeleitete nachricht',
  'begin forwarded message',
  'inicio del mensaje reenviado',
  'début du message réexpédié',
  'anfang der weitergeleiteten nachricht',
];

const OUTLOOK_FROM_PREFIXES = ['from:', 'de:', 'de :', 'von:'];
const OUTLOOK_FOLLOWUP_PREFIXES = [
  'sent:',
  'enviado:',
  'enviado el:',
  'gesendet:',
  'envoyé:',
  'envoyé :',
  'envoye:',
  'date:',
  'fecha:',
  'datum:',
  'to:',
  'para:',
  'an:',
  'à:',
  'à :',
  'subject:',
  'asunto:',
  'betreff:',
  'objet:',
  'objet :',
];

export function collapseQuotedThreadHtml(sanitizedHtml: string, options: CollapseQuotesOptions): CollapseQuotesResult {
  if (!sanitizedHtml.trim()) {
    return { html: sanitizedHtml, hasCollapsedQuotes: false };
  }

  const tpl = document.createElement('template');
  tpl.innerHTML = sanitizedHtml;
  const root = tpl.content;

  if (root.querySelector('details.eo-quoted-thread')) {
    return { html: sanitizedHtml, hasCollapsedQuotes: true };
  }

  // Strategy 1: Explicit mail-client quote containers (try each candidate in
  // document order so an unwrappable leading element does not block a later one,
  // unless an earlier quote has substantive own content after it — an interleaved
  // inline reply where collapsing a later chunk would hide part of the Q&A).
  for (const candidate of findExplicitQuoteCandidates(root, options.inThread)) {
    const outcome = tryWrapRange(root, candidate, options);
    if (outcome === 'wrapped') {
      return { html: tpl.innerHTML, hasCollapsedQuotes: true };
    }
    if (outcome === 'interleaved') {
      return { html: sanitizedHtml, hasCollapsedQuotes: false };
    }
  }

  // Strategy 2: Outlook border-top divider + header block (and all following siblings).
  // Outlook uses the exact same From/Sent header block for replies and forwards,
  // so only collapse it inside a multi-message thread to avoid hiding standalone forwards.
  if (options.inThread) {
    const outlookMatch = findOutlookDividerNodes(root);
    if (outlookMatch && tryWrapRange(root, outlookMatch, options) === 'wrapped') {
      return { html: tpl.innerHTML, hasCollapsedQuotes: true };
    }
  }

  // Strategy 3: Reply attribution or Original Message element + following blockquote/siblings.
  const attrMatch = findAttributionBlockNodes(root);
  if (attrMatch && tryWrapRange(root, attrMatch, options) === 'wrapped') {
    return { html: tpl.innerHTML, hasCollapsedQuotes: true };
  }

  // Strategy 4: Plain-text pre-wrap bodies (Gmail/Outlook/IMAP plain-text replies).
  if (tryCollapsePreWrap(root, options)) {
    return { html: tpl.innerHTML, hasCollapsedQuotes: true };
  }

  // Strategy 5: Inside a multi-message thread, collapse a trailing bare blockquote.
  if (options.inThread) {
    const trailingBq = findTrailingBlockquoteNodes(root);
    if (trailingBq && tryWrapRange(root, trailingBq, options) === 'wrapped') {
      return { html: tpl.innerHTML, hasCollapsedQuotes: true };
    }
  }

  return { html: sanitizedHtml, hasCollapsedQuotes: false };
}

function buildDetails(toggleLabel: string): { details: HTMLDetailsElement; body: HTMLDivElement } {
  const details = document.createElement('details');
  details.className = 'eo-quoted-thread';

  const summary = document.createElement('summary');
  summary.className = 'eo-quoted-toggle';
  summary.setAttribute('aria-label', toggleLabel);
  summary.setAttribute('title', toggleLabel);
  summary.textContent = '···';

  const body = document.createElement('div');
  body.className = 'eo-quoted-body';

  details.appendChild(summary);
  details.appendChild(body);
  return { details, body };
}

const HIDDEN_STYLE_RE =
  /\bdisplay\s*:\s*none\b|\bvisibility\s*:\s*hidden\b|\bopacity\s*:\s*0(?:\.0+)?(?:\s|;|$)|\bmax-height\s*:\s*0(?:px|em|rem|%)?(?:\s|;|$)/i;

function isHiddenElement(el: Element): boolean {
  if (el.hasAttribute('hidden')) return true;
  const style = el.getAttribute('style');
  return Boolean(style && HIDDEN_STYLE_RE.test(style));
}

function isEmptyOrBreak(node: Node): boolean {
  if (node.nodeType === Node.TEXT_NODE) return !(node.textContent ?? '').trim();
  if (node.nodeType === Node.ELEMENT_NODE) {
    const el = node as Element;
    if (el.tagName === 'BR') return true;
    if (el.tagName === 'STYLE') return false;
    if (isHiddenElement(el)) return true;
    return !el.querySelector('img') && !(el.textContent ?? '').trim();
  }
  return true;
}

/** True when any visible text or `<img>` (outside `<style>` and hidden preheaders) appears before `stopNode`. */
function hasSubstantiveContentBefore(root: Node, stopNode: Node): boolean {
  let found = false;
  let stopped = false;

  function walk(node: Node): void {
    if (found || stopped) return;
    if (node === stopNode) {
      stopped = true;
      return;
    }
    if (node.nodeType === Node.TEXT_NODE) {
      if ((node.textContent ?? '').trim().length > 0) found = true;
      return;
    }
    if (node.nodeType === Node.ELEMENT_NODE) {
      const el = node as Element;
      if (el.tagName === 'STYLE' || isHiddenElement(el)) return;
      if (el.tagName === 'IMG') {
        found = true;
        return;
      }
    }
    for (let child = node.firstChild; child && !found && !stopped; child = child.nextSibling) {
      walk(child);
    }
  }

  walk(root);
  return found;
}

/** True when any visible text or `<img>` (outside `<style>` and hidden elements) appears after `afterNode`. */
function hasSubstantiveContentAfter(root: Node, afterNode: Node): boolean {
  let past = false;
  let found = false;

  function walk(node: Node): void {
    if (found) return;
    if (node === afterNode) {
      past = true;
      return;
    }
    if (past) {
      if (node.nodeType === Node.TEXT_NODE) {
        if ((node.textContent ?? '').trim().length > 0) found = true;
        return;
      }
      if (node.nodeType === Node.ELEMENT_NODE) {
        const el = node as Element;
        if (el.tagName === 'STYLE' || isHiddenElement(el)) return;
        if (el.tagName === 'IMG') {
          found = true;
          return;
        }
      }
    }
    for (let child = node.firstChild; child && !found; child = child.nextSibling) {
      walk(child);
    }
  }

  walk(root);
  return found;
}

/** True when another quote block (`<blockquote>` or explicit client quote) appears after `afterNode`. */
function hasAnotherQuoteAfter(root: Node, afterNode: Node): boolean {
  let past = false;
  let found = false;

  function walk(node: Node): void {
    if (found) return;
    if (node === afterNode) {
      past = true;
      return;
    }
    if (past && node.nodeType === Node.ELEMENT_NODE) {
      const el = node as Element;
      if (el.tagName === 'STYLE' || isHiddenElement(el)) return;
      if (el.tagName === 'BLOCKQUOTE' || el.matches(EXPLICIT_QUOTE_SELECTOR)) {
        found = true;
        return;
      }
    }
    for (let child = node.firstChild; child && !found; child = child.nextSibling) {
      walk(child);
    }
  }

  walk(root);
  return found;
}

/** Previous non-empty sibling element, skipping whitespace text nodes and empty `<br>`/wrapper divs. */
function prevNonEmptySibling(node: Node): Element | null {
  let cur = node.previousSibling;
  while (cur) {
    if (!isEmptyOrBreak(cur)) {
      return cur.nodeType === Node.ELEMENT_NODE ? (cur as Element) : null;
    }
    cur = cur.previousSibling;
  }
  return null;
}

/** Next non-empty sibling element, skipping whitespace text nodes and empty `<br>`/wrapper divs. */
function nextNonEmptySibling(node: Node): Element | null {
  let cur = node.nextSibling;
  while (cur) {
    if (!isEmptyOrBreak(cur)) {
      return cur.nodeType === Node.ELEMENT_NODE ? (cur as Element) : null;
    }
    cur = cur.nextSibling;
  }
  return null;
}

/** Collect all sibling nodes from `start` through `end` (inclusive; or to end of parent if `end` is null). */
function siblingSpan(start: Node, end: Node | null): Node[] {
  const nodes: Node[] = [];
  let cur: Node | null = start;
  while (cur) {
    nodes.push(cur);
    if (cur === end) break;
    cur = cur.nextSibling;
  }
  return nodes;
}

// HTML5 forbids `<details>` as a direct child of table or list containers;
// inserting one there triggers foster-parenting when the iframe parses srcDoc.
const DISALLOWED_DETAILS_PARENTS = new Set(['TABLE', 'THEAD', 'TBODY', 'TFOOT', 'TR', 'COLGROUP', 'UL', 'OL', 'DL']);

interface WrapCandidate {
  nodes: Node[];
  /** Optional explicit insertion point (`insertBefore(details, before)` inside `parent`).
   *  Used when a header marker (`#htc_header`) sits inside an inline wrapper `<span>`
   *  whose following siblings carry the quoted message body. */
  insertParent?: Node;
  insertBefore?: Node | null;
  /** Optional trailing attribution child pulled from the end of the preceding
   *  paragraph (e.g. `<p>Thanks<br><span>On … wrote:</span></p><blockquote>`). */
  leadingInlineAttr?: Element;
}

type WrapOutcome = 'wrapped' | 'skipped' | 'interleaved';

function nodesTextWithBreaks(nodes: Node[]): string {
  return nodes
    .map((n) => (n.nodeType === Node.ELEMENT_NODE ? elementLines(n as Element).join('\n') : (n.textContent ?? '')))
    .join('\n');
}

function tryWrapRange(
  root: DocumentFragment,
  candidate: Node[] | WrapCandidate,
  options: CollapseQuotesOptions,
): WrapOutcome {
  const { nodes, insertParent, insertBefore, leadingInlineAttr } = Array.isArray(candidate)
    ? { nodes: candidate, insertParent: undefined, insertBefore: undefined, leadingInlineAttr: undefined }
    : candidate;
  if (nodes.length === 0) return 'skipped';
  const first = nodes[0];
  const last = nodes[nodes.length - 1];
  const parent = insertParent ?? first.parentNode;
  if (!parent) return 'skipped';
  if (parent.nodeType === Node.ELEMENT_NODE && DISALLOWED_DETAILS_PARENTS.has((parent as Element).tagName)) {
    return 'skipped';
  }

  if (!hasSubstantiveContentBefore(root, leadingInlineAttr ?? first)) return 'skipped';
  // Never collapse a quote when another quote follows it (an interleaved inline
  // reply like Q1 / A1 / Q2). Trailing non-quote text after a single explicit
  // quote (e.g. a server-appended corporate disclaimer or Google Groups footer)
  // stays visible below `···` without disabling collapsing.
  if (hasAnotherQuoteAfter(root, last)) return 'interleaved';

  const combinedText = nodesTextWithBreaks(nodes);
  // Never collapse a forwarded message (neither standalone nor inside a thread):
  // forwarded content is new to the reader, not repeated thread history.
  if (isForwardedHeader(combinedText)) return 'skipped';
  // Apple Mail places "Begin forwarded message:" as a standalone marker line in
  // a sibling <div> right before `<blockquote type="cite">`. Requiring an exact
  // marker line avoids false-positives on prose like "the forwarded message I sent".
  const prevSibling = prevNonEmptySibling(first);
  if (prevSibling && isStandaloneForwardMarker(elementLines(prevSibling))) return 'skipped';

  const { details, body } = buildDetails(options.toggleLabel);
  parent.insertBefore(details, insertParent ? (insertBefore ?? null) : first);

  if (leadingInlineAttr) {
    const attrParent = leadingInlineAttr.parentNode;
    body.appendChild(leadingInlineAttr);
    // Trim trailing `<br>` / whitespace left behind at the end of the preceding paragraph.
    while (attrParent?.lastChild && isEmptyOrBreak(attrParent.lastChild)) {
      attrParent.removeChild(attrParent.lastChild);
    }
  }

  for (const node of nodes) {
    body.appendChild(node);
  }
  return 'wrapped';
}

const OUTLOOK_FORWARD_SUBJECT_RE = /^(?:subject|asunto|betreff|objet)\s*:\s*(?:fw|fwd|rv|wg|tr)\s*:/i;

function isForwardMarkerLine(line: string): boolean {
  const norm = normalizeMarker(line).replace(/:$/, '').trim();
  return FORWARDED_MARKERS.includes(norm);
}

function isStandaloneForwardMarker(lines: string[]): boolean {
  const nonEmpty = lines.map((l) => l.trim()).filter(Boolean);
  if (nonEmpty.length === 0) return false;
  return nonEmpty.some(isForwardMarkerLine);
}

function isForwardedHeader(text: string): boolean {
  const lines = text
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean)
    .slice(0, 8);
  if (lines.length === 0) return false;
  // If an explicit reply attribution comes first, this is a reply that happens
  // to quote an earlier forward — not a forward itself.
  if (isReplyAttribution(lines[0])) return false;
  if (lines.some(isForwardMarkerLine)) return true;
  // Outlook forwards reuse the exact same From:/Sent:/To:/Subject: header block
  // as replies, distinguished by a FW:/FWD:/RV:/WG:/TR: Subject prefix.
  if (isOutlookHeaderLines(lines, 0) && lines.some((l) => OUTLOOK_FORWARD_SUBJECT_RE.test(l))) {
    return true;
  }
  return false;
}

function normalizeMarker(line: string): string {
  return line
    .trim()
    .toLowerCase()
    .replace(/^[-–—_\s]+|[-–—_\s]+$/g, '');
}

function isOriginalMessageMarker(line: string): boolean {
  const norm = normalizeMarker(line);
  return ORIGINAL_MARKERS.includes(norm);
}

function isReplyAttribution(raw: string): boolean {
  const collapsed = raw.replace(/\s+/g, ' ').trim();
  if (collapsed.length < 8 || collapsed.length > 300) return false;
  // Real mail-client attribution lines carry a date/time (digit) or an email
  // address — prose like "El cliente nos escribió:" or "On Slack Sarah wrote:" does not.
  if (!/\d|@/.test(collapsed)) return false;
  const lower = collapsed.toLowerCase();
  const normalized = lower.endsWith(':') ? `${lower.slice(0, -1).trimEnd()}:` : lower;
  const startsWithAttr =
    normalized.startsWith('on ') ||
    normalized.startsWith('el ') ||
    normalized.startsWith('le ') ||
    normalized.startsWith('am ');
  if (!startsWithAttr) return false;
  if (normalized.startsWith('am ') && normalized.includes(' schrieb ') && normalized.endsWith(':')) {
    return true;
  }
  return (
    normalized.endsWith('wrote:') ||
    normalized.endsWith('escribió:') ||
    normalized.endsWith('escribio:') ||
    normalized.endsWith('a écrit:') ||
    normalized.endsWith('a ecrit:') ||
    normalized.endsWith('schrieb:')
  );
}

function isOutlookHeaderLines(lines: string[], startIndex: number): boolean {
  const first = (lines[startIndex] ?? '').trim().toLowerCase();
  if (!OUTLOOK_FROM_PREFIXES.some((p) => first.startsWith(p))) return false;
  let seen = 0;
  for (let i = startIndex + 1; i < lines.length && seen < 5; i++) {
    const t = lines[i].trim().toLowerCase();
    if (!t) continue;
    seen++;
    if (OUTLOOK_FOLLOWUP_PREFIXES.some((p) => t.startsWith(p))) return true;
  }
  return false;
}

function elementLines(el: Element): string[] {
  // Insert synthetic newlines for <br> and block elements so Outlook headers
  // inside a single `<p><b>De:</b>...<br><b>Para:</b>...</p>` split cleanly.
  const clone = el.cloneNode(true) as Element;
  for (const br of clone.querySelectorAll('br')) {
    br.replaceWith('\n');
  }
  for (const block of clone.querySelectorAll('p, div, tr, li')) {
    block.append('\n');
  }
  return (clone.textContent ?? '').split(/\r?\n/);
}

function isOutlookHeaderBlock(el: Element): boolean {
  const lines = elementLines(el);
  const firstNonEmpty = lines.findIndex((l) => l.trim().length > 0);
  if (firstNonEmpty === -1) return false;
  // The element itself must START with the Outlook From:/De:/Von: header —
  // never match an outer container whose own reply text precedes a nested divider.
  return isOutlookHeaderLines(lines, firstNonEmpty);
}

const VISIBLE_BORDER_TOP = /border-top\s*:\s*(?!none\b|0(?:px|pt|em|rem|%)?(?:\s|;|$))[^;]+/i;

function includePrecedingAttribution(target: Element): WrapCandidate {
  const prev = prevNonEmptySibling(target);
  if (prev && (prev.classList.contains('moz-cite-prefix') || isReplyAttribution(prev.textContent ?? ''))) {
    return { nodes: siblingSpan(prev, target) };
  }
  if (prev && (prev.tagName === 'P' || prev.tagName === 'DIV')) {
    const nonEmptyChildren = Array.from(prev.childNodes).filter((n) => !isEmptyOrBreak(n));
    const lastChild = nonEmptyChildren[nonEmptyChildren.length - 1];
    if (
      nonEmptyChildren.length >= 2 &&
      lastChild?.nodeType === Node.ELEMENT_NODE &&
      isReplyAttribution(lastChild.textContent ?? '')
    ) {
      return { nodes: [target], leadingInlineAttr: lastChild as Element };
    }
  }
  return { nodes: [target] };
}

function findExplicitQuoteCandidates(root: DocumentFragment, inThread: boolean): WrapCandidate[] {
  const results: WrapCandidate[] = [];
  const matches = Array.from(root.querySelectorAll(EXPLICIT_QUOTE_SELECTOR));
  // Only consider outermost explicit quote containers: if an outer
  // `.gmail_quote` cannot be collapsed (e.g. quote-only message with no own
  // reply before it), we must not fall into its inner `<blockquote class="gmail_quote">`.
  const outermost = matches.filter((m) => !matches.some((other) => other !== m && other.contains(m)));
  for (const match of outermost) {
    const id = match.id;
    if (id === 'appendonsend' || id === 'divRplyFwdMsg' || id === 'stopSpelling') {
      // Outlook / Hotmail use these dividers for both replies and forwards.
      if (!inThread) continue;
      results.push({ nodes: siblingSpan(match, null) });
      continue;
    }

    if (id === 'htc_header') {
      if (!inThread) continue;
      const inOwnParent = siblingSpan(match, null);
      const hasBodyInOwnParent = inOwnParent.slice(1).some((n) => !isEmptyOrBreak(n));
      const wrapper = match.parentElement;
      if (!hasBodyInOwnParent && wrapper && wrapper.tagName === 'SPAN' && wrapper.parentNode && wrapper.nextSibling) {
        const trailing = siblingSpan(wrapper.nextSibling, null);
        results.push({
          nodes: [...inOwnParent, ...trailing],
          insertParent: wrapper.parentNode,
          insertBefore: wrapper.nextSibling,
        });
      } else {
        results.push({ nodes: inOwnParent });
      }
      continue;
    }

    if (match.classList.contains('moz-cite-prefix')) {
      const next = nextNonEmptySibling(match);
      if (next && next.tagName === 'BLOCKQUOTE') {
        results.push({ nodes: siblingSpan(match, next) });
      } else {
        results.push({ nodes: siblingSpan(match, null) });
      }
      continue;
    }

    if (match.tagName === 'BLOCKQUOTE') {
      results.push(includePrecedingAttribution(match));
      continue;
    }

    // Gmail wraps `.gmail_quote` inside `<div class="gmail_extra"><br><br>...</div>`
    // (sometimes followed by a trailing `-- ` signature when "insert signature
    // before quoted text" is off). When `.gmail_extra` has no own content before
    // `.gmail_quote`, collapse `.gmail_extra` itself so neither `<br><br>` nor
    // a trailing signature breaks collapsing.
    const extraParent = match.parentElement;
    if (
      extraParent &&
      (extraParent.classList.contains('gmail_extra') || extraParent.classList.contains('ecxgmail_extra'))
    ) {
      const beforeMatch = [];
      for (let cur = extraParent.firstChild; cur && cur !== match; cur = cur.nextSibling) {
        if (!isEmptyOrBreak(cur)) beforeMatch.push(cur);
      }
      if (beforeMatch.length === 0) {
        const afterMatch = (match.nextSibling ? siblingSpan(match.nextSibling, null) : []).filter(
          (n) => !isEmptyOrBreak(n),
        );
        const afterText = nodesTextWithBreaks(afterMatch).trim();
        const isEmptyOrSignature =
          afterMatch.length === 0 ||
          afterText.startsWith('--') ||
          afterMatch.every(
            (n) => n.nodeType === Node.ELEMENT_NODE && (n as Element).classList.contains('gmail_signature'),
          );
        if (isEmptyOrSignature) {
          results.push({ nodes: [extraParent] });
          continue;
        }
      }
    }

    results.push({ nodes: [match] });
  }
  return results;
}

function findOutlookDividerNodes(root: DocumentFragment): Node[] | null {
  const candidates = root.querySelectorAll('div, p, table');
  for (const el of candidates) {
    const style = el.getAttribute('style') ?? '';
    const hasBorderTop = VISIBLE_BORDER_TOP.test(style);
    const prevEl = prevNonEmptySibling(el);
    const afterHr = prevEl?.tagName === 'HR';
    if (!hasBorderTop && !afterHr) continue;
    if (!isOutlookHeaderBlock(el)) continue;

    // Outlook often wraps its border-top header div inside a single-child
    // `<div>` inside `.WordSection1`, with the quoted body as following
    // siblings of that outer `<div>`. Only walk up through generic `DIV`
    // wrappers so we never promote into a `TD`/`TR`/`TBODY` table cell/row.
    let anchor: Element = el;
    while (anchor.parentElement && anchor.parentElement.tagName === 'DIV') {
      const parent = anchor.parentElement;
      const nonEmptyChildren = Array.from(parent.childNodes).filter((n) => !isEmptyOrBreak(n));
      if (nonEmptyChildren.length === 1 && nonEmptyChildren[0] === anchor) {
        anchor = parent;
      } else {
        break;
      }
    }

    const startNode: Node = afterHr && prevEl && prevEl.parentNode === anchor.parentNode ? prevEl : anchor;
    return siblingSpan(startNode, null);
  }
  return null;
}

function findAttributionBlockNodes(root: DocumentFragment): Node[] | null {
  const candidates = root.querySelectorAll('div, p');
  for (const el of candidates) {
    if (el.closest(EXPLICIT_QUOTE_SELECTOR)) continue;
    // Skip container divs that wrap the entire email.
    if (el.querySelector('blockquote, table')) continue;
    const text = (el.textContent ?? '').trim();
    if (!text || text.length > 300) continue;

    if (isReplyAttribution(text)) {
      const next = nextNonEmptySibling(el);
      if (next && next.tagName === 'BLOCKQUOTE') {
        return siblingSpan(el, next);
      }
    } else if (isOriginalMessageMarker(text)) {
      return siblingSpan(el, null);
    }
  }
  return null;
}

function findTrailingBlockquoteNodes(root: DocumentFragment): WrapCandidate | null {
  const quotes = root.querySelectorAll('blockquote');
  for (const bq of quotes) {
    if (bq.closest(EXPLICIT_QUOTE_SELECTOR)) continue;
    if (!hasSubstantiveContentBefore(root, bq)) continue;
    if (hasSubstantiveContentAfter(root, bq)) continue;
    return includePrecedingAttribution(bq);
  }
  return null;
}

interface PreLine {
  text: string;
  nodes: Node[];
}

function splitIntoLines(container: Element): PreLine[] {
  const lines: PreLine[] = [{ text: '', nodes: [] }];
  const pushNode = (node: Node) => {
    const current = lines[lines.length - 1];
    current.nodes.push(node);
    current.text += node.textContent ?? '';
  };

  for (const child of Array.from(container.childNodes)) {
    if (child.nodeType === Node.TEXT_NODE) {
      const raw = child.textContent ?? '';
      const parts = raw.split('\n');
      for (let i = 0; i < parts.length; i++) {
        if (i > 0) lines.push({ text: '', nodes: [] });
        if (parts[i].length > 0) {
          pushNode(document.createTextNode(parts[i]));
        }
      }
    } else if (child.nodeType === Node.ELEMENT_NODE && (child as Element).tagName === 'BR') {
      lines.push({ text: '', nodes: [] });
    } else {
      pushNode(child);
    }
  }
  return lines;
}

function attributionLineSpan(lines: string[], start: number): number | null {
  let joined = lines[start].trim();
  if (!joined) return null;
  if (isReplyAttribution(joined)) return 1;
  for (let offset = 1; offset <= 2 && start + offset < lines.length; offset++) {
    const next = lines[start + offset].trim();
    if (!next) return null;
    joined = `${joined} ${next}`;
    if (isReplyAttribution(joined)) return offset + 1;
  }
  return null;
}

function isTrailingChevronQuote(lines: string[], start: number): boolean {
  const first = lines[start].trim();
  if (!first.startsWith('>')) return false;
  for (let i = start; i < lines.length; i++) {
    const t = lines[i].trim();
    if (t && !t.startsWith('>')) return false;
  }
  return true;
}

/**
 * True when the lines following a plain-text attribution look like a trailing
 * quoted message rather than an inline reply (where the sender intersperses
 * non-`>` answers between `>` quoted lines).
 */
function hasTrailingQuotedBodyAfter(lines: string[], afterIndex: number, inThread: boolean): boolean {
  const remaining = lines
    .slice(afterIndex)
    .map((l) => l.trim())
    .filter(Boolean);
  if (remaining.length === 0) return false;
  const anyChevron = remaining.some((l) => l.startsWith('>'));
  if (anyChevron) {
    return remaining.every((l) => l.startsWith('>'));
  }
  return inThread;
}

function findPlainQuoteStart(lineTexts: string[], inThread: boolean): number | null {
  let sawOwn = false;
  for (let i = 0; i < lineTexts.length; i++) {
    const trimmed = lineTexts[i].trim();
    if (!trimmed) continue;

    if (sawOwn) {
      const attrSpan = attributionLineSpan(lineTexts, i);
      if (attrSpan !== null && hasTrailingQuotedBodyAfter(lineTexts, i + attrSpan, inThread)) return i;
      if (isOriginalMessageMarker(trimmed)) return i;
      if (inThread && isOutlookHeaderLines(lineTexts, i)) return i;
      if (inThread && isTrailingChevronQuote(lineTexts, i)) return i;
    }
    sawOwn = true;
  }
  return null;
}

function appendLinesToElement(el: Element, lines: PreLine[]): void {
  for (let i = 0; i < lines.length; i++) {
    if (i > 0) el.appendChild(document.createTextNode('\n'));
    for (const node of lines[i].nodes) {
      el.appendChild(node);
    }
  }
}

function tryCollapsePreWrap(root: DocumentFragment, options: CollapseQuotesOptions): boolean {
  const candidates = Array.from(root.querySelectorAll('pre, div')).filter((el) => {
    if (el.querySelector('code')) return false;
    return /white-space\s*:\s*pre-wrap/i.test(el.getAttribute('style') ?? '');
  });

  for (const container of candidates) {
    const lines = splitIntoLines(container);
    const lineTexts = lines.map((l) => l.text);
    const splitAt = findPlainQuoteStart(lineTexts, options.inThread);
    if (splitAt === null) continue;

    const quotedLines = lines.slice(splitAt);
    const quotedText = quotedLines.map((l) => l.text).join('\n');
    if (isForwardedHeader(quotedText)) continue;

    let ownEnd = splitAt;
    while (ownEnd > 0 && !lines[ownEnd - 1].text.trim()) ownEnd--;
    const ownLines = lines.slice(0, ownEnd);
    const hasOwn =
      ownLines.some((l) => l.text.trim().length > 0 || l.nodes.some((n) => n.nodeType === Node.ELEMENT_NODE)) ||
      hasSubstantiveContentBefore(root, container);
    if (!hasOwn) continue;

    const parent = container.parentNode;
    if (!parent) continue;

    // Rebuild the own-reply portion in place and move the quoted lines into a
    // sibling `<details class="eo-quoted-thread">` with matching pre-wrap styling.
    container.textContent = '';
    appendLinesToElement(container, ownLines);

    const quotedWrapper = document.createElement(container.tagName.toLowerCase());
    const style = container.getAttribute('style');
    if (style) quotedWrapper.setAttribute('style', style);
    appendLinesToElement(quotedWrapper, quotedLines);

    const { details, body } = buildDetails(options.toggleLabel);
    body.appendChild(quotedWrapper);
    parent.insertBefore(details, container.nextSibling);
    return true;
  }

  return false;
}
