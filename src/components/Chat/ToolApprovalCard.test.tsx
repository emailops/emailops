// Before the chat calls another app's tool the bubble asks: nothing is sent
// until the user allows it, and what they read is what would be sent.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useChatStore } from '@/stores/chatStore';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock('@/stores/logStore', () => ({
  useLogStore: (selector: (s: { addLog: () => void }) => unknown) => selector({ addLog: () => {} }),
}));

const answerToolApproval = vi.hoisted(() =>
  vi.fn<(requestId: string, approved: boolean, always?: boolean) => Promise<boolean>>(),
);
vi.mock('@/lib/api', async (original) => ({
  ...(await original<typeof import('@/lib/api')>()),
  answerToolApproval: (...args: [string, boolean, boolean?]) => answerToolApproval(...args),
}));

import { ToolApprovalCard } from './ToolApprovalCard';

let container: HTMLDivElement;
let root: Root;

const request = {
  conversationId: 'c1',
  messageId: 'm1',
  requestId: 'r1',
  tool: 'notes__lookup',
  arguments: { id: 'T-1', note: 'a\u200Bb' },
};

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.clearAllMocks();
  answerToolApproval.mockResolvedValue(true);
  useChatStore.setState({ pendingApprovals: { m1: request } });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  useChatStore.setState({ pendingApprovals: {} });
});

const q = (id: string) => container.querySelector<HTMLElement>(`[data-testid="${id}"]`);

function render(messageId = 'm1') {
  act(() => root.render(<ToolApprovalCard messageId={messageId} />));
}

describe('ToolApprovalCard', () => {
  it('shows the server, the tool and the arguments that would be sent', () => {
    render();

    expect(q('chat-tool-approval-server')?.textContent).toBe('notes');
    expect(q('chat-tool-approval-tool')?.textContent).toBe('lookup');
    expect(q('chat-tool-approval-arguments')?.textContent).toContain('"id": "T-1"');
  });

  it('writes out an invisible character in the arguments', () => {
    render();

    expect(q('chat-tool-approval-arguments')?.textContent).toContain('a\\u{200B}b');
  });

  it('renders nothing for a message with no pending request', () => {
    render('m2');

    expect(q('chat-tool-approval')).toBeNull();
  });

  it('gives no button the focus when it appears', () => {
    render();

    expect(container.contains(document.activeElement)).toBe(false);
  });

  it('answers yes when the user allows the call', async () => {
    render();

    await act(async () => q('chat-tool-approval-allow')?.click());

    expect(answerToolApproval).toHaveBeenCalledWith('r1', true);
  });

  it('answers yes and asks to remember it when the user always allows the tool', async () => {
    render();

    await act(async () => q('chat-tool-approval-always')?.click());

    expect(answerToolApproval).toHaveBeenCalledTimes(1);
    expect(answerToolApproval).toHaveBeenCalledWith('r1', true, true);
  });

  it('answers no when the user denies the call', async () => {
    render();

    await act(async () => q('chat-tool-approval-deny')?.click());

    expect(answerToolApproval).toHaveBeenCalledWith('r1', false);
  });

  it('answers once: the buttons are off while the answer is on its way', async () => {
    render();

    await act(async () => q('chat-tool-approval-allow')?.click());
    await act(async () => q('chat-tool-approval-deny')?.click());

    expect(answerToolApproval).toHaveBeenCalledTimes(1);
  });

  it('goes away when the request closes', () => {
    render();

    act(() => useChatStore.getState().handleToolApprovalClosed({ messageId: 'm1', requestId: 'r1' }));

    expect(q('chat-tool-approval')).toBeNull();
  });
});
