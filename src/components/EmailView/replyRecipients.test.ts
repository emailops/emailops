import { describe, expect, it } from 'vitest';
import type { Email } from '@/types';
import {
  computeMessageReplyAllRecipients,
  computeReplyAllRecipients,
  computeReplyRecipients,
  defaultAddressing,
  inferDraftAddressing,
  planReaddress,
} from './ReplyCompose';

const ME = 'me@mine.test';

function email(overrides: Partial<Email>): Email {
  return {
    id: 'e1',
    accountId: 'acc',
    threadId: 't1',
    messageId: null,
    subject: 'Subject',
    sender: 'Someone',
    senderEmail: 'someone@example.test',
    recipients: [],
    cc: [],
    body: '',
    snippet: '',
    timestamp: 1000,
    isRead: true,
    triageStatus: null,
    category: 'primary',
    mailbox: 'inbox',
    isSent: false,
    isStarred: false,
    ...overrides,
  };
}

describe('computeReplyRecipients', () => {
  it('replies to the sender of an inbound message', () => {
    const inbound = email({ senderEmail: 'alice@example.test', recipients: [ME] });
    expect(computeReplyRecipients(inbound, [inbound], [ME])).toEqual(['alice@example.test']);
  });

  it('replies to the recipients when the last message is my own', () => {
    // Regression: replying to a thread whose latest message I sent used to
    // address the reply to myself, because it always used the sender.
    const mine = email({ senderEmail: ME, recipients: ['alice@example.test'], isSent: true });
    expect(computeReplyRecipients(mine, [mine], [ME])).toEqual(['alice@example.test']);
  });

  it('keeps every recipient of my own message', () => {
    const mine = email({
      senderEmail: ME,
      recipients: ['alice@example.test', 'bob@example.test'],
      isSent: true,
      isStarred: false,
    });
    expect(computeReplyRecipients(mine, [mine], [ME])).toEqual(['alice@example.test', 'bob@example.test']);
  });

  it('never addresses a reply to myself', () => {
    const mine = email({ senderEmail: ME, recipients: [ME, 'alice@example.test'], isSent: true });
    expect(computeReplyRecipients(mine, [mine], [ME])).not.toContain(ME);
  });

  it('falls back to the last inbound sender when my message has no usable recipients', () => {
    // A self-addressed note in a real conversation: the thread still has a
    // correspondent, so use them rather than producing an empty To field.
    const inbound = email({ id: 'a', senderEmail: 'alice@example.test', recipients: [ME], timestamp: 100 });
    const mine = email({ id: 'b', senderEmail: ME, recipients: [ME], isSent: true, timestamp: 200 });
    expect(computeReplyRecipients(mine, [inbound, mine], [ME])).toEqual(['alice@example.test']);
  });

  it('strips display names from recipient headers', () => {
    const mine = email({ senderEmail: ME, recipients: ['Alice <alice@example.test>'], isSent: true });
    expect(computeReplyRecipients(mine, [mine], [ME])).toEqual(['alice@example.test']);
  });

  it('compares self addresses case-insensitively', () => {
    // Providers vary the casing of the From header between messages.
    const mine = email({ senderEmail: 'Me@Mine.TEST', recipients: ['alice@example.test'], isSent: true });
    expect(computeReplyRecipients(mine, [mine], [ME])).toEqual(['alice@example.test']);
  });

  it('addresses a note only ever sent to myself back to its recipients', () => {
    // As Gmail does. The prefilled To is visible before sending, and a reply
    // from another of my accounts to my own note is a real use.
    const mine = email({ senderEmail: ME, recipients: ['Me <Me@Mine.test>'], isSent: true });
    expect(computeReplyRecipients(mine, [mine], [ME])).toEqual(['me@mine.test']);
  });
});

describe('Reply-To (#270)', () => {
  it('replies to the Reply-To of an inbound message instead of its sender', () => {
    const inbound = email({ id: 'in', senderEmail: 'noreply@shop.test', recipients: [ME] });
    expect(computeReplyRecipients(inbound, [inbound], [ME], { in: ['help@shop.test'] })).toEqual(['help@shop.test']);
  });

  it('puts every message’s Reply-To in Reply All, in place of its sender', () => {
    const inbound = email({ id: 'in', senderEmail: 'noreply@shop.test', recipients: [ME, 'bob@example.test'] });
    expect(computeReplyAllRecipients(inbound, [inbound], [ME], { in: ['help@shop.test'] })).toEqual([
      'help@shop.test',
      'bob@example.test',
    ]);
  });
});

describe('computeReplyAllRecipients', () => {
  it('addresses everyone in the thread except myself', () => {
    const inbound = email({ id: 'a', senderEmail: 'alice@example.test', recipients: [ME, 'bob@example.test'] });
    expect(computeReplyAllRecipients(inbound, [inbound], [ME])).toEqual(['alice@example.test', 'bob@example.test']);
  });

  it('addresses a note only ever sent to myself back to its recipients', () => {
    // Regression: Reply All on such a note left To empty, like Reply did.
    const mine = email({ senderEmail: ME, recipients: [ME], isSent: true });
    expect(computeReplyAllRecipients(mine, [mine], [ME])).toEqual([ME]);
  });
});

