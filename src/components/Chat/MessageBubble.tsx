import { memo, useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useOpenAttachment } from '@/hooks/useOpenAttachment';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { formatDuration, remainingSeconds } from '@/lib/researchTime';
import { budgetAffectsAnswer } from '@/lib/traceFlow';
import { useChatStore } from '@/stores/chatStore';
import { useEmailStore } from '@/stores/emailStore';
import { useLogStore } from '@/stores/logStore';
import type { ChatMessage, ChatPhase } from '@/types';
import { EmailRefPill } from './EmailRefPill';
import { MarkdownContent } from './MarkdownContent';
import { ReasoningSection, StatsFooter } from './ReasoningTrace';
import { answerCitesAnEmail, buildIdSearchQuery, collectReferencedEmailIds } from './referencedEmails';
import { SourcesList } from './SourcesList';
import { ToolApprovalCard } from './ToolApprovalCard';

interface MessageBubbleProps {
  message: ChatMessage;
  isStreaming: boolean;
  /** Coarse processing stage of the in-flight turn — only set for the message
   *  currently streaming. Drives the LM Studio-style status shown before any
   *  answer tokens arrive. */
  phase?: ChatPhase | null;
  accountId: string;
  onOpenEmail?: () => void;
  /** Show the emails this answer references in the email list, via this search query. */
  onShowEmailsInList?: (query: string) => void;
  /** The user marked this answer wrong and said why — run a corrective turn.
   *  Omitted where retrying makes no sense (an already-rejected answer, or a
   *  surface with no store wired). */
  onReject?: (reason: string) => void;
  /** Stable parent callback accepting `(messageId, reason)` so `MessageList`
   *  does not allocate a fresh closure per row on every streaming frame. */
  onRejectMessage?: (messageId: string, reason: string) => void;
  /** Already marked wrong: the control is replaced by a note, so the user
   *  cannot stack corrections on the same dead answer. */
  isRejected?: boolean;
  /** A turn is already in flight — the retry button stays visible but inert
   *  rather than queueing a second turn the store would drop anyway. */
  isSending?: boolean;
  /** Open Settings → AI, where the context window is set. Without it the
   *  context-budget note is shown with no button. */
  onOpenAiSettings?: () => void;
}

/** LM Studio-style "Processing…" status: a spinner plus a localized label for
 *  the stage the backend just entered (routing → retrieving → tools →
 *  generating). Shown in place of the bare typing dots once the backend tells
 *  us what it's doing, so a slow prompt-processing pass reads as progress
 *  rather than a hang. */
