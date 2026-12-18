import { beforeEach, describe, expect, it, vi } from 'vitest';
import * as api from '@/lib/api';
import type { ChatMessage, ChatPhaseEvent, ChatStreamEvent } from '@/types';
import { useChatStore } from './chatStore';

vi.mock('@/lib/api');

function assistantMessage(id: string): ChatMessage {
  return {
    id,
    conversationId: 'conv-1',
    role: 'assistant',
    content: '',
    model: null,
    tokenCount: null,
    latencyMs: null,
    createdAt: 0,
    sources: [],
    referencedEmailIds: [],
    referencedDraftIds: [],
  };
}

function phaseEvent(overrides: Partial<ChatPhaseEvent> = {}): ChatPhaseEvent {
  return { messageId: 'msg-1', conversationId: 'conv-1', phase: 'retrieving', ...overrides };
}

function streamEvent(overrides: Partial<ChatStreamEvent> = {}): ChatStreamEvent {
  return { messageId: 'msg-1', conversationId: 'conv-1', token: '', done: false, ...overrides };
}

describe('chatStore processing phase', () => {
  beforeEach(() => {
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: 'msg-1',
      streamingPhase: null,
      messages: [assistantMessage('msg-1')],
      error: null,
    });
  });

  it('records the phase for the active conversation’s streaming message', () => {
    useChatStore.getState().handlePhase(phaseEvent({ phase: 'runningTools' }));
    expect(useChatStore.getState().streamingPhase).toBe('runningTools');
  });

  it('ignores a phase event for a different conversation', () => {
    useChatStore.getState().handlePhase(phaseEvent({ conversationId: 'other' }));
    expect(useChatStore.getState().streamingPhase).toBeNull();
  });

  it('ignores a phase event that is not for the streaming message', () => {
    useChatStore.getState().handlePhase(phaseEvent({ messageId: 'stale' }));
    expect(useChatStore.getState().streamingPhase).toBeNull();
  });

  it('records an early phase for the active conversation before the streaming id is set', () => {
    // Race: the backend reaches the first emit_phase (e.g. thread-bound chat
    // jumps almost straight to RunningTools) before sendMessage's command
    // returns and assigns streamingMessageId. The event must still register.
    useChatStore.setState({ streamingMessageId: null });
    useChatStore.getState().handlePhase(phaseEvent({ phase: 'runningTools' }));
    expect(useChatStore.getState().streamingPhase).toBe('runningTools');
  });

  it('ignores an early phase for a different conversation even when no id is set', () => {
    useChatStore.setState({ streamingMessageId: null });
    useChatStore.getState().handlePhase(phaseEvent({ conversationId: 'other' }));
    expect(useChatStore.getState().streamingPhase).toBeNull();
  });

  it('clears the phase once the stream completes', () => {
    useChatStore.getState().handlePhase(phaseEvent({ phase: 'generating' }));
    useChatStore.getState().handleStreamToken(streamEvent({ token: 'hi', done: true, tokenCount: 5, latencyMs: 10 }));
    expect(useChatStore.getState().streamingPhase).toBeNull();
  });

  it('keeps the phase while tokens are still streaming', () => {
    useChatStore.getState().handlePhase(phaseEvent({ phase: 'generating' }));
    useChatStore.getState().handleStreamToken(streamEvent({ token: 'partial', done: false }));
    expect(useChatStore.getState().streamingPhase).toBe('generating');
  });

  it('drops the phase on reset', () => {
    useChatStore.getState().handlePhase(phaseEvent());
    useChatStore.getState().reset();
    expect(useChatStore.getState().streamingPhase).toBeNull();
  });
});

describe('chatStore stream token replace flag', () => {
  beforeEach(() => {
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: 'msg-1',
      streamingPhase: null,
      messages: [{ ...assistantMessage('msg-1'), content: 'No emails found.' }],
      error: null,
    });
  });

  it('appends tokens by default', () => {
    useChatStore.getState().handleStreamToken(streamEvent({ token: ' More.' }));
    expect(useChatStore.getState().messages[0].content).toBe('No emails found. More.');
  });

  it('replaces the bubble content when replace is set', () => {
    // Backend contradiction-guard retry: the wrong answer already streamed
    // live; the corrected answer must reset the bubble, not append to it.
    useChatStore.getState().handleStreamToken(streamEvent({ token: '', replace: true }));
    expect(useChatStore.getState().messages[0].content).toBe('');
    useChatStore.getState().handleStreamToken(streamEvent({ token: 'You got 1 email today.' }));
    expect(useChatStore.getState().messages[0].content).toBe('You got 1 email today.');
  });

  it('replace with a non-empty token restores that exact content', () => {
    useChatStore.getState().handleStreamToken(streamEvent({ token: 'Restored answer.', replace: true }));
    expect(useChatStore.getState().messages[0].content).toBe('Restored answer.');
  });
});

describe('chatStore selectConversation', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    // Simulate having navigated away mid-turn: the `done` stream event for the
    // backgrounded conversation is dropped by handleStreamToken's conversation
    // guard, so the streaming flags are still set when the user returns.
    useChatStore.setState({
      currentAccountId: 'acc-1',
      activeConversationId: 'conv-2',
      streamingMessageId: 'msg-1',
      streamingPhase: 'runningTools',
      messages: [],
      error: null,
      backgroundTurns: {},
    });
  });

  it('clears stale streaming state when opening a past conversation', async () => {
    const saved = { ...assistantMessage('msg-1'), content: 'the saved reply' };
    vi.mocked(api.getChatMessages).mockResolvedValue([saved]);

    await useChatStore.getState().selectConversation('conv-1');

    expect(useChatStore.getState().messages).toEqual([saved]);
    expect(useChatStore.getState().streamingMessageId).toBeNull();
    expect(useChatStore.getState().streamingPhase).toBeNull();
  });

  it('clears stale streaming state when deselecting the conversation', async () => {
    await useChatStore.getState().selectConversation(null);

    expect(useChatStore.getState().streamingMessageId).toBeNull();
    expect(useChatStore.getState().streamingPhase).toBeNull();
  });
});

