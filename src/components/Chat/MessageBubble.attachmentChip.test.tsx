// An attachment chip in an answer opens the attachment in a viewer tab, the
// way the email view does: the viewer fetches the bytes itself, so the chip
// also works for an attachment that was never downloaded to disk.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useEmailStore } from '@/stores/emailStore';
import type { ChatMessage, EmailAttachmentMeta } from '@/types';
import { MessageBubble } from './MessageBubble';

const addLog = vi.fn();
vi.mock('@/stores/logStore', () => ({
  useLogStore: (selector: (s: { addLog: typeof addLog }) => unknown) => selector({ addLog }),
}));

const api = vi.hoisted(() => ({
  getEmailAttachmentMeta: vi.fn(),
  getEmailById: vi.fn(),
  openEmailAttachmentMeta: vi.fn(),
  openAttachmentExternally: vi.fn(),
}));
vi.mock('@/lib/api', async (original) => ({ ...(await original<typeof import('@/lib/api')>()), ...api }));

const META: EmailAttachmentMeta = {
  id: 'att-1',
  emailId: 'e1',
  accountId: 'acc-1',
  providerAttachmentId: 'p1',
  filename: 'report.csv',
  mimeType: 'text/csv',
  fileSize: 245,
  filePath: null,
};

let container: HTMLDivElement;
let root: Root;
const openAttachmentTab = vi.fn(() => Promise.resolve());

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.clearAllMocks();
  useEmailStore.setState({ openAttachmentTab });
  api.getEmailAttachmentMeta.mockResolvedValue(META);
  api.getEmailById.mockResolvedValue({ id: 'e1', senderEmail: 'alex@example.com' });
  api.openAttachmentExternally.mockResolvedValue(undefined);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function answer(content: string, referencedAttachmentIds: string[]): ChatMessage {
  return {
    id: 'm1',
    conversationId: 'c1',
    role: 'assistant',
    content,
    sources: [],
    model: null,
    tokenCount: null,
    latencyMs: null,
    createdAt: 0,
    trace: {
      route: { mode: 'tools_first', reason: '', matchedKeywords: [], classifier: 'test' },
      toolCalls: [],
      model: 'test',
      totalElapsedMs: 1,
      steps: [],
      referencedAttachmentIds,
    },
  };
}

async function clickChip(content: string, referencedAttachmentIds: string[]) {
  act(() => {
    root.render(
      <MessageBubble message={answer(content, referencedAttachmentIds)} isStreaming={false} accountId="acc-1" />,
    );
  });
  const chip = Array.from(container.querySelectorAll('button')).find((b) => b.textContent === 'report.csv');
  if (!chip) throw new Error('attachment chip not rendered');
  await act(async () => {
    chip.click();
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
}

describe('MessageBubble — attachment chip', () => {
  it('opens an email attachment in a viewer tab, downloaded or not', async () => {
    await clickChip('See [report.csv](attachment://meta/att-1).', ['meta/att-1']);

    expect(api.getEmailAttachmentMeta).toHaveBeenCalledWith('acc-1', 'att-1');
    expect(openAttachmentTab).toHaveBeenCalledWith(META, 'alex@example.com');
    expect(api.openEmailAttachmentMeta).not.toHaveBeenCalled();
  });

  it('logs the failure when the attachment is not found', async () => {
    api.getEmailAttachmentMeta.mockRejectedValue(new Error('not found'));
    api.openAttachmentExternally.mockRejectedValue(new Error('not found'));
    await clickChip('See [report.csv](attachment://meta/att-1).', ['meta/att-1']);

    expect(openAttachmentTab).not.toHaveBeenCalled();
    expect(addLog).toHaveBeenCalledWith('error', 'chat', expect.stringContaining('Failed to open attachment'));
  });

  it('opens a rule-matched attachment with the default app', async () => {
    await clickChip('See [report.csv](attachment://attach/dl-1).', ['attach/dl-1']);

    expect(api.openAttachmentExternally).toHaveBeenCalledWith('acc-1', 'dl-1', false);
    expect(openAttachmentTab).not.toHaveBeenCalled();
  });

  it('drops attachment links not present in the turn allowlist', () => {
    act(() => {
      root.render(
        <MessageBubble
          message={answer('See [report.csv](attachment://meta/att-unseen).', [])}
          isStreaming={false}
          accountId="acc-1"
        />,
      );
    });
    const chip = Array.from(container.querySelectorAll('button')).find((b) => b.textContent === 'report.csv');
    expect(chip).toBeUndefined();
    expect(container.textContent).toContain('report.csv');
  });
});
