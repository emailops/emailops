import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock('@/hooks/useRemoteContentPolicy', () => ({
  useRemoteContentPolicy: () => ({
    ready: true,
    allowRemote: false,
    isTrusted: false,
    showImages: false,
    allowOnce: vi.fn(),
    markSenderTrusted: vi.fn(),
  }),
}));

import { initialThemeState, useThemeStore } from '@/stores/themeStore';
import { EmailBody } from './EmailBody';

describe('EmailBody quoted thread collapsing', () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    useThemeStore.setState({ ...initialThemeState, isLoading: false });
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    useThemeStore.setState({ ...initialThemeState });
  });

  const srcdoc = () => container.querySelector('iframe')?.getAttribute('srcdoc') ?? '';

  it('collapses quoted thread history inside the iframe when collapseQuoted is enabled', async () => {
    const replyHtml =
      '<div dir="ltr">Sounds good!</div>' +
      '<div class="gmail_quote"><div class="gmail_attr">On Mon, Ana wrote:</div>' +
      '<blockquote class="gmail_quote">Can we meet Tuesday?</blockquote></div>';

    await act(async () => {
      root.render(
        <EmailBody html={replyHtml} accountId="acc-1" senderEmail="bob@example.com" collapseQuoted inThread />,
      );
    });

    const doc = srcdoc();
    expect(doc).toContain('details class="eo-quoted-thread"');
    expect(doc).toContain('aria-label="inbox:emailView.toggleQuotedThread"');
    expect(doc).toContain('Sounds good!');
    expect(doc).toContain('Can we meet Tuesday?');
  });

  it('does not collapse trailing bare blockquotes outside a multi-message thread', async () => {
    const newsletterHtml = '<p>Weekly digest</p><blockquote><p>Notable quote.</p></blockquote>';

    await act(async () => {
      root.render(
        <EmailBody
          html={newsletterHtml}
          accountId="acc-1"
          senderEmail="news@example.com"
          collapseQuoted
          inThread={false}
        />,
      );
    });

    expect(srcdoc()).not.toContain('<details class="eo-quoted-thread"');
  });

  it('applies the dark-theme toggle pill overrides for an already-dark email on the dark theme', async () => {
    useThemeStore.setState({ scheme: 'dark' });
    // `schemeSource` receives the raw HTML (with `<body bgcolor>` intact before
    // DOMPurify strips `<body>`), so `planEmailScheme` picks the non-inverted
    // dark plan and `frameSchemeCss` emits the dark toggle-pill overrides.
    const darkReply =
      '<body bgcolor="#0b0b0b"><table style="background:#111111"><tr><td style="color:#eee">Got it</td></tr></table>' +
      '<div class="gmail_quote"><blockquote style="color:#ccc">Old dark message</blockquote></div></body>';

    await act(async () => {
      root.render(
        <EmailBody html={darkReply} accountId="acc-1" senderEmail="bob@example.com" collapseQuoted inThread />,
      );
    });

    const doc = srcdoc();
    expect(doc).toContain('<details class="eo-quoted-thread">');
    expect(doc).toContain('background: #1f2937;');
    expect(doc).toContain('border-color: #374151;');
  });

  it('leaves quoted threads uncollapsed when collapseQuoted is false (single-message conversations)', async () => {
    const replyHtml =
      '<div dir="ltr">Sounds good!</div>' +
      '<div class="gmail_quote"><div class="gmail_attr">On Mon, Jan 5, 2026, Ana wrote:</div>' +
      '<blockquote class="gmail_quote">Earlier unsynced message</blockquote></div>';

    await act(async () => {
      root.render(
        <EmailBody
          html={replyHtml}
          accountId="acc-1"
          senderEmail="bob@example.com"
          collapseQuoted={false}
          inThread={false}
        />,
      );
    });

    expect(srcdoc()).not.toContain('<details class="eo-quoted-thread"');
  });
});
