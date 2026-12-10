import { listen } from '@tauri-apps/api/event';
import { useEffect } from 'react';
import { useChatModelStatusStore } from '@/stores/chatModelStatusStore';
import type { ModelDownloadProgress } from '@/types';

function isDownloadProgress(payload: unknown): payload is ModelDownloadProgress {
  if (typeof payload !== 'object' || payload === null) return false;
  const p = payload as Record<string, unknown>;
  return typeof p.modelId === 'string' && typeof p.status === 'string';
}

/** Keep the chat model status current: read it on mount, again whenever the
 *  AI settings are saved, and follow the configured model's download. Mount
 *  once, at the app root. */
export function useChatModelStatusFeed() {
  const refresh = useChatModelStatusStore((s) => s.refresh);
  const applyDownloadEvent = useChatModelStatusStore((s) => s.applyDownloadEvent);
  useEffect(() => {
    void refresh();
    const unlisten = [
      listen('ai-config-updated', () => void refresh()),
      listen<unknown>('model-download-progress', ({ payload }) => {
        if (isDownloadProgress(payload)) applyDownloadEvent(payload);
      }),
    ];
    return () => {
      for (const p of unlisten) void p.then((off) => off());
    };
  }, [refresh, applyDownloadEvent]);
}
