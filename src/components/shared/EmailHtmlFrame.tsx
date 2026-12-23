// Renders pre-sanitized email HTML inside a sandboxed `<iframe srcdoc>`.
//
// Why an iframe: modern email templates rely on `<style>` blocks (responsive
// media queries, ticket cut-outs, hero-image sizing). Rendering them in a
// regular div forces a choice between stripping `<style>` (breaks layout) and
// letting it cascade into the app's Tailwind (breaks the app). The iframe
// sandbox (no `allow-same-origin`, no `allow-top-navigation`, no `allow-popups`) gives the email
// a null origin so its CSS can't escape and its scripts (already stripped by
// DOMPurify) couldn't reach the parent DOM even if they survived.
//
// The bridge script we inject is the *only* trusted JS that runs inside the
// frame. It handles these things via postMessage:
//   - auto-height (ResizeObserver on documentElement → `height` message)
//   - link click interception (capture-phase listener → `link` message; parent
//     decides whether to open via Tauri shell after a confirmation modal)
//   - in-frame search highlighting (wraps text matches in `<mark>` and scrolls
//     the first hit into view)
//   - http: images that could not be loaded over https: (`insecureImagesFailed`
//     message; the parent shows a warning above the message)

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { getSafeExternalUrl, type ParsedMailto, parseMailtoUrl } from '@/lib/emailFormatting';
import { type EmailSchemePlan, LIGHT_EMAIL_PLAN, planEmailScheme } from '@/lib/emailScheme';
import { computeMatchScrollTop, findScrollParent } from '@/lib/matchScroll';
import type { Scheme } from '@/lib/theme';
import { useThemeStore } from '@/stores/themeStore';
import { ExternalLinkDialog } from './ExternalLinkDialog';

export interface EmailHtmlFrameProps {
  /** Already-sanitized HTML. Callers run `sanitizeEmailHtml(Full)` themselves. */
  html: string;
  /** The message as received, read only for the colours it declares when
   *  choosing the dark-theme rendering: sanitizing drops `<body>` and with it
   *  a `bgcolor` that is often the page's only background. Defaults to `html`. */
  schemeSource?: string;
  /** Optional substring to highlight in the rendered body. Case-insensitive. */
  highlightQuery?: string | null;
  /** Index of the occurrence inside this body that is the active search
   *  match. It gets distinct styling and the surrounding scroll container is
   *  scrolled to it. null/undefined → no active occurrence in this body. */
  activeMatchIndex?: number | null;
  /** Reports how many occurrences of `highlightQuery` this body contains,
   *  whenever the highlight is (re-)applied. */
  onMatchesReported?: (count: number) => void;
  /** Class applied to the iframe element. */
  className?: string;
  /** Called when the user clicks a mailto: link in the body. When omitted,
   *  mailto clicks are ignored (they are never sent to the OS handler). */
  onMailtoLink?: (mailto: ParsedMailto) => void;
  /** Same decision the HTML was sanitized with. When false the frame carries
   *  its own CSP limiting images to inline sources, which also covers what
   *  the sanitizer leaves alone (`url()` inside `<style>` blocks). */
  allowRemoteContent: boolean;
  /** Render in this scheme whatever the app's theme: a document viewer keeps
   *  its paper white on the dark theme, as the PDF viewer does. */
  colorScheme?: Scheme;
  /** Accessible iframe title; defaults to the email message frame title. */
  title?: string;
}

