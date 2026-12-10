import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useShallow } from 'zustand/react/shallow';
import { prewarmChat } from '@/lib/api';
import { errorText } from '@/lib/errors';
import { useChatModelBlocking } from '@/stores/chatModelStatusStore';
import { useChatStore } from '@/stores/chatStore';
import { useLogStore } from '@/stores/logStore';
import { useChatViewContext } from '@/stores/viewContextStore';
import { AiNotReadyNotice } from './AiNotReadyNotice';
import { ChatAccountPicker } from './ChatAccountPicker';
import { ChatInput } from './ChatInput';
import { ChatStarters } from './ChatStarters';
import { ConversationList } from './ConversationList';
import { MessageList } from './MessageList';

interface ChatViewProps {
  accountId: string | null;
  /** Retarget which account the chat searches. */
  onAccountChange: (accountId: string) => void;
  /** Called when a citation opens an email — lets the parent switch to the inbox view. */
  onNavigateToInbox?: () => void;
  /** Show the emails an answer references in the email list, via this search query. */
  onShowEmailsInList?: (query: string) => void;
  /** Open Settings → AI (offered by the context-budget note under an answer). */
  onOpenAiSettings?: () => void;
}

export function ChatView({
  accountId,
  onAccountChange,
  onNavigateToInbox,
  onShowEmailsInList,
  onOpenAiSettings,
}: ChatViewProps) {
  const { t } = useTranslation(['chat', 'common']);
  // The chat model is still downloading or missing: nothing can be sent yet.
  const modelBlocking = useChatModelBlocking();
  // Chat conversations are hard-scoped to one account. In unified
  const {
    conversations,
    activeConversationId,
    currentAccountId,
    resetCount,
    messages,
    streamingMessageId,
    streamingPhase,
    isSending,
    isLoadingConversations,
    isLoadingMessages,
    error,
    selectAccount,
    createConversation,
    selectConversation,
    renameConversation,
    deleteConversation,
    sendMessage,
    retryWithCorrection,
    rejectedMessageIds,
    loadCategoriesPref,
    categoriesLoaded,
    selectedCategories,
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
      isLoadingConversations: s.isLoadingConversations,
      isLoadingMessages: s.isLoadingMessages,
      error: s.error,
      selectAccount: s.selectAccount,
      createConversation: s.createConversation,
      selectConversation: s.selectConversation,
      renameConversation: s.renameConversation,
      deleteConversation: s.deleteConversation,
      sendMessage: s.sendMessage,
      retryWithCorrection: s.retryWithCorrection,
      rejectedMessageIds: s.rejectedMessageIds,
      loadCategoriesPref: s.loadCategoriesPref,
      categoriesLoaded: s.categoriesLoaded,
      selectedCategories: s.selectedCategories,
    })),
  );
  const addLog = useLogStore((s) => s.addLog);
  // What the user has on screen, sent with each turn so "esto" / "aquí"
  // resolve and an open form can be edited from here.
  const viewContext = useChatViewContext();
  // Prefill plumbing for starters that ask the user to finish the sentence
  // (e.g. "Write a draft for …") instead of auto-sending. The nonce lets us
  // re-apply the same text after another click — useState skips re-renders
  // when the literal value is unchanged.
  const [inputPrefillText, setInputPrefillText] = useState<string | undefined>(undefined);
  const [inputPrefillNonce, setInputPrefillNonce] = useState(0);
  const [inputFocusNonce, setInputFocusNonce] = useState<number | undefined>(undefined);

  // Load the persisted category filter once, so the dropdown reflects the
  // user's last choice immediately on mount.
  useEffect(() => {
    if (!categoriesLoaded) void loadCategoriesPref();
  }, [categoriesLoaded, loadCategoriesPref]);

  // Load conversations whenever the active account changes. Track the previous
  // accountId so that re-mounting the view (e.g. when navigating from inbox
  // back to chat, or via "Chat about this thread") does NOT wipe the currently
  // active conversation — only an actual account switch should clear it.
  // App.tsx already resets the entire chat store on account switch, so this
  // effect just needs to (re)load the conversation list for the current
  // account.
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
    // Seed the local model's prompt-prefix cache for this account so the
    // first turn skips most of its prefill (also re-seeds after the 30-min
    // idle eviction). Fire-and-forget: a failure just means a cold prefill.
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

  // `threadId`: a starter about one thread of this account grounds the turn in it.
  const handleSend = async (content: string, threadId?: string) => {
    // A first message creates its conversation inside the store, after the
    // user's text is already on screen (`chatStore.dispatchTurn`).
    if (!accountId) return;
    addLog('info', 'ai', `Sent: ${content.slice(0, 60)}${content.length > 60 ? '…' : ''}`);
    await sendMessage(content, threadId ?? null, threadId ? accountId : null, viewContext, accountId);
  };

  if (!accountId) {
    return (
      <div className="flex-1 flex items-center justify-center bg-white text-gray-500 text-sm">
        {t('chat:noAccount')}
      </div>
    );
  }

  // Show the intro + starters whenever the main pane is otherwise empty —
  // either no conversation is selected yet, or the selected conversation has no
  // messages. That way a user who created a fresh "New chat" still gets the
  // same one-click requests as the first-ever visit.
  const showIntro = !activeConversationId || (!isLoadingMessages && messages.length === 0);

  return (
    <div className="flex flex-1 overflow-hidden bg-white">
      <ConversationList
        conversations={conversations}
        activeId={activeConversationId}
        isLoading={isLoadingConversations}
        onSelect={(id) => void selectConversation(id)}
        onCreate={() => void handleCreate()}
        onRename={(id, title) => void renameConversation(id, title)}
        onDelete={(id) => void deleteConversation(id)}
      />

      <div className="flex-1 flex flex-col overflow-hidden">
        {/* Unified ("All accounts") mode: conversations are hard-scoped to one
            account — surface that scope persistently, in intro AND while a
            conversation is open. The tooltip carries the full explanation. */}
        {/* Not gated on unified mode: chat answers from ONE account whatever
            the mail view is doing, so which account that is matters just as
            much when the sidebar is on a single account. The picker hides
            itself when there is only one to choose from. */}
        <ChatAccountPicker accountId={accountId} onChange={onAccountChange} />
        {showIntro ? (
          <>
            <div className="flex-1 flex flex-col items-center justify-center text-center px-6 gap-5">
              <div>
                <h2 className="text-lg font-medium text-gray-900 mb-1">{t('chat:intro.title')}</h2>
                <p className="text-sm text-gray-500 max-w-md">{t('chat:intro.body')}</p>
              </div>
              <div className="text-xs text-gray-500 max-w-md">
                {t('chat:intro.retrievalRestricted', {
                  categories: selectedCategories.length > 0 ? selectedCategories.join(', ') : 'primary',
                })}
              </div>
              <ChatStarters
                accountId={accountId}
                disabled={isSending || modelBlocking}
                onSend={(prompt, threadId) => void handleSend(prompt, threadId)}
                onPrefill={(text) => {
                  setInputPrefillText(text);
                  setInputPrefillNonce((n) => n + 1);
                }}
                onSomethingElse={() => setInputFocusNonce((n) => (n ?? 0) + 1)}
              />
            </div>
            <AiNotReadyNotice />
            <ChatInput
              onSend={handleSend}
              onClear={handleCreate}
              disabled={isSending || modelBlocking}
              placeholder={t('chat:input.placeholderEmails')}
              prefillText={inputPrefillText}
              prefillNonce={inputPrefillNonce}
              focusNonce={inputFocusNonce}
            />
          </>
        ) : (
          <>
            <div className="flex-1 flex flex-col overflow-hidden">
              {isLoadingMessages ? (
                <div className="flex-1 flex items-center justify-center text-sm text-gray-500">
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
                  onRejectMessage={(messageId, reason) =>
                    void retryWithCorrection(messageId, reason, null, null, viewContext)
                  }
                  rejectedMessageIds={rejectedMessageIds}
                  isSending={isSending}
                  onOpenAiSettings={onOpenAiSettings}
                />
              )}
              {error && <div className="px-6 py-2 text-xs text-red-600 bg-red-50 border-t border-red-200">{error}</div>}
            </div>
            <AiNotReadyNotice />
            <ChatInput
              onSend={handleSend}
              onClear={handleCreate}
              disabled={isSending || streamingMessageId !== null || modelBlocking}
              placeholder={streamingMessageId ? t('chat:input.waitingReply') : t('chat:input.placeholderEmails')}
            />
          </>
        )}
      </div>
    </div>
  );
}
