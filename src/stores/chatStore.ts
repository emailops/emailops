// Chat-with-your-emails store.
//
// Streams token-level updates from the backend into `messages`. The backend is
// the source of truth — conversations and final message content live in SQLite;
// the store holds only the view state for the active account/conversation.

import { create } from 'zustand';
import type { ChatToolApprovalClosedEvent } from '@/lib/api';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { isToolApprovalEvent, type PendingApprovals, withoutToolApproval, withToolApproval } from '@/lib/toolApproval';
import type {
  ChatConversation,
  ChatDraftContext,
  ChatMessage,
  ChatPhase,
  ChatPhaseEvent,
  ChatRenamedEvent,
  ChatResearchProgressEvent,
  ChatSourcesEvent,
  ChatStreamEvent,
  ChatTraceEvent,
  EmailCategory,
  ResearchEstimate,
} from '@/types';

/** Preference key shared with the Rust backend (`commands/chat.rs`). */
const CATEGORIES_PREF_KEY = 'chat.default_categories';
/** Order the checkbox list is rendered in. Primary first, noisier ones last. */
export const CHAT_CATEGORY_ORDER: EmailCategory[] = ['primary', 'updates', 'promotions', 'social', 'forums'];
/** Default filter — matches `DEFAULT_RAG_CATEGORIES` in services/chat.rs. */
const DEFAULT_CATEGORIES: EmailCategory[] = ['primary'];

function parseCategoriesPref(raw: string | null | undefined): EmailCategory[] {
  if (!raw) return [...DEFAULT_CATEGORIES];
  const valid = new Set<string>(CHAT_CATEGORY_ORDER);
  const parsed = raw
    .split(',')
    .map((t) => t.trim().toLowerCase())
    .filter((t) => valid.has(t)) as EmailCategory[];
  // If the stored value is somehow empty/corrupt, fall back to the default
  // so the user never ends up with a broken "search nothing" filter.
  return parsed.length > 0 ? parsed : [...DEFAULT_CATEGORIES];
}

interface ChatStore {
  conversations: ChatConversation[];
  activeConversationId: string | null;
  /**
   * Turns still streaming in a conversation that is not on screen.
   *
   * The backend keeps generating after you navigate away, but its tokens used
   * to be dropped by the active-conversation guard, and the answer is only
   * persisted when the turn ends. Returning mid-flight therefore showed an
   * empty bubble with no progress — and looked fixed on the next visit purely
   * because the turn had finished by then. Buffering here lets the answer and
   * its status be restored on return.
   */
  backgroundTurns: Record<string, BackgroundTurn>;
  /**
   * Stream events for the open conversation's new turn that arrived before
   * `sendChatMessage` returned the message ids (the backend queues the turn
   * and returns, so a fast answer or error can win the race). Keyed by
   * assistant message id; spliced in when the send resolves.
   */
  earlyStream: Record<string, EarlyStream>;
  /** Account key the chat was last reset for (see `resetForAccount`). */
  resetAccountKey: string | null;
  /** Times the chat was reset. A chat surface reloads the list when it changes:
   *  a reset in the commit that mounts the surface leaves `currentAccountId`
   *  as that surface last rendered it, so the account alone does not show it. */
  resetCount: number;
  /** Last conversation open per account, this session only. See `selectAccount`. */
  lastConversationByAccount: Record<string, string>;
  /** Account chat is currently answering from. */
  currentAccountId: string | null;
  messages: ChatMessage[];
  /** id of the assistant message currently receiving tokens, if any */
  streamingMessageId: string | null;
  /** Coarse processing stage of the in-flight turn (routing → retrieving →
   *  running tools → generating). Null when nothing is streaming. Drives the
   *  bubble's "Processing…" status before the first answer token arrives. */
  streamingPhase: ChatPhase | null;
  /** Research mode armed for the NEXT message only: the send disarms it, so a
   *  follow-up question is a normal (fast) turn unless the user arms it again. */
  researchMode: boolean;
  /** Batch progress of the in-flight research turn; null otherwise. */
  researchProgress: ChatResearchProgressEvent | null;
  /** The research reading right now in ANY conversation — for the status bar
   *  and the quit confirmation, which do not care which chat is on screen. */
  runningResearch: ChatResearchProgressEvent | null;
  /** The user tried to quit while research runs; the confirmation is open. */
  researchExitRequested: boolean;
  /** When the in-flight research started reading (ms), for the time left. */
  researchStartedAt: number | null;
  /** External tool calls waiting for the user's answer, by assistant message. */
  pendingApprovals: PendingApprovals;
  /** The user pressed Stop; the run is finishing its batch and the report. */
  turnCancelling: boolean;
  /** A research question awaiting the user's go-ahead: its estimate (how many
   *  emails, how long) is shown before anything is sent. */
  pendingResearch: PendingResearch | null;
  /** Text to put back in the input (a cancelled research question); the
   *  nonce lets the same text be restored twice. */
  inputPrefill: { text: string; nonce: number } | null;
  /** A new conversation wants the caret in the input; the input takes it
   *  (now, or when it mounts) and clears the flag. */
  focusInputPending: boolean;
  isSending: boolean;
  isLoadingConversations: boolean;
  isLoadingMessages: boolean;
  error: string | null;
  /** Gmail categories RAG is allowed to search this turn. */
  selectedCategories: EmailCategory[];
  /** True once the store has loaded the persisted preference at least once. */
  categoriesLoaded: boolean;