// Defined as a string so we can stamp it into srcDoc. Lives in `<head>` so
// stray `</script>` text in email body content (e.g. inside `<style>` blocks) // i18n-ignore: source-code comment, not user-facing
// cannot terminate it — head parses before body.
export const BRIDGE_SCRIPT = String.raw`
(function(){
  var zoomLevel = 1;
  var gestureBaseZoom = 1;
  function send(msg){
    parent.postMessage(Object.assign({ __emailFrame: true }, msg), '*');
  }
  function postHeight(){
    // Measure the body's content height, NOT documentElement.scrollHeight.
    // The root element's scrollHeight floors to the viewport height, and the
    // viewport equals the height the parent just set on the iframe — using it
    // creates a one-way ratchet that can only grow (the v0.5.0 runaway-height
    // bug). The body shrink-wraps its content, so its scrollHeight reflects the
    // real height and stays stable across re-measurements.
    //
    // Zoom lives on the documentElement, so the body's scrollHeight stays in
    // its own (unzoomed) coordinate space — multiply by the zoom factor to get
    // the visual height the parent must give the iframe.
    var h = document.body ? document.body.scrollHeight : document.documentElement.scrollHeight;
    send({ type: 'height', height: Math.round(h * zoomLevel) });
  }
  function applyZoom(z){
    z = Math.min(3, Math.max(0.5, z));
    zoomLevel = z;
    var root = document.documentElement;
    root.style.zoom = z === 1 ? '' : String(z);
    root.setAttribute('data-email-zoom', String(z));
    postHeight();
  }
  // The reading pane is always light, but the frame inherits the OS
  // appearance. A newsletter's dark-scheme media rules would then switch its
  // text to white while its dark background never shows — white on white.
  // Drop those conditions from the email's own (parsed) stylesheets.
  // The message's own colour-scheme media rules. On the app's light theme a
  // dark-scheme rule is dropped (the pane is light whatever the OS says). On
  // the dark theme (<html data-dark-rules="force">) a dark-scheme rule is made
  // unconditional and a light-scheme rule is dropped, so the message's own
  // dark design applies whatever scheme the webview reports.
  function adaptSchemeRules(owner, force){
    var rules = owner.cssRules;
    for (var i = rules.length - 1; i >= 0; i--){
      var rule = rules[i];
      if (!rule.cssRules) continue;
      if (rule.media){
        var dark = [], light = [];
        for (var j = 0; j < rule.media.length; j++){
          var medium = rule.media.item(j);
          if (/prefers-color-scheme\s*:\s*dark/i.test(medium)) dark.push(medium);
          else if (/prefers-color-scheme\s*:\s*light/i.test(medium)) light.push(medium);
        }
        if (force && dark.length > 0){
          while (rule.media.length > 0) rule.media.deleteMedium(rule.media.item(0));
          rule.media.appendMedium('all');
        } else {
          var drop = force ? light : dark;
          if (drop.length > 0 && drop.length === rule.media.length){
            owner.deleteRule(i);
            continue;
          }
          drop.forEach(function(m){ rule.media.deleteMedium(m); });
        }
      }
      adaptSchemeRules(rule, force);
    }
  }
  // The frame asks for http: images over https: (see UPGRADE_REMOTE_IMAGES_CSP),
  // so one that fails usually sits on a server without https:. Hidden images
  // (a mobile-only copy of a block) and tracking pixels are left out: nobody
  // misses them. Listening starts here, in <head>, because an image can fail
  // before DOMContentLoaded.
  var insecureFailed = [];
  function isUnseen(img){
    for (var n = img; n; n = n.parentElement){
      if (getComputedStyle(n).display === 'none') return true;
    }
    return [img.getAttribute('width'), img.getAttribute('height'), img.style.width, img.style.height]
      .some(function(size){ return parseFloat(size) <= 1; });
  }
  document.addEventListener('error', function(e){
    var img = e.target;
    if (!img || img.tagName !== 'IMG') return;
    if (!/^\s*http:/i.test(img.getAttribute('src') || '') || isUnseen(img)) return;
    if (insecureFailed.indexOf(img) !== -1) return;
    insecureFailed.push(img);
    send({ type: 'insecureImagesFailed', count: insecureFailed.length });
  }, true);
  function init(){
    var force = document.documentElement.getAttribute('data-dark-rules') === 'force';
    for (var s = 0; s < document.styleSheets.length; s++){
      adaptSchemeRules(document.styleSheets[s], force);
    }
    // macOS touchpad pinch: Chromium/Firefox deliver it as ctrl+wheel; WebKit
    // (the Tauri webview) fires proprietary gesture events with an absolute
    // scale relative to the gesture's start. Cmd/Ctrl+0 resets.
    window.addEventListener('wheel', function(e){
      if (!e.ctrlKey) return;
      e.preventDefault();
      applyZoom(zoomLevel * Math.exp(-e.deltaY * 0.01));
    }, { passive: false });
    // Vertical wheel scrolling belongs to the reading pane around the frame:
    // the frame is as tall as its content, so it has nothing to scroll. But
    // a wide email (fixed-width table, narrow column) makes the frame
    // scrollable sideways, and the webview then gives every wheel turn over
    // it to the frame — the pane only scrolled with the pointer off the
    // email. Only then hand vertical turns to the parent; any other email
    // keeps native scrolling and its overscroll bounce. An element inside
    // the email, or the document itself when the email is taller than the
    // frame's 50 000 px height clamp, keeps the turn while it can still
    // scroll that way.
    window.addEventListener('wheel', function(e){
      if (e.ctrlKey || e.defaultPrevented) return;
      if (Math.abs(e.deltaX) > Math.abs(e.deltaY) || e.deltaY === 0) return;
      var root = document.documentElement;
      if (root.scrollWidth <= root.clientWidth) return;
      function canScroll(n){
        if (n.scrollHeight <= n.clientHeight) return false;
        return e.deltaY > 0 ? n.scrollTop + n.clientHeight < n.scrollHeight - 1 : n.scrollTop > 0;
      }
      for (var n = e.target; n && n.nodeType === 1 && n !== document.body && n !== root; n = n.parentNode){
        var oy = getComputedStyle(n).overflowY;
        if ((oy === 'auto' || oy === 'scroll') && canScroll(n)) return;
      }
      if (canScroll(root)) return;
      e.preventDefault();
      var unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? window.innerHeight : 1;
      send({ type: 'wheel', deltaY: e.deltaY * unit });
    }, { passive: false });
    window.addEventListener('gesturestart', function(e){
      e.preventDefault();
      gestureBaseZoom = zoomLevel;
    });
    window.addEventListener('gesturechange', function(e){
      e.preventDefault();
      if (e.scale) applyZoom(gestureBaseZoom * e.scale);
    });
    window.addEventListener('gestureend', function(e){
      e.preventDefault();
    });
    window.addEventListener('keydown', function(e){
      if ((e.metaKey || e.ctrlKey) && e.key === '0'){
        e.preventDefault();
        applyZoom(1);
      }
    });
    if (window.ResizeObserver){
      var ro = new ResizeObserver(postHeight);
      ro.observe(document.documentElement);
      if (document.body) ro.observe(document.body);
    }
    // Late image loads change height after the initial load event.
    document.querySelectorAll('img').forEach(function(img){
      if (!img.complete) img.addEventListener('load', postHeight);
      img.addEventListener('error', postHeight);
    });
    document.addEventListener('toggle', function(e){
      var t = e.target;
      if (t && t.tagName === 'DETAILS') postHeight();
    }, true);
    document.addEventListener('click', function(e){
      var t = e.target;
      var link = t && t.closest ? t.closest('a, area') : null;
      if (!link) return;
      e.preventDefault();
      var href = link.getAttribute('href') || link.getAttribute('xlink:href');
      if (href) send({ type: 'link', href: href });
    }, true);
    window.addEventListener('message', function(ev){
      var data = ev.data || {};
      if (data && data.__emailFrameCmd === 'highlight'){
        clearMarks();
        var marks = wrapMatches(String(data.query || ''));
        // The parent tells us which occurrence inside THIS body is the
        // globally active one; style it distinctly and report its position so
        // the parent can scroll its container (a null-origin iframe cannot
        // scroll the parent itself).
        var activeIndex = typeof data.activeIndex === 'number' ? data.activeIndex : -1;
        var activeTop = null;
        if (activeIndex >= 0 && activeIndex < marks.length){
          var active = marks[activeIndex];
          var quoted = active.closest ? active.closest('details.eo-quoted-thread') : null;
          if (quoted && !quoted.open) quoted.open = true;
          active.setAttribute('data-email-search-active', '1');
          active.style.backgroundColor = '#f59e0b';
          activeTop = active.getBoundingClientRect().top;
        }
        var h = document.body ? document.body.scrollHeight : document.documentElement.scrollHeight;
        send({ type: 'matches', count: marks.length, activeTop: activeTop, height: Math.round(h * zoomLevel) });
        postHeight();
      }
    });
    postHeight();
    window.addEventListener('load', postHeight);
  }
  function clearMarks(){
    var marks = document.querySelectorAll('mark[data-email-search-mark]');
    marks.forEach(function(m){
      var p = m.parentNode;
      if (!p) return;
      while (m.firstChild) p.insertBefore(m.firstChild, m);
      p.removeChild(m);
      if (p.normalize) p.normalize();
    });
  }
  function wrapMatches(q){
    if (!q) return [];
    var ql = q.toLowerCase();
    var walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
      acceptNode: function(n){
        var p = n.parentElement;
        if (!p) return NodeFilter.FILTER_REJECT;
        var t = p.tagName;
        if (t === 'SCRIPT' || t === 'STYLE' || t === 'MARK') return NodeFilter.FILTER_REJECT;
        if (p.closest && p.closest('summary.eo-quoted-toggle')) return NodeFilter.FILTER_REJECT;
        if (!n.nodeValue || n.nodeValue.toLowerCase().indexOf(ql) === -1) return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      }
    });
    var nodes = []; var n;
    while ((n = walker.nextNode())) nodes.push(n);
    var allMarks = [];
    nodes.forEach(function(textNode){
      var text = textNode.nodeValue || '';
      var lower = text.toLowerCase();
      var frag = document.createDocumentFragment();
      var cursor = 0;
      while (cursor < text.length){
        var idx = lower.indexOf(ql, cursor);
        if (idx === -1){
          frag.appendChild(document.createTextNode(text.slice(cursor)));
          break;
        }
        if (idx > cursor) frag.appendChild(document.createTextNode(text.slice(cursor, idx)));
        var mark = document.createElement('mark');
        mark.setAttribute('data-email-search-mark', '1');
        mark.style.backgroundColor = '#fde68a';
        mark.style.color = 'inherit';
        mark.style.padding = '0 1px';
        mark.style.borderRadius = '2px';
        mark.textContent = text.slice(idx, idx + q.length);
        allMarks.push(mark);
        frag.appendChild(mark);
        cursor = idx + q.length;
      }
      if (textNode.parentNode) textNode.parentNode.replaceChild(frag, textNode);
    });
    return allMarks;
  }
  if (document.readyState === 'loading'){
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
`;

