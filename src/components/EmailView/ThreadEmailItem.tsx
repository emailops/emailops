import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useFormatters } from '@/hooks/useFormatters';
import * as api from '@/lib/api';
import { senderName } from '@/lib/emailFormatting';
import { useAiStore } from '@/stores/aiStore';
import { useTranslationEnabledStore } from '@/stores/featureToggleStore';
import { useTranslationStore } from '@/stores/translationStore';
import type { Email, EmailAttachmentMeta } from '@/types';
import { AiMarkupBanner } from './AiMarkupBanner';
import { CalendarInviteCard } from './CalendarInviteCard';
import { canDeleteMessage } from './composerSession';
import { EmailAttachments } from './EmailAttachments';
import { EmailBody } from './EmailBody';
import { JunkBanner } from './JunkBanner';
import { type MessageAction, MessageActionsMenu } from './MessageActionsMenu';
import { SenderBanner, UnsubscribeButton } from './SenderControls';
import { TranslatedEmailBody, TranslationControls } from './TranslationControls';

export interface ThreadEmailItemProps {
  email: Email;
  isExpanded: boolean;
  /** Open, its header not a collapse toggle: the latest message, or every
   *  message in the own-first view. */
  pinnedOpen: boolean;
  /** Whether the conversation has more than one message. */
  inThread?: boolean;
  isFocused?: boolean;
  isSearchMatch?: boolean;
  highlightQuery: string | null;
  /** Occurrence index inside this email's body that is the active search
   *  match; null when the active match lives in another email. */
  searchActiveMatchIndex?: number | null;
  /** Reports how many highlight occurrences this email's body contains. */
  onSearchMatches?: (emailId: string, count: number) => void;
  onToggle: () => void;
  onOpenAttachment: (meta: EmailAttachmentMeta) => void;
  /** Reply, Reply all, Forward or Delete this message (its own buttons). */
  onMessageAction: (email: Email, action: MessageAction) => void;
}

