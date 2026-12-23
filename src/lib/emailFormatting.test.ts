import { describe, expect, it } from 'vitest';
import type { Email } from '@/types';
import {
  getSafeExternalUrl,
  isOwnMessage,
  parseAddressEntry,
  parseMailtoRequest,
  parseMailtoUrl,
  rowParty,
  sanitizeCssValue,
  sanitizeEmailHtml,
  sanitizeEmailHtmlFull,
  senderName,
} from './emailFormatting';

// ---------------------------------------------------------------------------
// senderName
// ---------------------------------------------------------------------------

describe('senderName', () => {
  it('uses the display name when the From header carried one', () => {
    expect(senderName({ sender: 'Ada Example', senderEmail: 'ada@example.com' })).toBe('Ada Example');
  });

  // Regression: a bare-address From header (`From: info@example.com`) syncs
  // with an empty display name over IMAP, and the list rendered a blank name.
  it('falls back to the address when the display name is empty', () => {
    expect(senderName({ sender: '', senderEmail: 'info@example.com' })).toBe('info@example.com');
  });
});

// ---------------------------------------------------------------------------
// isOwnMessage / parseAddressEntry / rowParty
// ---------------------------------------------------------------------------

const OWNER = 'me@mine.example';

function message(overrides: Partial<Email> = {}): Email {
  return {
    id: 'e1',
    accountId: 'acc',
    threadId: 't1',
    messageId: null,
    subject: 'Subject',
    sender: 'Me Myself',
    senderEmail: OWNER,
    recipients: [],
    cc: [],
    body: '',
    snippet: '',
    timestamp: 1000,
    isRead: true,
    triageStatus: null,
    category: 'primary',
    mailbox: 'sent',
    isSent: true,
    isStarred: false,
    ...overrides,
  };
}

describe('isOwnMessage', () => {
  it.each([
    ['the provider marked it sent', { mailbox: 'archive', isSent: true, senderEmail: 'alias@mine.example' }, true],
    ['it sits in Sent', { mailbox: 'sent', isSent: false, senderEmail: 'alias@mine.example' }, true],
    ['the sender is the account', { mailbox: 'trash', isSent: false }, true],
    [
      'the sender is the account, in another case',
      { mailbox: 'folder:Work', isSent: false, senderEmail: ' Me@Mine.Example ' },
      true,
    ],
    ['someone else wrote it', { mailbox: 'archive', isSent: false, senderEmail: 'ana@example.com' }, false],
    // A From header is trivially forged; in Inbox and Spam only the
    // provider's own flag says the user sent it.
    ['an Inbox message forges the account address', { mailbox: 'inbox', isSent: false }, false],
    ['a Spam message forges the account address', { mailbox: 'spam', isSent: false }, false],
    ['a note to self in the Gmail Inbox carries the sent flag', { mailbox: 'inbox', isSent: true }, true],
  ] as const)('%s → %s', (_case, overrides, expected) => {
    expect(isOwnMessage(message(overrides), OWNER)).toBe(expected);
  });

  it('does not match the address against a missing owner', () => {
    expect(isOwnMessage(message({ mailbox: 'trash', isSent: false, senderEmail: '' }), '')).toBe(false);
    expect(isOwnMessage(message({ mailbox: 'trash', isSent: false }), undefined)).toBe(false);
  });
});

