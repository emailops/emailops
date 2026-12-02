import { describe, expect, it, vi } from 'vitest';
import type { ChatStreamEvent } from '@/types';
import { createStreamBatcher } from './streamBatcher';

function evt(overrides: Partial<ChatStreamEvent>): ChatStreamEvent {
  return {
    messageId: 'm1',
    conversationId: 'c1',
    token: '',
    done: false,
    ...overrides,
  };
}

function makeManualScheduler() {
  let nextId = 1;
  const callbacks = new Map<number, () => void>();
  return {
    scheduler: {
      request: (cb: () => void) => {
        const id = nextId++;
        callbacks.set(id, cb);
        return id;
      },
      cancel: (id: number) => {
        callbacks.delete(id);
      },
    },
    tick: () => {
      const current = [...callbacks.values()];
      callbacks.clear();
      for (const cb of current) cb();
    },
    pendingFrames: () => callbacks.size,
  };
}

describe('createStreamBatcher', () => {
  it('coalesces consecutive deltas for the same message into a single frame flush', () => {
    const flushed: ChatStreamEvent[] = [];
    const { scheduler, tick, pendingFrames } = makeManualScheduler();
    const batcher = createStreamBatcher((e) => flushed.push(e), scheduler);

    batcher.push(evt({ token: 'Hello' }));
    batcher.push(evt({ token: ' ' }));
    batcher.push(evt({ token: 'world' }));

    expect(flushed).toHaveLength(0);
    expect(pendingFrames()).toBe(1);

    tick();

    expect(flushed).toEqual([evt({ token: 'Hello world' })]);
    expect(pendingFrames()).toBe(0);
  });

  it('flushes buffered deltas synchronously before delivering done, error, or replace events', () => {
    const flushed: ChatStreamEvent[] = [];
    const { scheduler, pendingFrames } = makeManualScheduler();
    const batcher = createStreamBatcher((e) => flushed.push(e), scheduler);

    batcher.push(evt({ token: 'Part 1 ' }));
    batcher.push(evt({ token: 'Part 2' }));
    batcher.push(evt({ token: '', done: true, tokenCount: 12, latencyMs: 350 }));

    expect(pendingFrames()).toBe(0);
    expect(flushed).toEqual([
      evt({ token: 'Part 1 Part 2' }),
      evt({ token: '', done: true, tokenCount: 12, latencyMs: 350 }),
    ]);

    batcher.push(evt({ token: 'wrong' }));
    batcher.push(evt({ token: 'corrected', replace: true }));
    expect(flushed.slice(2)).toEqual([evt({ token: 'wrong' }), evt({ token: 'corrected', replace: true })]);
  });

  it('flushes the previous message before buffering tokens for a different message', () => {
    const flushed: ChatStreamEvent[] = [];
    const { scheduler, tick } = makeManualScheduler();
    const batcher = createStreamBatcher((e) => flushed.push(e), scheduler);

    batcher.push(evt({ conversationId: 'c1', messageId: 'm1', token: 'A' }));
    batcher.push(evt({ conversationId: 'c2', messageId: 'm2', token: 'B' }));

    expect(flushed).toEqual([evt({ conversationId: 'c1', messageId: 'm1', token: 'A' })]);
    tick();
    expect(flushed).toEqual([
      evt({ conversationId: 'c1', messageId: 'm1', token: 'A' }),
      evt({ conversationId: 'c2', messageId: 'm2', token: 'B' }),
    ]);
  });

  it('cancels pending frames cleanly on unmount', () => {
    const onFlush = vi.fn();
    const { scheduler, tick, pendingFrames } = makeManualScheduler();
    const batcher = createStreamBatcher(onFlush, scheduler);

    batcher.push(evt({ token: 'buffered' }));
    expect(pendingFrames()).toBe(1);
    batcher.cancel();
    expect(pendingFrames()).toBe(0);
    tick();
    expect(onFlush).not.toHaveBeenCalled();
  });
});
