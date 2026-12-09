// At startup the app resets the chat for the active account in an effect that
// runs right after the panel's own, in the same commit. The panel has already
// asked for the conversation list by then; it must end up on screen anyway.

import { act, useEffect } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
const api = vi.hoisted(() => ({
  prewarmChat: vi.fn(async () => {}),
  listChatConversations: vi.fn(),
  getChatMessages: vi.fn(async () => []),
}));
vi.mock('@/lib/api', () => api);
vi.mock('@/components/shared/Select', () => ({ Select: () => null }));
vi.mock('@/stores/viewContextStore', () => ({ useChatViewContext: () => null }));
vi.mock('./ChatAccountPicker', () => ({ ChatAccountPicker: () => null }));
vi.mock('./ChatStarters', () => ({ ChatStarters: () => null }));
vi.mock('./OtherAccountContextNotice', () => ({ OtherAccountContextNotice: () => null }));
vi.mock('./MessageList', () => ({ MessageList: () => null }));
vi.mock('./ChatInput', () => ({ ChatInput: () => null }));

import { useChatStore } from '@/stores/chatStore';
import { ChatPanel } from './ChatPanel';

const conversation = { id: 'c-1', accountId: 'a1', title: 'Chat', createdAt: 0, updatedAt: 0 };

/** The app shell: its effect runs after the panel's, as a parent's does. */
function Shell() {
  useEffect(() => {
    useChatStore.getState().resetForAccount('a1');
  }, []);
  return <ChatPanel accountId="a1" onAccountChange={() => {}} context={null} onClose={() => {}} onExpand={() => {}} />;
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.clearAllMocks();
  useChatStore.setState({
    currentAccountId: null,
    resetAccountKey: null,
    conversations: [],
    activeConversationId: null,
    categoriesLoaded: true,
    messages: [],
  });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe('ChatPanel — chat reset in the commit that mounts it', () => {
  it('still loads the conversation list', async () => {
    api.listChatConversations.mockResolvedValue([conversation]);

    await act(async () => {
      root.render(<Shell />);
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

    expect(useChatStore.getState().conversations).toEqual([conversation]);
  });
});
