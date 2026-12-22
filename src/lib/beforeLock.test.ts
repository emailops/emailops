import { beforeEach, describe, expect, it } from 'vitest';
import { useLogStore } from '@/stores/logStore';
import { delayLock, onBeforeLock, saveBeforeLock } from './beforeLock';

beforeEach(() => useLogStore.setState({ entries: [] }));

describe('saveBeforeLock', () => {
  it('waits for every saver, and a failing one stops nobody', async () => {
    const done: string[] = [];
    const stops = [
      onBeforeLock(async () => {
        throw new Error('disk full');
      }),
      onBeforeLock(async () => {
        await Promise.resolve();
        done.push('draft');
      }),
    ];

    await saveBeforeLock();

    expect(done).toEqual(['draft']);
    expect(useLogStore.getState().entries[0]?.message).toContain('disk full');
    for (const stop of stops) stop();
  });

  it('waits for a send under way, then saves what it left behind', async () => {
    const order: string[] = [];
    let send: () => void = () => {};
    delayLock(
      new Promise<void>((resolve) => {
        send = resolve;
      }).then(() => order.push('sent')),
    );
    const stop = onBeforeLock(async () => order.push('saved'));

    const saving = saveBeforeLock().then(() => order.push('lock'));
    await Promise.resolve();
    expect(order).toEqual(['saved']);
    send();
    await saving;

    expect(order).toEqual(['saved', 'sent', 'saved', 'lock']);
    stop();
  });

  it('is not held up by work that failed', async () => {
    delayLock(Promise.reject(new Error('refused')));
    await saveBeforeLock();
  });

  it('forgets a saver once it is unregistered', async () => {
    let calls = 0;
    const stop = onBeforeLock(async () => {
      calls += 1;
    });
    stop();
    await saveBeforeLock();
    expect(calls).toBe(0);
  });
});