describe('parseAddressEntry', () => {
  it.each([
    ['a bare address', 'ana@example.com', { name: '', address: 'ana@example.com' }],
    ['name and address', 'Ana Ruiz <ana@example.com>', { name: 'Ana Ruiz', address: 'ana@example.com' }],
    ['a quoted name with a comma', '"Ruiz, Ana" <ana@example.com>', { name: 'Ruiz, Ana', address: 'ana@example.com' }],
    [
      'escaped quotes',
      '"Ana \\"Nani\\" Ruiz" <ana@example.com>',
      { name: 'Ana "Nani" Ruiz', address: 'ana@example.com' },
    ],
    ['angle brackets in the name', 'Ops <team> <ops@example.com>', { name: 'Ops <team>', address: 'ops@example.com' }],
    ['surrounding spaces', '  luis@example.org  ', { name: '', address: 'luis@example.org' }],
    // A name that is itself an address says nothing the address does not.
    ['an address used as the name', '"ana@example.com" <ana@example.com>', { name: '', address: 'ana@example.com' }],
  ])('parses %s', (_case, entry, expected) => {
    expect(parseAddressEntry(entry)).toEqual(expected);
  });

  it.each([
    ['an empty entry', ''],
    ['an undisclosed-recipients group', 'undisclosed-recipients:;'],
    ['a name with no address', 'Ana Ruiz'],
  ])('rejects %s', (_case, entry) => {
    expect(parseAddressEntry(entry)).toBeNull();
  });
});

describe('rowParty', () => {
  const noNames = () => undefined;

  it('leaves a received message in "from" mode', () => {
    const received = message({ mailbox: 'inbox', isSent: false, senderEmail: 'ana@example.com' });
    expect(rowParty(received, { ownerEmail: OWNER, nameOf: noNames, maxNames: 2 })).toEqual({ mode: 'from' });
  });

  // The Sent view lists an Inbox copy whose sender is the account (an IMAP
  // reply-all to yourself has no sent flag); its query already decided it is
  // the user's, so the row must not fall back to the user's own name there.
  it('names the recipients of every row listed in the Sent view', () => {
    const inboxCopy = message({ mailbox: 'inbox', isSent: false, recipients: ['ana@example.com'] });
    expect(rowParty(inboxCopy, { ownerEmail: OWNER, nameOf: noNames, maxNames: 2 }).mode).toBe('from');
    expect(rowParty(inboxCopy, { ownerEmail: OWNER, nameOf: noNames, maxNames: 2, inSentView: true }).mode).toBe('to');
  });

  it('names the recipients of an own message, To before Cc', () => {
    const party = rowParty(message({ recipients: ['Ana <ana@example.com>'], cc: ['luis@example.org'] }), {
      ownerEmail: OWNER,
      nameOf: noNames,
      maxNames: 2,
    });
    expect(party).toEqual({
      mode: 'to',
      shown: [
        { address: 'ana@example.com', name: 'Ana', source: 'header' },
        { address: 'luis@example.org', name: '', source: 'address' },
      ],
      more: 0,
      to: [{ address: 'ana@example.com', name: 'Ana', source: 'header' }],
      cc: [{ address: 'luis@example.org', name: '', source: 'address' }],
      primary: { address: 'ana@example.com', name: 'Ana', source: 'header' },
    });
  });

  it('takes a name from how the address writes to the account when the header has none', () => {
    const nameOf = (address: string) => (address === 'luis@example.org' ? 'Luis Gil' : undefined);
    const party = rowParty(message({ recipients: ['Luis@Example.org'] }), { ownerEmail: OWNER, nameOf, maxNames: 2 });
    expect(party.mode === 'to' && party.shown).toEqual([
      { address: 'Luis@Example.org', name: 'Luis Gil', source: 'contacts' },
    ]);
  });

  it('prefers the header name over the contacts name', () => {
    const party = rowParty(message({ recipients: ['Ana <ana@example.com>'] }), {
      ownerEmail: OWNER,
      nameOf: () => 'Ana From Contacts',
      maxNames: 2,
    });
    expect(party.mode === 'to' && party.shown[0]).toEqual({
      address: 'ana@example.com',
      name: 'Ana',
      source: 'header',
    });
  });

  it('drops repeated addresses case-insensitively, keeping the first', () => {
    const party = rowParty(
      message({ recipients: ['Ana <ana@example.com>'], cc: ['ANA@example.com', 'luis@example.org'] }),
      {
        ownerEmail: OWNER,
        nameOf: noNames,
        maxNames: 5,
      },
    );
    expect(party.mode === 'to' && party.shown.map((e) => e.address)).toEqual(['ana@example.com', 'luis@example.org']);
    expect(party.mode === 'to' && party.cc.map((e) => e.address)).toEqual(['luis@example.org']);
  });

  it('moves the owner to the end and marks it as self', () => {
    const party = rowParty(message({ recipients: ['Me <ME@mine.example>', 'ana@example.com'] }), {
      ownerEmail: OWNER,
      nameOf: noNames,
      maxNames: 5,
    });
    expect(party.mode === 'to' && party.shown).toEqual([
      { address: 'ana@example.com', name: '', source: 'address' },
      { address: 'ME@mine.example', name: '', source: 'self' },
    ]);
    expect(party.mode === 'to' && party.primary?.address).toBe('ana@example.com');
  });

  it('shows at most maxNames entries and counts the rest', () => {
    const party = rowParty(message({ recipients: ['a@example.com', 'b@example.com'], cc: ['c@example.com'] }), {
      ownerEmail: OWNER,
      nameOf: noNames,
      maxNames: 1,
    });
    expect(party.mode === 'to' && party.shown.map((e) => e.address)).toEqual(['a@example.com']);
    expect(party.mode === 'to' && party.more).toBe(2);
  });

  it('makes the owner the primary entry of a note to self', () => {
    const party = rowParty(message({ mailbox: 'inbox', recipients: [OWNER] }), {
      ownerEmail: OWNER,
      nameOf: noNames,
      maxNames: 2,
    });
    expect(party.mode === 'to' && party.primary).toEqual({ address: OWNER, name: '', source: 'self' });
  });

  it('has no primary entry when every recipient was hidden', () => {
    const party = rowParty(message({ recipients: ['undisclosed-recipients:;'] }), {
      ownerEmail: OWNER,
      nameOf: noNames,
      maxNames: 2,
    });
    expect(party).toEqual({ mode: 'to', shown: [], more: 0, to: [], cc: [], primary: null });
  });
});

