import type { ChatToolApprovalClosedEvent, ChatToolApprovalEvent } from '@/lib/api';

/** Pending approval cards, by the assistant message whose turn is waiting. */
export type PendingApprovals = Record<string, ChatToolApprovalEvent>;

/** Whether a `chat-tool-approval` payload has the shape the card needs. */
export function isToolApprovalEvent(e: unknown): e is ChatToolApprovalEvent {
  if (typeof e !== 'object' || e === null) return false;
  const o = e as Record<string, unknown>;
  return (
    typeof o.conversationId === 'string' &&
    typeof o.messageId === 'string' &&
    typeof o.requestId === 'string' &&
    typeof o.tool === 'string'
  );
}

/** `pending` with the card for a new request. A turn asks one at a time, so a
 *  later request of the same message replaces the earlier one. */
export function withToolApproval(pending: PendingApprovals, evt: ChatToolApprovalEvent): PendingApprovals {
  return { ...pending, [evt.messageId]: evt };
}

/** `pending` without the closed request. A close for a request that is no
 *  longer the message's current one changes nothing. */
export function withoutToolApproval(pending: PendingApprovals, evt: ChatToolApprovalClosedEvent): PendingApprovals {
  if (pending[evt.messageId]?.requestId !== evt.requestId) return pending;
  const { [evt.messageId]: _closed, ...rest } = pending;
  return rest;
}

/** `server__tool` → its two halves. The server name cannot hold `__`, so the
 *  first one is the boundary. */
export function splitToolName(name: string): { server: string; tool: string } {
  const at = name.indexOf('__');
  if (at < 0) return { server: '', tool: name };
  return { server: name.slice(0, at), tool: name.slice(at + 2) };
}

// Control characters, zero-width characters and bidirectional controls:
// invisible on screen, so text that carries them could show one thing and
// send another. (JSON already escapes the controls below U+0020.)
const INVISIBLE_RANGES: readonly (readonly [number, number])[] = [
  [0x7f, 0x9f],
  [0xad, 0xad],
  [0x61c, 0x61c],
  [0x200b, 0x200f],
  [0x2028, 0x202e],
  [0x2060, 0x2069],
  [0xfeff, 0xfeff],
];

function isInvisible(codePoint: number): boolean {
  return INVISIBLE_RANGES.some(([from, to]) => codePoint >= from && codePoint <= to);
}

/** The arguments exactly as they would be sent, as indented JSON in which
 *  every invisible character is written out as its code point. */
export function renderArguments(args: unknown): string {
  const json = JSON.stringify(args ?? {}, null, 2);
  let shown = '';
  for (const ch of json) {
    const codePoint = ch.codePointAt(0) ?? 0;
    shown += isInvisible(codePoint) ? `\\u{${codePoint.toString(16).toUpperCase().padStart(4, '0')}}` : ch;
  }
  return shown;
}