describe('chatStore sendMessage preserves an early phase', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: null,
      streamingPhase: null,
      messages: [],
      isSending: false,
      error: null,
      selectedCategories: ['primary'],
    });
  });

  it('keeps a phase that arrives during the send round-trip', async () => {
    // Thread-bound turns reach their first emit_phase almost immediately —
    // often before the send_chat_message command returns the assistant id.
    // Simulate that by emitting the phase from inside the mocked command,
    // before it resolves. The resolution must not wipe streamingPhase.
    vi.mocked(api.sendChatMessage).mockImplementation(async () => {
      useChatStore.getState().handlePhase(phaseEvent({ messageId: 'msg-1', phase: 'runningTools' }));
      return {
        userMessage: { ...assistantMessage('user-1'), role: 'user', content: 'resume este email' },
        assistantMessage: assistantMessage('msg-1'),
      };
    });

    await useChatStore.getState().sendMessage('resume este email');

    expect(useChatStore.getState().streamingMessageId).toBe('msg-1');
    expect(useChatStore.getState().streamingPhase).toBe('runningTools');
  });

  it('clears a stale phase from a previous turn when a new send starts', async () => {
    useChatStore.setState({ streamingPhase: 'generating' });
    vi.mocked(api.sendChatMessage).mockResolvedValue({
      userMessage: { ...assistantMessage('user-2'), role: 'user', content: 'hi' },
      assistantMessage: assistantMessage('msg-2'),
    });

    await useChatStore.getState().sendMessage('hi');

    expect(useChatStore.getState().streamingPhase).toBeNull();
  });
});

describe('selectAccount', () => {
  function conversation(id: string, title = 'Chat') {
    return { id, accountId: 'ignored', title, createdAt: 0, updatedAt: 0 };
  }

  beforeEach(() => {
    vi.mocked(api.getChatMessages).mockResolvedValue([]);
    useChatStore.setState({
      conversations: [],
      activeConversationId: null,
      messages: [],
      lastConversationByAccount: {},
      currentAccountId: null,
    });
  });

  // Switching accounts twice in a row: the slower list must not land on the
  // account shown by then, nor undo what that switch restored.
  it('ignores the conversations of an account left before they arrived', async () => {
    useChatStore.setState({ lastConversationByAccount: { 'acct-b': 'c-b1' } });
    let finishA: (list: ReturnType<typeof conversation>[]) => void = () => {};
    vi.mocked(api.listChatConversations).mockImplementation((accountId) =>
      accountId === 'acct-a'
        ? new Promise((resolve) => {
            finishA = resolve;
          })
        : Promise.resolve([conversation('c-b1')]),
    );

    const slow = useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectAccount('acct-b');
    finishA([conversation('c-a1')]);
    await slow;

    const s = useChatStore.getState();
    expect(s.conversations.map((c) => c.id)).toEqual(['c-b1']);
    expect(s.activeConversationId).toBe('c-b1');
  });

  it('does not report the failure of a list nobody is waiting for', async () => {
    let failA: (error: Error) => void = () => {};
    vi.mocked(api.listChatConversations).mockImplementation((accountId) =>
      accountId === 'acct-a'
        ? new Promise((_resolve, reject) => {
            failA = reject;
          })
        : Promise.resolve([conversation('c-b1')]),
    );

    const slow = useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectAccount('acct-b');
    failA(new Error('db locked'));
    await slow;

    expect(useChatStore.getState().error).toBeNull();
  });

  it('opens a fresh chat for an account not used this session', async () => {
    vi.mocked(api.listChatConversations).mockResolvedValue([conversation('c-1')]);

    await useChatStore.getState().selectAccount('acct-a');

    // Not c-1: an account we have never switched to starts a new conversation
    // rather than resuming whatever happens to be most recent in its history.
    expect(useChatStore.getState().activeConversationId).toBeNull();
  });

  it('restores the conversation last open for that account this session', async () => {
    vi.mocked(api.listChatConversations).mockResolvedValue([conversation('c-a1')]);
    await useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectConversation('c-a1');

    vi.mocked(api.listChatConversations).mockResolvedValue([conversation('c-b1')]);
    await useChatStore.getState().selectAccount('acct-b');
    expect(useChatStore.getState().activeConversationId).toBeNull();

    // Back to A: the conversation we were on must come back, not a new chat.
    vi.mocked(api.listChatConversations).mockResolvedValue([conversation('c-a1')]);
    await useChatStore.getState().selectAccount('acct-a');
    expect(useChatStore.getState().activeConversationId).toBe('c-a1');
  });

  it('falls back to a fresh chat when the remembered conversation is gone', async () => {
    vi.mocked(api.listChatConversations).mockResolvedValue([conversation('c-a1')]);
    await useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectConversation('c-a1');

    vi.mocked(api.listChatConversations).mockResolvedValue([]);
    await useChatStore.getState().selectAccount('acct-b');

    // A's conversation was deleted meanwhile — selecting a dead id would fail
    // to load, so it must degrade to a new chat.
    vi.mocked(api.listChatConversations).mockResolvedValue([]);
    await useChatStore.getState().selectAccount('acct-a');
    expect(useChatStore.getState().activeConversationId).toBeNull();
  });

  it('is a no-op when the account has not changed', async () => {
    vi.mocked(api.listChatConversations).mockResolvedValue([conversation('c-a1')]);
    await useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectConversation('c-a1');

    vi.mocked(api.listChatConversations).mockClear();
    await useChatStore.getState().selectAccount('acct-a');

    // Re-running the effect for the same account must not reload or reset the
    // open conversation.
    expect(api.listChatConversations).not.toHaveBeenCalled();
    expect(useChatStore.getState().activeConversationId).toBe('c-a1');
  });
});