function ProcessingStatus({
  phase,
  accountId,
  onOpenEmail,
}: {
  phase: ChatPhase;
  accountId: string;
  onOpenEmail?: () => void;
}) {
  const { t } = useTranslation(['chat']);
  const research = useChatStore((s) => s.researchProgress);
  const startedAt = useChatStore((s) => s.researchStartedAt);
  const stopping = useChatStore((s) => s.turnCancelling);
  const cancelTurn = useChatStore((s) => s.cancelTurn);
  // Re-render every few seconds so the time left counts down between batches.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (phase !== 'researching') return;
    const id = setInterval(() => setNow(Date.now()), 5000);
    return () => clearInterval(id);
  }, [phase]);

  let label =
    phase === 'researching' && research
      ? t(`chat:processing.research.${research.stage}` as const, {
          read: research.emailsRead.toLocaleString(),
          total: research.emailsTotal.toLocaleString(),
          batch: research.batch,
          batches: research.batches,
        })
      : t(`chat:processing.${phase}` as const);
  if (phase === 'researching' && research?.stage === 'reading' && startedAt != null) {
    const left = remainingSeconds(research, startedAt, now);
    if (left != null) label += t('chat:processing.research.remaining', { time: formatDuration(left) });
  }
  const recent = phase === 'researching' ? (research?.recent ?? []) : [];
  const status = (
    <span className="inline-flex items-center gap-2 text-gray-500 flex-wrap">
      <svg className="w-3.5 h-3.5 animate-spin text-gray-400" viewBox="0 0 24 24" fill="none">
        <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
        <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4z" />
      </svg>
      <span>{label}</span>
      {/* Any running turn can be cancelled; a normal one keeps what it
          already showed. */}
      <button
        type="button"
        data-testid="turn-cancel"
        disabled={stopping}
        onClick={() => void cancelTurn()}
        className="rounded border border-gray-300 bg-white px-2 py-0.5 text-xs text-gray-700 hover:bg-gray-50 disabled:opacity-60"
      >
        {phase === 'researching'
          ? stopping
            ? t('chat:research.stopping')
            : t('chat:research.stop')
          : stopping
            ? t('chat:processing.cancelling')
            : t('chat:processing.cancel')}
      </button>
    </span>
  );
  if (recent.length === 0) return status;
  // The latest matches, newest last: a user who sees the run finding the
  // wrong mail can cancel it early instead of waiting for the report.
  return (
    <div className="space-y-1.5">
      {status}
      <div data-testid="research-recent" className="text-xs text-gray-600">
        <div className="mb-0.5 text-gray-500">
          {t('chat:research.matchesSoFar', { n: (research?.matches ?? recent.length).toLocaleString() })}
        </div>
        <ul className="space-y-0.5">
          {recent.map((m) => (
            <li key={m.emailId} className="min-w-0">
              <div className="flex min-w-0 items-baseline gap-1.5">
                <span className="shrink-0 tabular-nums text-gray-400">{m.date}</span>
                <EmailRefPill emailId={m.emailId} accountId={accountId} label={m.subject} onOpenEmail={onOpenEmail} />
                {m.emails > 1 && (
                  <span className="shrink-0 text-gray-400">{t('chat:research.threadEmails', { n: m.emails })}</span>
                )}
              </div>
              {m.finding && (
                <div data-testid="research-recent-finding" className="ml-1 line-clamp-2 text-gray-600">
                  {m.finding}
                </div>
              )}
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

/** Split assistant content into "thinking" (scratchpad inside <think>...</think>
 *  tags that reasoning models like Qwen3-thinking, DeepSeek-R1, QwQ, gpt-oss
 *  emit) and the remaining answer text.
 *
 *  Handles streaming: if the opening tag is present but the closing tag hasn't
 *  arrived yet, treat everything after <think> as in-progress thinking and
 *  return `thinkingComplete: false` so the UI can keep the section expanded
 *  while tokens are still arriving. Handles multiple consecutive blocks too,
 *  in case the model wraps several reasoning passes.
 */
function splitThinking(content: string): {
  thinking: string;
  answer: string;
  thinkingComplete: boolean;
} {
  const OPEN = '<think>';
  const CLOSE = '</think>';
  let answer = '';
  let thinking = '';
  let inProgress = false;
  let i = 0;
  while (i < content.length) {
    const open = content.indexOf(OPEN, i);
    if (open === -1) {
      answer += content.slice(i);
      break;
    }
    answer += content.slice(i, open);
    const close = content.indexOf(CLOSE, open + OPEN.length);
    if (close === -1) {
      // Streaming: closing tag hasn't arrived yet — treat the rest as live thinking.
      thinking += (thinking ? '\n' : '') + content.slice(open + OPEN.length);
      inProgress = true;
      break;
    }
    thinking += (thinking ? '\n' : '') + content.slice(open + OPEN.length, close);
    i = close + CLOSE.length;
  }
  return { thinking, answer, thinkingComplete: !inProgress };
}

/** Collapsible section that shows a reasoning model's <think>...</think> scratchpad.
 *  Auto-expanded while the closing tag hasn't streamed yet; collapsed by default
 *  once thinking finishes so it doesn't dominate the bubble.
 */
function ThinkingSection({ text, streaming }: { text: string; streaming: boolean }) {
  return (
    <details
      className="mb-2 rounded-lg border border-gray-200 bg-gray-50/70 text-xs"
      // `key` forces a re-mount when the streaming flag flips so the `open`
      // attribute is re-applied (browsers ignore changes to `open` on existing
      // <details> elements that the user has interacted with — re-mount is the
      // simplest way to keep the default state honest).
      open={streaming || undefined}
    >
      <summary className="cursor-pointer select-none px-2.5 py-1.5 text-gray-600 font-medium flex items-center gap-1.5 hover:text-gray-800">
        <svg
          className={`w-3.5 h-3.5 text-gray-400 ${streaming ? 'animate-pulse' : ''}`}
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
          strokeWidth={2}
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            d="M9.663 17h4.673M12 3v1m6.364 1.636l-.707.707M21 12h-1M4 12H3m3.343-5.657l-.707-.707m2.828 9.9a5 5 0 117.072 0l-.548.547A3.374 3.374 0 0014 18.469V19a2 2 0 11-4 0v-.531c0-.895-.356-1.754-.988-2.386l-.548-.547z"
          />
        </svg>
        <span>{streaming ? 'Thinking…' : 'Reasoning'}</span>
      </summary>
      <pre className="px-2.5 pb-2 pt-1 whitespace-pre-wrap font-sans text-[11px] leading-relaxed text-gray-600">
        {text}
      </pre>
    </details>
  );
}

/**
 * "This answer isn't right" → say why → retry.
 *
 * Two steps on purpose: a one-click thumbs-down tells the model nothing it can
 * act on, and the whole point of this control is to feed the retry something
 * specific ("esos correos son de septiembre"). Module scope, not nested in
 * `MessageBubble`, so typing in the textarea survives the parent re-rendering
 * on every stream token (see `src/CLAUDE.md` → Component Identity & Remounts).
 */
function WrongAnswerControl({ onReject, disabled }: { onReject: (reason: string) => void; disabled: boolean }) {
  const { t } = useTranslation(['chat', 'common']);
  const [open, setOpen] = useState(false);
  const [reason, setReason] = useState('');
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  // Focus on open rather than `autoFocus`: the attribute is an a11y hazard on a
  // control that can mount at any time (a screen reader loses its place), while
  // focusing the box the user just chose to open is exactly what they asked for.
  useEffect(() => {
    if (open) textareaRef.current?.focus();
  }, [open]);

  if (!open) {
    return (
      <button
        type="button"
        data-testid="chat-mark-wrong"
        onClick={() => setOpen(true)}
        className="mt-2 inline-flex items-center gap-1.5 rounded-lg px-2 py-1 text-xs text-gray-500 transition-colors hover:bg-gray-200 hover:text-gray-700"
      >
        <svg className="h-3 w-3" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            strokeWidth={2}
            d="M10 14H5.236a2 2 0 01-1.789-2.894l3.5-7A2 2 0 018.736 3h4.018a2 2 0 01.485.06l3.76.94m-7 10v5a2 2 0 002 2h.096c.5 0 .905-.405.905-.904 0-.715.211-1.413.608-2.008L17 13V4m-7 10h2m5-10h2a2 2 0 012 2v6a2 2 0 01-2 2h-2.5"
          />
        </svg>
        {t('chat:message.wrong')}
      </button>
    );
  }

  const submit = () => {
    const trimmed = reason.trim();
    if (!trimmed || disabled) return;
    onReject(trimmed);
    setOpen(false);
    setReason('');
  };

  return (
    <div className="mt-2 rounded-lg border border-gray-300 bg-white p-2">
      <label className="mb-1 block text-xs text-gray-600" htmlFor="chat-wrong-reason">
        {t('chat:message.wrongPrompt')}
      </label>
      <textarea
        id="chat-wrong-reason"
        data-testid="chat-wrong-reason"
        value={reason}
        onChange={(e) => setReason(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) submit();
        }}
        rows={2}
        ref={textareaRef}
        placeholder={t('chat:message.wrongPlaceholder')}
        className="w-full resize-y rounded border border-gray-300 px-2 py-1 text-xs text-gray-900 focus:border-primary-500 focus:outline-none"
      />
      <div className="mt-1.5 flex justify-end gap-2">
        <button
          type="button"
          onClick={() => {
            setOpen(false);
            setReason('');
          }}
          className="rounded px-2 py-1 text-xs text-gray-600 hover:bg-gray-100"
        >
          {t('common:actions.cancel')}
        </button>
        <button
          type="button"
          data-testid="chat-wrong-submit"
          onClick={submit}
          disabled={disabled || reason.trim().length === 0}
          className="rounded bg-primary-600 px-2.5 py-1 text-xs font-medium text-white transition-colors hover:bg-primary-700 disabled:opacity-50"
        >
          {t('chat:message.wrongSubmit')}
        </button>
      </div>
    </div>
  );
}

/** Compact cancel control shown while a turn is actively streaming text or
 *  thinking tokens (after `ProcessingStatus` has handed off to live output). */
function StreamingCancelButton() {
  const { t } = useTranslation(['chat']);
  const stopping = useChatStore((s) => s.turnCancelling);
  const cancelTurn = useChatStore((s) => s.cancelTurn);
  return (
    <div className="mt-2">
      <button
        type="button"
        data-testid="turn-cancel"
        disabled={stopping}
        onClick={() => void cancelTurn()}
        className="rounded border border-gray-300 bg-white px-2 py-0.5 text-xs text-gray-700 hover:bg-gray-50 disabled:opacity-60"
      >
        {stopping ? t('chat:processing.cancelling') : t('chat:processing.cancel')}
      </button>
    </div>
  );
}

export const MessageBubble = memo(function MessageBubble({
  message,
  isStreaming,
  phase,
  accountId,
  onOpenEmail,
  onShowEmailsInList,
  onReject,
  onRejectMessage,
  isRejected,
  isSending,
  onOpenAiSettings,
}: MessageBubbleProps) {
  const { t } = useTranslation(['chat']);
  const isUser = message.role === 'user';
  const addLog = useLogStore((s) => s.addLog);
  const { openAttachment, confirmDialog } = useOpenAttachment();
  const openAttachmentTab = useEmailStore((st) => st.openAttachmentTab);
  const referencedEmailIds = isUser ? [] : collectReferencedEmailIds(message);

  const handleReject = useCallback(
    (reason: string) => {
      if (onReject) {
        onReject(reason);
      } else if (onRejectMessage) {
        onRejectMessage(message.id, reason);
      }
    },
    [onReject, onRejectMessage, message.id],
  );
  const canReject = Boolean(onReject || onRejectMessage);

  // `meta/<id>` is an email's attachment: it opens in a viewer tab, as from
  // the email view, and the viewer fetches the bytes itself, so the file need
  // not be on disk. `attach/<id>` is a rule-matched download, already a file:
  // it opens with the default app. Each falls back to the other, since the
  // tool's choice of namespace can miss.
  const handleOpenAttachment = useCallback(
    async (ns: 'meta' | 'attach', id: string) => {
      const openInTab = async () => {
        const meta = await api.getEmailAttachmentMeta(accountId, id);
        const email = await api.getEmailById(accountId, meta.emailId);
        await openAttachmentTab(meta, email.senderEmail);
      };
      const openWithDefaultApp = () =>
        openAttachment((confirmed) => api.openAttachmentExternally(accountId, id, confirmed));
      const [first, second] = ns === 'meta' ? [openInTab, openWithDefaultApp] : [openWithDefaultApp, openInTab];
      try {
        try {
          await first();
        } catch {
          await second();
        }
      } catch (err) {
        addLog('error', 'chat', `Failed to open attachment: ${errorText(err)}`);
      }
    },
    [accountId, addLog, openAttachment, openAttachmentTab],
  );

  // Reasoning models emit their scratchpad inline as <think>...</think>. Split
  // it out so we can render the actual answer as markdown and the reasoning as
  // a collapsible section — but only if there's something inside the tags.
  const { thinking, answer, thinkingComplete } = isUser
    ? { thinking: '', answer: message.content, thinkingComplete: true }
    : splitThinking(message.content);
  const trimmedThinking = thinking.trim();
  const hasThinking = trimmedThinking.length > 0;
  const hasAnswer = answer.trim().length > 0;
  // Show typing dots while nothing visible has arrived yet (covers the case
  // where the model has only emitted "<think>" so far with no body).
  const showTypingDots = !isUser && isStreaming && !hasAnswer && !hasThinking;

  return (
    <div className={`flex ${isUser ? 'justify-end' : 'justify-start'} my-2`}>
      {confirmDialog}
      <div
        className={`max-w-[80%] rounded-2xl px-4 py-3 text-sm leading-relaxed break-words ${
          isUser ? 'bg-primary-600 text-white whitespace-pre-wrap' : 'bg-gray-100 text-gray-900 border border-gray-200'
        }`}
      >
        {isUser ? (
          message.content
        ) : (
          <>
            {showTypingDots &&
              (phase ? (
                <ProcessingStatus phase={phase} accountId={accountId} onOpenEmail={onOpenEmail} />
              ) : (
                <span className="inline-flex items-center gap-1 text-gray-500">
                  <span className="w-1.5 h-1.5 bg-gray-400 rounded-full animate-bounce" />
                  <span className="w-1.5 h-1.5 bg-gray-400 rounded-full animate-bounce [animation-delay:150ms]" />
                  <span className="w-1.5 h-1.5 bg-gray-400 rounded-full animate-bounce [animation-delay:300ms]" />
                </span>
              ))}
            {hasThinking && <ThinkingSection text={trimmedThinking} streaming={!thinkingComplete && isStreaming} />}
            {hasAnswer && (
              <MarkdownContent
                content={answer}
                sources={message.sources}
                accountId={accountId}
                onOpenEmail={onOpenEmail}
                onOpenAttachment={handleOpenAttachment}
                emailRefAllowlist={message.referencedEmailIds}
                draftRefAllowlist={message.referencedDraftIds}
                attachmentRefAllowlist={message.trace?.referencedAttachmentIds}
              />
            )}
            {!isStreaming && hasAnswer && message.sources.length > 0 && !answerCitesAnEmail(message) && (
              <div data-testid="chat-uncited-sources" className="mt-1.5 flex flex-wrap gap-y-1">
                {[...message.sources]
                  .sort((a, b) => a.citationNumber - b.citationNumber)
                  .map((source) => (
                    <EmailRefPill
                      key={source.emailId}
                      emailId={source.emailId}
                      accountId={accountId}
                      label={source.subject}
                      onOpenEmail={onOpenEmail}
                    />
                  ))}
              </div>
            )}
            {isStreaming && hasAnswer && (
              <span className="inline-block w-1.5 h-4 ml-0.5 bg-gray-500 align-middle animate-pulse" />
            )}
            {isStreaming && !(showTypingDots && phase) && <StreamingCancelButton />}
            {!isStreaming && <StatsFooter message={message} />}
            {!isStreaming && <SourcesList sources={message.sources} accountId={accountId} onOpenEmail={onOpenEmail} />}
            {!isStreaming && onShowEmailsInList && referencedEmailIds.length > 0 && (
              <button
                type="button"
                data-testid="chat-show-in-list"
                onClick={() => onShowEmailsInList(buildIdSearchQuery(referencedEmailIds))}
                className="mt-2 inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-primary-600 text-xs font-medium text-white hover:bg-primary-700 transition-colors"
              >
                <svg className="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 6h16M4 12h16M4 18h10" />
                </svg>
                {t('chat:sources.showInList', { count: referencedEmailIds.length })}
              </button>
            )}
            {!isStreaming && budgetAffectsAnswer(message.trace?.budget) && (
              <div
                data-testid="chat-budget-notice"
                data-variant={message.trace?.budget?.fits === false ? 'overflow' : 'cut'}
                className="mt-2 flex items-start gap-2 rounded-md border border-amber-200 bg-amber-50 px-2 py-1 text-xs text-amber-900"
              >
                <span>
                  {message.trace?.budget?.fits === false
                    ? t('chat:message.budgetOverflow')
                    : t('chat:message.budgetNotice')}
                </span>
                {onOpenAiSettings && (
                  <button
                    type="button"
                    data-testid="chat-budget-settings"
                    onClick={onOpenAiSettings}
                    className="ml-auto flex-shrink-0 rounded border border-amber-300 px-1.5 py-0.5 font-medium hover:bg-amber-100"
                  >
                    {t('chat:message.budgetSettings')}
                  </button>
                )}
              </div>
            )}
            {!isStreaming && message.trace?.answerTruncated && (
              <div
                data-testid="chat-truncated-notice"
                className="mt-2 rounded-md border border-amber-200 bg-amber-50 px-2 py-1 text-xs text-amber-900"
              >
                {t('chat:message.answerTruncated')}
              </div>
            )}
            {!isStreaming && message.trace && <ReasoningSection trace={message.trace} />}
            {!isStreaming && hasAnswer && canReject && !isRejected && (
              <WrongAnswerControl onReject={handleReject} disabled={Boolean(isSending)} />
            )}
            {isRejected && (
              <div data-testid="chat-rejected-note" className="mt-2 text-xs italic text-amber-700">
                {t('chat:message.rejected')}
              </div>
            )}
          </>
        )}
        <ToolApprovalCard messageId={message.id} />
      </div>
    </div>
  );
});
