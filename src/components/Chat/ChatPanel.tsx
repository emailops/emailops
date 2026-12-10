import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useShallow } from 'zustand/react/shallow';
import { Select } from '@/components/shared/Select';
import { prewarmChat } from '@/lib/api';
import {
  type ChatContext,
  chatContextKey,
  chatTurnContext,
  isConversationThreadBound,
  planChatContextOffer,
} from '@/lib/chatContext';
import { draftForTurn, planDraftOffer } from '@/lib/chatDraft';
import { errorText } from '@/lib/errors';
import { useChatModelBlocking } from '@/stores/chatModelStatusStore';
import { useChatStore } from '@/stores/chatStore';
import { useDraftContextStore } from '@/stores/draftContextStore';
import { useLogStore } from '@/stores/logStore';
import { useChatViewContext } from '@/stores/viewContextStore';
import { AiNotReadyNotice } from './AiNotReadyNotice';
import { ChatAccountPicker } from './ChatAccountPicker';
import { ChatInput } from './ChatInput';
import { ChatStarters } from './ChatStarters';
import { DraftContextChip } from './DraftContextChip';
import { MessageList } from './MessageList';
import { OtherAccountContextNotice } from './OtherAccountContextNotice';
import { pickerConversations } from './recentConversations';
import { ThreadContextChip } from './ThreadContextChip';

interface ChatPanelProps {
  accountId: string | null;
  /** Retarget which account the chat searches. */
  onAccountChange: (accountId: string) => void;
  /** Thread the main view currently shows, or null. */
  context: ChatContext | null;
  onClose: () => void;
  /** Switch to the roomy full-page chat view (same conversation). */
  onExpand: () => void;
  /** A citation was clicked — the parent navigates the main view to it. */
  onNavigateToInbox?: () => void;
  /** Show the emails an answer references in the email list, via this search query. */
  onShowEmailsInList?: (query: string) => void;
  /** Open Settings → AI (offered by the context-budget note under an answer). */
  onOpenAiSettings?: () => void;
}

/**
 * Right-docked chat panel: the same conversation as the full-page view (both
 * read `chatStore`), in a narrow column beside the mail content, with the open
 * thread offered as ambient context.
 */