  fetchConversations: (accountId: string) => Promise<void>;
  /**
   * Point chat at `accountId`, restoring the conversation last open for it.
   *
   * Chat answers from one account at a time, so switching accounts has to
   * switch conversations too — a conversation belongs to the account it was
   * created under. Dropping straight to a new chat each time made switching
   * back and forth lose the thread you were on, so the last conversation used
   * for an account this session is remembered and restored.
   *
   * "This session" is literal: the memory lives in the store, not the DB, so a
   * restart starts clean rather than reopening something from days ago. An
   * account never visited since startup (or whose remembered conversation has
   * since been deleted) opens a fresh chat.
   */
  selectAccount: (accountId: string) => Promise<void>;
  createConversation: (accountId: string, title?: string) => Promise<string>;
  prefillInput: (text: string) => void;
  consumeInputFocus: () => void;
  /** Create a chat seeded with the cleaned content of an email thread. */
  createConversationFromThread: (accountId: string, threadId: string) => Promise<string>;
  selectConversation: (id: string | null) => Promise<void>;
  renameConversation: (id: string, title: string) => Promise<void>;
  deleteConversation: (id: string) => Promise<void>;

  /**
   * Send a turn. `contextThreadId` is the thread the main view currently
   * shows (chat panel only) — the backend grounds the answer in it for this
   * turn instead of running retrieval. Omitted by the full-page chat view.
   */
  sendMessage: (
    content: string,
    contextThreadId?: string | null,
    contextAccountId?: string | null,
    contextView?: api.ChatViewContext | null,
    /** The account the sending surface shows; a first message creates its
     * conversation there. Falls back to `currentAccountId`. */
    accountId?: string | null,
    /** PDF attachment open in the viewer (chat panel only), grounding the
     * turn in place of `contextThreadId`; owned by `contextAccountId`. */
    contextAttachmentId?: string | null,
    /** The draft on screen, as read-only context (chat panel only). */
    contextDraft?: ChatDraftContext | null,
    /** A composer is open, even with its chip off: the backend refuses to
     *  create a draft that would replace it. */
    composerOpen?: boolean,
  ) => Promise<void>;
  /**
   * "This answer is wrong" → a fresh corrective turn.
   *
   * The rejected answer stays in the history, marked, and the correction runs
   * as a new turn carrying what the user said was wrong. Nothing is persisted
   * beyond the conversation itself.
   */
  retryWithCorrection: (
    rejectedMessageId: string,
    reason: string,
    contextThreadId?: string | null,
    contextAccountId?: string | null,
    contextView?: api.ChatViewContext | null,
    contextAttachmentId?: string | null,
    /** The draft as it is when the retry is pressed. */
    contextDraft?: ChatDraftContext | null,
    composerOpen?: boolean,
  ) => Promise<void>;
  /** Ids of assistant messages the user marked wrong, for this session. */
  rejectedMessageIds: string[];
  /** Shared turn dispatcher behind `sendMessage` and `retryWithCorrection` —
   *  one place that owns the isSending guard, the optimistic append and the
   *  error handling, so a correction cannot drift from a normal turn. */
  dispatchTurn: (content: string, opts: TurnOptions) => Promise<void>;
  /** Send the pending research question the user confirmed. */
  confirmResearch: () => Promise<void>;
  /** Drop the pending research question and hand its text back to the input. */
  cancelResearch: () => void;
  /** Cancel the running turn: a normal one keeps what it showed, a research
   *  run stops at its next batch. */
  cancelTurn: () => Promise<void>;
  /** Load persisted categories preference from the DB (called once on mount). */
  loadCategoriesPref: () => Promise<void>;
  /** Update the current selection + persist it so the next session reuses it. */
  setSelectedCategories: (cats: EmailCategory[]) => Promise<void>;

