import { Children, isValidElement, memo, type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import ReactMarkdown, { type Components, defaultUrlTransform } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { helpLinkToDocsUrl } from '@/lib/helpLinks';
import { useLogStore } from '@/stores/logStore';
import type { ChatMessageSource } from '@/types';
import { ExternalLinkDialog } from '../shared/ExternalLinkDialog';
import { CitationPill } from './CitationPill';
import { DraftRefPill } from './DraftRefPill';
import { EmailRefPill } from './EmailRefPill';

/** react-markdown 10 ships a `urlTransform` whose safe-protocol allowlist
 *  is `https?|ircs?|mailto|xmpp` — anything else (including our four
 *  custom schemes) gets rewritten to "". That silently empties every
 *  citation/attachment/email/draft href before the custom `a` renderer
 *  ever sees it, so all four chip types render as plain text. We override
 *  it to pass our schemes through verbatim and delegate everything else to
 *  the upstream default (which still strips `javascript:` and friends). */
const CHAT_URI_SCHEMES = ['citation://', 'attachment://', 'email://', 'draft://', 'help://'] as const;
function chatUrlTransform(url: string): string {
  if (CHAT_URI_SCHEMES.some((s) => url.startsWith(s))) return url;
  return defaultUrlTransform(url);
}

/** Paragraph renderer extracted as a named function so the `<li>` override
 *  below can compare element types by identity (`c.type === Paragraph`).
 *  The function reference is what react-markdown puts on rendered `<p>`
 *  children — comparing against the string `'p'` would always fail. */
function Paragraph({ children }: { children?: ReactNode }) {
  return <p className="mb-1 last:mb-0">{children}</p>;
}

/** Flatten any `<p>`-rendered children of an `<li>` into the `<li>`
 *  directly. remark renders multi-line or blank-separated list items
 *  "loose" — `<li><p>…</p></li>` — which combined with our block-level
 *  `<p>` renderer pushes the chip below the marker. Whitespace text nodes
 *  around the `<p>` (from remark's serialization) pass through unchanged
 *  so list items that genuinely mix prose and paragraphs still render
 *  with their non-paragraph children intact. */
function unwrapLooseListParagraph(children: ReactNode): ReactNode {
  return Children.map(children, (c) => {
    if (isValidElement<{ children?: ReactNode }>(c) && c.type === Paragraph) {
      return c.props.children;
    }
    return c;
  });
}

/** Pre-process raw content before handing to react-markdown.
 *  Converts bare `[n]` citation markers to `[n](citation://n)` so
 *  react-markdown treats them as links that we can intercept in the
 *  custom `a` renderer below.
 */
function preprocessContent(content: string): string {
  // A model (qwen3.6-35b) wraps whole chip links in backticks, which makes
  // them inline code shown as raw markdown: unwrap a code span that is
  // nothing but one chat link. Code that merely mentions a link stays code.
  const unwrapped = content.replace(
    /`(\[[^\]`\n]+\]\((?:email|draft|attachment|citation|help):\/\/[^)`\s]+\))`/g,
    '$1',
  );
  // Match [n] that is NOT already followed by ( (i.e., not already a link)
  return unwrapped.replace(/\[(\d+)\](?!\()/g, '[$1](citation://$1)');
}

function AttachmentChip({ label, onOpen }: { label: string; onOpen: () => void }) {
  return (
    <button
      type="button"
      onClick={onOpen}
      className="inline-flex items-center gap-1 px-1.5 py-0.5 mx-0.5 rounded bg-primary-50 border border-primary-200 text-primary-700 text-xs font-medium hover:bg-primary-100 transition-colors align-baseline"
      title={`Open ${label}`}
    >
      <svg className="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24">
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          strokeWidth={2}
          d="M15.172 7l-6.586 6.586a2 2 0 102.828 2.828l6.414-6.586a4 4 0 00-5.656-5.656l-6.415 6.585a6 6 0 108.486 8.486L20.5 13"
        />
      </svg>
      <span className="truncate max-w-[180px]">{label}</span>
    </button>
  );
}

const REMARK_PLUGINS = [remarkGfm];

export const MarkdownContent = memo(function MarkdownContent({
  content,
  sources,
  accountId,
  onOpenEmail,
  onOpenAttachment,
  emailRefAllowlist,
  draftRefAllowlist,
  attachmentRefAllowlist,
}: {
  content: string;
  sources: ChatMessageSource[];
  accountId: string;
  onOpenEmail?: () => void;
  onOpenAttachment?: (ns: 'meta' | 'attach', id: string) => void;
  /** Email IDs the chat-turn tools handed to the LLM. The `email://` link
   *  handler renders only ids in this set as `EmailRefPill`s — anything
   *  outside it is treated as a hallucinated reference: dropped to plain
   *  text and a warning logged via `useLogStore`. Pass `undefined`/missing
   *  on pre-migration messages and user/system rows; both degrade to "no
   *  pills, no warning" since absence == empty allowlist. */
  emailRefAllowlist?: string[];
  /** Same shape as `emailRefAllowlist` but for `draft://DRAFT_ID` links. */
  draftRefAllowlist?: string[];
  /** Optional allowlist of `ns/id` keys (e.g. `meta/att-1`) permitted for `attachment://` links. */
  attachmentRefAllowlist?: string[];
}) {
  const [confirmUrl, setConfirmUrl] = useState<string | null>(null);
  const byNumber = useMemo(() => {
    const map = new Map<number, ChatMessageSource>();
    for (const s of sources) map.set(s.citationNumber, s);
    return map;
  }, [sources]);
  // Set, not Array, so the link handlers' lookups are O(1).
  const emailAllowSet = useMemo(() => new Set(emailRefAllowlist ?? []), [emailRefAllowlist]);
  const draftAllowSet = useMemo(() => new Set(draftRefAllowlist ?? []), [draftRefAllowlist]);
  const attachmentAllowSet = useMemo(
    () => (attachmentRefAllowlist ? new Set(attachmentRefAllowlist) : null),
    [attachmentRefAllowlist],
  );
  const processedContent = useMemo(() => preprocessContent(content), [content]);
  const addLog = useLogStore((s) => s.addLog);

  // Dropped-ref warnings are gathered during render and flushed from an
  // effect — never logged inline in the `a` renderer. The renderer runs in
  // React's render phase, where side effects are forbidden: a streaming
  // bubble re-renders on every token, so an inline `addLog` re-fires the same
  // "Dropping draft://…" warning dozens of times (the v0.5.x duplicate-warning
  // bug). `pendingWarnings` collects this render's messages (reset each
  // render); `loggedWarnings` is the persistent set of everything already
  // logged for this mounted bubble, so re-renders and repeated ids never
  // re-warn.
  const pendingWarnings = useRef<string[]>([]);
  pendingWarnings.current = [];
  const loggedWarnings = useRef<Set<string>>(new Set());
  useEffect(() => {
    for (const msg of pendingWarnings.current) {
      if (!loggedWarnings.current.has(msg)) {
        loggedWarnings.current.add(msg);
        addLog('warn', 'chat', msg);
      }
    }
  });

  const components = useMemo<Components>(
    () => ({
      // Custom link renderer: intercept citation:// and attachment:// hrefs
      a({ href, children }) {
        if (href?.startsWith('citation://')) {
          const n = Number(href.slice('citation://'.length));
          const source = byNumber.get(n);
          if (source) {
            return <CitationPill source={source} accountId={accountId} onOpenEmail={onOpenEmail} />;
          }
          return <>[{n}]</>;
        }
        if (href?.startsWith('attachment://')) {
          const rest = href.slice('attachment://'.length);
          const slash = rest.indexOf('/');
          if (slash !== -1) {
            const rawNs = rest.slice(0, slash);
            const id = rest.slice(slash + 1).trim();
            if ((rawNs !== 'meta' && rawNs !== 'attach') || !id) {
              pendingWarnings.current.push(`Dropping invalid attachment://${rest} link.`);
              return <>{children}</>;
            }
            const refKey = `${rawNs}/${id}`;
            if (attachmentAllowSet && !attachmentAllowSet.has(refKey)) {
              pendingWarnings.current.push(
                `Dropping attachment://${refKey} — not in this turn's attachment allowlist.`,
              );
              return <>{children}</>;
            }
            const label = typeof children === 'string' ? children : String(children);
            return <AttachmentChip label={label} onOpen={() => onOpenAttachment?.(rawNs, id)} />;
          }
          return <>{children}</>;
        }
        if (href?.startsWith('email://')) {
          const emailId = href.slice('email://'.length).trim();
          const label = typeof children === 'string' ? children : String(children);
          // Validate against the structural allowlist produced by the
          // turn's tool calls. The LLM is told (in CHAT_SYSTEM's EMAIL
          // LINKS clause) to only emit ids from tool output, but a 4B
          // local model will occasionally invent one — render plain text
          // and log a warning so the regression is visible without
          // surfacing a broken chip to the user.
          if (!emailId || !emailAllowSet.has(emailId)) {
            pendingWarnings.current.push(
              `Dropping email://${emailId || '<empty>'} — not in this turn's tool allowlist (likely hallucinated).`,
            );
            return <>{children}</>;
          }
          return <EmailRefPill emailId={emailId} accountId={accountId} label={label} onOpenEmail={onOpenEmail} />;
        }
        if (href?.startsWith('draft://')) {
          const draftId = href.slice('draft://'.length).trim();
          const label = typeof children === 'string' ? children : String(children);
          // Same allowlist guarantee as `email://` — drafts the LLM never
          // saw can't be opened via a chip.
          if (!draftId || !draftAllowSet.has(draftId)) {
            pendingWarnings.current.push(
              `Dropping draft://${draftId || '<empty>'} — not in this turn's tool allowlist (likely hallucinated).`,
            );
            return <>{children}</>;
          }
          return <DraftRefPill draftId={draftId} accountId={accountId} label={label} onOpenEmail={onOpenEmail} />;
        }
        if (href?.startsWith('help://')) {
          // A guide section cited by the "EmailOps help" block. No
          // allowlist needed: the link is validated by shape and only ever
          // opens the public docs site, so an invented anchor lands on the
          // page top instead of anywhere harmful.
          const docsUrl = helpLinkToDocsUrl(href);
          if (!docsUrl) {
            pendingWarnings.current.push(`Dropping malformed help link ${href}.`);
            return <>{children}</>;
          }
          return (
            <a
              href={docsUrl}
              target="_blank"
              rel="noopener noreferrer"
              title={docsUrl}
              className="text-primary-600 underline hover:text-primary-800"
            >
              {children}
            </a>
          );
        }
        // Any remaining non-http(s)/mailto scheme is treated as a stray
        // model invention and rendered as plain text — keeps the bubble
        // from launching useless browser tabs against custom schemes.
        const isSafeExternal = !!href && /^(https?:|mailto:)/i.test(href);
        if (!isSafeExternal) {
          return <>{children}</>;
        }
        return (
          <a
            href={href}
            title={href}
            onClick={(e) => {
              e.preventDefault();
              setConfirmUrl(href);
            }}
            className="text-primary-600 underline hover:text-primary-800"
          >
            {children}
          </a>
        );
      },
      // Images render as their alt text. The reply can echo text from
      // received mail, and an `<img>` fetches its URL on render with no
      // click, so nothing in a chat bubble may load a remote resource.
      img({ alt }) {
        return <>{alt}</>;
      },
      // Table styling
      table({ children }) {
        return (
          <div className="overflow-x-auto my-2">
            <table className="text-xs border-collapse w-full">{children}</table>
          </div>
        );
      },
      thead({ children }) {
        return <thead className="bg-gray-200">{children}</thead>;
      },
      th({ children }) {
        return <th className="border border-gray-300 px-2 py-1 font-semibold text-left">{children}</th>;
      },
      td({ children }) {
        return <td className="border border-gray-300 px-2 py-1">{children}</td>;
      },
      tr({ children }) {
        return <tr className="even:bg-gray-50">{children}</tr>;
      },
      // Code blocks
      code({ className, children, ...props }) {
        const isBlock = className?.startsWith('language-');
        if (isBlock) {
          return (
            <pre className="my-1.5 p-2 rounded bg-gray-800 text-gray-100 text-[11px] overflow-x-auto whitespace-pre">
              <code>{children}</code>
            </pre>
          );
        }
        return (
          <code className="px-1 py-0.5 rounded bg-gray-200 text-gray-800 text-[11px] font-mono" {...props}>
            {children}
          </code>
        );
      },
      // Lists. `list-inside` puts the marker in the same line box as
      // the item content, but only if the content isn't wrapped in a
      // block-level element. remark renders multi-line / blank-separated
      // items "loose" — `<li><p>…</p></li>` — and our `<p>` renderer is
      // block-level, so the marker ("1.") lands on one line and the
      // chip on the next. `li()` below unwraps that single-`<p>` child
      // so the marker, the pill, and trailing prose share one line.
      ul({ children }) {
        return <ul className="list-disc list-inside my-1 space-y-0.5">{children}</ul>;
      },
      ol({ children }) {
        return <ol className="list-decimal list-inside my-1 space-y-0.5">{children}</ol>;
      },
      li({ children }) {
        return <li>{unwrapLooseListParagraph(children)}</li>;
      },
      // Headings
      h1({ children }) {
        return <h1 className="text-base font-bold mt-2 mb-1">{children}</h1>;
      },
      h2({ children }) {
        return <h2 className="text-sm font-bold mt-2 mb-1">{children}</h2>;
      },
      h3({ children }) {
        return <h3 className="text-sm font-semibold mt-1.5 mb-0.5">{children}</h3>;
      },
      // Paragraphs — no extra margin so bubble stays compact. Routed
      // through the named `Paragraph` function so `<li>` can detect and
      // unwrap loose-list `<p>` children by element identity.
      p: Paragraph,
      // Blockquote
      blockquote({ children }) {
        return (
          <blockquote className="border-l-2 border-gray-300 pl-3 my-1 text-gray-600 italic">{children}</blockquote>
        );
      },
    }),
    [byNumber, emailAllowSet, draftAllowSet, attachmentAllowSet, accountId, onOpenEmail, onOpenAttachment],
  );

  return (
    <>
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} urlTransform={chatUrlTransform} components={components}>
        {processedContent}
      </ReactMarkdown>
      {confirmUrl && <ExternalLinkDialog url={confirmUrl} onClose={() => setConfirmUrl(null)} />}
    </>
  );
});