describe('a turn that is still generating when you navigate away', () => {
  function msg(id: string, conversationId: string, role: 'user' | 'assistant', content = ''): ChatMessage {
    return {
      id,
      conversationId,
      role,
      content,
      model: null,
      tokenCount: null,
      latencyMs: null,
      createdAt: 0,
      sources: [],
      referencedEmailIds: [],
      referencedDraftIds: [],
    };
  }
  const convA = { id: 'c-a1', accountId: 'acct-a', title: 'A', createdAt: 0, updatedAt: 0 };
  const convB = { id: 'c-b1', accountId: 'acct-b', title: 'B', createdAt: 0, updatedAt: 0 };

  beforeEach(() => {
    useChatStore.setState({
      conversations: [],
      activeConversationId: null,
      messages: [],
      streamingMessageId: null,
      streamingPhase: null,
      isSending: false,
      lastConversationByAccount: {},
      currentAccountId: null,
      backgroundTurns: {},
    });
  });

  it('keeps streaming the answer and shows it on return', async () => {
    // Start a turn on account A.
    vi.mocked(api.listChatConversations).mockResolvedValue([convA]);
    vi.mocked(api.getChatMessages).mockResolvedValue([]);
    await useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectConversation('c-a1');

    vi.mocked(api.sendChatMessage).mockResolvedValue({
      userMessage: msg('u-1', 'c-a1', 'user', 'hola'),
      assistantMessage: msg('a-1', 'c-a1', 'assistant'),
    });
    await useChatStore.getState().sendMessage('hola');
    expect(useChatStore.getState().streamingMessageId).toBe('a-1');

    // Switch to account B before the answer arrives.
    vi.mocked(api.listChatConversations).mockResolvedValue([convB]);
    await useChatStore.getState().selectAccount('acct-b');

    // The backend keeps going: tokens (and a phase) arrive for A while B is on
    // screen. They used to be dropped on the floor.
    useChatStore.getState().handlePhase(phaseEvent({ messageId: 'a-1', conversationId: 'c-a1' }));
    useChatStore
      .getState()
      .handleStreamToken(streamEvent({ messageId: 'a-1', conversationId: 'c-a1', token: 'Hola ' }));
    useChatStore
      .getState()
      .handleStreamToken(streamEvent({ messageId: 'a-1', conversationId: 'c-a1', token: 'mundo' }));

    // Back to A. The DB row is still empty — the backend only persists the
    // content when the turn ends — so the UI must fall back to what streamed.
    vi.mocked(api.listChatConversations).mockResolvedValue([convA]);
    vi.mocked(api.getChatMessages).mockResolvedValue([
      msg('u-1', 'c-a1', 'user', 'hola'),
      msg('a-1', 'c-a1', 'assistant'),
    ]);
    await useChatStore.getState().selectAccount('acct-a');

    const s = useChatStore.getState();
    expect(s.messages.find((m) => m.id === 'a-1')?.content).toBe('Hola mundo');
    // And it must still read as in-flight, not as a finished empty answer.
    expect(s.streamingMessageId).toBe('a-1');
    expect(s.streamingPhase).not.toBeNull();
  });

  it('stops reporting progress once the background turn finished', async () => {
    vi.mocked(api.listChatConversations).mockResolvedValue([convA]);
    vi.mocked(api.getChatMessages).mockResolvedValue([]);
    await useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectConversation('c-a1');
    vi.mocked(api.sendChatMessage).mockResolvedValue({
      userMessage: msg('u-1', 'c-a1', 'user', 'hola'),
      assistantMessage: msg('a-1', 'c-a1', 'assistant'),
    });
    await useChatStore.getState().sendMessage('hola');

    vi.mocked(api.listChatConversations).mockResolvedValue([convB]);
    await useChatStore.getState().selectAccount('acct-b');

    useChatStore
      .getState()
      .handleStreamToken(streamEvent({ messageId: 'a-1', conversationId: 'c-a1', token: 'Listo' }));
    useChatStore.getState().handleStreamToken(streamEvent({ messageId: 'a-1', conversationId: 'c-a1', done: true }));

    // Finished while away: the DB now has the answer, so returning shows it
    // with no lingering "generating" state.
    vi.mocked(api.listChatConversations).mockResolvedValue([convA]);
    vi.mocked(api.getChatMessages).mockResolvedValue([msg('a-1', 'c-a1', 'assistant', 'Listo')]);
    await useChatStore.getState().selectAccount('acct-a');

    const s = useChatStore.getState();
    expect(s.messages.find((m) => m.id === 'a-1')?.content).toBe('Listo');
    expect(s.streamingMessageId).toBeNull();
    expect(s.streamingPhase).toBeNull();
  });
});

