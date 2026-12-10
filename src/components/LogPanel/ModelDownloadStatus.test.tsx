// The status bar offers to resume or retry a chat model download that
// stopped; a running download is shown by BackgroundActivityStatus instead.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatModelStatus } from '@/types';

const api = vi.hoisted(() => ({ startModelDownload: vi.fn(), getChatModelStatus: vi.fn(), setPref: vi.fn() }));
vi.mock('@/lib/api', () => api);

import { useAiStore } from '@/stores/aiStore';
import { useChatModelStatusStore } from '@/stores/chatModelStatusStore';
import { useLogStore } from '@/stores/logStore';
import { ModelDownloadStatus } from './ModelDownloadStatus';

let container: HTMLDivElement;
let root: Root;

function notDownloaded(partialBytes: number, downloadable = true): ChatModelStatus {
  return { kind: 'notDownloaded', modelId: 'm', displayName: 'Model', partialBytes, totalBytes: 1000, downloadable };
}

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  api.startModelDownload.mockReset();
  useAiStore.setState({ enabled: true });
  useChatModelStatusStore.setState({ status: null, lastError: null });
  useLogStore.setState({ entries: [] });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render() {
  act(() => root.render(<ModelDownloadStatus />));
  return container.querySelector('[data-testid="model-download-status"]');
}

describe('ModelDownloadStatus', () => {
  it('offers a retry after a failed download, with the reason on hover', () => {
    useChatModelStatusStore.setState({ status: notDownloaded(400), lastError: 'disk full' });
    const el = render();
    expect(el?.textContent).toContain('modelDownload.failed');
    expect(el?.textContent).toContain('modelDownload.retry');
    expect(el?.getAttribute('title')).toContain('disk full');
  });

  it('offers to resume an interrupted download', () => {
    useChatModelStatusStore.setState({ status: notDownloaded(400) });
    const el = render();
    expect(el?.textContent).toContain('modelDownload.interrupted');
    expect(el?.textContent).toContain('modelDownload.resume');
  });

  it('shows nothing when no download was started, for a model outside the catalog or with AI off', () => {
    useChatModelStatusStore.setState({ status: notDownloaded(0) });
    expect(render()).toBeNull();
    useChatModelStatusStore.setState({ status: notDownloaded(400, false) });
    expect(render()).toBeNull();
    useChatModelStatusStore.setState({ status: notDownloaded(400) });
    useAiStore.setState({ enabled: false });
    expect(render()).toBeNull();
  });

  it('resumes the download from what is on disk', async () => {
    api.startModelDownload.mockResolvedValue(undefined);
    useChatModelStatusStore.setState({ status: notDownloaded(400) });
    const button = render()?.querySelector('button');

    await act(async () => button?.click());

    expect(api.startModelDownload).toHaveBeenCalledWith('m');
  });

  it('keeps and logs the reason when the download cannot start', async () => {
    api.startModelDownload.mockRejectedValue(new Error('Not enough disk space'));
    useChatModelStatusStore.setState({ status: notDownloaded(400) });
    const button = render()?.querySelector('button');

    await act(async () => button?.click());

    expect(useChatModelStatusStore.getState().lastError).toBe('Not enough disk space');
    expect(useLogStore.getState().entries.some((e) => e.level === 'error')).toBe(true);
  });
});
