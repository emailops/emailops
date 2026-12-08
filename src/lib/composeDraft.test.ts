import { describe, expect, it, vi } from 'vitest';
import type { Draft } from '@/types';
import {
  buildSaveDraftRequest,
  type ComposeDraftState,
  canSend,
  createDebouncedDraftSaver,
  createDraftAutosaver,
  findThreadReplyDraft,
  replySubject,
  savedDraftContent,
  shouldAutosaveDraft,
} from './composeDraft';

const base: ComposeDraftState = {
  accountId: 'acct-1',
  toAddresses: [],
  ccAddresses: [],
  bccAddresses: [],
  subject: '',
  plainBody: '',
  bodyHtml: '',
  isSending: false,
  sent: false,
};

describe('shouldAutosaveDraft', () => {
  it('is false for a just-opened empty composer', () => {
    expect(shouldAutosaveDraft(base)).toBe(false);
  });

  it('is false when only whitespace is present', () => {
    expect(shouldAutosaveDraft({ ...base, subject: '   ', plainBody: '\n\t' })).toBe(false);
  });

  it('is true once there is a recipient', () => {
    expect(shouldAutosaveDraft({ ...base, toAddresses: ['a@example.com'] })).toBe(true);
    expect(shouldAutosaveDraft({ ...base, ccAddresses: ['a@example.com'] })).toBe(true);
    expect(shouldAutosaveDraft({ ...base, bccAddresses: ['a@example.com'] })).toBe(true);
  });

  it('is true once there is a subject or body', () => {
    expect(shouldAutosaveDraft({ ...base, subject: 'Hi' })).toBe(true);
    expect(shouldAutosaveDraft({ ...base, plainBody: 'body' })).toBe(true);
  });

  it('is false while sending or after sent so a save cannot race the send', () => {
    expect(shouldAutosaveDraft({ ...base, subject: 'Hi', isSending: true })).toBe(false);
    expect(shouldAutosaveDraft({ ...base, subject: 'Hi', sent: true })).toBe(false);
  });
});

describe('buildSaveDraftRequest', () => {
  it('carries the draft id, recipients, and nulls empty html', () => {
    const req = buildSaveDraftRequest({
      ...base,
      draftId: 'd1',
      toAddresses: ['a@example.com'],
      ccAddresses: ['c@example.com'],
      bccAddresses: ['h@example.com'],
      subject: 'Hi',
      plainBody: 'hello',
      bodyHtml: '   ',
    });
    expect(req.id).toBe('d1');
    expect(req.toAddresses).toEqual(['a@example.com']);
    expect(req.ccAddresses).toEqual(['c@example.com']);
    expect(req.bccAddresses).toEqual(['h@example.com']);
    expect(req.body).toBe('hello');
    expect(req.bodyHtml).toBeNull();
  });

  it('keeps a reply draft attached to the message it answers', () => {
    expect(buildSaveDraftRequest({ ...base, subject: 'Re: Hi', emailId: 'e1' }).emailId).toBe('e1');
    expect('emailId' in buildSaveDraftRequest({ ...base, subject: 'Hi' })).toBe(false);
  });

  it('links a reply draft to the email it answers', () => {
    expect(buildSaveDraftRequest({ ...base, emailId: 'e1', plainBody: 'Hi' }).emailId).toBe('e1');
    expect(buildSaveDraftRequest({ ...base, plainBody: 'Hi' }).emailId).toBeUndefined();
  });

  it('keeps non-empty html', () => {
    const req = buildSaveDraftRequest({ ...base, subject: 'Hi', bodyHtml: '<p>hi</p>' });
    expect(req.bodyHtml).toBe('<p>hi</p>');
  });
});

describe('the saved draft and the Instructions for AI', () => {
  it('writes only the message, never instructions a composer holds beside it', () => {
    // A composer's state may grow; the save request names its fields one by
    // one, so the instructions (kept apart from the body) never reach it.
    const composer = {
      ...base,
      toAddresses: ['a@example.com'],
      subject: 'Plan',
      plainBody: 'Body',
      bodyHtml: '<p>Body</p>',
      attachments: [],
      aiInstructions: 'SECRET-STEER make it short',
    } as ComposeDraftState;
    const req = buildSaveDraftRequest(composer);
    expect(Object.keys(req).sort()).toEqual(
      [
        'id',
        'accountId',
        'toAddresses',
        'ccAddresses',
        'bccAddresses',
        'subject',
        'body',
        'bodyHtml',
        'attachments',
      ].sort(),
    );
    expect(JSON.stringify(req)).not.toContain('SECRET-STEER');
    expect(savedDraftContent(composer)).not.toContain('SECRET-STEER');
  });
});

