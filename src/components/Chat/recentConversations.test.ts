import { describe, expect, it } from 'vitest';
import type { ChatConversation } from '@/types';
import { PICKER_CONVERSATION_LIMIT, pickerConversations } from './recentConversations';

function conversation(n: number): ChatConversation {
  return { id: `c${n}`, accountId: 'acc-1', title: `Chat ${n}`, createdAt: 0, updatedAt: 1000 - n };
}

/** `count` conversations, most recent first, the way the store holds them. */
function history(count: number): ChatConversation[] {
  return Array.from({ length: count }, (_, i) => conversation(i + 1));
}

describe('pickerConversations', () => {
  it('keeps a short history whole', () => {
    const all = history(3);
    expect(pickerConversations(all, null)).toEqual(all);
  });

  it('shows only the most recent of a long history', () => {
    const shown = pickerConversations(history(50), null);
    expect(shown).toHaveLength(PICKER_CONVERSATION_LIMIT);
    expect(shown.map((c) => c.id)).toEqual(history(PICKER_CONVERSATION_LIMIT).map((c) => c.id));
  });

  it('adds the open conversation when it is older than the ones shown', () => {
    const shown = pickerConversations(history(50), 'c40');
    expect(shown).toHaveLength(PICKER_CONVERSATION_LIMIT + 1);
    expect(shown[shown.length - 1].id).toBe('c40');
  });

  it('does not repeat the open conversation when it is already shown', () => {
    const shown = pickerConversations(history(50), 'c2');
    expect(shown.filter((c) => c.id === 'c2')).toHaveLength(1);
    expect(shown).toHaveLength(PICKER_CONVERSATION_LIMIT);
  });
});
