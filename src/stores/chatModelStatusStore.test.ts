// chatModelStatusStore: why the chat cannot answer yet, and what the status
// bar offers for a download that stopped. The decisions are pure functions;
// the store only applies them.

import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatModelStatus, ModelDownloadProgress } from '@/types';

const api = vi.hoisted(() => ({ getChatModelStatus: vi.fn() }));
vi.mock('@/lib/api', () => api);

import {
  chatModelBlocking,
  chatNotice,
  downloadEventAction,
  stoppedDownload,
  useChatModelStatusStore,
} from './chatModelStatusStore';

const downloading: ChatModelStatus = { kind: 'downloading', modelId: 'm', displayName: 'Model' };
const ready: ChatModelStatus = { kind: 'ready', modelId: 'm' };

function notDownloaded(partialBytes = 0, downloadable = true): ChatModelStatus {
  return {
    kind: 'notDownloaded',
    modelId: 'm',
    displayName: 'Model',
    partialBytes,
    totalBytes: 1000,
    downloadable,
  };
}

function event(status: string, modelId = 'm', error?: string): ModelDownloadProgress {
  return { modelId, downloadedBytes: 0, totalBytes: 0, status, error };
}

describe('downloadEventAction', () => {
  it('ignores the download of a model the chat does not use', () => {
    expect(downloadEventAction(downloading, event('error', 'other', 'boom'))).toBeNull();
    expect(downloadEventAction({ kind: 'notApplicable' }, event('complete'))).toBeNull();
  });

  it('keeps the reason of a failed download and asks again', () => {
    expect(downloadEventAction(downloading, event('error', 'm', 'disk full'))).toEqual({
      refresh: true,
      error: 'disk full',
    });
  });

  it('asks again when the download ends', () => {
    expect(downloadEventAction(downloading, event('complete'))).toEqual({ refresh: true });
    expect(downloadEventAction(downloading, event('cancelled'))).toEqual({ refresh: true });
  });

  it('forgets the last failure once a download runs again, asking only if it did not know', () => {
    expect(downloadEventAction(notDownloaded(400), event('downloading'))).toEqual({
      refresh: true,
      clearError: true,
    });
    expect(downloadEventAction(downloading, event('downloading'))).toEqual({ refresh: false, clearError: true });
  });

  it('ignores the checksum step', () => {
    expect(downloadEventAction(downloading, event('verifying'))).toBeNull();
  });
});

describe('chatModelBlocking', () => {
  it('blocks the chat while its model is missing and the AI is on', () => {
    expect(chatModelBlocking(downloading, true)).toBe(true);
    expect(chatModelBlocking(notDownloaded(), true)).toBe(true);
  });

  it('does not block a ready model, another provider, an unknown status or AI turned off', () => {
    expect(chatModelBlocking(ready, true)).toBe(false);
    expect(chatModelBlocking({ kind: 'notApplicable' }, true)).toBe(false);
    expect(chatModelBlocking(null, true)).toBe(false);
    expect(chatModelBlocking(downloading, false)).toBe(false);
  });
});

describe('stoppedDownload', () => {
  it('offers a retry after a failure in this session', () => {
    expect(stoppedDownload(notDownloaded(400), 'disk full', true)).toEqual({
      kind: 'failed',
      modelId: 'm',
      error: 'disk full',
    });
  });

  it('offers to resume what a stopped download left', () => {
    expect(stoppedDownload(notDownloaded(400), null, true)).toEqual({
      kind: 'interrupted',
      modelId: 'm',
      percent: 40,
    });
  });

  /** An upgrading user whose model was never downloaded gets no permanent
   *  warning in the bar; the chat offers the download. */
  it('says nothing when no download was started', () => {
    expect(stoppedDownload(notDownloaded(0), null, true)).toBeNull();
  });

  it('says nothing for a model outside the catalog, a running download or AI turned off', () => {
    expect(stoppedDownload(notDownloaded(400, false), null, true)).toBeNull();
    expect(stoppedDownload(downloading, 'disk full', true)).toBeNull();
    expect(stoppedDownload(notDownloaded(400), null, false)).toBeNull();
  });
});

describe('chatNotice', () => {
  it('follows a running download', () => {
    expect(chatNotice(downloading)).toEqual({ kind: 'downloading', modelId: 'm' });
  });

  it('offers to resume a stopped download', () => {
    expect(chatNotice(notDownloaded(400))).toEqual({ kind: 'interrupted', modelId: 'm', percent: 40 });
  });

  it('offers the download with its size when nothing was downloaded', () => {
    expect(chatNotice(notDownloaded())).toEqual({ kind: 'download', modelId: 'm', name: 'Model', totalBytes: 1000 });
  });

  it('sends a model outside the catalog to Settings', () => {
    expect(chatNotice(notDownloaded(0, false))).toEqual({ kind: 'chooseAnother', name: 'Model' });
  });

  it('says nothing when the model is ready or another provider answers', () => {
    expect(chatNotice(ready)).toBeNull();
    expect(chatNotice({ kind: 'notApplicable' })).toBeNull();
  });
});

describe('useChatModelStatusStore', () => {
  beforeEach(() => {
    api.getChatModelStatus.mockReset();
    useChatModelStatusStore.setState({ status: null, lastError: null });
  });

  it('records a failed download of the configured model and refreshes', async () => {
    useChatModelStatusStore.setState({ status: downloading });
    api.getChatModelStatus.mockResolvedValue(notDownloaded(400));

    useChatModelStatusStore.getState().applyDownloadEvent(event('error', 'm', 'disk full'));
    await vi.waitFor(() => expect(useChatModelStatusStore.getState().status).toEqual(notDownloaded(400)));

    expect(useChatModelStatusStore.getState().lastError).toBe('disk full');
  });

  it('keeps the last status when the backend cannot be read', async () => {
    useChatModelStatusStore.setState({ status: downloading });
    api.getChatModelStatus.mockRejectedValue(new Error('gone'));

    await useChatModelStatusStore.getState().refresh();

    expect(useChatModelStatusStore.getState().status).toEqual(downloading);
  });

  it('drops the failure of a model the user moved away from', async () => {
    useChatModelStatusStore.setState({ status: notDownloaded(400), lastError: 'disk full' });
    api.getChatModelStatus.mockResolvedValue({ kind: 'ready', modelId: 'other' });

    await useChatModelStatusStore.getState().refresh();

    expect(useChatModelStatusStore.getState().lastError).toBeNull();
  });
});