// ---------------------------------------------------------------------------
// sanitizeEmailHtmlFull — remote-content gating
// ---------------------------------------------------------------------------

describe('sanitizeEmailHtmlFull link targets', () => {
  it.each([
    ['an image-map area', '<map name="m"><area href="data:text/html,x"></map>', 'area'],
    ['an anchor', '<a href="data:text/html,x">y</a>', 'a'],
  ])('drops a data: target on %s', (_name, input, selector) => {
    const { html: clean } = sanitizeEmailHtmlFull(input, false);

    const parsed = new DOMParser().parseFromString(clean, 'text/html');
    expect(parsed.querySelector(selector)?.hasAttribute('href')).toBe(false);
  });
});

describe('sanitizeEmailHtmlFull remote-content gating', () => {
  // Regression: the blocking hook only inspected IMG and SOURCE, so a sender
  // could get a guaranteed read-receipt through <video>/<audio> even with
  // "load remote images" off. `poster` is the worst of them — it fetches on
  // render with no user interaction at all.
  it('strips remote media sources on video and audio, not just images', () => {
    const html =
      '<video src="https://tracker.example/x.mp4" poster="https://tracker.example/p.jpg"></video>' +
      '<audio src="https://tracker.example/a.mp3"></audio>';

    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull(html, false);

    expect(clean).not.toContain('tracker.example');
    expect(hasBlockedImages).toBe(true);
  });

  it('strips a remote video poster even when the video has no src', () => {
    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull(
      '<video poster="https://tracker.example/p.jpg"></video>',
      false,
    );

    expect(clean).not.toContain('tracker.example');
    expect(hasBlockedImages).toBe(true);
  });

  // The browser resolves every one of these to a remote host.
  it.each([
    ['protocol-relative', '//tracker.example/p.png'],
    ['leading whitespace', '  https://tracker.example/p.png'],
    ['upper-case scheme', 'HTTPS://tracker.example/p.png'],
    ['backslashes', '\\\\tracker.example/p.png'],
    ['a slash and a backslash', '/\\tracker.example/p.png'],
    ['a scheme without slashes', 'https:tracker.example/p.png'],
  ])('strips a src and a poster written with %s', (_form, url) => {
    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull(
      `<img src="${url}"><video poster="${url}"></video>`,
      false,
    );

    expect(clean).not.toContain('tracker.example');
    expect(hasBlockedImages).toBe(true);
  });

  it('keeps a path on the same origin: it names no remote host', () => {
    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull('<img src="/images/logo.png">', false);

    expect(clean).toContain('/images/logo.png');
    expect(hasBlockedImages).toBe(false);
  });

  it('keeps remote media when the user has allowed remote content', () => {
    const html = '<video src="https://cdn.example/x.mp4" poster="https://cdn.example/p.jpg"></video>';

    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull(html, true);

    expect(clean).toContain('https://cdn.example/x.mp4');
    expect(clean).toContain('https://cdn.example/p.jpg');
    expect(hasBlockedImages).toBe(false);
  });

  it('still blocks remote images (the original behaviour)', () => {
    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull('<img src="https://tracker.example/i.png">', false);

    expect(clean).not.toContain('tracker.example');
    expect(hasBlockedImages).toBe(true);
  });

  it('leaves inline data: media alone — it discloses nothing to the sender', () => {
    const dataUri = 'data:image/gif;base64,R0lGODlhAQABAAAAACw=';
    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull(`<img src="${dataUri}">`, false);

    expect(clean).toContain(dataUri);
    expect(hasBlockedImages).toBe(false);
  });

  // The legacy HTML `background` attribute fetches like an <img> on any
  // element that carries it (tables and cells in old newsletter templates).
  it('strips a remote background attribute', () => {
    const { html: clean, hasBlockedImages } = sanitizeEmailHtmlFull(
      '<table background="https://tracker.example/bg.png"><tr><td background="//tracker.example/c.png">x</td></tr></table>',
      false,
    );

    expect(clean).not.toContain('tracker.example');
    expect(hasBlockedImages).toBe(true);
  });

  it('keeps a remote background attribute when remote content is allowed', () => {
    const { html: clean } = sanitizeEmailHtmlFull('<table background="https://cdn.example/bg.png"></table>', true);

    expect(clean).toContain('https://cdn.example/bg.png');
  });

  // CSS in <style> blocks is not rewritten (the frame's own CSP blocks the
  // fetch), but the user still needs the "Load images" banner to see them.
  it('reports remote url() in a <style> block as blocked content', () => {
    const { hasBlockedImages } = sanitizeEmailHtmlFull(
      '<style>.hero { background-image: url("https://tracker.example/h.png"); }</style><div class="hero">x</div>',
      false,
    );

    expect(hasBlockedImages).toBe(true);
  });

  it('does not report a <style> block that only uses data: urls', () => {
    const { hasBlockedImages } = sanitizeEmailHtmlFull(
      '<style>.a { background: url(data:image/gif;base64,R0lGODlhAQABAAAAACw=); }</style><div class="a">x</div>',
      false,
    );

    expect(hasBlockedImages).toBe(false);
  });
});