// Baseline styles inside the frame. Tailwind doesn't apply here — these
// reproduce the look the previous div-based renderer had via utility classes.
export const FRAME_BASE_CSS = `
  /* The light rendering: system colours (Canvas, CanvasText, form controls)
     resolve light whatever the OS says, on a white canvas of the frame's own
     rather than the pane showing through. frameSchemeCss() appends the dark
     theme's overrides after this. */
  :root { color-scheme: light only; }
  html { background: #fff; }
  html, body { margin: 0; padding: 0; }
  body { background: transparent; }
  body {
    /* flow-root establishes a block formatting context so the first/last child's
       vertical margins stay *inside* the body instead of collapsing through it.
       With a margin-less body, a leading <p>'s top margin escapes above the body
       and shifts content down without being counted in body.scrollHeight — so
       auto-height under-measures by that margin and clips the trailing footer.
       Containing the margins keeps scrollHeight accurate. */
    display: flow-root;
    font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, 'Helvetica Neue', Arial, sans-serif;
    color: #1f2937;
    font-size: 14px;
    line-height: 1.5;
    word-wrap: break-word;
    overflow-wrap: anywhere;
  }
  img { max-width: 100%; height: auto; }
  a { color: #2563eb; text-decoration: underline; cursor: pointer; }
  table { max-width: 100%; }
  blockquote {
    border-left: 4px solid #d1d5db;
    padding-left: 1rem;
    color: #4b5563;
    margin: 0.5rem 0;
  }
  pre { white-space: pre-wrap; word-break: break-word; }
  details.eo-quoted-thread { margin-top: 10px; }
  details.eo-quoted-thread > summary.eo-quoted-toggle {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    list-style: none;
    cursor: pointer;
    user-select: none;
    width: 28px;
    height: 16px;
    padding: 0;
    border-radius: 9999px;
    border: 1px solid #d1d5db;
    background: #f3f4f6;
    color: #4b5563;
    font-size: 14px;
    line-height: 1;
    letter-spacing: 1px;
    font-weight: 700;
  }
  details.eo-quoted-thread > summary.eo-quoted-toggle::-webkit-details-marker { display: none; }
  details.eo-quoted-thread > summary.eo-quoted-toggle:hover {
    background: #e5e7eb;
    color: #1f2937;
  }
  details.eo-quoted-thread > summary.eo-quoted-toggle:focus-visible {
    outline: 2px solid #2563eb;
    outline-offset: 2px;
  }
  details.eo-quoted-thread[open] > summary.eo-quoted-toggle { margin-bottom: 8px; }
`;