describe('createDraftAutosaver', () => {
  const withBody = (plainBody: string): ComposeDraftState => ({ ...base, subject: 'Hi', plainBody });

  it('reuses the id from the first save on the next save (no duplicate rows)', async () => {
    const seen: (string | undefined)[] = [];
    let n = 0;
    const saveDraft = vi.fn(async (req) => {
      seen.push(req.id);
      const id = req.id ?? `d${++n}`;
      return { id };
    });
    const autosaver = createDraftAutosaver(saveDraft);

    await autosaver.save(withBody('Buen'));
    await autosaver.save(withBody('Buenas tardes'));

    expect(saveDraft).toHaveBeenCalledTimes(2);
    expect(seen[0]).toBeUndefined(); // first save creates the row
    expect(seen[1]).toBe('d1'); // second save upserts the same row
  });

  it('saves into a draft adopted after it was created', async () => {
    const saveDraft = vi.fn(async (req) => ({ id: req.id ?? 'd-new' }));
    const autosaver = createDraftAutosaver(saveDraft);

    autosaver.adopt('draft-chat');
    await autosaver.save(withBody('Hola'));

    expect(saveDraft).toHaveBeenCalledWith(expect.objectContaining({ id: 'draft-chat' }));
    await expect(autosaver.flush()).resolves.toBe('draft-chat');
  });

  it('serializes overlapping saves so the second still sees the first id', async () => {
    // First save is slow; a second save is enqueued before it resolves. Without
    // serialization both would send id=undefined and create two rows.
    const seen: (string | undefined)[] = [];
    let releaseFirst: (v: { id: string }) => void = () => {};
    let call = 0;
    const saveDraft = vi.fn((req) => {
      seen.push(req.id);
      call += 1;
      if (call === 1) {
        return new Promise<{ id: string }>((resolve) => {
          releaseFirst = resolve;
        });
      }
      return Promise.resolve({ id: req.id ?? 'unexpected-new-id' });
    });
    const autosaver = createDraftAutosaver(saveDraft);

    const p1 = autosaver.save(withBody('Buen'));
    const p2 = autosaver.save(withBody('Buenas tardes')); // enqueued while #1 in flight
    await vi.waitFor(() => expect(saveDraft).toHaveBeenCalledTimes(1)); // first save is in flight
    releaseFirst({ id: 'd1' });
    await Promise.all([p1, p2]);

    expect(seen[0]).toBeUndefined();
    expect(seen[1]).toBe('d1'); // reused, not a fresh undefined → no second row
  });

  it('flush awaits an in-flight save and returns its id (for delete-after-send)', async () => {
    let releaseFirst: (v: { id: string }) => void = () => {};
    const saveDraft = vi.fn(
      () =>
        new Promise<{ id: string }>((resolve) => {
          releaseFirst = resolve;
        }),
    );
    const autosaver = createDraftAutosaver(saveDraft);

    autosaver.save(withBody('Buen'));
    await vi.waitFor(() => expect(saveDraft).toHaveBeenCalledTimes(1));
    expect(autosaver.currentId()).toBeUndefined(); // not resolved yet

    const flushed = autosaver.flush();
    releaseFirst({ id: 'd1' });
    expect(await flushed).toBe('d1');
    expect(autosaver.currentId()).toBe('d1');
  });

  it('reports errors without breaking the id chain', async () => {
    const onError = vi.fn();
    let call = 0;
    const saveDraft = vi.fn(async (req) => {
      call += 1;
      if (call === 1) throw new Error('network');
      return { id: req.id ?? 'd1' };
    });
    const autosaver = createDraftAutosaver(saveDraft, onError);

    await autosaver.save(withBody('Buen')); // fails
    await autosaver.save(withBody('Buenas')); // recovers, still no id yet → creates row

    expect(onError).toHaveBeenCalledTimes(1);
    expect(saveDraft).toHaveBeenCalledTimes(2);
  });
});

describe('savedDraftContent', () => {
  const opened: ComposeDraftState = {
    ...base,
    draftId: 'd1',
    emailId: 'e1',
    toAddresses: ['a@example.test'],
    subject: 'Plan',
    plainBody: 'Line one',
    bodyHtml: '<div>Line one</div>',
    attachments: [{ filePath: 'attachments/a/drafts/x.pdf', filename: 'x.pdf', mimeType: 'application/pdf' }],
  };

  it('is the same for snapshots a save would write the same way', () => {
    // The id and the sending flags are not draft content.
    const same = { ...opened, draftId: undefined, isSending: true, sent: true };
    expect(savedDraftContent(same)).toBe(savedDraftContent(opened));
  });

  it('changes with every field a save writes', () => {
    const changes: Partial<ComposeDraftState>[] = [
      { accountId: 'acct-2' },
      { emailId: undefined },
      { toAddresses: ['b@example.test'] },
      { ccAddresses: ['c@example.test'] },
      { bccAddresses: ['d@example.test'] },
      { subject: 'Plan B' },
      { plainBody: 'Line one!' },
      { bodyHtml: '<p>Line one</p>' },
      { attachments: [] },
      { attachments: undefined },
    ];
    for (const change of changes) {
      expect(savedDraftContent({ ...opened, ...change }), JSON.stringify(change)).not.toBe(savedDraftContent(opened));
    }
  });
});