// ---------------------------------------------------------------------------
// sanitizeCssValue
// ---------------------------------------------------------------------------

describe('sanitizeCssValue', () => {
  it('passes safe properties through', () => {
    const result = sanitizeCssValue('color: red; font-size: 14px; font-weight: bold');
    expect(result).toContain('color: red');
    expect(result).toContain('font-size: 14px');
    expect(result).toContain('font-weight: bold');
  });

  it('preserves layout properties (position, display) — iframe sandbox isolates them', () => {
    const result = sanitizeCssValue('position: absolute; display: none; color: blue');
    expect(result).toContain('position: absolute');
    expect(result).toContain('display: none');
    expect(result).toContain('color: blue');
  });

  it('strips the IE-only behavior property (can load .htc scripts)', () => {
    const result = sanitizeCssValue('behavior: url(evil.htc); color: red');
    expect(result).not.toContain('behavior');
    expect(result).toContain('color: red');
  });

  it('blocks remote url() when allowRemote is false', () => {
    const result = sanitizeCssValue('background-image: url(https://evil.com/tracker.png)');
    expect(result).toBe('');
  });

  it('allows remote url() when allowRemote is true', () => {
    const result = sanitizeCssValue('background-image: url(https://example.com/bg.png)', true);
    expect(result).toContain('background-image');
  });

  it('allows url() with raster data:image/ URIs', () => {
    const result = sanitizeCssValue('background-image: url(data:image/png;base64,abc)');
    expect(result).toContain('background-image');
  });

  it('blocks url(data:image/svg+xml,...) which can carry inline scripts', () => {
    const result = sanitizeCssValue('background-image: url(data:image/svg+xml;utf8,<svg onload="alert(1)"/>)');
    expect(result).toBe('');
  });

  it('blocks values that mix a safe substring with an unsafe url()', () => {
    // Old check used a substring match for `data:image/`, so a malicious
    // url() right next to a benign mention slipped through.
    const result = sanitizeCssValue('background-image: url(https://evil.com/x.png) /* data:image/png hint */');
    expect(result).toBe('');
  });

  it('blocks expression()', () => {
    const result = sanitizeCssValue('color: expression(alert(1))');
    expect(result).toBe('');
  });

  it('blocks javascript: in CSS values', () => {
    const result = sanitizeCssValue('background: javascript:alert(1)');
    expect(result).toBe('');
  });

  it('handles empty and whitespace-only input', () => {
    expect(sanitizeCssValue('')).toBe('');
    expect(sanitizeCssValue('   ')).toBe('');
  });

  it('handles declarations without a colon', () => {
    const result = sanitizeCssValue('color red; font-size: 14px');
    expect(result).not.toContain('color red');
    expect(result).toContain('font-size: 14px');
  });

  it('is case-insensitive for property names', () => {
    const result = sanitizeCssValue('COLOR: blue; FONT-SIZE: 12px');
    expect(result).toContain('COLOR: blue');
    expect(result).toContain('FONT-SIZE: 12px');
  });
});

