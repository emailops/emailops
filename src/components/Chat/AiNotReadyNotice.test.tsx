// The chat says why it cannot answer while its model is missing: the download
// with its progress, a stopped download to resume, the model to download, or
// a model to pick in Settings.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatModelStatus } from '@/types';

const api = vi.hoisted(() => ({ startModelDownload: vi.fn(), getChatModelStatus: vi.fn(), setPref: vi.fn() }));
vi.mock('@/lib/api', () => api);

import { useActivityStore } from '@/stores/activityStore';
import { useAiStore } from '@/stores/aiStore';
import { useChatModelStatusStore } from '@/stores/chatModelStatusStore';
import { useLogStore } from '@/stores/logStore';
import { AiNotReadyNotice } from './AiNotReadyNotice';

let container: HTMLDivElement;
let root: Root;

function notDownloaded(partialBytes: number, downloadable = true): ChatModelStatus {
  return {
    kind: 'notDownloaded',
    modelId: 'm',
    displayName: 'Model',
    partialBytes,
    totalBytes: 5_700_000_000,
    downloadable,
  };
}

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  api.startModelDownload.mockReset();
  useAiStore.setState({ enabled: true });
  useChatModelStatusStore.setState({ status: null, lastError: null });
  useActivityStore.setState({ activities: [], progress: {} });
  useLogStore.setState({ entries: [] });
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render() {
  act(() => root.render(<AiNotReadyNotice />));
  return container.querySelector('[data-testid="ai-not-ready-notice"]');
}

describe('AiNotReadyNotice', () => {
  it('follows the download with its percentage', () => {
    useChatModelStatusStore.setState({ status: { kind: 'downloading', modelId: 'm', displayName: 'Model' } });
    useActivityStore.setState({ progress: { 'modelDownload:m': { current: 42, total: 100, unit: 'bytes' } } });
    const el = render();
    expect(el?.textContent).toContain('aiNotReady.downloading');
    expect(el?.textContent).toContain('42%');
  });

  it('says the model is being checked once the bytes are in', () => {
    useChatModelStatusStore.setState({ status: { kind: 'downloading', modelId: 'm', displayName: 'Model' } });
    useActivityStore.setState({
      progress: { 'modelDownload:m': { current: 100, total: 100, unit: 'bytes', phase: 'verifying' } },
    });
    const el = render();
    expect(el?.textContent).toContain('aiNotReady.verifying');
    expect(el?.textContent).not.toContain('%');
  });

  it('offers to resume a stopped download', () => {
    useChatModelStatusStore.setState({ status: notDownloaded(400) });
    const el = render();
    expect(el?.textContent).toContain('aiNotReady.interrupted');
    expect(el?.querySelector('button')?.textContent).toContain('aiNotReady.resume');
  });

  it('offers the download when nothing was downloaded', () => {
    useChatModelStatusStore.setState({ status: notDownloaded(0) });
    const el = render();
    expect(el?.textContent).toContain('aiNotReady.needsModel');
    expect(el?.querySelector('button')?.textContent).toContain('aiNotReady.download');
  });

  it('sends a model outside the catalog to Settings, with no button', () => {
    useChatModelStatusStore.setState({ status: notDownloaded(0, false) });
    const el = render();
    expect(el?.textContent).toContain('aiNotReady.chooseAnother');
    expect(el?.querySelector('button')).toBeNull();
  });

  it('asks for a chat model when none is configured', () => {
    useChatModelStatusStore.setState({
      status: { ...notDownloaded(0, false), modelId: '', displayName: '' } as ChatModelStatus,
    });
    const el = render();
    expect(el?.textContent).toContain('aiNotReady.chooseModel');
  });

  it('shows nothing when the model is ready or AI is off', () => {
    useChatModelStatusStore.setState({ status: { kind: 'ready', modelId: 'm' } });
    expect(render()).toBeNull();
    useChatModelStatusStore.setState({ status: notDownloaded(0) });
    useAiStore.setState({ enabled: false });
    expect(render()).toBeNull();
  });

  it('starts the download and keeps the reason when it cannot start', async () => {
    api.startModelDownload.mockRejectedValue(new Error('Not enough disk space'));
    useChatModelStatusStore.setState({ status: notDownloaded(0) });
    const button = render()?.querySelector('button');

    await act(async () => button?.click());

    expect(api.startModelDownload).toHaveBeenCalledWith('m');
    expect(useChatModelStatusStore.getState().lastError).toBe('Not enough disk space');
    expect(useLogStore.getState().entries.some((e) => e.level === 'error')).toBe(true);
  });
});
