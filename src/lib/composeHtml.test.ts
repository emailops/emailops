import { describe, expect, it } from 'vitest';
import { htmlToPlainText, plainTextToHtml, plainTextToParagraphsHtml, prepareOutgoingHtml } from './composeHtml';

describe('prepareOutgoingHtml', () => {
  it('passes through HTML with no images unchanged (modulo serialization)', () => {
    const out = prepareOutgoingHtml('<p>hello <strong>world</strong></p>');
    expect(out.inlineImages).toHaveLength(0);
    expect(out.bodyHtml).toContain('<p>hello <strong>world</strong></p>');
  });

  it('extracts a data:image into an inline attachment with cid src', () => {
    const png = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=';
    const html = `<p>see this <img src="data:image/png;base64,${png}" alt="logo"></p>`;
    const out = prepareOutgoingHtml(html, 'fixed');
    expect(out.inlineImages).toHaveLength(1);
    expect(out.inlineImages[0]).toMatchObject({
      filename: 'inline-1.png',
      mimeType: 'image/png',
      data: png,
      contentId: 'fixed-1',
      isInline: true,
    });
    expect(out.bodyHtml).toContain('src="cid:fixed-1"');
    expect(out.bodyHtml).not.toContain('data:image/png');
  });

  it('handles multiple pasted images with unique cids', () => {
    const a = 'AAA=';
    const b = 'BBB=';
    const html = `<p><img src="data:image/jpeg;base64,${a}"><img src="data:image/gif;base64,${b}"></p>`;
    const out = prepareOutgoingHtml(html, 'p');
    expect(out.inlineImages).toHaveLength(2);
    expect(out.inlineImages[0].contentId).toBe('p-1');
    expect(out.inlineImages[1].contentId).toBe('p-2');
    expect(out.inlineImages[0].filename).toBe('inline-1.jpg');
    expect(out.inlineImages[1].filename).toBe('inline-2.gif');
    expect(out.bodyHtml).toContain('cid:p-1');
    expect(out.bodyHtml).toContain('cid:p-2');
  });

  it('leaves remote https images untouched', () => {
    const html = '<p><img src="https://example.com/logo.png"></p>';
    const out = prepareOutgoingHtml(html);
    expect(out.inlineImages).toHaveLength(0);
    expect(out.bodyHtml).toContain('https://example.com/logo.png');
  });

  it('rejects non-image data URLs (e.g. data:text/html)', () => {
    // Even if a hostile script slipped a `data:text/html` past the editor,
    // we should not turn it into an attachment with a fabricated MIME type.
    const html = '<p><img src="data:text/html;base64,PHNjcmlwdD4="></p>';
    const out = prepareOutgoingHtml(html);
    expect(out.inlineImages).toHaveLength(0);
    // The src is left as-is — backend ammonia sanitizer will strip `data:`
    // URLs that aren't valid image schemes when we tighten the allowlist.
    expect(out.bodyHtml).toContain('data:text/html');
  });

  it('produces a plaintext fallback that flattens block elements', () => {
    const out = prepareOutgoingHtml('<p>hello</p><p>world</p>');
    expect(out.plainText).toBe('hello\nworld');
  });
});

describe('htmlToPlainText', () => {
  it('renders a caption, header, body and footer of a table as one line each', () => {
    const table =
      '<p>Costs:</p><table><caption>Totals</caption><colgroup><col width="80"><col></colgroup>' +
      '<thead><tr><th><p>Item</p></th><th><p>Cost</p></th></tr></thead>' +
      '<tbody><tr><td><p>Hosting</p></td><td><p>120 EUR</p></td></tr></tbody>' +
      '<tfoot><tr><td><p>Sum</p></td><td><p>120 EUR</p></td></tr></tfoot></table><p>Thanks</p>';
    expect(htmlToPlainText(table)).toBe('Costs:\nTotals\nItem | Cost\nHosting | 120 EUR\nSum | 120 EUR\nThanks');
  });

  it('keeps centred, subscript, superscript and small text readable', () => {
    expect(htmlToPlainText('<p>before</p><center><p>mid</p></center><p>H<sub>2</sub>O <small>fine</small></p>')).toBe(
      // A block inside a block ends both, as a quoted paragraph does.
      'before\nmid\n\nH2O fine',
    );
    expect(htmlToPlainText('<center>one</center><center>two</center>')).toBe('one\ntwo');
  });

  it('renders a table as one line per row', () => {
    const table =
      '<p>Costs:</p><table><tbody><tr><th><p>Item</p></th><th><p>Cost</p></th></tr>' +
      '<tr><td><p>Hosting</p></td><td><p>120 EUR</p></td></tr></tbody></table><p>Thanks</p>';
    expect(htmlToPlainText(table)).toBe('Costs:\nItem | Cost\nHosting | 120 EUR\nThanks');
  });

  it('replaces <br> with a single newline', () => {
    expect(htmlToPlainText('one<br>two')).toBe('one\ntwo');
  });

  it('treats <p> as a paragraph break', () => {
    expect(htmlToPlainText('<p>one</p><p>two</p>')).toBe('one\ntwo');
  });

  it('renders <a href> as "label (href)" when label differs', () => {
    expect(htmlToPlainText('<a href="https://example.com">click</a>')).toBe('click (https://example.com)');
  });

  it('renders <a href> as just the label when label equals href', () => {
    expect(htmlToPlainText('<a href="https://example.com">https://example.com</a>')).toBe('https://example.com');
  });

  it('replaces images with placeholders, preserving alt text when present', () => {
    expect(htmlToPlainText('see <img src="cid:x" alt="logo"> here')).toBe('see [image: logo] here');
    expect(htmlToPlainText('see <img src="cid:x"> here')).toBe('see [image] here');
  });

  it('keeps image alt text and destination for linked images (#406)', () => {
    expect(htmlToPlainText('<a href="https://example.com/a"><img src="cid:1" alt="GitHub"></a>')).toBe(
      '[image: GitHub] (https://example.com/a)',
    );
    expect(htmlToPlainText('<a href="https://example.com/b"><img src="cid:2"></a>')).toBe(
      '[image] (https://example.com/b)',
    );
    expect(htmlToPlainText('<a href="https://example.com/c"><img src="cid:3" alt="Icon"> Visit</a>')).toBe(
      '[image: Icon] Visit (https://example.com/c)',
    );
    expect(htmlToPlainText('<a href="https://example.com/d"></a>')).toBe('https://example.com/d');
    expect(htmlToPlainText('<a><img src="cid:4" alt="Only"></a>')).toBe('[image: Only]');
    expect(htmlToPlainText('see<a href="https://example.com"> foo</a>')).toBe('see foo (https://example.com)');
  });

  it('flattens nested formatting cleanly', () => {
    expect(htmlToPlainText('<p>hello <strong>bold</strong> world</p>')).toBe('hello bold world');
  });

  it('collapses 3+ blank lines down to one blank line', () => {
    expect(htmlToPlainText('<p>a</p><p></p><p></p><p>b</p>')).toBe('a\n\nb');
  });
});