// ---------------------------------------------------------------------------
// sanitizeEmailHtml
// ---------------------------------------------------------------------------

describe('sanitizeEmailHtml', () => {
  // --- XSS / dangerous elements ---

  it('removes <script> tags', () => {
    const result = sanitizeEmailHtml('<p>Hello</p><script>alert(1)</script>');
    expect(result).not.toContain('<script');
    expect(result).not.toContain('alert(1)');
    expect(result).toContain('<p>Hello</p>');
  });

  it('preserves <style> tags (needed for modern email layouts; iframe sandbox isolates them)', () => {
    const result = sanitizeEmailHtml('<style>.h-0{display:none}</style><p>Body</p>');
    expect(result).toContain('<style');
    expect(result).toContain('.h-0');
    expect(result).toContain('<p>Body</p>');
  });

  it('removes <iframe> tags', () => {
    const result = sanitizeEmailHtml('<iframe src="https://evil.com"></iframe><p>Safe</p>');
    expect(result).not.toContain('<iframe');
    expect(result).toContain('<p>Safe</p>');
  });

  it('removes onclick and other event handlers', () => {
    const result = sanitizeEmailHtml('<a href="https://example.com" onclick="alert(1)">Link</a>');
    expect(result).not.toContain('onclick');
    expect(result).toContain('href="https://example.com"');
  });

  it('removes onerror on images', () => {
    const result = sanitizeEmailHtml('<img src="x" onerror="alert(1)" />');
    expect(result).not.toContain('onerror');
  });

  it('strips javascript: hrefs', () => {
    const result = sanitizeEmailHtml('<a href="javascript:alert(1)">Click</a>');
    expect(result).not.toContain('javascript:');
  });

  it('strips data-* attributes', () => {
    const result = sanitizeEmailHtml('<p data-secret="token123">Hello</p>');
    expect(result).not.toContain('data-secret');
    expect(result).toContain('<p');
  });

  // --- Preserved structure elements ---

  it('preserves heading tags h1–h4', () => {
    const html = '<h1>Title</h1><h2>Section</h2><h3>Sub</h3><h4>Detail</h4>';
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('<h1>Title</h1>');
    expect(result).toContain('<h2>Section</h2>');
    expect(result).toContain('<h3>Sub</h3>');
    expect(result).toContain('<h4>Detail</h4>');
  });

  it('preserves unordered and ordered lists', () => {
    const html = '<ul><li>One</li><li>Two</li></ul><ol><li>A</li></ol>';
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('<ul>');
    expect(result).toContain('<li>One</li>');
    expect(result).toContain('<ol>');
  });

  it('preserves inline formatting: strong, em, b, i', () => {
    const html = '<p><strong>Bold</strong> and <em>italic</em> and <b>b</b> and <i>i</i></p>';
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('<strong>Bold</strong>');
    expect(result).toContain('<em>italic</em>');
    expect(result).toContain('<b>b</b>');
    expect(result).toContain('<i>i</i>');
  });

  it('preserves <blockquote> for quoted replies', () => {
    const html = '<blockquote>On Monday Alice wrote: Hi</blockquote>';
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('<blockquote>');
  });

  it('preserves https links', () => {
    const result = sanitizeEmailHtml('<a href="https://example.com">Visit</a>');
    expect(result).toContain('href="https://example.com"');
    expect(result).toContain('>Visit</a>');
  });

  it('preserves mailto links', () => {
    const result = sanitizeEmailHtml('<a href="mailto:user@example.com">Email</a>');
    expect(result).toContain('href="mailto:user@example.com"');
  });

  it('preserves inline styles including layout properties', () => {
    const html = '<p style="color: red; position: absolute">Text</p>';
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('color: red');
    expect(result).toContain('position: absolute');
  });

  it('preserves img tags with src', () => {
    const result = sanitizeEmailHtml('<img src="https://example.com/img.png" alt="photo" />');
    expect(result).toContain('<img');
    expect(result).toContain('src="https://example.com/img.png"');
  });

  it('preserves table structure', () => {
    const html = '<table><tr><td>Cell</td></tr></table>';
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('<table');
    expect(result).toContain('<td>Cell</td>');
  });

  // --- Realistic email scenarios ---

  it('handles a Zoom-style meeting summary with headings and lists', () => {
    const html = `
      <h2>Resumen rápido</h2>
      <p>Se discutieron los siguientes puntos.</p>
      <h3>Siguientes pasos</h3>
      <ul>
        <li>Revisar el documento</li>
        <li>Enviar el informe</li>
      </ul>
      <h3>Resumen</h3>
      <p>La reunión fue productiva.</p>
    `;
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('<h2>');
    expect(result).toContain('Resumen rápido');
    expect(result).toContain('<h3>');
    expect(result).toContain('<ul>');
    expect(result).toContain('<li>Revisar el documento</li>');
  });

  it('keeps display:none on inline styles (iframe isolates email from app)', () => {
    // The previous renderer stripped `display:none` because email CSS leaked
    // into the app's Tailwind layer; the iframe sandbox removes that concern.
    const html = '<div style="display:none">Hidden</div><p>Visible</p>';
    const result = sanitizeEmailHtml(html);
    expect(result).toContain('display:none');
    expect(result).toContain('<p>Visible</p>');
  });
});