export function ChatPanel({
  accountId,
  onAccountChange,
  context,
  onClose,
  onExpand,
  onNavigateToInbox,
  onShowEmailsInList,
  onOpenAiSettings,
}: ChatPanelProps) {
  const { t } = useTranslation(['chat', 'common']);
  // The chat model is still downloading or missing: nothing can be sent yet.
  const modelBlocking = useChatModelBlocking();
  const {
    conversations,
    activeConversationId,
    currentAccountId,
    resetCount,
    messages,
    streamingMessageId,
    streamingPhase,
    isSending,
    isLoadingMessages,
    error,
    selectAccount,
    createConversation,
    selectConversation,
    sendMessage,
    retryWithCorrection,
    rejectedMessageIds,
    loadCategoriesPref,
    categoriesLoaded,
    inputPrefill,
    prefillInput,
    researchMode,
  } = useChatStore(
    useShallow((s) => ({
      conversations: s.conversations,
      activeConversationId: s.activeConversationId,
      currentAccountId: s.currentAccountId,
      resetCount: s.resetCount,
      messages: s.messages,
      streamingMessageId: s.streamingMessageId,
      streamingPhase: s.streamingPhase,
      isSending: s.isSending,
      isLoadingMessages: s.isLoadingMessages,
      error: s.error,
      selectAccount: s.selectAccount,
      createConversation: s.createConversation,
      selectConversation: s.selectConversation,
      sendMessage: s.sendMessage,
      retryWithCorrection: s.retryWithCorrection,
      rejectedMessageIds: s.rejectedMessageIds,
      loadCategoriesPref: s.loadCategoriesPref,
      categoriesLoaded: s.categoriesLoaded,
      inputPrefill: s.inputPrefill,
      prefillInput: s.prefillInput,
      researchMode: s.researchMode,
    })),
  );
  const addLog = useLogStore((s) => s.addLog);
  // What the user has on screen, sent with each turn so "esto" / "aquí"
  // resolve and an open form can be edited from here.
  const viewContext = useChatViewContext();

  // Whether the offered context is armed. Keyed by thread so moving to another
  // thread re-arms it — a dismissal applies to the thread it was made on, not
  // to every thread the user visits afterwards.
  const [dismissedContextKey, setDismissedContextKey] = useState<string | null>(null);
  const [inputFocusNonce, setInputFocusNonce] = useState<number | undefined>(undefined);
  const contextKey = chatContextKey(context);
  // A conversation seeded via "Chat about this thread" already owns its
  // grounding — the backend ignores ambient context for it, so don't offer any.
  // Only a thread from the account chat is scoped to may be grounded on — in
  // "All accounts" the list shows every account, and grounding a turn in a
  // mailbox the following turns cannot search is incoherent. A thread from
  // another account is surfaced as such rather than dropped silently.
  const contextOffer = planChatContextOffer(context, accountId, isConversationThreadBound(messages));
  const offeredContext = contextOffer.kind === 'offered' ? contextOffer.context : null;
  const contextActive = offeredContext !== null && dismissedContextKey !== contextKey;
  // The thread binding for this turn. Hoisted so the retry path sends the same
  // grounding the rejected answer was produced with — retrying a thread-bound
  // answer against the whole mailbox would "fix" it by changing the question.
  const turnContext = chatTurnContext(offeredContext, contextActive);

  // The draft on screen (a compose tab or an inline reply), offered as
  // read-only context. Switched off per composer; a new composer offers it again.
  const draftHandle = useDraftContextStore((s) => s.active);
  const draftSubject = useDraftContextStore((s) => s.subject);
  const draftHasText = useDraftContextStore((s) => s.hasUserText);
  const [disabledDrafts, setDisabledDrafts] = useState<ReadonlySet<string>>(() => new Set());
  const draftOffer = planDraftOffer({
    kind: draftHandle?.kind ?? null,
    hasUserText: draftHasText,
    disabled: draftHandle !== null && disabledDrafts.has(draftHandle.instanceId),
    sameAccount: draftHandle !== null && (accountId === null || draftHandle.accountId() === accountId),
  });
  // An active reply draft brings its own thread: the open one is not sent apart.
  const threadGrounding = draftOffer.carriesThread ? null : turnContext;
  // Read when the turn is sent, so it has what the user typed last. A composer
  // open with its chip off still counts: the backend then refuses to write a
  // draft that would replace it.
  const draftTurn = () => ({
    draft:
      draftHandle && draftOffer.active
        ? draftForTurn({
            snapshot: draftHandle.snapshot(),
            accountId: draftHandle.accountId(),
            chatAccountId: accountId,
            disabled: false,
            research: researchMode,
          })
        : null,
    composerOpen: draftHandle !== null,
  });
  const toggleDraft = (instanceId: string, on: boolean) =>
    setDisabledDrafts((prev) => {
      const next = new Set(prev);
      if (on) next.delete(instanceId);
      else next.add(instanceId);
      return next;
    });

  useEffect(() => {
    if (!categoriesLoaded) void loadCategoriesPref();
  }, [categoriesLoaded, loadCategoriesPref]);

  // Mirror ChatView's account plumbing: (re)load the conversation list and seed
  // the local model's prompt-prefix cache. Both surfaces share one store, so
  // whichever mounts first does the work and the other reuses it.
  useEffect(() => {
    // `selectAccount` owns the conversation swap: it remembers where we were
    // and restores the conversation last open for this account this session,
    // falling back to a fresh chat. It also re-runs when `currentAccountId`
    // goes null — the chat was reset for an account switch — so the list
    // reloads even if `accountId` (the first enabled account in "All
    // accounts") did not change.
    if (!accountId || currentAccountId === accountId) return;
    void selectAccount(accountId);
    // `resetCount` re-runs this after a reset that left `currentAccountId` as
    // rendered: one in the commit that mounted this surface, at startup.
  }, [accountId, selectAccount, currentAccountId, resetCount]);

  useEffect(() => {
    if (!accountId) return;
    prewarmChat(accountId).catch(() => {});
  }, [accountId]);

  const handleCreate = async () => {
    if (!accountId) return;
    try {
      await createConversation(accountId);
    } catch (e) {
      addLog('error', 'ai', `Failed to create conversation: ${errorText(e)}`);
    }
  };

  // `threadId`: a starter about one thread of this account grounds the turn in
  // it, as the context chip does.
  const handleSend = async (content: string, threadId?: string) => {
    // A first message creates its conversation inside the store, after the
    // user's text is already on screen (`chatStore.dispatchTurn`).
    if (!accountId) return;
    addLog('info', 'ai', `Sent: ${content.slice(0, 60)}${content.length > 60 ? '…' : ''}`);
    // Only pass the thread when the chip is armed — a dismissed chip must
    // behave exactly like having nothing open (normal retrieval).
    // The thread's OWN account travels with it — in unified mode it differs
    // from the chat's account, and grounding looked the thread up under the
    // chat's account and found nothing.
    const grounding = threadId ? { threadId, accountId } : threadGrounding;
    const { draft, composerOpen } = draftTurn();
    await sendMessage(
      content,
      grounding?.threadId ?? null,
      grounding?.accountId ?? null,
      viewContext,
      accountId,
      grounding?.attachmentId ?? null,
      draft,
      composerOpen,
    );
  };

  const header = (
    <div className="flex items-center gap-1 border-b border-gray-200 bg-white px-2 py-1.5">
      <ChatAccountPicker accountId={accountId} onChange={onAccountChange} compact />
      <Select
        value={activeConversationId ?? ''}
        options={[
          { value: '', label: t('chat:conversations.newChat') },
          ...pickerConversations(conversations, activeConversationId).map((c) => ({ value: c.id, label: c.title })),
        ]}
        onChange={(id) => void selectConversation(id || null)}
        ariaLabel={t('chat:panel.conversationPicker')}
        title={t('chat:panel.conversationPicker')}
        size="xs"
        align="right"
        className="min-w-0 flex-1 font-medium"
      />
      <button
        type="button"
        onClick={() => void handleCreate()}
        title={t('chat:newConversation')}
        aria-label={t('chat:newConversation')}
        className="rounded p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-600"
      >
        <svg className="h-3.5 w-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={2}>
          <path d="M8 3v10M3 8h10" strokeLinecap="round" />
        </svg>
      </button>
      <button
        type="button"
        onClick={onExpand}
        title={t('chat:panel.expand')}
        aria-label={t('chat:panel.expand')}
        className="rounded p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-600"
      >
        <svg className="h-3.5 w-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.5}>
          <path d="M6 2H2v4M10 14h4v-4" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M2 2l5 5M14 14l-5-5" strokeLinecap="round" />
        </svg>
      </button>
      <button
        type="button"
        onClick={onClose}
        title={t('chat:panel.close')}
        aria-label={t('chat:panel.close')}
        className="rounded p-1 text-gray-400 hover:bg-gray-100 hover:text-gray-600"
      >
        <svg className="h-3.5 w-3.5" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={2}>
          <path d="M4 4l8 8M12 4l-8 8" strokeLinecap="round" />
        </svg>
      </button>
    </div>
  );

  if (!accountId) {
    return (
      <div className="flex h-full flex-col bg-white">
        {header}
        <div className="flex flex-1 items-center justify-center px-4 text-center text-xs text-gray-500">
          {t('chat:noAccount')}
        </div>
      </div>
    );
  }

  const showEmpty = !activeConversationId || (!isLoadingMessages && messages.length === 0);

  return (
    <div className="flex h-full flex-col bg-white">
      {header}

      <div className="flex flex-1 flex-col overflow-hidden">
        {showEmpty ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 overflow-y-auto px-4 py-4">
            <p className="text-center text-sm leading-relaxed text-gray-500">{t('chat:panel.emptyHint')}</p>
            <ChatStarters
              accountId={accountId}
              openContext={threadGrounding ? (threadGrounding.attachmentId ? 'document' : 'thread') : undefined}
              compact
              disabled={isSending || streamingMessageId !== null || modelBlocking}
              onSend={(prompt, threadId) => void handleSend(prompt, threadId)}
              onPrefill={prefillInput}
              onSomethingElse={() => setInputFocusNonce((n) => (n ?? 0) + 1)}
            />
          </div>
        ) : isLoadingMessages ? (
          <div className="flex flex-1 items-center justify-center text-xs text-gray-500">
            {t('common:state.loading')}
          </div>
        ) : (
          <MessageList
            messages={messages}
            streamingMessageId={streamingMessageId}
            streamingPhase={streamingPhase}
            accountId={accountId}
            onOpenEmail={onNavigateToInbox}
            onShowEmailsInList={onShowEmailsInList}
            onRejectMessage={(messageId, reason) => {
              const { draft, composerOpen } = draftTurn();
              void retryWithCorrection(
                messageId,
                reason,
                threadGrounding?.threadId ?? null,
                threadGrounding?.accountId ?? null,
                viewContext,
                threadGrounding?.attachmentId ?? null,
                draft,
                composerOpen,
              );
            }}
            rejectedMessageIds={rejectedMessageIds}
            isSending={isSending}
            onOpenAiSettings={onOpenAiSettings}
          />
        )}
        {error && <div className="border-t border-red-200 bg-red-50 px-3 py-2 text-xs text-red-600">{error}</div>}
      </div>

      <AiNotReadyNotice />
      <ChatInput
        compact
        onSend={handleSend}
        onClear={handleCreate}
        prefillText={inputPrefill?.text}
        prefillNonce={inputPrefill?.nonce}
        focusNonce={inputFocusNonce}
        disabled={isSending || streamingMessageId !== null || modelBlocking}
        placeholder={streamingMessageId ? t('chat:input.waitingReply') : t('chat:input.placeholderEmails')}
        contextSlot={
          draftOffer.shown || contextOffer.kind !== 'none' ? (
            <>
              {draftHandle && draftOffer.shown && (
                <DraftContextChip
                  subject={draftSubject}
                  scope={draftOffer.scope}
                  active={draftOffer.active}
                  research={researchMode}
                  onToggle={(on) => toggleDraft(draftHandle.instanceId, on)}
                />
              )}
              {draftOffer.carriesThread ? null : contextOffer.kind === 'offered' ? (
                <ThreadContextChip
                  context={contextOffer.context}
                  active={contextActive}
                  onToggle={(next) => setDismissedContextKey(next ? null : contextKey)}
                />
              ) : contextOffer.kind === 'otherAccount' ? (
                <OtherAccountContextNotice context={contextOffer.context} onSwitchAccount={onAccountChange} />
              ) : null}
            </>
          ) : undefined
        }
      />
    </div>
  );
}