  /** Event handlers — wired once in App.tsx via tauri listen() */
  handleStreamToken: (e: ChatStreamEvent) => void;
  handlePhase: (e: ChatPhaseEvent) => void;
  handleResearchProgress: (e: ChatResearchProgressEvent) => void;
  /** An external tool call asks for approval / stopped asking. */
  handleToolApproval: (e: unknown) => void;
  handleToolApprovalClosed: (e: ChatToolApprovalClosedEvent) => void;
  /** The backend held a quit because research runs: ask the user. */
  handleResearchExitRequested: () => void;
  dismissResearchExit: () => void;
  setResearchMode: (on: boolean) => void;
  handleSources: (e: ChatSourcesEvent) => void;
  handleTrace: (e: ChatTraceEvent) => void;
  handleRenamed: (e: ChatRenamedEvent) => void;

  /** Clear everything. */
  reset: () => void;
  /**
   * Clear the chat because the app switched to `accountKey` — a no-op when it
   * was already reset for that key. The App effect that calls this re-runs
   * whenever the account list reloads, not only on a real switch, and an
   * unconditional reset there emptied the conversation list (and dropped an
   * in-flight turn) while the account stayed the same.
   */
  resetForAccount: (accountKey: string) => void;
}

/** What a turn carries besides its text. */
interface TurnOptions {
  contextThreadId?: string | null;
  contextAccountId?: string | null;
  contextAttachmentId?: string | null;
  contextView?: api.ChatViewContext | null;
  /** The draft on screen. Carried here so a retry and a confirmed research
   *  get it the same way as a plain send. */
  contextDraft?: ChatDraftContext | null;
  composerOpen?: boolean;
  correction?: api.ChatCorrection | null;
  research?: boolean;
  researchEstimateId?: string | null;
  /** Account for the conversation a first message creates. */
  accountId?: string | null;
}

/** A research question waiting for the user to confirm its estimate. */
export interface PendingResearch {
  content: string;
  opts: TurnOptions;
  status: 'estimating' | 'ready' | 'error';
  estimate: ResearchEstimate | null;
  error: string | null;
}

/** What streamed for a message the store did not know yet. */
interface EarlyStream {
  content: string;
  done: boolean;
  error: string | null;
}

/** A turn still running in a conversation that is not on screen. */
interface BackgroundTurn {
  messageId: string;
  content: string;
  phase: ChatPhase | null;
  /** Research batch progress, so a research turn shows where it is on return. */
  research: ChatResearchProgressEvent | null;
  done: boolean;
}