describe('chatStore research mode', () => {
  const estimate = {
    estimateId: 'est-1',
    emails: 1240,
    batches: 124,
    seconds: 2100,
    mode: 'analysis' as const,
    filter: { subject: 'x' },
  };

  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: null,
      streamingPhase: null,
      researchMode: false,
      researchProgress: null,
      pendingResearch: null,
      inputPrefill: null,
      messages: [],
      isSending: false,
      error: null,
      selectedCategories: ['primary'],
    });
    vi.mocked(api.sendChatMessage).mockResolvedValue({
      userMessage: { ...assistantMessage('user-1'), role: 'user', content: 'q' },
      assistantMessage: assistantMessage('msg-1'),
    });
    vi.mocked(api.estimateResearch).mockResolvedValue(estimate);
  });

  const pending = (content: string) => ({
    content,
    opts: {},
    status: 'ready' as const,
    estimate: { ...estimate, emails: 0 },
    error: null,
  });

  it('switching the chat account drops a pending research and gives its question back', async () => {
    useChatStore.setState({ currentAccountId: 'acct-a', pendingResearch: pending('los correos con Ana') });
    vi.mocked(api.listChatConversations).mockResolvedValue([]);

    await useChatStore.getState().selectAccount('acct-b');

    // The estimate was for acct-a: shown under acct-b it reads as that
    // account's answer.
    expect(useChatStore.getState().pendingResearch).toBeNull();
    expect(useChatStore.getState().inputPrefill?.text).toBe('los correos con Ana');
  });

  it('opening another conversation drops a pending research too', async () => {
    useChatStore.setState({ pendingResearch: pending('los correos con Ana') });
    vi.mocked(api.getChatMessages).mockResolvedValue([]);

    await useChatStore.getState().selectConversation('conv-2');

    expect(useChatStore.getState().pendingResearch).toBeNull();
    expect(useChatStore.getState().inputPrefill?.text).toBe('los correos con Ana');
  });

  it('sends a normal turn when research mode is off', async () => {
    await useChatStore.getState().sendMessage('q');
    expect(vi.mocked(api.sendChatMessage).mock.calls[0][7]).toBe(false);
    expect(api.estimateResearch).not.toHaveBeenCalled();
  });

  it('sends the open PDF with the turn, under the account that owns it', async () => {
    await useChatStore.getState().sendMessage('summarise it', 'thread-1', 'acct-pdf', null, null, 'att-1');
    const call = vi.mocked(api.sendChatMessage).mock.calls[0];
    expect(call[4]).toBe('acct-pdf');
    expect(call[9]).toBe('att-1');
  });

  const draft = {
    kind: 'reply' as const,
    subject: 'Re: Q3 report',
    to: ['ana@example.com'],
    cc: [],
    body: 'The report is attached.',
    replyToEmailId: 'e1',
  };

  it('sends the draft on screen, and that a composer is open', async () => {
    await useChatStore.getState().sendMessage('is it complete?', null, null, null, null, null, draft, true);
    const call = vi.mocked(api.sendChatMessage).mock.calls[0];
    expect(call[10]).toEqual(draft);
    expect(call[11]).toBe(true);
  });

  it('says a composer is open even when its draft is not sent', async () => {
    await useChatStore.getState().sendMessage('what came in today?', null, null, null, null, null, null, true);
    const call = vi.mocked(api.sendChatMessage).mock.calls[0];
    expect(call[10]).toBeNull();
    expect(call[11]).toBe(true);
  });

  it('a retry sends the draft as it is when the retry is pressed', async () => {
    await useChatStore.getState().retryWithCorrection('rep-1', 'too long', null, null, null, null, draft, true);
    const call = vi.mocked(api.sendChatMessage).mock.calls[0];
    expect(call[6]).toEqual({ rejectedMessageId: 'rep-1', reason: 'too long' });
    expect(call[10]).toEqual(draft);
    expect(call[11]).toBe(true);
  });

  it('estimates first and waits for confirmation instead of sending', async () => {
    useChatStore.getState().setResearchMode(true);
    await useChatStore.getState().sendMessage('themes this quarter?');
    expect(api.estimateResearch).toHaveBeenCalledWith('conv-1', 'themes this quarter?', ['primary'], null);
    expect(api.sendChatMessage).not.toHaveBeenCalled();
    const pending = useChatStore.getState().pendingResearch;
    expect(pending?.status).toBe('ready');
    expect(pending?.estimate).toEqual(estimate);
    // Per message: the toggle is spent on this question.
    expect(useChatStore.getState().researchMode).toBe(false);
  });

  it('sends the confirmed research with its estimate', async () => {
    useChatStore.getState().setResearchMode(true);
    await useChatStore.getState().sendMessage('themes this quarter?');
    await useChatStore.getState().confirmResearch();
    const call = vi.mocked(api.sendChatMessage).mock.calls[0];
    expect(call[1]).toBe('themes this quarter?');
    expect(call[7]).toBe(true);
    expect(call[8]).toBe('est-1');
    expect(useChatStore.getState().pendingResearch).toBeNull();
  });

  it('cancelling sends nothing and hands the question back to the input', async () => {
    useChatStore.getState().setResearchMode(true);
    await useChatStore.getState().sendMessage('themes this quarter?');
    useChatStore.getState().cancelResearch();
    expect(api.sendChatMessage).not.toHaveBeenCalled();
    expect(useChatStore.getState().pendingResearch).toBeNull();
    expect(useChatStore.getState().inputPrefill?.text).toBe('themes this quarter?');
  });

  it('shows an estimate that failed', async () => {
    vi.mocked(api.estimateResearch).mockRejectedValue(new Error('AI is disabled'));
    useChatStore.getState().setResearchMode(true);
    await useChatStore.getState().sendMessage('q');
    const pending = useChatStore.getState().pendingResearch;
    expect(pending?.status).toBe('error');
    expect(pending?.error).toContain('AI is disabled');
  });

  it('stops the running research', async () => {
    vi.mocked(api.cancelChatTurn).mockResolvedValue(true);
    useChatStore.setState({ streamingMessageId: 'msg-9' });
    await useChatStore.getState().cancelTurn();
    expect(api.cancelChatTurn).toHaveBeenCalledWith('msg-9');
    expect(useChatStore.getState().turnCancelling).toBe(true);
  });

  it('tracks progress for the in-flight turn and clears it when the turn ends', async () => {
    await useChatStore.getState().sendMessage('q');
    useChatStore.getState().handleResearchProgress({
      messageId: 'msg-1',
      conversationId: 'conv-1',
      stage: 'reading',
      batch: 2,
      batches: 5,
      emailsRead: 20,
      emailsTotal: 50,
    });
    expect(useChatStore.getState().researchProgress?.emailsRead).toBe(20);
    expect(useChatStore.getState().researchStartedAt).not.toBeNull();

    // A late event from another message is ignored.
    useChatStore.getState().handleResearchProgress({
      messageId: 'other',
      conversationId: 'conv-1',
      stage: 'writing',
      batch: 5,
      batches: 5,
      emailsRead: 50,
      emailsTotal: 50,
    });
    expect(useChatStore.getState().researchProgress?.stage).toBe('reading');

    useChatStore.getState().handleStreamToken(streamEvent({ messageId: 'msg-1', done: true }));
    expect(useChatStore.getState().researchProgress).toBeNull();
    expect(useChatStore.getState().turnCancelling).toBe(false);
  });
});

