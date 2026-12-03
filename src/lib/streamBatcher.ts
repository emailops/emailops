import type { ChatStreamEvent } from '@/types';

export interface StreamBatcher {
  /** Enqueue one incoming `chat-stream` event; consecutive token deltas for
   *  the same `(conversationId, messageId)` are coalesced and flushed once per
   *  animation frame so React re-renders at most once per frame (~60 fps)
   *  instead of once per decoded token (~40–80 fps). */
  push: (evt: ChatStreamEvent) => void;
  /** Flush any buffered delta synchronously right now. */
  flush: () => void;
  /** Cancel any scheduled frame and drop pending buffered state (on unmount). */
  cancel: () => void;
}

type FrameScheduler = {
  request: (cb: () => void) => number;
  cancel: (id: number) => void;
};

const defaultScheduler: FrameScheduler = {
  request: (cb) =>
    typeof requestAnimationFrame === 'function' ? requestAnimationFrame(cb) : (setTimeout(cb, 16) as unknown as number),
  cancel: (id) => {
    if (typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(id);
    } else {
      clearTimeout(id);
    }
  },
};

/**
 * Coalesce high-frequency `chat-stream` token deltas into at most one store
 * update per animation frame. Control events (`done`, `error`, `replace`) and
 * message switches flush any buffered tokens immediately in exact order so
 * terminal state, stats, and retries are never delayed or reordered.
 */
export function createStreamBatcher(
  onFlush: (evt: ChatStreamEvent) => void,
  scheduler: FrameScheduler = defaultScheduler,
): StreamBatcher {
  let pending: ChatStreamEvent | null = null;
  let frameId: number | null = null;

  const cancelFrame = () => {
    if (frameId !== null) {
      scheduler.cancel(frameId);
      frameId = null;
    }
  };

  const flush = () => {
    cancelFrame();
    if (pending !== null) {
      const toSend = pending;
      pending = null;
      onFlush(toSend);
    }
  };

  const isCoalesceableDelta = (evt: ChatStreamEvent): boolean => !evt.done && !evt.error && !evt.replace;

  const push = (evt: ChatStreamEvent) => {
    if (!isCoalesceableDelta(evt)) {
      // Flush any earlier buffered delta for the same message (or another
      // message) before delivering a terminal/replace/error event verbatim.
      flush();
      onFlush(evt);
      return;
    }

    if (pending !== null) {
      if (pending.conversationId === evt.conversationId && pending.messageId === evt.messageId) {
        pending = { ...pending, token: pending.token + evt.token };
        return;
      }
      // Different message/conversation started streaming — flush the old one
      // first so ordering is strictly preserved.
      flush();
    }

    pending = evt;
    if (frameId === null) {
      frameId = scheduler.request(() => {
        frameId = null;
        if (pending !== null) {
          const toSend = pending;
          pending = null;
          onFlush(toSend);
        }
      });
    }
  };

  const cancel = () => {
    cancelFrame();
    pending = null;
  };

  return { push, flush, cancel };
}