/**
 * Per-frame policy while remote content is blocked. A srcdoc frame inherits
 * the app CSP, whose `img-src` allows `https:` for the app's own UI; a policy
 * declared by the frame applies on top of it, so this narrows the frame's
 * images to inline sources. Only `img-src` is set: scripts stay governed by
 * the app CSP (the bridge script's hash), and remote fonts, media and
 * stylesheets are already refused by it.
 */
const BLOCK_REMOTE_IMAGES_CSP = 'img-src data: blob: cid:';

/**
 * Per-frame policy while remote content is allowed. The inherited app CSP
 * refuses `http:` images, which plenty of newsletters still use, so the frame
 * asks for them over `https:`. It also covers `srcset` and CSS `url()`.
 */
const UPGRADE_REMOTE_IMAGES_CSP = 'upgrade-insecure-requests';

/** The dark canvas behind a message on the dark theme (the app's `--eo-surface`). */
const DARK_CANVAS = '#111827';

/**
 * What the dark theme adds on top of `FRAME_BASE_CSS` (`src/lib/emailScheme`
 * decides which). Empty for the light rendering.
 *
 * - `invert`: luminance inversion with the hue kept, applied to the body and
 *   undone on images, so dark text reads light and a white design reads dark
 *   while a photo stays a photo (the Dark Reader technique).
 * - dark canvas without inversion: the message brings its own dark styles
 *   (or is dark already); only the frame's defaults change to light text.
 */