describe('a running turn survives leaving its conversation', () => {
  function msg(id: string, role: 'user' | 'assistant', content = ''): ChatMessage {
    return { ...assistantMessage(id), role, content };
  }
  const progress = {
    messageId: 'msg-1',
    conversationId: 'conv-1',
    stage: 'reading' as const,
    batch: 3,
    batches: 10,
    emailsRead: 30,
    emailsTotal: 100,
  };

  beforeEach(() => {
    vi.clearAllMocks();
    // A research turn mid-flight in conv-1: no answer text yet, only status.
    useChatStore.setState({
      currentAccountId: 'acc-1',
      conversations: [],
      activeConversationId: 'conv-1',
      messages: [msg('user-1', 'user', 'q'), msg('msg-1', 'assistant')],
      streamingMessageId: 'msg-1',
      streamingPhase: 'researching',
      researchProgress: progress,
      backgroundTurns: {},
      isSending: false,
      error: null,
    });
    vi.mocked(api.getChatMessages).mockImplementation(async (_accountId: string, id: string) =>
      id === 'conv-1' ? [msg('user-1', 'user', 'q'), msg('msg-1', 'assistant')] : [],
    );
  });

  it('restores the status when you come back before any new event arrives', async () => {
    // A research batch takes ~20 s: leaving and returning inside that window
    // used to find no background record and show an empty, finished answer.
    await useChatStore.getState().selectConversation('conv-2');
    await useChatStore.getState().selectConversation('conv-1');

    const s = useChatStore.getState();
    expect(s.streamingMessageId).toBe('msg-1');
    expect(s.streamingPhase).toBe('researching');
    expect(s.researchProgress).toEqual(progress);
  });

  it('keeps the status when the open conversation is selected again', async () => {
    await useChatStore.getState().selectConversation('conv-1');

    const s = useChatStore.getState();
    expect(s.streamingMessageId).toBe('msg-1');
    expect(s.streamingPhase).toBe('researching');
    expect(s.researchProgress).toEqual(progress);
  });

  it('keeps research progress that arrives while the conversation is off screen', async () => {
    await useChatStore.getState().selectConversation('conv-2');
    const later = { ...progress, batch: 5, emailsRead: 50 };
    useChatStore.getState().handleResearchProgress(later);
    expect(useChatStore.getState().researchProgress).toBeNull();

    await useChatStore.getState().selectConversation('conv-1');
    expect(useChatStore.getState().researchProgress).toEqual(later);
  });

  it('does not resurrect a turn that finished while you were away', async () => {
    await useChatStore.getState().selectConversation('conv-2');
    useChatStore
      .getState()
      .handleStreamToken(streamEvent({ messageId: 'msg-1', conversationId: 'conv-1', token: 'Informe', done: true }));

    await useChatStore.getState().selectConversation('conv-1');
    const s = useChatStore.getState();
    expect(s.streamingMessageId).toBeNull();
    expect(s.streamingPhase).toBeNull();
    expect(s.researchProgress).toBeNull();
    expect(s.messages.find((m) => m.id === 'msg-1')?.content).toBe('Informe');
  });
});

describe('chat reset on account change', () => {
  const conv = { id: 'c-1', accountId: 'acct-a', title: 'A', createdAt: 0, updatedAt: 0 };

  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      conversations: [conv],
      activeConversationId: 'c-1',
      currentAccountId: 'acct-a',
      resetAccountKey: 'acct-a',
      messages: [],
      streamingMessageId: null,
    });
  });

  it('keeps the chat when the account did not change', () => {
    // The account list reloading (accountsLoading flips) re-runs the App
    // effect for the same account; that emptied the conversation list.
    useChatStore.getState().resetForAccount('acct-a');
    expect(useChatStore.getState().conversations).toEqual([conv]);
    expect(useChatStore.getState().activeConversationId).toBe('c-1');
  });

  it('clears the chat and forgets the account on a real switch, so it reloads', () => {
    useChatStore.getState().resetForAccount('acct-b');
    const s = useChatStore.getState();
    expect(s.conversations).toEqual([]);
    expect(s.activeConversationId).toBeNull();
    // Without this, selectAccount() for the chat's account is a no-op and the
    // list stays empty until the panel is remounted.
    expect(s.currentAccountId).toBeNull();
  });

  it('reloads the list when selectAccount runs after a reset', async () => {
    useChatStore.getState().resetForAccount('acct-b');
    vi.mocked(api.listChatConversations).mockResolvedValue([conv]);
    vi.mocked(api.getChatMessages).mockResolvedValue([]);
    await useChatStore.getState().selectAccount('acct-a');
    expect(api.listChatConversations).toHaveBeenCalledWith('acct-a');
    expect(useChatStore.getState().conversations).toEqual([conv]);
  });
});

describe('the research running anywhere in the app', () => {
  const progress = {
    messageId: 'msg-bg',
    conversationId: 'conv-other',
    stage: 'reading' as const,
    batch: 3,
    batches: 10,
    emailsRead: 30,
    emailsTotal: 100,
  };

  beforeEach(() => {
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: null,
      runningResearch: null,
      backgroundTurns: {},
      researchExitRequested: false,
    });
  });

  it('is tracked whichever conversation it runs in', () => {
    useChatStore.getState().handleResearchProgress(progress);
    expect(useChatStore.getState().runningResearch).toEqual(progress);
  });

  it('ends when its answer is done, even off screen', () => {
    useChatStore.getState().handleResearchProgress(progress);
    useChatStore
      .getState()
      .handleStreamToken(streamEvent({ messageId: 'msg-bg', conversationId: 'conv-other', done: true }));
    expect(useChatStore.getState().runningResearch).toBeNull();
  });

  it('asks before quitting and can be dismissed', () => {
    useChatStore.getState().handleResearchExitRequested();
    expect(useChatStore.getState().researchExitRequested).toBe(true);
    useChatStore.getState().dismissResearchExit();
    expect(useChatStore.getState().researchExitRequested).toBe(false);
  });
});

describe('returning to an account whose research is still running', () => {
  const convA1 = { id: 'c-a1', accountId: 'acct-a', title: 'A1', createdAt: 0, updatedAt: 0 };
  const convA2 = { id: 'c-a2', accountId: 'acct-a', title: 'A2', createdAt: 0, updatedAt: 0 };
  const convB = { id: 'c-b1', accountId: 'acct-b', title: 'B', createdAt: 0, updatedAt: 0 };

  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      conversations: [],
      activeConversationId: null,
      messages: [],
      streamingMessageId: null,
      streamingPhase: null,
      researchProgress: null,
      runningResearch: null,
      lastConversationByAccount: {},
      currentAccountId: null,
      backgroundTurns: {},
    });
    vi.mocked(api.getChatMessages).mockResolvedValue([]);
  });

  it('opens the conversation where the research runs, not the last one visited', async () => {
    vi.mocked(api.listChatConversations).mockResolvedValue([convA1, convA2]);
    await useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectConversation('c-a1');
    // A research runs in c-a1 …
    useChatStore.setState({ streamingMessageId: 'msg-r', streamingPhase: 'researching' });
    // … the user wanders to c-a2, then to another account.
    await useChatStore.getState().selectConversation('c-a2');
    vi.mocked(api.listChatConversations).mockResolvedValue([convB]);
    await useChatStore.getState().selectAccount('acct-b');

    vi.mocked(api.listChatConversations).mockResolvedValue([convA1, convA2]);
    await useChatStore.getState().selectAccount('acct-a');
    expect(useChatStore.getState().activeConversationId).toBe('c-a1');
    expect(useChatStore.getState().streamingPhase).toBe('researching');
  });

  it('falls back to the last conversation when nothing runs there', async () => {
    vi.mocked(api.listChatConversations).mockResolvedValue([convA1, convA2]);
    await useChatStore.getState().selectAccount('acct-a');
    await useChatStore.getState().selectConversation('c-a2');
    vi.mocked(api.listChatConversations).mockResolvedValue([convB]);
    await useChatStore.getState().selectAccount('acct-b');
    vi.mocked(api.listChatConversations).mockResolvedValue([convA1, convA2]);
    await useChatStore.getState().selectAccount('acct-a');
    expect(useChatStore.getState().activeConversationId).toBe('c-a2');
  });
});

