// While the chat model is still downloading or missing, nothing can be sent:
// the chat input and the conversation starters are disabled, in the side
// panel and in the full chat view alike.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
const api = vi.hoisted(() => ({
  prewarmChat: vi.fn(async () => {}),
  listChatConversations: vi.fn(async () => []),
  getChatMessages: vi.fn(async () => []),
  getChatModelStatus: vi.fn(),
  setPref: vi.fn(),
}));
vi.mock('@/lib/api', () => api);
vi.mock('@/components/shared/Select', () => ({ Select: () => null }));
vi.mock('@/stores/viewContextStore', () => ({ useChatViewContext: () => null }));
vi.mock('./ChatAccountPicker', () => ({ ChatAccountPicker: () => null }));
vi.mock('./ConversationList', () => ({ ConversationList: () => null }));
vi.mock('./OtherAccountContextNotice', () => ({ OtherAccountContextNotice: () => null }));
vi.mock('./MessageList', () => ({ MessageList: () => null }));
vi.mock('./ChatStarters', () => ({
  ChatStarters: ({ disabled }: { disabled?: boolean }) => (
    <div data-testid="starters" data-disabled={String(disabled)} />
  ),
}));
vi.mock('./ChatInput', () => ({
  ChatInput: ({ disabled }: { disabled?: boolean }) => <div data-testid="input" data-disabled={String(disabled)} />,
}));

import { useAiStore } from '@/stores/aiStore';
import { useChatModelStatusStore } from '@/stores/chatModelStatusStore';
import { useChatStore } from '@/stores/chatStore';
import { ChatPanel } from './ChatPanel';
import { ChatView } from './ChatView';

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  useChatStore.setState({
    currentAccountId: 'a1',
    resetAccountKey: null,
    conversations: [],
    activeConversationId: null,
    categoriesLoaded: true,
    messages: [],
    isSending: false,
    streamingMessageId: null,
  });
  useAiStore.setState({ enabled: true });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const surfaces = {
  panel: () => (
    <ChatPanel accountId="a1" onAccountChange={() => {}} context={null} onClose={() => {}} onExpand={() => {}} />
  ),
  view: () => <ChatView accountId="a1" onAccountChange={() => {}} />,
};

function disabledFlags() {
  return [...container.querySelectorAll('[data-testid="input"], [data-testid="starters"]')].map((el) =>
    el.getAttribute('data-disabled'),
  );
}

describe.each(Object.entries(surfaces))('the %s chat while its model is missing', (_name, Surface) => {
  it('disables the input and the starters during the download', async () => {
    useChatModelStatusStore.setState({ status: { kind: 'downloading', modelId: 'm', displayName: 'Model' } });

    await act(async () => root.render(<Surface />));

    expect(disabledFlags().length).toBeGreaterThan(0);
    expect(disabledFlags().every((d) => d === 'true')).toBe(true);
    expect(container.querySelector('[data-testid="ai-not-ready-notice"]')).not.toBeNull();
  });

  it('enables them once the model is ready', async () => {
    useChatModelStatusStore.setState({ status: { kind: 'ready', modelId: 'm' } });

    await act(async () => root.render(<Surface />));

    expect(disabledFlags().length).toBeGreaterThan(0);
    expect(disabledFlags().every((d) => d === 'false')).toBe(true);
    expect(container.querySelector('[data-testid="ai-not-ready-notice"]')).toBeNull();
  });
});
