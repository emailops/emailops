import type { ChatConversation } from '@/types';

/** How many conversations the chat panel's picker lists. */
export const PICKER_CONVERSATION_LIMIT = 20;

/**
 * The conversations the chat panel's picker lists: the most recent ones, plus
 * the open one when it is older, so the picker can still show it selected.
 * `conversations` comes most recent first. The full history stays in the chat
 * view's list.
 */
export function pickerConversations(conversations: ChatConversation[], activeId: string | null): ChatConversation[] {
  const recent = conversations.slice(0, PICKER_CONVERSATION_LIMIT);
  if (!activeId || recent.some((c) => c.id === activeId)) return recent;
  const active = conversations.find((c) => c.id === activeId);
  return active ? [...recent, active] : recent;
}