describe('an account reset keeps a running turn', () => {
  it('parks the running turn so returning to its conversation shows it', () => {
    useChatStore.setState({
      activeConversationId: 'c-run',
      streamingMessageId: 'msg-run',
      streamingPhase: 'researching',
      messages: [],
      backgroundTurns: {},
      resetAccountKey: 'acct-a',
    });
    useChatStore.getState().resetForAccount('acct-b');
    expect(useChatStore.getState().backgroundTurns['c-run']).toMatchObject({
      messageId: 'msg-run',
      phase: 'researching',
      done: false,
    });
  });
});

describe('retrying a rejected research', () => {
  const estimate = {
    estimateId: 'est-9',
    emails: 40,
    batches: 4,
    seconds: 70,
    mode: 'analysis' as const,
    filter: null,
  };
  const research = {
    nCtx: 16384,
    plannedEmails: 40,
    searchHits: 40,
    semanticHits: 0,
    emailsAnalyzed: 40,
    batches: 4,
    failedBatches: 0,
    findings: 5,
    relevantEmails: 5,
    condenseCalls: 0,
    stopped: false,
    gatherMs: 1,
    mapMs: 1,
    condenseMs: 0,
    reduceMs: 1,
  };

  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: null,
      pendingResearch: null,
      isSending: false,
      rejectedMessageIds: [],
      selectedCategories: ['primary'],
      messages: [
        {
          ...assistantMessage('rep-1'),
          content: 'report',
          trace: {
            route: { mode: 'tools_first', reason: '', matchedKeywords: [], classifier: 'heuristic' },
            toolCalls: [],
            model: 'm',
            totalElapsedMs: 1,
            research,
            steps: [],
          },
        },
      ],
    });
    vi.mocked(api.estimateResearch).mockResolvedValue(estimate);
    vi.mocked(api.sendChatMessage).mockResolvedValue({
      userMessage: { ...assistantMessage('u-2'), role: 'user', content: 'faltan los de marzo' },
      assistantMessage: assistantMessage('msg-2'),
    });
  });

  it('re-estimates a new research with the correction before sending', async () => {
    await useChatStore.getState().retryWithCorrection('rep-1', 'faltan los de marzo');
    expect(api.sendChatMessage).not.toHaveBeenCalled();
    expect(api.estimateResearch).toHaveBeenCalledWith('conv-1', 'faltan los de marzo', ['primary'], {
      rejectedMessageId: 'rep-1',
      reason: 'faltan los de marzo',
    });
    expect(useChatStore.getState().pendingResearch?.status).toBe('ready');
    expect(useChatStore.getState().rejectedMessageIds).toContain('rep-1');
  });

  it('sends it as research, with the correction and the estimate, once confirmed', async () => {
    await useChatStore.getState().retryWithCorrection('rep-1', 'faltan los de marzo');
    await useChatStore.getState().confirmResearch();
    const call = vi.mocked(api.sendChatMessage).mock.calls[0];
    expect(call[6]).toEqual({ rejectedMessageId: 'rep-1', reason: 'faltan los de marzo' });
    expect(call[7]).toBe(true);
    expect(call[8]).toBe('est-9');
  });
});

describe('prefillInput', () => {
  it('queues text for the chat input, with a new nonce each time so a repeat still lands', () => {
    useChatStore.setState({ inputPrefill: null });
    useChatStore.getState().prefillInput('crea un AI lens');
    const first = useChatStore.getState().inputPrefill;
    expect(first?.text).toBe('crea un AI lens');
    useChatStore.getState().prefillInput('crea un AI lens');
    expect(useChatStore.getState().inputPrefill?.nonce).not.toBe(first?.nonce);
  });
});

describe('leaving a conversation with a running turn for a new or deleted one', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      currentAccountId: 'acc-1',
      conversations: [],
      activeConversationId: 'conv-1',
      messages: [{ ...assistantMessage('msg-1'), content: 'partial' }],
      streamingMessageId: 'msg-1',
      streamingPhase: 'generating',
      researchProgress: null,
      backgroundTurns: {},
      isSending: false,
      error: null,
    });
    const conv = { id: 'conv-new', accountId: 'acc-1', title: 'New', createdAt: 0, updatedAt: 0 };
    vi.mocked(api.createChatConversation).mockResolvedValue(conv as never);
    vi.mocked(api.createChatConversationWithThread).mockResolvedValue(conv as never);
    vi.mocked(api.getChatMessages).mockResolvedValue([]);
    vi.mocked(api.deleteChatConversation).mockResolvedValue(undefined as never);
  });

  it.each([
    ['createConversation', () => useChatStore.getState().createConversation('acc-1')],
    ['createConversationFromThread', () => useChatStore.getState().createConversationFromThread('acc-1', 'thread-1')],
  ])('%s frees the input and parks the running turn', async (_name, action) => {
    await action();

    const s = useChatStore.getState();
    expect(s.streamingMessageId).toBeNull();
    expect(s.streamingPhase).toBeNull();
    expect(s.backgroundTurns['conv-1']).toMatchObject({ messageId: 'msg-1', content: 'partial', done: false });
  });

  it.each([
    ['createConversation', () => useChatStore.getState().createConversation('acc-1')],
    ['createConversationFromThread', () => useChatStore.getState().createConversationFromThread('acc-1', 'thread-1')],
  ])('%s asks the input for the caret', async (_name, action) => {
    useChatStore.setState({ focusInputPending: false });
    await action();
    expect(useChatStore.getState().focusInputPending).toBe(true);
  });

  it('deleting the open conversation frees the input', async () => {
    await useChatStore.getState().deleteConversation('conv-1');

    const s = useChatStore.getState();
    expect(s.streamingMessageId).toBeNull();
    expect(s.streamingPhase).toBeNull();
    expect(s.backgroundTurns['conv-1']).toBeUndefined();
  });
});