export function ThreadEmailItem({
  email,
  isExpanded,
  pinnedOpen,
  inThread = false,
  isFocused,
  isSearchMatch,
  highlightQuery,
  searchActiveMatchIndex,
  onSearchMatches,
  onToggle,
  onOpenAttachment,
  onMessageAction,
}: ThreadEmailItemProps) {
  const { t } = useTranslation(['common', 'inbox', 'compose']);
  const fmt = useFormatters();
  const itemRef = useRef<HTMLDivElement>(null);
  // Body is fetched lazily on expand. The store pre-loads the body for the selected
  // email so it is available immediately; collapsed older emails fetch on demand.
  const [body, setBody] = useState<string | null>(email.body || null);

  useEffect(() => {
    if (!isExpanded || body !== null) return;
    api
      .getEmailBody(email.accountId, email.id)
      .then(setBody)
      .catch(() => setBody(''));
  }, [isExpanded, email.accountId, email.id, body]);

  // Lazy AI language detection: fire once per email when it is expanded with
  // a body present (the store + backend both dedupe, so re-renders are free).
  const { enabled: aiEnabled } = useAiStore();
  const { enabled: translationEnabled } = useTranslationEnabledStore();
  useEffect(() => {
    if (!isExpanded || !body) return;
    if (!aiEnabled || !translationEnabled) return;
    void useTranslationStore.getState().detect(email.accountId, email.id);
  }, [isExpanded, body, aiEnabled, translationEnabled, email.id]);

  const translation = useTranslationStore((s) => s.translations[email.id]);
  const showTranslated = useTranslationStore((s) => !!s.showTranslated[email.id]);

  useEffect(() => {
    if ((isFocused || isSearchMatch) && itemRef.current) {
      itemRef.current.scrollIntoView({ behavior: 'smooth', block: 'start' });
    }
  }, [isFocused, isSearchMatch]);

  const handleMatchesReported = useCallback(
    (count: number) => {
      onSearchMatches?.(email.id, count);
    },
    [onSearchMatches, email.id],
  );

  const formattedDate = fmt.dateTime(email.timestamp);
  const shortDate = fmt.date(email.timestamp, { month: 'short', day: 'numeric' });
  const named = { sender: senderName(email), date: formattedDate };

  if (!isExpanded) {
    return (
      <div
        ref={itemRef}
        className="border-b border-gray-100 hover:bg-gray-50 cursor-pointer transition-colors"
        onClick={onToggle}
      >
        <div className="px-6 py-3 flex items-center gap-3">
          <div className="flex-shrink-0 w-8 h-8 bg-gray-200 rounded-full flex items-center justify-center">
            <span className="text-sm font-medium text-gray-600">{senderName(email).charAt(0).toUpperCase()}</span>
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2">
              <span className="font-medium text-sm text-gray-900 truncate">{senderName(email)}</span>
              <span className="text-xs text-gray-400">{shortDate}</span>
            </div>
            <p className="text-sm text-gray-500 truncate">{email.snippet || t('inbox:emailView.noPreview')}</p>
          </div>
          <svg className="w-5 h-5 text-gray-400 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M19 9l-7 7-7-7" />
          </svg>
        </div>
      </div>
    );
  }

  return (
    <div ref={itemRef} className={`@container border-b border-gray-200 ${pinnedOpen ? '' : 'bg-gray-50/50'}`}>
      <div
        className={`px-6 py-4 ${!pinnedOpen ? 'cursor-pointer hover:bg-gray-100/50' : ''}`}
        onClick={!pinnedOpen ? onToggle : undefined}
      >
        <div className="flex items-start gap-3">
          <div className="flex min-w-0 flex-1 items-start gap-3">
            <div className="flex-shrink-0 w-10 h-10 bg-primary-100 rounded-full flex items-center justify-center">
              <span className="text-sm font-medium text-primary-700">{senderName(email).charAt(0).toUpperCase()}</span>
            </div>
            <div className="min-w-0">
              <div className="flex items-center gap-2 min-w-0">
                <span className="font-medium text-gray-900 truncate">{senderName(email)}</span>
                <span className="text-gray-400 text-sm truncate">&lt;{email.senderEmail}&gt;</span>
                {!email.isSent && (
                  <UnsubscribeButton accountId={email.accountId} emailId={email.id} senderName={senderName(email)} />
                )}
              </div>
              <div className="text-xs text-gray-500 mt-0.5">{formattedDate}</div>
              {email.recipients.length > 0 && (
                <div className="text-xs text-gray-400 mt-1">
                  {t('inbox:emailView.toLine', { recipients: email.recipients.join(', ') })}
                </div>
              )}
              {email.cc.length > 0 && (
                <div className="text-xs text-gray-400 mt-0.5">
                  {t('inbox:emailView.ccLine', { recipients: email.cc.join(', ') })}
                </div>
              )}
            </div>
          </div>
          <div className="flex flex-shrink-0 items-center gap-1">
            <button
              type="button"
              data-testid={`thread-message-reply-${email.id}`}
              aria-label={t('inbox:messageActions.replyAria', named)}
              title={t('inbox:messageActions.replyAria', named)}
              onClick={(e) => {
                e.stopPropagation();
                onMessageAction(email, 'reply');
              }}
              className="flex items-center gap-1 rounded px-2 py-1 text-sm text-gray-600 hover:bg-gray-100 hover:text-gray-900 transition-colors"
            >
              <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  strokeWidth={2}
                  d="M3 10h10a8 8 0 018 8v2M3 10l6 6m-6-6l6-6"
                />
              </svg>
              {/* Icon only in a narrow pane (under 24rem). */}
              <span className="hidden @sm:inline">{t('compose:reply')}</span>
            </button>
            <MessageActionsMenu
              emailId={email.id}
              canDelete={canDeleteMessage(email)}
              label={t('inbox:messageActions.moreAria', named)}
              onAction={(action) => onMessageAction(email, action)}
            />
            {!pinnedOpen && (
              <svg
                className="w-5 h-5 text-gray-400 flex-shrink-0"
                fill="none"
                stroke="currentColor"
                viewBox="0 0 24 24"
              >
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M5 15l7-7 7 7" />
              </svg>
            )}
          </div>
        </div>
      </div>

      <div className="px-6 pb-6">
        <CalendarInviteCard email={email} />
        {body === null ? (
          <div className="flex items-center gap-2 py-4 text-sm text-gray-400">
            <div className="animate-spin rounded-full h-4 w-4 border-b-2 border-gray-300" />
            {t('common:state.loading')}
          </div>
        ) : (
          <>
            {/* Above everything else in the message: a warning about what the
                message IS has to be read before the message itself. */}
            <JunkBanner
              emailId={email.id}
              accountId={email.accountId}
              threadId={email.threadId}
              mailbox={email.mailbox}
            />
            {!email.isSent && <AiMarkupBanner accountId={email.accountId} emailId={email.id} />}
            {!email.isSent && <SenderBanner accountId={email.accountId} emailId={email.id} />}
            {translationEnabled && aiEnabled && <TranslationControls accountId={email.accountId} emailId={email.id} />}
            {showTranslated && translation ? (
              <TranslatedEmailBody
                text={translation.text}
                targetLanguage={translation.targetLanguage}
                truncated={translation.truncated}
              />
            ) : (
              <EmailBody
                html={body}
                highlightQuery={highlightQuery}
                activeMatchIndex={searchActiveMatchIndex ?? null}
                onMatchesReported={onSearchMatches ? handleMatchesReported : undefined}
                accountId={email.accountId}
                senderEmail={email.senderEmail}
                collapseQuoted={inThread}
                inThread={inThread}
              />
            )}
          </>
        )}
        <EmailAttachments emailId={email.id} accountId={email.accountId} onOpenAttachment={onOpenAttachment} />
      </div>
    </div>
  );
}