describe('computeMessageReplyAllRecipients', () => {
  const m3 = email({
    id: 'm3',
    senderEmail: 'dave@example.test',
    recipients: ['alice@example.test', 'Bob <bob@example.test>'],
    cc: ['carol@example.test'],
  });

  it('keeps the message’s To and Cc apart, with its sender in To', () => {
    expect(computeMessageReplyAllRecipients(m3, [m3], [ME])).toEqual({
      to: ['dave@example.test', 'alice@example.test', 'bob@example.test'],
      cc: ['carol@example.test'],
    });
  });

  it('answers the Reply-To in place of the sender', () => {
    expect(computeMessageReplyAllRecipients(m3, [m3], [ME], { m3: ['list@example.test'] }).to[0]).toBe(
      'list@example.test',
    );
  });

  it('leaves my addresses out, whatever their case', () => {
    const toMe = email({ id: 'x', senderEmail: 'dave@example.test', recipients: ['ME@Mine.test'], cc: [ME] });
    expect(computeMessageReplyAllRecipients(toMe, [toMe], [ME])).toEqual({ to: ['dave@example.test'], cc: [] });
  });

  it('lists each address once, in To before Cc', () => {
    const repeated = email({
      id: 'x',
      senderEmail: 'dave@example.test',
      recipients: ['dave@example.test', 'alice@example.test'],
      cc: ['alice@example.test', 'carol@example.test'],
    });
    expect(computeMessageReplyAllRecipients(repeated, [repeated], [ME])).toEqual({
      to: ['dave@example.test', 'alice@example.test'],
      cc: ['carol@example.test'],
    });
  });

  it('answers the people my own message went to', () => {
    const mine = email({ id: 'x', senderEmail: ME, recipients: ['alice@example.test'], cc: ['carol@example.test'] });
    expect(computeMessageReplyAllRecipients(mine, [mine], [ME])).toEqual({
      to: ['alice@example.test'],
      cc: ['carol@example.test'],
    });
  });

  it('falls back to Reply when nobody else is left', () => {
    const note = email({ id: 'x', senderEmail: ME, recipients: [ME], isSent: true });
    expect(computeMessageReplyAllRecipients(note, [note], [ME])).toEqual({ to: [ME], cc: [] });
  });
});

describe('defaultAddressing', () => {
  const m1 = email({ id: 'm1', senderEmail: 'alice@example.test', recipients: [ME] });
  const m2 = email({ id: 'm2', senderEmail: 'bob@example.test', recipients: [ME], cc: ['carol@example.test'] });
  const thread = [m1, m2];

  it('addresses nobody on a forward', () => {
    expect(defaultAddressing(m2, thread, [ME], {}, 'forward', 'message')).toEqual({ to: [], cc: [] });
  });

  it('answers the sender on Reply', () => {
    expect(defaultAddressing(m1, thread, [ME], {}, 'reply', 'message')).toEqual({
      to: ['alice@example.test'],
      cc: [],
    });
  });

  it('puts the whole conversation in To on Reply all of the conversation', () => {
    expect(defaultAddressing(m2, thread, [ME], {}, 'reply-all', 'thread')).toEqual({
      to: ['alice@example.test', 'bob@example.test', 'carol@example.test'],
      cc: [],
    });
  });

  it('keeps one message’s To and Cc on Reply all of that message', () => {
    expect(defaultAddressing(m2, thread, [ME], {}, 'reply-all', 'message')).toEqual({
      to: ['bob@example.test'],
      cc: ['carol@example.test'],
    });
  });
});

describe('planReaddress', () => {
  const next = { to: ['new@example.test'], cc: [] };

  it('readdresses recipients the user left as they were, in any order or case', () => {
    const addressedAs = { to: ['a@example.test', 'b@example.test'], cc: ['c@example.test'] };
    const current = { to: ['B@example.test', 'a@example.test'], cc: ['c@example.test'] };
    expect(planReaddress(current, addressedAs, next)).toBe(next);
  });

  it('keeps recipients the user changed', () => {
    const addressedAs = { to: ['a@example.test'], cc: [] };
    expect(planReaddress({ to: ['a@example.test', 'x@example.test'], cc: [] }, addressedAs, next)).toBeNull();
  });

  it('keeps recipients that came from no default (a draft matching no mode)', () => {
    expect(planReaddress({ to: ['a@example.test'], cc: [] }, null, next)).toBeNull();
  });
});

describe('inferDraftAddressing', () => {
  const m3 = email({
    id: 'm3',
    senderEmail: 'dave@example.test',
    recipients: ['alice@example.test', ME],
    cc: ['carol@example.test'],
  });
  const m1 = email({ id: 'm1', senderEmail: 'erin@example.test', recipients: [ME] });
  const thread = [m1, m3];

  it('recognises a Reply', () => {
    const draft = { toAddresses: ['dave@example.test'], ccAddresses: [] };
    expect(inferDraftAddressing(draft, m3, thread, [ME], {})).toEqual({ mode: 'reply', scope: 'message' });
  });

  it('recognises a Reply all of the message', () => {
    const draft = { toAddresses: ['alice@example.test', 'dave@example.test'], ccAddresses: ['carol@example.test'] };
    expect(inferDraftAddressing(draft, m3, thread, [ME], {})).toEqual({ mode: 'reply-all', scope: 'message' });
  });

  it('recognises a Reply all of the conversation', () => {
    const draft = {
      toAddresses: ['erin@example.test', 'dave@example.test', 'alice@example.test', 'carol@example.test'],
      ccAddresses: [],
    };
    expect(inferDraftAddressing(draft, m3, thread, [ME], {})).toEqual({ mode: 'reply-all', scope: 'thread' });
  });

  it('matches nothing when the user changed the recipients', () => {
    const draft = { toAddresses: ['someone-else@example.test'], ccAddresses: [] };
    expect(inferDraftAddressing(draft, m3, thread, [ME], {})).toBeNull();
  });
});