describe('createConversationFromThread aligns account state before ChatView mounts', () => {
  it('sets currentAccountId when chat has not been opened yet so selectAccount does not wipe the thread card', async () => {
    vi.clearAllMocks();
    useChatStore.setState({
      currentAccountId: null,
      conversations: [],
      lastConversationByAccount: {},
      activeConversationId: null,
      messages: [],
      streamingMessageId: null,
      streamingPhase: null,
      backgroundTurns: {},
      isSending: false,
      error: null,
    });
    const conv = { id: 'conv-thread', accountId: 'acc-1', title: 'Payment failed', createdAt: 1, updatedAt: 1 };
    const sysMsg = {
      ...assistantMessage('sys-1'),
      conversationId: 'conv-thread',
      role: 'system' as const,
      content: 'EMAIL THREAD CONTEXT\n...',
    };
    vi.mocked(api.createChatConversationWithThread).mockResolvedValue(conv as never);
    vi.mocked(api.getChatMessages).mockResolvedValue([sysMsg]);
    vi.mocked(api.listChatConversations).mockResolvedValue([conv] as never);

    await useChatStore.getState().createConversationFromThread('acc-1', 'thread-1');

    // Simulate ChatView's mount effect: `if (currentAccountId !== accountId) selectAccount(accountId)`.
    await useChatStore.getState().selectAccount('acc-1');

    const s = useChatStore.getState();
    expect(s.currentAccountId).toBe('acc-1');
    expect(s.activeConversationId).toBe('conv-thread');
    expect(s.messages).toEqual([sysMsg]);
    expect(s.lastConversationByAccount['acc-1']).toBe('conv-thread');
  });

  it('switches from another account without losing the previous account memory or wiping the new thread', async () => {
    vi.clearAllMocks();
    useChatStore.setState({
      currentAccountId: 'acc-1',
      conversations: [{ id: 'conv-old', accountId: 'acc-1', title: 'Old', createdAt: 0, updatedAt: 0 }],
      lastConversationByAccount: {},
      activeConversationId: 'conv-old',
      messages: [assistantMessage('m-old')],
      streamingMessageId: null,
      streamingPhase: null,
      backgroundTurns: {},
      isSending: false,
      error: null,
    });
    const conv = { id: 'conv-b', accountId: 'acc-2', title: 'Subject B', createdAt: 2, updatedAt: 2 };
    const sysMsg = {
      ...assistantMessage('sys-b'),
      conversationId: 'conv-b',
      role: 'system' as const,
      content: 'EMAIL THREAD CONTEXT\n...',
    };
    vi.mocked(api.createChatConversationWithThread).mockResolvedValue(conv as never);
    vi.mocked(api.getChatMessages).mockResolvedValue([sysMsg]);
    vi.mocked(api.listChatConversations).mockResolvedValue([conv] as never);

    await useChatStore.getState().createConversationFromThread('acc-2', 'thread-b');

    const s = useChatStore.getState();
    expect(s.currentAccountId).toBe('acc-2');
    expect(s.activeConversationId).toBe('conv-b');
    expect(s.messages).toEqual([sysMsg]);
    expect(s.lastConversationByAccount['acc-1']).toBe('conv-old');
    expect(s.lastConversationByAccount['acc-2']).toBe('conv-b');
  });
});

describe('a send that resolves after the conversation changed', () => {
  it('releases the sending lock', async () => {
    vi.clearAllMocks();
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: null,
      messages: [],
      isSending: false,
      error: null,
      backgroundTurns: {},
    });
    vi.mocked(api.sendChatMessage).mockImplementation(async () => {
      useChatStore.setState({ activeConversationId: 'conv-2' });
      return {
        userMessage: { ...assistantMessage('user-1'), role: 'user', content: 'hi' },
        assistantMessage: assistantMessage('msg-1'),
      };
    });

    await useChatStore.getState().sendMessage('hi');

    expect(useChatStore.getState().isSending).toBe(false);
  });
});

describe('tokens that arrive before the send returns the message ids', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      activeConversationId: 'conv-1',
      streamingMessageId: null,
      streamingPhase: null,
      messages: [],
      isSending: false,
      error: null,
      backgroundTurns: {},
      selectedCategories: ['primary'],
    });
  });

  function sendEmitting(...events: ChatStreamEvent[]) {
    vi.mocked(api.sendChatMessage).mockImplementation(async () => {
      for (const e of events) useChatStore.getState().handleStreamToken(e);
      return {
        userMessage: { ...assistantMessage('user-1'), role: 'user', content: 'hi' },
        assistantMessage: assistantMessage('msg-1'),
      };
    });
  }

  it('keeps the streamed text', async () => {
    sendEmitting(streamEvent({ token: 'Hel' }), streamEvent({ token: 'lo' }));
    await useChatStore.getState().sendMessage('hi');

    const s = useChatStore.getState();
    expect(s.messages.find((m) => m.id === 'msg-1')?.content).toBe('Hello');
    expect(s.streamingMessageId).toBe('msg-1');
  });

  it('ends the turn when it already finished (e.g. a fast error)', async () => {
    sendEmitting(streamEvent({ token: '', error: 'No model loaded', done: true }));
    await useChatStore.getState().sendMessage('hi');

    const s = useChatStore.getState();
    expect(s.streamingMessageId).toBeNull();
    expect(s.messages.find((m) => m.id === 'msg-1')?.content).toBe('No model loaded');
    expect(s.error).toBe('No model loaded');
  });
});

