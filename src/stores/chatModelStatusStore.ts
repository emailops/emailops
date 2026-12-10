// What the configured chat model of the embedded runtime is doing — ready,
// downloading, stopped half-way — so the chat and the status bar can say why
// the AI is not answering yet. The backend computes it from disk and memory
// (`get_chat_model_status`); `useChatModelStatusFeed` keeps it current.

import { create } from 'zustand';
import * as api from '@/lib/api';
import { useAiStore } from '@/stores/aiStore';
import type { ChatModelStatus, ModelDownloadProgress } from '@/types';

/** What a `model-download-progress` event means for the stored status. */
export interface DownloadEventAction {
  /** Ask the backend again: the download started, ended or failed. */
  refresh: boolean;
  /** The download failed with this message. */
  error?: string;
  /** A download is running again: forget the last failure. */
  clearError?: boolean;
}

function configuredModelId(status: ChatModelStatus | null): string | null {
  return status && status.kind !== 'notApplicable' ? status.modelId : null;
}

/** How the store reacts to a download event; `null` ignores it (another
 *  model's download, or a verification step that changes nothing). */
export function downloadEventAction(
  status: ChatModelStatus | null,
  event: ModelDownloadProgress,
): DownloadEventAction | null {
  if (event.modelId !== configuredModelId(status)) return null;
  switch (event.status) {
    case 'error':
      return { refresh: true, error: event.error ?? '' };
    case 'complete':
    case 'cancelled':
      return { refresh: true };
    case 'downloading':
      return { refresh: status?.kind !== 'downloading', clearError: true };
    default:
      return null;
  }
}

/** The chat cannot answer: the AI is on and its chat model is not on disk. */
export function chatModelBlocking(status: ChatModelStatus | null, aiEnabled: boolean): boolean {
  return aiEnabled && (status?.kind === 'downloading' || status?.kind === 'notDownloaded');
}

/** `chatModelBlocking` for the current status and AI switch, as a hook. */
export function useChatModelBlocking(): boolean {
  const { enabled } = useAiStore();
  const status = useChatModelStatusStore((s) => s.status);
  return chatModelBlocking(status, enabled);
}

function percentOf(part: number, total: number): number {
  return total > 0 ? Math.floor((part / total) * 100) : 0;
}

export type StoppedDownload =
  | { kind: 'failed'; modelId: string; error: string }
  | { kind: 'interrupted'; modelId: string; percent: number };

/** The status-bar line for a download that stopped, or `null` when there is
 *  nothing to resume: no download was ever started, or the model cannot be
 *  downloaded at all. */
export function stoppedDownload(
  status: ChatModelStatus | null,
  lastError: string | null,
  aiEnabled: boolean,
): StoppedDownload | null {
  if (!aiEnabled || status?.kind !== 'notDownloaded' || !status.downloadable) return null;
  if (lastError !== null) return { kind: 'failed', modelId: status.modelId, error: lastError };
  if (status.partialBytes > 0) {
    return { kind: 'interrupted', modelId: status.modelId, percent: percentOf(status.partialBytes, status.totalBytes) };
  }
  return null;
}

export type ChatNotice =
  | { kind: 'downloading'; modelId: string }
  | { kind: 'interrupted'; modelId: string; percent: number }
  | { kind: 'download'; modelId: string; name: string; totalBytes: number }
  | { kind: 'chooseAnother'; name: string };

/** What the chat says while its model is missing; `null` when it is ready or
 *  another provider answers. */
export function chatNotice(status: ChatModelStatus | null): ChatNotice | null {
  if (status?.kind === 'downloading') return { kind: 'downloading', modelId: status.modelId };
  if (status?.kind !== 'notDownloaded') return null;
  if (!status.downloadable) return { kind: 'chooseAnother', name: status.displayName };
  if (status.partialBytes > 0) {
    return { kind: 'interrupted', modelId: status.modelId, percent: percentOf(status.partialBytes, status.totalBytes) };
  }
  return { kind: 'download', modelId: status.modelId, name: status.displayName, totalBytes: status.totalBytes };
}

interface ChatModelStatusStore {
  status: ChatModelStatus | null;
  /** Why the configured model's last download in this session failed. */
  lastError: string | null;
  /** Re-read the status from the backend. */
  refresh: () => Promise<void>;
  applyDownloadEvent: (event: ModelDownloadProgress) => void;
  /** A download could not even start (no disk space, too little memory). */
  recordError: (message: string) => void;
}

export const useChatModelStatusStore = create<ChatModelStatusStore>((set, get) => ({
  status: null,
  lastError: null,
  refresh: async () => {
    try {
      const status = await api.getChatModelStatus();
      // A failure belongs to the model it happened to; another model starts clean.
      const sameModel = configuredModelId(status) === configuredModelId(get().status);
      set(sameModel ? { status } : { status, lastError: null });
    } catch {
      // Best-effort, like the rest of the status bar: keep the last known state.
    }
  },
  applyDownloadEvent: (event) => {
    const action = downloadEventAction(get().status, event);
    if (!action) return;
    if (action.error !== undefined) set({ lastError: action.error });
    if (action.clearError) set({ lastError: null });
    if (action.refresh) void get().refresh();
  },
  recordError: (message) => set({ lastError: message }),
}));
