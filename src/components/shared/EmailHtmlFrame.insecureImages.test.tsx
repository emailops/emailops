// The frame asks for http: images over https:. When the server has no https:,
// the image stays blank with nothing to say why, so the bridge reports it and
// the frame shows a warning above the message.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, opts?: { count?: number }) => (opts?.count === undefined ? key : `${key}:${opts.count}`),
    i18n: { language: 'en' },
  }),
}));
vi.mock('@tauri-apps/plugin-shell', () => ({ open: vi.fn(async () => {}) }));

import { BRIDGE_SCRIPT, EmailHtmlFrame } from './EmailHtmlFrame';

const WARNING = 'inbox:emailView.insecureImagesFailed';

describe('EmailHtmlFrame bridge insecure images', () => {
  beforeAll(() => {
    // The bridge's listeners live on the document, so it only runs once.
    new Function(BRIDGE_SCRIPT)();
  });

  afterEach(() => {
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });

  /** How many failed images the bridge has reported after each one in `html` fails. */
  function reportedAfterFailing(html: string): number[] {
    document.body.innerHTML = html;
    const spy = vi.spyOn(window, 'postMessage');
    for (const img of document.querySelectorAll('img')) img.dispatchEvent(new Event('error'));
    return spy.mock.calls
      .map((call) => call[0] as { type?: string; count?: number })
      .filter((msg) => msg?.type === 'insecureImagesFailed')
      .map((msg) => msg.count ?? 0);
  }

  it.each([
    ['an https image', '<img src="https://example.com/a.png">'],
    ['an inline image', '<img src="data:image/png;base64,AAA">'],
    ['a hidden tracking pixel', '<img src="http://example.com/p" style="display: none">'],
    ['a 1x1 tracking pixel', '<img src="http://example.com/p" width="1" height="1">'],
    ['a tracking pixel sized in css', '<img src="http://example.com/p" style="width: 1px; height: 1px">'],
    [
      'an image in a hidden mobile-only block',
      '<div style="display: none"><p><img src="http://example.com/a.png"></p></div>',
    ],
  ])('says nothing about %s that fails', (_what, html) => {
    expect(reportedAfterFailing(html)).toEqual([]);
  });

  it('counts the http images that fail', () => {
    expect(
      reportedAfterFailing('<img src="http://example.com/a.png"><img src=" HTTP://example.com/b.png" width="60">'),
    ).toEqual([1, 2]);
  });
});

describe('EmailHtmlFrame bridge insecure images, repeated errors', () => {
  it('counts an image once however often it fails', () => {
    document.body.innerHTML = '<img src="http://example.com/a.png">';
    const spy = vi.spyOn(window, 'postMessage');
    const img = document.querySelector('img');
    img?.dispatchEvent(new Event('error'));
    img?.dispatchEvent(new Event('error'));
    const reports = spy.mock.calls.filter((call) => (call[0] as { type?: string })?.type === 'insecureImagesFailed');
    expect(reports).toHaveLength(1);
    vi.restoreAllMocks();
    document.body.innerHTML = '';
  });
});

describe('EmailHtmlFrame insecure images warning', () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  function render(html: string) {
    act(() => root.render(<EmailHtmlFrame html={html} allowRemoteContent />));
  }

  function report(count: unknown) {
    const source = container.querySelector('iframe')?.contentWindow;
    act(() => {
      window.dispatchEvent(
        new MessageEvent('message', { source, data: { __emailFrame: true, type: 'insecureImagesFailed', count } }),
      );
    });
  }

  it('shows no warning while no image has failed', () => {
    render('<p>hi</p>');
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it('says how many images could not be loaded', () => {
    render('<p>hi</p>');
    report(1);
    report(2);
    expect(container.querySelector('[role="status"]')?.textContent).toBe(`${WARNING}:2`);
  });

  it('ignores a malformed count', () => {
    render('<p>hi</p>');
    report('2');
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it('does not bring an old warning back with the message it was about', () => {
    render('<p>one</p>');
    report(1);
    render('<p>two</p>');
    render('<p>one</p>');
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it('ignores a report from another frame', () => {
    render('<p>hi</p>');
    act(() => {
      window.dispatchEvent(
        new MessageEvent('message', {
          source: window,
          data: { __emailFrame: true, type: 'insecureImagesFailed', count: 1 },
        }),
      );
    });
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it('drops the warning when the message changes', () => {
    render('<p>one</p>');
    report(1);
    render('<p>two</p>');
    expect(container.querySelector('[role="status"]')).toBeNull();
  });
});