describe('createDraftAutosaver opened on an existing draft', () => {
  const opened: ComposeDraftState = {
    ...base,
    toAddresses: ['a@example.test'],
    subject: 'Plan',
    plainBody: 'Line one',
    bodyHtml: '<div>Line one</div>',
  };
  const saver = () => {
    const saveDraft = vi.fn(async (req) => ({ id: req.id ?? 'd-new' }));
    return { saveDraft, autosaver: createDraftAutosaver(saveDraft, undefined, 'd1', opened) };
  };

  it('does not save the draft as it opened', async () => {
    const { saveDraft, autosaver } = saver();
    await autosaver.save({ ...opened });
    expect(saveDraft).not.toHaveBeenCalled();
    await expect(autosaver.flush()).resolves.toBe('d1');
  });

  it('saves an edit once', async () => {
    const { saveDraft, autosaver } = saver();
    const edited = { ...opened, subject: 'Plan B' };
    await autosaver.save(edited);
    await autosaver.save({ ...edited });
    expect(saveDraft).toHaveBeenCalledTimes(1);
    expect(saveDraft).toHaveBeenCalledWith(expect.objectContaining({ id: 'd1', subject: 'Plan B' }));
  });

  it('saves a return to the opened content after an edit', async () => {
    // The row holds the edit by then, so going back is a change too.
    const { saveDraft, autosaver } = saver();
    await autosaver.save({ ...opened, subject: 'Plan B' });
    await autosaver.save(opened);
    expect(saveDraft).toHaveBeenCalledTimes(2);
    expect(saveDraft.mock.calls[1][0]).toMatchObject({ subject: 'Plan' });
  });

  it('saves again after a save that failed', async () => {
    let call = 0;
    const saveDraft = vi.fn(async (req) => {
      call += 1;
      if (call === 1) throw new Error('offline');
      return { id: req.id ?? 'd-new' };
    });
    const autosaver = createDraftAutosaver(saveDraft, () => {}, 'd1', opened);
    const edited = { ...opened, subject: 'Plan B' };
    await autosaver.save(edited);
    await autosaver.save(edited);
    expect(saveDraft).toHaveBeenCalledTimes(2);
  });

  it('saves whatever it has into a draft it adopts', async () => {
    const { saveDraft, autosaver } = saver();
    autosaver.adopt('draft-chat');
    await autosaver.save(opened);
    expect(saveDraft).toHaveBeenCalledWith(expect.objectContaining({ id: 'draft-chat' }));
  });

  it('creates a new draft and removes the old one when the From account changes', async () => {
    let next = 0;
    const saveDraft = vi.fn(async (req) => ({ id: req.id ?? `d-${++next}` }));
    const deleteDraft = vi.fn(async () => {});
    const autosaver = createDraftAutosaver(saveDraft, undefined, undefined, undefined, deleteDraft);

    await autosaver.save({ ...opened, accountId: 'acct-1' });
    expect(autosaver.currentId()).toBe('d-1');
    expect(autosaver.currentAccountId()).toBe('acct-1');

    await autosaver.save({ ...opened, accountId: 'acct-2' });
    expect(saveDraft).toHaveBeenCalledTimes(2);
    expect(saveDraft.mock.calls[1][0]).toMatchObject({ id: undefined, accountId: 'acct-2' });
    expect(deleteDraft).toHaveBeenCalledWith('d-1', 'acct-1');
    expect(autosaver.currentId()).toBe('d-2');
    expect(autosaver.currentAccountId()).toBe('acct-2');
  });

  it('migrates an opened draft when the From account changes and keeps the old one if saving fails', async () => {
    const saveDraft = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce({ id: 'd-moved' });
    const deleteDraft = vi.fn(async () => {});
    const onError = vi.fn();
    const autosaver = createDraftAutosaver(saveDraft, onError, 'd1', opened, deleteDraft);

    await autosaver.save({ ...opened, accountId: 'acct-2' });
    expect(onError).toHaveBeenCalledTimes(1);
    expect(deleteDraft).not.toHaveBeenCalled();
    expect(autosaver.currentId()).toBe('d1');
    expect(autosaver.currentAccountId()).toBe('acct-1');

    await autosaver.save({ ...opened, accountId: 'acct-2' });
    expect(saveDraft.mock.calls[1][0]).toMatchObject({ id: undefined, accountId: 'acct-2' });
    expect(deleteDraft).toHaveBeenCalledWith('d1', 'acct-1');
    expect(autosaver.currentId()).toBe('d-moved');
    expect(autosaver.currentAccountId()).toBe('acct-2');
  });
});