export function frameSchemeCss(plan: EmailSchemePlan): string {
  if (plan.canvas === 'light') return '';
  if (plan.invert) {
    return `
  html { background: ${DARK_CANVAS}; }
  body { filter: invert(1) hue-rotate(180deg); }
  img, picture, video, svg, canvas, mark, [style*="background-image"] { filter: invert(1) hue-rotate(180deg); }
`;
  }
  return `
  :root { color-scheme: dark; }
  html { background: ${DARK_CANVAS}; }
  body { color: #e5e7eb; }
  a { color: #60a5fa; }
  blockquote { color: #9ca3af; border-left-color: #374151; }
  details.eo-quoted-thread > summary.eo-quoted-toggle {
    background: #1f2937;
    border-color: #374151;
    color: #9ca3af;
  }
  details.eo-quoted-thread > summary.eo-quoted-toggle:hover {
    background: #374151;
    color: #e5e7eb;
  }
`;
}

export function buildSrcDoc(
  sanitizedHtml: string,
  allowRemoteContent: boolean,
  plan: EmailSchemePlan = LIGHT_EMAIL_PLAN,
): string {
  const csp = allowRemoteContent ? UPGRADE_REMOTE_IMAGES_CSP : BLOCK_REMOTE_IMAGES_CSP;
  const htmlAttrs = plan.darkRules === 'force' ? ' data-dark-rules="force"' : '';
  const metaScheme = plan.canvas === 'dark' && !plan.invert ? 'dark' : 'light';
  return `<!doctype html><html${htmlAttrs}><head>
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta charset="utf-8">
<meta name="color-scheme" content="${metaScheme}">
<base target="_top">
<style>${FRAME_BASE_CSS}${frameSchemeCss(plan)}</style>
<script>${BRIDGE_SCRIPT}</script>
</head><body>${sanitizedHtml}</body></html>`;
}