// ---------------------------------------------------------------------------
// getSafeExternalUrl
// ---------------------------------------------------------------------------

describe('getSafeExternalUrl', () => {
  it('returns https URLs unchanged', () => {
    expect(getSafeExternalUrl('https://example.com/path?q=1')).toBe('https://example.com/path?q=1');
  });

  it('returns http URLs unchanged', () => {
    expect(getSafeExternalUrl('http://example.com')).toBe('http://example.com/');
  });

  it('returns null for javascript: URLs', () => {
    expect(getSafeExternalUrl('javascript:alert(1)')).toBeNull();
  });

  it('returns null for file: URLs', () => {
    expect(getSafeExternalUrl('file:///etc/passwd')).toBeNull();
  });

  it('returns null for data: URLs', () => {
    expect(getSafeExternalUrl('data:text/html,<script>alert(1)</script>')).toBeNull();
  });

  it('returns null for malformed URLs', () => {
    expect(getSafeExternalUrl('not a url')).toBeNull();
    expect(getSafeExternalUrl('')).toBeNull();
  });

  it('returns null for mailto: URLs (not navigable externally)', () => {
    expect(getSafeExternalUrl('mailto:user@example.com')).toBeNull();
  });
});

describe('parseMailtoUrl', () => {
  it('keeps Cc and Bcc recipients', () => {
    expect(parseMailtoUrl('mailto:a@example.com?cc=b@example.com,c@example.com&BCC=d%40example.com')).toEqual({
      to: ['a@example.com'],
      cc: ['b@example.com', 'c@example.com'],
      bcc: ['d@example.com'],
      subject: '',
      body: '',
    });
  });

  it('parses a bare address', () => {
    expect(parseMailtoUrl('mailto:user@example.com')).toEqual({
      to: ['user@example.com'],
      subject: '',
      body: '',
    });
  });

  it('parses multiple comma-separated addresses', () => {
    expect(parseMailtoUrl('mailto:a@example.com,b@example.com')?.to).toEqual(['a@example.com', 'b@example.com']);
  });

  it('decodes percent-encoded addresses', () => {
    expect(parseMailtoUrl('mailto:user%40example.com')?.to).toEqual(['user@example.com']);
  });

  it('parses subject and body query params', () => {
    expect(parseMailtoUrl('mailto:user@example.com?subject=Hello%20there&body=First%20line%0ASecond')).toEqual({
      to: ['user@example.com'],
      subject: 'Hello there',
      body: 'First line\nSecond',
    });
  });

  it('merges to= query param addresses with the path address', () => {
    expect(parseMailtoUrl('mailto:a@example.com?to=b@example.com')?.to).toEqual(['a@example.com', 'b@example.com']);
  });

  it('deduplicates repeated addresses case-insensitively', () => {
    expect(parseMailtoUrl('mailto:A@Example.com,a@example.com')?.to).toEqual(['a@example.com']);
  });

  it('ignores entries that are not email addresses', () => {
    expect(parseMailtoUrl('mailto:not-an-address,user@example.com')?.to).toEqual(['user@example.com']);
  });

  it('returns null when no valid address is present', () => {
    expect(parseMailtoUrl('mailto:')).toBeNull();
    expect(parseMailtoUrl('mailto:?subject=hi')).toBeNull();
    expect(parseMailtoUrl('mailto:not-an-address')).toBeNull();
  });

  it('returns null for non-mailto URLs', () => {
    expect(parseMailtoUrl('https://example.com')).toBeNull();
    expect(parseMailtoUrl('javascript:alert(1)')).toBeNull();
    expect(parseMailtoUrl('')).toBeNull();
  });

  it('survives malformed percent-encoding without throwing', () => {
    expect(parseMailtoUrl('mailto:user@example.com?subject=%E0%A4%A')?.to).toEqual(['user@example.com']);
  });
});

describe('parseMailtoRequest', () => {
  it('opens a share link that names no recipient', () => {
    expect(parseMailtoRequest('mailto:?subject=Read%20this&body=https%3A%2F%2Fexample.com')).toEqual({
      to: [],
      subject: 'Read this',
      body: 'https://example.com',
    });
  });

  it('ignores the attachment a link asks for', () => {
    expect(parseMailtoRequest('mailto:a@example.com?attach=/etc/passwd')).toEqual({
      to: ['a@example.com'],
      subject: '',
      body: '',
    });
  });

  it('refuses any other scheme', () => {
    expect(parseMailtoRequest('https://example.com')).toBeNull();
  });
});