describe('createDebouncedDraftSaver', () => {
  const state = (subject: string): ComposeDraftState => ({
    draftId: undefined,
    accountId: 'acct-1',
    toAddresses: ['a@example.com'],
    ccAddresses: [],
    bccAddresses: [],
    subject,
    plainBody: 'body',
    bodyHtml: '<p>body</p>',
    isSending: false,
    sent: false,
  });

  it('saves once, with the latest snapshot, after the quiet period', () => {
    vi.useFakeTimers();
    const save = vi.fn((_state: ComposeDraftState) => Promise.resolve());
    const saver = createDebouncedDraftSaver(save, 800);
    saver.schedule(state('a'));
    saver.schedule(state('ab'));
    vi.advanceTimersByTime(799);
    expect(save).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(save).toHaveBeenCalledTimes(1);
    expect(save.mock.calls[0][0].subject).toBe('ab');
    vi.useRealTimers();
  });

  it('flushPending saves an edit that was still waiting when the composer closed', () => {
    // The bug: the last keystrokes before Escape were lost because the
    // debounce timer was simply cleared on unmount.
    vi.useFakeTimers();
    const save = vi.fn((_state: ComposeDraftState) => Promise.resolve());
    const saver = createDebouncedDraftSaver(save, 800);
    saver.schedule(state('typed just before closing'));
    vi.advanceTimersByTime(100);
    saver.flushPending();
    expect(save).toHaveBeenCalledTimes(1);
    expect(save.mock.calls[0][0].subject).toBe('typed just before closing');
    vi.advanceTimersByTime(1000);
    expect(save).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
  });

  it('flushPending is a no-op when nothing is waiting', () => {
    const save = vi.fn((_state: ComposeDraftState) => Promise.resolve());
    const saver = createDebouncedDraftSaver(save, 800);
    saver.flushPending();
    expect(save).not.toHaveBeenCalled();
  });

  it('cancel drops a pending save without running it', () => {
    vi.useFakeTimers();
    const save = vi.fn((_state: ComposeDraftState) => Promise.resolve());
    const saver = createDebouncedDraftSaver(save, 800);
    saver.schedule(state('x'));
    saver.cancel();
    vi.advanceTimersByTime(1000);
    expect(save).not.toHaveBeenCalled();
    vi.useRealTimers();
  });
});

describe('findThreadReplyDraft', () => {
  const draft = (id: string, emailId: string | null, updatedAt: number) =>
    ({ id, emailId, updatedAt }) as unknown as Draft;

  it('picks the most recently edited draft answering an email of the thread', () => {
    const drafts = [draft('old', 'e1', 10), draft('new', 'e2', 20), draft('elsewhere', 'x9', 30)];
    expect(findThreadReplyDraft(drafts, ['e1', 'e2'])?.id).toBe('new');
  });

  it('ignores drafts that answer no email or another thread', () => {
    expect(findThreadReplyDraft([draft('new-mail', null, 5), draft('other', 'x1', 6)], ['e1'])).toBeNull();
  });
});

describe('replySubject', () => {
  it('adds Re: once', () => {
    expect(replySubject('Hello')).toBe('Re: Hello');
    expect(replySubject('RE: Hello')).toBe('RE: Hello');
  });
});

describe('canSend', () => {
  const ready = {
    to: ['a@example.com'],
    cc: [],
    bcc: [],
    subject: 'Report',
    requireSubject: true,
    plainBody: '',
    inlineImages: 0,
    attachments: 0,
  };

  it('sends a message whose only content is an attachment', () => {
    // Regression: the button was enabled, but Send returned silently when the
    // text was empty, so a PDF sent with no text never left.
    expect(canSend({ ...ready, attachments: 1 })).toBe(true);
  });

  it('sends text, or an inline image, without attachments', () => {
    expect(canSend({ ...ready, plainBody: 'Hi' })).toBe(true);
    expect(canSend({ ...ready, inlineImages: 1 })).toBe(true);
  });

  it('has nothing to send when there is no text, image or attachment', () => {
    expect(canSend({ ...ready, plainBody: '  \n ' })).toBe(false);
  });

  it('needs a recipient, and a subject where the composer asks for one', () => {
    const content = { ...ready, plainBody: 'Hi' };
    expect(canSend({ ...content, to: [] })).toBe(false);
    expect(canSend({ ...content, to: [], cc: ['c@example.com'] })).toBe(true);
    expect(canSend({ ...content, to: [], bcc: ['h@example.com'] })).toBe(true);
    expect(canSend({ ...content, subject: ' ' })).toBe(false);
    expect(canSend({ ...content, subject: '', requireSubject: false })).toBe(true);
  });
});