describe('plainTextToHtml', () => {
  it('wraps a single line in a <p>', () => {
    expect(plainTextToHtml('hello')).toBe('<p>hello</p>');
  });

  it('converts single newlines inside a paragraph to <br>', () => {
    expect(plainTextToHtml('line1\nline2')).toBe('<p>line1<br>line2</p>');
  });

  it('treats blank lines as paragraph breaks', () => {
    expect(plainTextToHtml('para1\n\npara2')).toBe('<p>para1</p><p>para2</p>');
  });

  it('escapes HTML special characters so they cannot inject markup', () => {
    expect(plainTextToHtml('<script>alert(1)</script>')).toBe('<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>');
  });

  it('handles ampersands without double-escaping', () => {
    expect(plainTextToHtml('Tom & Jerry')).toBe('<p>Tom &amp; Jerry</p>');
  });

  it('renders markdown bold from an AI draft as bold, not literal asterisks', () => {
    expect(plainTextToHtml('Go to **Settings > Accounts** and click Add.')).toBe(
      '<p>Go to <strong>Settings &gt; Accounts</strong> and click Add.</p>',
    );
  });

  it('keeps asterisks that are not a closed bold span on one line', () => {
    expect(plainTextToHtml('a ** b')).toBe('<p>a ** b</p>');
    expect(plainTextToHtml('**open\nclose**')).toBe('<p>**open<br>close**</p>');
    expect(plainTextToHtml('2 * 3 * 4')).toBe('<p>2 * 3 * 4</p>');
  });

  it('does not bold an empty or whitespace-padded span', () => {
    expect(plainTextToHtml('****')).toBe('<p>****</p>');
    expect(plainTextToHtml('x ** y ** z')).toBe('<p>x ** y ** z</p>');
  });
});

describe('plainTextToParagraphsHtml', () => {
  it('wraps each line in its own <p>', () => {
    expect(plainTextToParagraphsHtml('a\nb')).toBe('<p>a</p><p>b</p>');
  });

  it('preserves a blank line as an empty paragraph (visible spacing)', () => {
    expect(plainTextToParagraphsHtml('a\n\nb')).toBe('<p>a</p><p></p><p>b</p>');
  });

  it('preserves multiple blank lines', () => {
    expect(plainTextToParagraphsHtml('a\n\n\nb')).toBe('<p>a</p><p></p><p></p><p>b</p>');
  });

  it('escapes HTML special characters', () => {
    expect(plainTextToParagraphsHtml('<b> & </b>')).toBe('<p>&lt;b&gt; &amp; &lt;/b&gt;</p>');
  });
});

describe('the signature delimiter in the plain-text part', () => {
  const sig = '<div data-emailops-signature=""><p>Ana Lopez</p><p>Example Ltd</p></div>';

  it('puts "-- " (dash dash space) on its own line before a closing signature', () => {
    const out = prepareOutgoingHtml(`<p>Hello Bea,</p><p>See you.</p><p></p>${sig}`, 'x').plainText;
    expect(out).toBe('Hello Bea,\nSee you.\n\n-- \nAna Lopez\nExample Ltd');
  });

  it('keeps the HTML part free of it', () => {
    const { bodyHtml } = prepareOutgoingHtml(`<p>Hi</p>${sig}`, 'x');
    expect(bodyHtml).not.toContain('-- ');
    expect(bodyHtml).toContain('data-emailops-signature');
  });

  it('leaves it out when the forwarded message follows the signature', () => {
    const out = prepareOutgoingHtml(
      `<p></p>${sig}<p>---------- Forwarded message ----------</p><p>Body</p>`,
      'x',
    ).plainText;
    expect(out).not.toMatch(/^-- $/m);
    expect(out).toContain('Ana Lopez');
  });

  it('does not double a delimiter the user typed into the signature', () => {
    const typed = '<div data-emailops-signature=""><p>--</p><p>Ana</p></div>';
    const out = prepareOutgoingHtml(`<p>Hi</p>${typed}`, 'x').plainText;
    expect(out.match(/^--\s*$/gm)).toHaveLength(1);
  });

  it('adds nothing to a message without a signature', () => {
    expect(prepareOutgoingHtml('<p>Hi</p><p>Bye</p>', 'x').plainText).toBe('Hi\nBye');
  });

  it('is not added by the generic converter used for quotes and translation', () => {
    expect(htmlToPlainText(`<p>Hi</p>${sig}`)).not.toMatch(/^-- $/m);
  });
});
