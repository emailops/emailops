import { describe, expect, it } from 'vitest';
import type { ChatToolApprovalEvent } from '@/lib/api';
import {
  isToolApprovalEvent,
  renderArguments,
  splitToolName,
  withoutToolApproval,
  withToolApproval,
} from './toolApproval';

const request = (over: Partial<ChatToolApprovalEvent> = {}): ChatToolApprovalEvent => ({
  conversationId: 'c1',
  messageId: 'm1',
  requestId: 'r1',
  tool: 'notes__lookup',
  arguments: { id: 'T-1' },
  ...over,
});

describe('splitToolName', () => {
  it.each([
    ['notes__lookup', { server: 'notes', tool: 'lookup' }],
    ['notes__get__item', { server: 'notes', tool: 'get__item' }],
    ['search_emails', { server: '', tool: 'search_emails' }],
  ])('%s', (name, expected) => {
    expect(splitToolName(name)).toEqual(expected);
  });
});

describe('renderArguments', () => {
  it('indents the arguments as JSON', () => {
    expect(renderArguments({ id: 'T-1' })).toBe('{\n  "id": "T-1"\n}');
  });

  it('shows no arguments as an empty object', () => {
    expect(renderArguments(undefined)).toBe('{}');
    expect(renderArguments(null)).toBe('{}');
  });

  it.each([
    ['a zero-width space', 'pay\u200Bload', 'pay\\u{200B}load'],
    ['a right-to-left override', 'abc\u202Etxt', 'abc\\u{202E}txt'],
    ['a byte order mark', '\uFEFFx', '\\u{FEFF}x'],
    ['a soft hyphen', 'a\u00ADb', 'a\\u{00AD}b'],
  ])('writes out %s', (_what, value, shown) => {
    expect(renderArguments({ q: value })).toContain(shown);
  });

  it('keeps ordinary text, accents included, as written', () => {
    expect(renderArguments({ q: 'reunión — mañana' })).toContain('reunión — mañana');
  });
});

describe('pending approvals', () => {
  it('keeps the request under its message', () => {
    expect(withToolApproval({}, request())).toEqual({ m1: request() });
  });

  it('replaces an earlier request of the same message', () => {
    const pending = withToolApproval({ m1: request() }, request({ requestId: 'r2' }));
    expect(pending.m1.requestId).toBe('r2');
  });

  it('drops the request when it closes', () => {
    expect(withoutToolApproval({ m1: request() }, { messageId: 'm1', requestId: 'r1' })).toEqual({});
  });

  it('ignores the close of a request that is no longer the current one', () => {
    const pending = { m1: request({ requestId: 'r2' }) };
    expect(withoutToolApproval(pending, { messageId: 'm1', requestId: 'r1' })).toBe(pending);
  });
});

describe('isToolApprovalEvent', () => {
  it('accepts a full payload and refuses a partial one', () => {
    expect(isToolApprovalEvent(request())).toBe(true);
    expect(isToolApprovalEvent({ messageId: 'm1' })).toBe(false);
    expect(isToolApprovalEvent(null)).toBe(false);
  });
});