describe('a send shows the user text at once', () => {
  function deferred<T>() {
    let resolve!: (v: T) => void;
    let reject!: (e: unknown) => void;
    const promise = new Promise<T>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }
  const saved = () => ({
    userMessage: { ...assistantMessage('user-1'), role: 'user' as const, content: 'hola' },
    assistantMessage: assistantMessage('msg-1'),
  });

  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      currentAccountId: 'acct',
      activeConversationId: 'conv-1',
      conversations: [],
      streamingMessageId: null,
      streamingPhase: null,
      messages: [],
      isSending: false,
      researchMode: false,
      error: null,
      selectedCategories: ['primary'],
    });
  });

  it('puts the user bubble on screen before the backend answers', () => {
    vi.mocked(api.sendChatMessage).mockReturnValue(new Promise(() => {}));
    void useChatStore.getState().sendMessage('hola');
    const { messages, isSending } = useChatStore.getState();
    expect(messages.map((m) => [m.role, m.content])).toEqual([['user', 'hola']]);
    expect(isSending).toBe(true);
  });

  it('swaps the pending bubble for the saved message', async () => {
    vi.mocked(api.sendChatMessage).mockResolvedValue(saved());
    await useChatStore.getState().sendMessage('hola');
    expect(useChatStore.getState().messages.map((m) => m.id)).toEqual(['user-1', 'msg-1']);
  });

  it('takes the pending bubble back when the send fails', async () => {
    vi.mocked(api.sendChatMessage).mockRejectedValue(new Error('db busy'));
    await useChatStore.getState().sendMessage('hola');
    expect(useChatStore.getState().messages).toEqual([]);
    expect(useChatStore.getState().error).toBeTruthy();
  });

  it('creates the conversation itself, and a second click meanwhile is ignored', async () => {
    useChatStore.setState({ activeConversationId: null });
    const created = deferred<unknown>();
    vi.mocked(api.createChatConversation).mockReturnValue(created.promise as never);
    vi.mocked(api.sendChatMessage).mockResolvedValue(saved());

    const first = useChatStore.getState().sendMessage('hola');
    const second = useChatStore.getState().sendMessage('otra');
    expect(useChatStore.getState().messages.map((m) => m.content)).toEqual(['hola']);

    created.resolve({ id: 'conv-new', accountId: 'acct', title: 'New chat', createdAt: 0, updatedAt: 0 });
    await Promise.all([first, second]);

    expect(api.createChatConversation).toHaveBeenCalledTimes(1);
    expect(api.sendChatMessage).toHaveBeenCalledTimes(1);
    expect(vi.mocked(api.sendChatMessage).mock.calls[0][0]).toBe('conv-new');
    expect(useChatStore.getState().activeConversationId).toBe('conv-new');
  });
});

describe('a first research question', () => {
  it('creates its conversation before asking for the estimate', async () => {
    vi.clearAllMocks();
    useChatStore.setState({
      currentAccountId: 'acct',
      activeConversationId: null,
      conversations: [],
      messages: [],
      isSending: false,
      researchMode: true,
      pendingResearch: null,
      selectedCategories: ['primary'],
    });
    vi.mocked(api.createChatConversation).mockResolvedValue({
      id: 'conv-new',
      accountId: 'acct',
      title: 'New chat',
      createdAt: 0,
      updatedAt: 0,
    } as never);
    vi.mocked(api.estimateResearch).mockReturnValue(new Promise(() => {}));
    void useChatStore.getState().sendMessage('todas las facturas de 2025');
    await vi.waitFor(() => expect(vi.mocked(api.estimateResearch).mock.calls[0]?.[0]).toBe('conv-new'));
  });
});

describe('the processing status of a first message', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useChatStore.setState({
      currentAccountId: 'acct',
      activeConversationId: null,
      conversations: [],
      messages: [],
      isSending: false,
      researchMode: false,
      streamingMessageId: null,
      streamingPhase: null,
      backgroundTurns: {},
      earlyStream: {},
      selectedCategories: ['primary'],
    });
    vi.mocked(api.createChatConversation).mockResolvedValue({
      id: 'conv-new',
      accountId: 'acct',
      title: 'New chat',
      createdAt: 0,
      updatedAt: 0,
    } as never);
  });

  it('keeps a phase that arrives during the send', async () => {
    vi.mocked(api.sendChatMessage).mockImplementation(async () => {
      useChatStore
        .getState()
        .handlePhase(phaseEvent({ conversationId: 'conv-new', messageId: 'msg-1', phase: 'retrieving' }));
      return {
        userMessage: { ...assistantMessage('user-1'), conversationId: 'conv-new', role: 'user', content: 'hola' },
        assistantMessage: { ...assistantMessage('msg-1'), conversationId: 'conv-new' },
      };
    });
    await useChatStore.getState().sendMessage('hola');
    expect(useChatStore.getState().streamingMessageId).toBe('msg-1');
    expect(useChatStore.getState().streamingPhase).toBe('retrieving');
  });

  it('shows a phase that arrives after the send returns', async () => {
    vi.mocked(api.sendChatMessage).mockResolvedValue({
      userMessage: { ...assistantMessage('user-1'), conversationId: 'conv-new', role: 'user', content: 'hola' },
      assistantMessage: { ...assistantMessage('msg-1'), conversationId: 'conv-new' },
    });
    await useChatStore.getState().sendMessage('hola');
    useChatStore
      .getState()
      .handlePhase(phaseEvent({ conversationId: 'conv-new', messageId: 'msg-1', phase: 'runningTools' }));
    expect(useChatStore.getState().streamingPhase).toBe('runningTools');
  });
});

describe('a first message while the store has no account yet', () => {
  // Right after an account switch `reset()` clears `currentAccountId` until the
  // surface's `selectAccount` runs again; a click in that gap must still land.
  it('creates its conversation on the account the surface passes', async () => {
    vi.clearAllMocks();
    useChatStore.setState({
      currentAccountId: null,
      activeConversationId: null,
      conversations: [],
      messages: [],
      isSending: false,
      researchMode: false,
      error: null,
      selectedCategories: ['primary'],
    });
    vi.mocked(api.createChatConversation).mockResolvedValue({
      id: 'conv-new',
      accountId: 'acct',
      title: 'New chat',
      createdAt: 0,
      updatedAt: 0,
    } as never);
    vi.mocked(api.sendChatMessage).mockReturnValue(new Promise(() => {}));
    void useChatStore.getState().sendMessage('hola', null, null, null, 'acct');
    await vi.waitFor(() => expect(api.createChatConversation).toHaveBeenCalledWith('acct'));
    expect(useChatStore.getState().error).toBeNull();
  });
});
