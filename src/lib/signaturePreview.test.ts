import { describe, expect, it } from 'vitest';
import { normalizeComposeHtml } from './composeEditorExtensions';
import {
  detectComposerNormalization,
  honorHeightOnlyPreviewImages,
  insertAtRange,
  neutralizeRemotePreviewImages,
  shouldResetRemotePreview,
  utf8ByteLength,
} from './signaturePreview';

describe('utf8ByteLength', () => {
  it('counts multi-byte UTF-8 characters the same way Rust str::len() does', () => {
    expect(utf8ByteLength('abc')).toBe(3);
    expect(utf8ByteLength('ñ')).toBe(2);
    expect(utf8ByteLength('🚀')).toBe(4);
  });
});

describe('neutralizeRemotePreviewImages', () => {
  it('strips remote http/https/protocol-relative and SVG data srcs while keeping raster data URLs and alt text', () => {
    const html =
      '<p>' +
      '<img src="https://cdn.example/a.png" alt="Remote">' +
      '<img src="  HTTP://cdn.example/b.png " alt="Http">' +
      '<img src="//cdn.example/c.png" alt="Proto">' +
      '<img src="data:image/svg+xml;base64,PHN2Zy8+" alt="Svg">' +
      '<img src="data:image/png;base64,AAAA" alt="Png">' +
      '</p>';
    const out = neutralizeRemotePreviewImages(html);
    const body = new DOMParser().parseFromString(`<body>${out}</body>`, 'text/html').body;
    const imgs = Array.from(body.querySelectorAll('img'));
    expect(imgs).toHaveLength(5);
    expect(imgs[0].getAttribute('src')).toBeNull();
    expect(imgs[0].getAttribute('alt')).toBe('Remote');
    expect(imgs[1].getAttribute('src')).toBeNull();
    expect(imgs[2].getAttribute('src')).toBeNull();
    expect(imgs[3].getAttribute('src')).toBeNull();
    expect(imgs[4].getAttribute('src')).toBe('data:image/png;base64,AAAA');
  });
});

describe('detectComposerNormalization', () => {
  it('returns false for a clean table signature with linked inline images', () => {
    const html =
      '<table><tbody><tr><td><a href="https://example.com" style="text-decoration: none;"><img src="data:image/png;base64,AAAA" width="24" height="24" alt="Icon"></a></td></tr></tbody></table>';
    expect(detectComposerNormalization(html, normalizeComposeHtml(html))).toBe(false);
  });

  it('returns false when inline formatting tag styles survive normalization', () => {
    const styledName = '<p><strong style="font-size: 16px; color: #0a4b8c;">Ana Example</strong></p>';
    expect(detectComposerNormalization(styledName, normalizeComposeHtml(styledName))).toBe(false);
  });

  it('ignores visually equivalent nested shadowed spans and Google Docs <b style="font-weight:normal"> (N5)', () => {
    const shadowed = '<p><span style="color: red;"><span style="color: blue;">b</span></span></p>';
    expect(detectComposerNormalization(shadowed, normalizeComposeHtml(shadowed))).toBe(false);

    const gdocs = '<p><b style="font-weight: normal;">Plain text</b></p>';
    expect(detectComposerNormalization(gdocs, normalizeComposeHtml(gdocs))).toBe(false);
  });

  it('returns true whenever normalization drops any CSS declaration or layout attribute', () => {
    const styledWrapper = '<div style="border-left: 2px solid #ccc; padding-left: 8px;"><p>Ana</p><p>CTO</p></div>';
    expect(detectComposerNormalization(styledWrapper, normalizeComposeHtml(styledWrapper))).toBe(true);

    const styledThead = '<table><thead style="color: red;"><tr><th>H</th></tr></thead></table>';
    expect(detectComposerNormalization(styledThead, normalizeComposeHtml(styledThead))).toBe(true);

    // Direct before-vs-after detection catches any dropped CSS declaration or layout attribute generically.
    expect(detectComposerNormalization('<p style="letter-spacing: 1px;">Ana</p>', '<p>Ana</p>')).toBe(true);
    expect(detectComposerNormalization('<p dir="rtl">Ana</p>', '<p>Ana</p>')).toBe(true);
  });
});

describe('shouldResetRemotePreview', () => {
  it('resets when a newly pasted remote URL was not approved', () => {
    expect(shouldResetRemotePreview(['https://cdn.example/a.png'], ['https://cdn.example/a.png'])).toBe(false);
    expect(
      shouldResetRemotePreview(
        ['https://cdn.example/a.png'],
        ['https://cdn.example/a.png', 'https://tracker.example/b.png'],
      ),
    ).toBe(true);
    expect(shouldResetRemotePreview([], [])).toBe(false);
  });
});

describe('honorHeightOnlyPreviewImages', () => {
  it('applies inline height and auto width only to height-only images in signature preview (N3)', () => {
    const html =
      '<p><img src="data:image/png;base64,AAAA" height="40" alt="Logo">' +
      '<img src="data:image/png;base64,BBBB" width="24" height="24" alt="Icon"></p>';
    const body = new DOMParser().parseFromString(
      `<body>${honorHeightOnlyPreviewImages(html)}</body>`,
      'text/html',
    ).body;
    const imgs = Array.from(body.querySelectorAll<HTMLImageElement>('img'));
    expect(imgs[0].style.height).toBe('40px');
    expect(imgs[0].style.width).toBe('auto');
    expect(imgs[1].getAttribute('style')).toBeNull();
  });
});

describe('insertAtRange', () => {
  it('replaces the selected range and positions the caret right after the snippet', () => {
    expect(insertAtRange('<td></td>', 4, 4, '<img src="x">')).toEqual({
      next: '<td><img src="x"></td>',
      caret: 17,
    });
    expect(insertAtRange('<p>old</p>', 3, 6, 'new')).toEqual({
      next: '<p>new</p>',
      caret: 6,
    });
  });
});