export function EmailHtmlFrame({
  html,
  schemeSource = html,
  highlightQuery,
  activeMatchIndex,
  onMatchesReported,
  className,
  onMailtoLink,
  allowRemoteContent,
  colorScheme,
  title,
}: EmailHtmlFrameProps) {
  const { t } = useTranslation(['common', 'inbox']);
  const frameRef = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState(40);
  const [confirmUrl, setConfirmUrl] = useState<string | null>(null);
  const [insecureFailed, setInsecureFailed] = useState(0);

  // On the dark theme the message is shown dark whenever it can be; the
  // planner reads the message's markup, so the frame never looks inside the DOM.
  const appScheme = useThemeStore((s) => s.scheme);
  const scheme = colorScheme ?? appScheme;
  const plan = useMemo(() => planEmailScheme(schemeSource, scheme), [schemeSource, scheme]);
  const srcDoc = useMemo(() => buildSrcDoc(html, allowRemoteContent, plan), [html, allowRemoteContent, plan]);

  // The count belongs to the document that reported it. A layout effect, so the
  // old warning is never painted over the new message.
  // biome-ignore lint/correctness/useExhaustiveDependencies: srcDoc is a trigger, not a value read inside the effect.
  useLayoutEffect(() => setInsecureFailed(0), [srcDoc]);

  useEffect(() => {
    function onMessage(e: MessageEvent) {
      const data = e.data as {
        __emailFrame?: boolean;
        type?: string;
        height?: number;
        deltaY?: number;
        href?: string;
        count?: number;
        activeTop?: number | null;
      } | null;
      if (!data?.__emailFrame) return;
      if (e.source !== frameRef.current?.contentWindow) return;
      if (data.type === 'height' && typeof data.height === 'number') {
        // Clamp to avoid runaway growth from rounding loops; emails over
        // 50k px tall are pathological and almost always tracking artefacts.
        const clamped = Math.min(Math.max(data.height, 40), 50000);
        setHeight((prev) => (Math.abs(prev - clamped) > 1 ? clamped : prev));
      } else if (data.type === 'wheel' && typeof data.deltaY === 'number' && frameRef.current) {
        // A wheel turn over the email, handed over by the frame (see the bridge).
        findScrollParent(frameRef.current)?.scrollBy({ top: data.deltaY });
      } else if (data.type === 'matches') {
        if (typeof data.count === 'number') onMatchesReported?.(data.count);
        // When opening a collapsed quoted thread expanded the frame, apply the
        // new iframe height synchronously on the DOM before scrolling so the
        // container does not clamp scrollTop to the old collapsed height.
        if (typeof data.height === 'number' && frameRef.current) {
          const clamped = Math.min(Math.max(data.height, 40), 50000);
          frameRef.current.style.height = `${clamped}px`;
          setHeight((prev) => (Math.abs(prev - clamped) > 1 ? clamped : prev));
        }
        // The bridge only reports a position when this body holds the active
        // occurrence; scroll the surrounding container to it — the sandboxed
        // iframe can't scroll the parent itself.
        if (typeof data.activeTop === 'number' && frameRef.current) {
          const container = findScrollParent(frameRef.current);
          if (container) {
            container.scrollTo({
              top: computeMatchScrollTop(
                {
                  scrollTop: container.scrollTop,
                  rectTop: container.getBoundingClientRect().top,
                  clientHeight: container.clientHeight,
                },
                frameRef.current.getBoundingClientRect().top,
                data.activeTop,
              ),
              behavior: 'smooth',
            });
          }
        }
      } else if (data.type === 'insecureImagesFailed' && typeof data.count === 'number') {
        setInsecureFailed(data.count);
      } else if (data.type === 'link' && typeof data.href === 'string') {
        const href = data.href;
        if (href.startsWith('#')) return;
        const mailto = parseMailtoUrl(href);
        if (mailto) {
          onMailtoLink?.(mailto);
          return;
        }
        if (href.toLowerCase().startsWith('mailto:')) return;
        const safe = getSafeExternalUrl(href);
        if (!safe) return;
        setConfirmUrl(safe);
      }
    }
    window.addEventListener('message', onMessage);
    return () => window.removeEventListener('message', onMessage);
  }, [onMailtoLink, onMatchesReported]);

  // Re-send the highlight command whenever the query or the frame contents
  // change. `srcDoc` is intentional in the dep list — when html changes the
  // iframe reloads and previously-applied highlights are wiped, so we must
  // re-apply once the new body has parsed (the `onLoad` handler covers the
  // immediate post-reload case; this effect covers query updates after that).
  // biome-ignore lint/correctness/useExhaustiveDependencies: srcDoc presence is intentional
  useEffect(() => {
    const win = frameRef.current?.contentWindow;
    if (!win) return;
    win.postMessage(
      { __emailFrameCmd: 'highlight', query: highlightQuery ?? '', activeIndex: activeMatchIndex ?? null },
      '*',
    );
  }, [highlightQuery, activeMatchIndex, srcDoc]);

  const handleLoad = useCallback(() => {
    const win = frameRef.current?.contentWindow;
    if (!win) return;
    win.postMessage(
      { __emailFrameCmd: 'highlight', query: highlightQuery ?? '', activeIndex: activeMatchIndex ?? null },
      '*',
    );
  }, [highlightQuery, activeMatchIndex]);

  return (
    <>
      {insecureFailed > 0 && (
        <div
          role="status"
          className="px-4 py-2 mb-2 bg-amber-50 border-b border-amber-200 text-xs text-amber-800 flex-shrink-0"
        >
          {t('inbox:emailView.insecureImagesFailed', { count: insecureFailed })}
        </div>
      )}
      <iframe
        ref={frameRef}
        title={title ?? t('inbox:emailView.frameTitle')}
        sandbox="allow-scripts"
        srcDoc={srcDoc}
        onLoad={handleLoad}
        className={className}
        style={{ width: '100%', height, border: 'none', display: 'block' }}
      />
      {confirmUrl && <ExternalLinkDialog url={confirmUrl} onClose={() => setConfirmUrl(null)} />}
    </>
  );
}