export const useChatStore = create<ChatStore>((set, get) => {
  /** Estimate a research question and hold it for the user to confirm. */
  /** Drop a research awaiting confirmation and give its question back to
   *  the input. Its estimate belongs to the conversation (and account) it was
   *  made in: left on screen elsewhere, it reads as that account's answer. */
  /** The account a conversation belongs to: its own record, else the account
   *  whose conversations are loaded. The backend refuses another account's id. */
  const conversationAccount = (id: string): string => {
    const { conversations, currentAccountId } = get();
    const accountId = conversations.find((c) => c.id === id)?.accountId ?? currentAccountId;
    if (!accountId) throw new Error('No account is selected for this conversation');
    return accountId;
  };

  const dropPendingResearch = () => {
    const pending = get().pendingResearch;
    if (!pending) return;
    set((s) => ({
      pendingResearch: null,
      inputPrefill: { text: pending.content, nonce: (s.inputPrefill?.nonce ?? 0) + 1 },
    }));
  };

  const holdForEstimate = async (content: string, opts: TurnOptions) => {
    const trimmed = content.trim();
    const conversationId = get().activeConversationId;
    if (!trimmed || !conversationId) return;
    set({ pendingResearch: { content: trimmed, opts, status: 'estimating', estimate: null, error: null } });
    try {
      const estimate = await api.estimateResearch(
        conversationId,
        trimmed,
        get().selectedCategories,
        opts.correction ?? null,
      );
      if (get().pendingResearch?.content !== trimmed) return; // cancelled meanwhile
      set({ pendingResearch: { content: trimmed, opts, status: 'ready', estimate, error: null } });
    } catch (e) {
      if (get().pendingResearch?.content !== trimmed) return;
      set({ pendingResearch: { content: trimmed, opts, status: 'error', estimate: null, error: errorText(e) } });
    }
  };

  return {
    conversations: [],
    activeConversationId: null,
    // Deliberately NOT persisted — "since startup" is the contract.
    lastConversationByAccount: {},
    currentAccountId: null,
    backgroundTurns: {},
    earlyStream: {},
    resetAccountKey: null,
    resetCount: 0,
    messages: [],
    streamingMessageId: null,
    streamingPhase: null,
    researchMode: false,
    researchProgress: null,
    researchStartedAt: null,
    turnCancelling: false,
    runningResearch: null,
    researchExitRequested: false,
    pendingApprovals: {},
    pendingResearch: null,
    inputPrefill: null,
    focusInputPending: false,
    isSending: false,
    isLoadingConversations: false,
    isLoadingMessages: false,
    error: null,
    rejectedMessageIds: [],
    selectedCategories: [...DEFAULT_CATEGORIES],
    categoriesLoaded: false,

    loadCategoriesPref: async () => {
      try {
        const raw = await api.getPref(CATEGORIES_PREF_KEY);
        set({ selectedCategories: parseCategoriesPref(raw), categoriesLoaded: true });
      } catch {
        // Fall back to default; the dropdown still works, we just didn't read the DB.
        set({ selectedCategories: [...DEFAULT_CATEGORIES], categoriesLoaded: true });
      }
    },

    setSelectedCategories: async (cats) => {
      // Dedupe + enforce canonical order so the backend + persisted value stay predictable.
      const canonical = CHAT_CATEGORY_ORDER.filter((c) => cats.includes(c));
      // Guard: never let the user clear every category — default back to primary.
      const effective = canonical.length > 0 ? canonical : [...DEFAULT_CATEGORIES];
      set({ selectedCategories: effective });
      try {
        await api.setPref(CATEGORIES_PREF_KEY, effective.join(','));
      } catch {
        // Non-fatal — the in-memory selection still applies to the current turn.
      }
    },

    fetchConversations: async (accountId) => {
      set({ isLoadingConversations: true, error: null });
      // The account may have changed by the time the list arrives; it is then
      // that account's load that decides what is on screen.
      const isCurrent = () => get().currentAccountId === accountId;
      try {
        const conversations = await api.listChatConversations(accountId);
        if (isCurrent()) set({ conversations, isLoadingConversations: false });
      } catch (e) {
        if (isCurrent()) set({ isLoadingConversations: false, error: errorText(e) });
      }
    },

    selectAccount: async (accountId) => {
      const { currentAccountId, activeConversationId, lastConversationByAccount } = get();
      if (currentAccountId === accountId) return;
      dropPendingResearch();

      // Remember where we were, so switching back returns to it.
      const remembered = { ...lastConversationByAccount };
      if (currentAccountId && activeConversationId) {
        remembered[currentAccountId] = activeConversationId;
      }
      set({ currentAccountId: accountId, lastConversationByAccount: remembered });

      await get().fetchConversations(accountId);
      if (get().currentAccountId !== accountId) return;

      // A conversation of this account with a turn still running (a research
      // that reads for minutes) wins: coming back to the account means coming
      // back to it. Otherwise restore the last one — only if it still exists, as
      // it may have been deleted since and a dead id would error on load.
      const inAccount = (id: string) => get().conversations.some((c) => c.id === id);
      const running = Object.entries(get().backgroundTurns).find(([id, turn]) => !turn.done && inAccount(id))?.[0];
      const researching = get().runningResearch?.conversationId;
      const previous = remembered[accountId];
      const target =
        running ??
        (researching && inAccount(researching) ? researching : undefined) ??
        (previous && inAccount(previous) ? previous : null);
      await get().selectConversation(target);
    },

    prefillInput: (text) => set((s) => ({ inputPrefill: { text, nonce: (s.inputPrefill?.nonce ?? 0) + 1 } })),

    consumeInputFocus: () => set({ focusInputPending: false }),

    createConversation: async (accountId, title) => {
      const conv = await api.createChatConversation(accountId, title);
      dropPendingResearch();
      set((s) => ({
        ...leaveOpenConversation(s),
        conversations: [conv, ...s.conversations],
        activeConversationId: conv.id,
        messages: [],
        focusInputPending: true,
      }));
      return conv.id;
    },

    createConversationFromThread: async (accountId, threadId) => {
      const conv = await api.createChatConversationWithThread(accountId, threadId);
      // Hydrate messages immediately so the system message (the thread context)
      // is available for the UI to render as a context card.
      const messages = await api.getChatMessages(accountId, conv.id);
      dropPendingResearch();
      const switchedAccount = get().currentAccountId !== accountId;
      set((s) => {
        const remembered = { ...s.lastConversationByAccount };
        if (s.currentAccountId && s.currentAccountId !== accountId && s.activeConversationId) {
          remembered[s.currentAccountId] = s.activeConversationId;
        }
        remembered[accountId] = conv.id;
        return {
          ...leaveOpenConversation(s),
          // Align currentAccountId before ChatView mounts: otherwise ChatView's
          // mount effect sees currentAccountId !== accountId, calls
          // selectAccount(accountId), and wipes this thread-bound conversation
          // with selectConversation(null) before the user sends.
          currentAccountId: accountId,
          lastConversationByAccount: remembered,
          conversations: switchedAccount ? [conv] : [conv, ...s.conversations.filter((c) => c.id !== conv.id)],
          activeConversationId: conv.id,
          messages,
          focusInputPending: true,
        };
      });
      if (switchedAccount) {
        void get().fetchConversations(accountId);
      }
      return conv.id;
    },

    selectConversation: async (id) => {
      // Clear streaming flags from a turn left behind in another conversation:
      // its `done` event is dropped by handleStreamToken's conversation guard,
      // so a stale streamingMessageId would make the freshly loaded copy of that
      // message render as still processing.
      //
      // A turn still running in the conversation being left is parked in
      // `backgroundTurns` first. Its next event can be ~20 s away (a research
      // batch), and returning before it arrived found no record and showed an
      // empty, finished-looking answer. Re-selecting the open conversation
      // parks and restores it the same way.
      if (id !== get().activeConversationId) dropPendingResearch();
      const parked = parkRunningTurn(get());
      if (!id) {
        set({
          activeConversationId: null,
          messages: [],
          streamingMessageId: null,
          streamingPhase: null,
          researchProgress: null,
          backgroundTurns: parked,
        });
        return;
      }
      set({
        activeConversationId: id,
        isLoadingMessages: true,
        messages: [],
        error: null,
        streamingMessageId: null,
        streamingPhase: null,
        researchProgress: null,
        backgroundTurns: parked,
      });
      try {
        const messages = await api.getChatMessages(conversationAccount(id), id);
        // If the user switched conversations again before this resolved, ignore.
        if (get().activeConversationId !== id) return;

        // Splice back a turn that kept running while this conversation was off
        // screen. The DB copy is authoritative once the turn ends, but stays
        // empty until then — so fall back to what streamed, and re-show the
        // in-flight status so it doesn't read as a finished empty answer.
        const pending = get().backgroundTurns[id];
        if (!pending) {
          set({ messages, isLoadingMessages: false });
          return;
        }
        set((s) => {
          const remaining = { ...s.backgroundTurns };
          delete remaining[id];
          return {
            messages: messages.map((m) =>
              m.id === pending.messageId && !m.content ? { ...m, content: pending.content } : m,
            ),
            isLoadingMessages: false,
            backgroundTurns: remaining,
            streamingMessageId: pending.done ? null : pending.messageId,
            streamingPhase: pending.done ? null : pending.phase,
            researchProgress: pending.done ? null : pending.research,
          };
        });
      } catch (e) {
        if (get().activeConversationId !== id) return;
        set({ isLoadingMessages: false, error: errorText(e) });
      }
    },

    renameConversation: async (id, title) => {
      await api.renameChatConversation(conversationAccount(id), id, title);
      set((s) => ({
        conversations: s.conversations.map((c) => (c.id === id ? { ...c, title } : c)),
      }));
    },

    deleteConversation: async (id) => {
      await api.deleteChatConversation(conversationAccount(id), id);
      if (get().activeConversationId === id) dropPendingResearch();
      set((s) => {
        const remaining = s.conversations.filter((c) => c.id !== id);
        const wasActive = s.activeConversationId === id;
        // The deleted conversation's turn has nowhere to be shown again, so it
        // is dropped rather than parked.
        const backgroundTurns = { ...s.backgroundTurns };
        delete backgroundTurns[id];
        if (!wasActive) return { conversations: remaining, backgroundTurns };
        return {
          conversations: remaining,
          activeConversationId: null,
          messages: [],
          backgroundTurns,
          streamingMessageId: null,
          streamingPhase: null,
          researchProgress: null,
        };
      });
    },

    sendMessage: async (
      content,
      contextThreadId,
      contextAccountId,
      contextView,
      accountId,
      contextAttachmentId,
      contextDraft,
      composerOpen,
    ) => {
      const opts: TurnOptions = {
        contextThreadId,
        contextAccountId,
        contextAttachmentId,
        contextView,
        accountId,
        contextDraft,
        composerOpen,
      };
      if (!get().researchMode) {
        await get().dispatchTurn(content, opts);
        return;
      }
      // Research: estimate first, send only once the user confirms. The toggle
      // is spent on this question either way.
      set({ researchMode: false });
      // The estimate is asked per conversation; a first question creates it.
      const owner = accountId ?? get().currentAccountId;
      if (!get().activeConversationId && owner) {
        try {
          await get().createConversation(owner);
        } catch (e) {
          set({ error: errorText(e) });
          return;
        }
      }
      await holdForEstimate(content, opts);
    },

    confirmResearch: async () => {
      const pending = get().pendingResearch;
      if (pending?.status !== 'ready' || !pending.estimate) return;
      set({ pendingResearch: null });
      await get().dispatchTurn(pending.content, {
        ...pending.opts,
        research: true,
        researchEstimateId: pending.estimate.estimateId,
      });
    },

    cancelResearch: dropPendingResearch,

    cancelTurn: async () => {
      const messageId = get().streamingMessageId;
      if (!messageId) return;
      set({ turnCancelling: true });
      try {
        await api.cancelChatTurn(messageId);
      } catch (e) {
        set({ turnCancelling: false, error: errorText(e) });
      }
    },

    retryWithCorrection: async (
      rejectedMessageId,
      reason,
      contextThreadId,
      contextAccountId,
      contextView,
      contextAttachmentId,
      contextDraft,
      composerOpen,
    ) => {
      const trimmed = reason.trim();
      if (!trimmed) return;
      // Mark first so the rejected bubble is struck through while the corrective
      // turn runs, rather than only once the new answer lands.
      set((s) => ({
        rejectedMessageIds: s.rejectedMessageIds.includes(rejectedMessageId)
          ? s.rejectedMessageIds
          : [...s.rejectedMessageIds, rejectedMessageId],
      }));
      const opts: TurnOptions = {
        contextThreadId,
        contextAccountId,
        contextAttachmentId,
        contextView,
        contextDraft,
        composerOpen,
        correction: { rejectedMessageId, reason: trimmed },
      };
      // A rejected research is retried as a research: the new run reads again
      // with the correction, and — being as long — is estimated and confirmed
      // first, like the original.
      const rejected = get().messages.find((m) => m.id === rejectedMessageId);
      if (rejected?.trace?.research) {
        await holdForEstimate(trimmed, opts);
        return;
      }
      await get().dispatchTurn(trimmed, opts);
    },

    dispatchTurn: async (content, opts) => {
      const { contextThreadId, contextAccountId, contextView, correction } = opts;
      const trimmed = content.trim();
      if (!trimmed) return;
      if (get().isSending) return;
      // The user's text goes on screen at once, before any backend write: on a
      // busy mailbox creating the conversation and saving the turn can wait
      // behind sync on the single write connection, and a click with nothing to
      // show for it reads as a click that did not land. The saved message
      // replaces this bubble when the command returns.
      const pendingId = `pending-${Date.now()}`;
      const pendingBubble: ChatMessage = {
        id: pendingId,
        conversationId: get().activeConversationId ?? '',
        role: 'user',
        content: trimmed,
        model: null,
        tokenCount: null,
        latencyMs: null,
        createdAt: Math.floor(Date.now() / 1000),
        sources: [],
      };
      const withoutPending = (messages: ChatMessage[]) => messages.filter((m) => m.id !== pendingId);
      // Clear any stale phase from a previous turn up front. We must NOT clear it
      // again when the command returns: a fast turn (e.g. thread-bound chat) can
      // emit its first phase during the await, and that early phase must survive
      // the streamingMessageId assignment so the status shows instead of bare dots.
      const research = opts.research ?? false;
      set((s) => ({
        isSending: true,
        error: null,
        streamingPhase: null,
        researchProgress: null,
        researchStartedAt: null,
        turnCancelling: false,
        messages: [...s.messages, pendingBubble],
      }));

      // A first message creates its conversation here, behind the bubble and the
      // isSending lock, so a second click meanwhile cannot start another one.
      let conversationId = get().activeConversationId;
      if (!conversationId) {
        // The surface's account, not only the store's: right after an account
        // switch `reset()` leaves `currentAccountId` null until `selectAccount`
        // runs again, and a click in that gap must still land.
        const accountId = opts.accountId ?? get().currentAccountId;
        if (!accountId) {
          set((s) => ({ isSending: false, error: 'No active conversation', messages: withoutPending(s.messages) }));
          return;
        }
        try {
          const conv = await api.createChatConversation(accountId);
          set((s) => ({
            conversations: [conv, ...s.conversations],
            activeConversationId: conv.id,
            focusInputPending: true,
          }));
          conversationId = conv.id;
        } catch (e) {
          set((s) => ({ isSending: false, error: errorText(e), messages: withoutPending(s.messages) }));
          return;
        }
      }

      try {
        const { userMessage, assistantMessage } = await api.sendChatMessage(
          conversationId,
          trimmed,
          get().selectedCategories,
          contextThreadId,
          contextAccountId,
          contextView,
          correction,
          research,
          opts.researchEstimateId,
          opts.contextAttachmentId,
          opts.contextDraft,
          opts.composerOpen ?? false,
        );
        // Only mutate if we're still on the same conversation. The turn keeps
        // streaming into `backgroundTurns`; the lock must still be released or
        // the conversation now on screen can never send.
        if (get().activeConversationId !== conversationId) {
          set((s) => ({ isSending: false, earlyStream: {}, messages: withoutPending(s.messages) }));
          return;
        }
        set((s) => {
          const early = s.earlyStream[assistantMessage.id];
          if (!early) {
            return {
              messages: [...withoutPending(s.messages), userMessage, assistantMessage],
              streamingMessageId: assistantMessage.id,
              isSending: false,
              earlyStream: {},
            };
          }
          return {
            messages: [...withoutPending(s.messages), userMessage, { ...assistantMessage, content: early.content }],
            streamingMessageId: early.done ? null : assistantMessage.id,
            streamingPhase: early.done ? null : s.streamingPhase,
            researchProgress: early.done ? null : s.researchProgress,
            error: early.error ?? s.error,
            isSending: false,
            earlyStream: {},
          };
        });
      } catch (e) {
        set((s) => ({
          isSending: false,
          error: errorText(e),
          streamingMessageId: null,
          streamingPhase: null,
          earlyStream: {},
          messages: withoutPending(s.messages),
        }));
      }
    },

    handleStreamToken: (evt) => {
      // The research that answers this message is over, on screen or not.
      if (evt.done && get().runningResearch?.messageId === evt.messageId) {
        set({ runningResearch: null });
      }
      const { activeConversationId } = get();
      if (evt.conversationId !== activeConversationId) {
        // Not on screen — accumulate so returning to it shows the answer and
        // whether it is still running, rather than an empty bubble.
        set((s) => {
          const prev = s.backgroundTurns[evt.conversationId];
          const base = evt.replace ? '' : (prev?.content ?? '');
          return {
            backgroundTurns: {
              ...s.backgroundTurns,
              [evt.conversationId]: {
                messageId: evt.messageId,
                content: evt.error ?? base + evt.token,
                phase: prev?.phase ?? null,
                research: prev?.research ?? null,
                done: evt.done ?? false,
              },
            },
          };
        });
        return;
      }

      set((s) => {
        const idx = s.messages.findIndex((m) => m.id === evt.messageId);
        if (idx === -1) {
          // The send has not returned this turn's ids yet: hold what streams
          // so dispatchTurn can splice it in (see `earlyStream`).
          if (!s.isSending) return s;
          const prev = s.earlyStream[evt.messageId];
          const base = evt.replace ? '' : (prev?.content ?? '');
          return {
            earlyStream: {
              ...s.earlyStream,
              [evt.messageId]: {
                content: evt.error ?? base + evt.token,
                done: evt.done ?? false,
                error: evt.error ?? prev?.error ?? null,
              },
            },
          };
        }
        const existing = s.messages[idx];
        let updated: ChatMessage = evt.error
          ? { ...existing, content: evt.error }
          : // `replace` resets the bubble (contradiction-guard retry overwrites
            // an already-streamed wrong answer); default appends.
            { ...existing, content: evt.replace ? evt.token : existing.content + evt.token };
        // On the final event, persist stats from the backend.
        if (evt.done) {
          updated = {
            ...updated,
            tokenCount: evt.tokenCount ?? updated.tokenCount,
            latencyMs: evt.latencyMs ?? updated.latencyMs,
          };
        }
        const messages = [...s.messages];
        messages[idx] = updated;
        const streamingMessageId = evt.done ? null : s.streamingMessageId;
        // The turn is over once `done` fires — drop the processing status so a
        // stale "Generating…" can't linger under the finished answer.
        const streamingPhase = evt.done ? null : s.streamingPhase;
        const researchProgress = evt.done ? null : s.researchProgress;
        const error = evt.error ?? s.error;
        return {
          messages,
          streamingMessageId,
          streamingPhase,
          researchProgress,
          researchStartedAt: evt.done ? null : s.researchStartedAt,
          turnCancelling: evt.done ? false : s.turnCancelling,
          error,
        };
      });
    },

    handleToolApproval: (evt) => {
      if (!isToolApprovalEvent(evt)) return;
      set((s) => ({ pendingApprovals: withToolApproval(s.pendingApprovals, evt) }));
    },
    handleToolApprovalClosed: (evt) => set((s) => ({ pendingApprovals: withoutToolApproval(s.pendingApprovals, evt) })),

    handleResearchExitRequested: () => set({ researchExitRequested: true }),
    dismissResearchExit: () => set({ researchExitRequested: false }),

    handleResearchProgress: (evt) => {
      set({ runningResearch: evt });
      const { activeConversationId, streamingMessageId } = get();
      if (evt.conversationId !== activeConversationId) {
        // Off screen: keep it with the parked turn so the return shows it.
        set((s) => {
          const prev = s.backgroundTurns[evt.conversationId];
          if (prev?.done) return s;
          return {
            backgroundTurns: {
              ...s.backgroundTurns,
              [evt.conversationId]: {
                messageId: prev?.messageId ?? evt.messageId,
                content: prev?.content ?? '',
                phase: prev?.phase ?? 'researching',
                research: evt,
                done: false,
              },
            },
          };
        });
        return;
      }
      // Same scoping as `handlePhase`: accept while the id is still unknown.
      if (streamingMessageId !== null && evt.messageId !== streamingMessageId) return;
      // The clock for "time left" starts when reading starts.
      const startedAt = get().researchStartedAt ?? (evt.stage === 'reading' ? Date.now() : null);
      set({ researchProgress: evt, researchStartedAt: startedAt });
    },

    setResearchMode: (on) => set({ researchMode: on }),

    handlePhase: (evt) => {
      const { activeConversationId, streamingMessageId } = get();
      if (evt.conversationId !== activeConversationId) {
        // Keep the status for a turn running off screen (see `backgroundTurns`).
        set((s) => {
          const prev = s.backgroundTurns[evt.conversationId];
          return {
            backgroundTurns: {
              ...s.backgroundTurns,
              [evt.conversationId]: {
                messageId: prev?.messageId ?? evt.messageId,
                content: prev?.content ?? '',
                phase: evt.phase,
                research: prev?.research ?? null,
                done: prev?.done ?? false,
              },
            },
          };
        });
        return;
      }
      // Scope to the active conversation's in-flight turn so a late event from a
      // previous turn can't flip the status back. The streaming id is only known
      // once sendMessage's command returns, so a turn that reaches its first
      // emit_phase quickly (e.g. thread-bound chat jumping straight to
      // RunningTools) can beat that assignment — accept the event while the id is
      // still null. handleStreamToken nulls streamingPhase on `done`, so no event
      // after the turn ends can re-show a phase.
      if (streamingMessageId !== null && evt.messageId !== streamingMessageId) return;
      set({ streamingPhase: evt.phase });
    },

    handleSources: (evt) => {
      const { activeConversationId } = get();
      if (evt.conversationId !== activeConversationId) return;

      set((s) => {
        const idx = s.messages.findIndex((m) => m.id === evt.messageId);
        if (idx === -1) return s;
        const updated: ChatMessage = { ...s.messages[idx], sources: evt.sources };
        const messages = [...s.messages];
        messages[idx] = updated;
        return { messages };
      });
    },

    handleTrace: (evt) => {
      const { activeConversationId } = get();
      if (evt.conversationId !== activeConversationId) return;

      set((s) => {
        const idx = s.messages.findIndex((m) => m.id === evt.messageId);
        if (idx === -1) return s;
        // Backend ships the email-ref + draft-ref allowlists on the same
        // end-of-turn event as the trace. Splice both onto the message so
        // the bubble's `email://` / `draft://` validators see them the moment
        // streaming concludes.
        const updated: ChatMessage = {
          ...s.messages[idx],
          trace: evt.trace,
          referencedEmailIds: evt.referencedEmailIds ?? [],
          referencedDraftIds: evt.referencedDraftIds ?? [],
        };
        const messages = [...s.messages];
        messages[idx] = updated;
        return { messages };
      });
    },

    handleRenamed: (evt) => {
      // Update both the conversation list and any currently-open conversation
      // header. This event is global (not scoped to the active conversation)
      // so the sidebar can reflect renames even for other open chats.
      set((s) => ({
        conversations: s.conversations.map((c) => (c.id === evt.conversationId ? { ...c, title: evt.title } : c)),
      }));
    },

    resetForAccount: (accountKey) => {
      if (get().resetAccountKey === accountKey) return;
      get().reset();
      set({ resetAccountKey: accountKey });
    },

    reset: () => {
      set({
        // A turn still running (a research can read for an hour) keeps going on
        // the backend: park it so coming back to its conversation shows it.
        backgroundTurns: parkRunningTurn(get()),
        // Forget the account too, so the chat surfaces' `selectAccount` reloads
        // the list instead of treating the account as already loaded.
        currentAccountId: null,
        resetCount: get().resetCount + 1,
        conversations: [],
        activeConversationId: null,
        messages: [],
        streamingMessageId: null,
        streamingPhase: null,
        researchMode: false,
        researchProgress: null,
        isSending: false,
        isLoadingConversations: false,
        isLoadingMessages: false,
        error: null,
        rejectedMessageIds: [],
      });
    },
  };
});

/** State for switching away from the open conversation: its running turn is
 *  parked and the streaming flags that disable the input are cleared, the same
 *  way `selectConversation` leaves one. */
function leaveOpenConversation(s: ChatStore): Partial<ChatStore> {
  return {
    backgroundTurns: parkRunningTurn(s),
    streamingMessageId: null,
    streamingPhase: null,
    researchProgress: null,
  };
}

/** `backgroundTurns` with the open conversation's running turn parked in it. */
function parkRunningTurn(s: ChatStore): Record<string, BackgroundTurn> {
  const { activeConversationId, streamingMessageId } = s;
  if (!activeConversationId || !streamingMessageId) return s.backgroundTurns;
  const message = s.messages.find((m) => m.id === streamingMessageId);
  return {
    ...s.backgroundTurns,
    [activeConversationId]: {
      messageId: streamingMessageId,
      content: message?.content ?? '',
      phase: s.streamingPhase,
      research: s.researchProgress,
      done: false,
    },
  };
}
