// Settings → Signatures: edit an account's signature and its two options,
// save it through the backend (which sanitizes), import Gmail's own.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/components/shared/RichTextEditor', () => ({
  RichTextEditor: ({ value, onChange }: { value: string; onChange: (html: string) => void }) => (
    <textarea data-testid="signature-editor" value={value} onChange={(e) => onChange(e.target.value)} />
  ),
}));
vi.mock('@/components/shared/EmailHtmlFrame', () => ({
  EmailHtmlFrame: ({
    html,
    allowRemoteContent,
    colorScheme,
    title,
  }: {
    html: string;
    allowRemoteContent: boolean;
    colorScheme?: string;
    title?: string;
  }) => (
    <div
      data-testid="signature-preview-frame"
      data-allow-remote={String(allowRemoteContent)}
      data-color-scheme={colorScheme ?? ''}
      data-title={title ?? ''}
    >
      {html}
    </div>
  ),
}));
vi.mock('@/lib/api', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/api')>()),
  getAccountSignature: vi.fn(),
  saveAccountSignature: vi.fn(),
  importProviderSignature: vi.fn(),
  inspectSignatureHtml: vi.fn(),
}));

vi.mock('@/lib/signatureImage', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/signatureImage')>()),
  browserSignatureImageDeps: {
    readDataUrl: async () => 'data:image/png;base64,iVBORw0KGgo=',
    measure: async () => ({ width: 300, height: 80 }),
    resize: async () => 'data:image/png;base64,iVBORw0KGgo=',
  },
}));

import { initI18n } from '@/i18n';
import * as api from '@/lib/api';
import { useLogStore } from '@/stores/logStore';
import { useSignatureStore } from '@/stores/signatureStore';
import { useThemeStore } from '@/stores/themeStore';
import type { Account, AccountSignature, SignatureInspection } from '@/types';
import { SignaturesSettings } from './SignaturesSettings';

const gmail = { id: 'g1', email: 'ana@example.com', provider: 'gmail', enabled: true } as Account;
const imap = { id: 'i1', email: 'ana@example.org', provider: 'imap', enabled: true } as Account;

const stored = (accountId: string, html: string): AccountSignature => ({
  accountId,
  html,
  useForNew: true,
  useForReplies: true,
  updatedAt: 1,
});

const cleanInspection = (html: string, over: Partial<SignatureInspection> = {}): SignatureInspection => ({
  sanitizedHtml: html,
  byteLength: new TextEncoder().encode(html).length,
  maxBytes: 512 * 1024,
  oversized: false,
  emptiedBySanitizer: false,
  strippedTags: [],
  strippedAttributes: [],
  strippedStyles: [],
  strippedUrls: [],
  unresolvedCidImages: false,
  remoteImageUrls: [],
  imageIssue: null,
  ...over,
});

let container: HTMLDivElement;
let root: Root;

beforeAll(async () => {
  await initI18n('en');
});

beforeEach(() => {
  useSignatureStore.setState({ byAccount: {} });
  vi.mocked(api.getAccountSignature).mockImplementation(async (id) => stored(id, '<p>Ana</p>'));
  vi.mocked(api.inspectSignatureHtml).mockImplementation(async (html) => cleanInspection(html));
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.clearAllMocks();
});

async function render(accounts: Account[]) {
  await act(async () => {
    root.render(<SignaturesSettings accounts={accounts} />);
  });
}

const editor = () => container.querySelector<HTMLTextAreaElement>('[data-testid="signature-editor"]');
const button = (label: string) => [...container.querySelectorAll('button')].find((b) => b.textContent === label);
const checkbox = (label: string) =>
  [...container.querySelectorAll('label')].find((l) => l.textContent === label)?.querySelector('input');

async function edit(value: string) {
  const el = editor();
  if (!el) throw new Error('editor not rendered');
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
  await act(async () => {
    setter?.call(el, value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

describe('SignaturesSettings', () => {
  it("shows the account's stored signature", async () => {
    await render([gmail]);
    expect(api.getAccountSignature).toHaveBeenCalledWith('g1');
    expect(editor()?.value).toBe('<p>Ana</p>');
  });

  it('saves the edited signature with its options and shows what was stored', async () => {
    vi.mocked(api.saveAccountSignature).mockResolvedValue({
      ...stored('g1', '<p>Ana Lopez</p>'),
      useForReplies: false,
      updatedAt: 2,
    });
    await render([gmail]);
    await edit('<p onclick="x()">Ana Lopez</p>');
    await act(async () => checkbox('Insert in replies and forwards')?.click());
    await act(async () => button('Save signature')?.click());

    expect(api.saveAccountSignature).toHaveBeenCalledWith('g1', {
      html: '<p onclick="x()">Ana Lopez</p>',
      useForNew: true,
      useForReplies: false,
    });
    // The sanitized copy the backend stored replaces the editor content.
    expect(editor()?.value).toBe('<p>Ana Lopez</p>');
    expect(container.textContent).toContain('Signature saved');
    expect(useSignatureStore.getState().byAccount.g1?.html).toBe('<p>Ana Lopez</p>');
  });

  it('shows why a save failed', async () => {
    vi.mocked(api.saveAccountSignature).mockRejectedValue(new Error('too large'));
    await render([gmail]);
    await edit('<p>Big</p>');
    await act(async () => button('Save signature')?.click());
    expect(container.textContent).toContain('too large');
  });

  it("imports Gmail's signature into the editor without saving it", async () => {
    vi.mocked(api.importProviderSignature).mockResolvedValue('<div>Ana from Gmail</div>');
    await render([gmail]);
    await act(async () => button('Import from Gmail')?.click());
    expect(editor()?.value).toBe('<div>Ana from Gmail</div>');
    expect(api.saveAccountSignature).not.toHaveBeenCalled();
    await act(async () => button('Discard changes')?.click());
    expect(editor()?.value).toBe('<p>Ana</p>');
  });

  it('offers the Gmail import only for Gmail accounts', async () => {
    await render([imap]);
    expect(button('Import from Gmail')).toBeUndefined();
  });
});

describe('SignaturesSettings — Add image', () => {
  const pick = async (file: File) => {
    const input = container.querySelector<HTMLInputElement>('[data-testid="signature-image-input"]');
    if (!input) throw new Error('file input not rendered');
    Object.defineProperty(input, 'files', { configurable: true, value: [file] });
    await act(async () => {
      input.dispatchEvent(new Event('change', { bubbles: true }));
    });
  };

  it('offers an Add image button that opens a picker limited to PNG, JPEG, GIF and WebP', async () => {
    await render([gmail]);
    expect(button('Add image')).toBeDefined();
    const input = container.querySelector<HTMLInputElement>('[data-testid="signature-image-input"]');
    expect(input?.accept).toBe('image/png,image/jpeg,image/gif,image/webp');
  });

  it('inserts an accepted image into the signature', async () => {
    await render([gmail]);
    await pick(new File(['x'], 'logo.png', { type: 'image/png' }));
    expect(editor()?.value).toBe(
      '<p>Ana</p><p><img src="data:image/png;base64,iVBORw0KGgo=" alt="logo.png" width="300" height="80"></p>',
    );
    expect(button('Save signature')?.disabled).toBe(false);
  });

  it('refuses an SVG with a visible, logged reason and leaves the signature alone', async () => {
    await render([gmail]);
    await pick(new File(['<svg/>'], 'logo.svg', { type: 'image/svg+xml' }));
    expect(container.textContent).toContain('PNG, JPEG, GIF or WebP');
    expect(editor()?.value).toBe('<p>Ana</p>');
    expect(useLogStore.getState().entries.some((e) => e.level === 'error' && e.message.includes('logo.svg'))).toBe(
      true,
    );
  });
});

describe('SignaturesSettings — HTML source mode, preview and feedback (#405)', () => {
  const htmlSource = () => container.querySelector<HTMLTextAreaElement>('[data-testid="signature-html-source"]');
  const previewFrame = () => container.querySelector<HTMLDivElement>('[data-testid="signature-preview-frame"]');
  const modeButton = (mode: 'visual' | 'html') =>
    container.querySelector<HTMLButtonElement>(`[data-testid="signature-mode-${mode}"]`);
  const remoteToggle = () =>
    container.querySelector<HTMLButtonElement>('[data-testid="signature-toggle-remote-preview"]');

  async function editHtmlSource(value: string) {
    const el = htmlSource();
    if (!el) throw new Error('HTML source textarea not rendered');
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    await act(async () => {
      setter?.call(el, value);
      el.dispatchEvent(new Event('input', { bubbles: true }));
    });
    // Allow debounced inspection to fire and resolve.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 300));
    });
  }

  it('switches to HTML source mode, renders a light-scheme preview, and shows sanitizer warnings', async () => {
    vi.mocked(api.inspectSignatureHtml).mockImplementation(async (html) =>
      html.includes('<script>')
        ? cleanInspection('<p>Ana</p>', {
            strippedTags: ['script', 'style'],
            strippedAttributes: ['onclick'],
            strippedStyles: ['position'],
          })
        : cleanInspection(html),
    );
    await render([gmail]);
    await act(async () => modeButton('html')?.click());

    expect(htmlSource()?.value).toBe('<p>Ana</p>');
    expect(previewFrame()?.getAttribute('data-color-scheme')).toBe('');
    expect(previewFrame()?.getAttribute('data-allow-remote')).toBe('false');

    await editHtmlSource('<style>.a{}</style><script>x()</script><p onclick="x()" style="position:fixed">Ana</p>');
    expect(container.textContent).toContain('Some unsupported HTML will be removed when saving');
    expect(container.textContent).toContain('script, style');
    expect(container.textContent).toContain('onclick');
    expect(container.textContent).toContain('position');
    expect(previewFrame()?.textContent).toBe('<p>Ana</p>');
  });

  it('blocks remote images in preview by default, loads on explicit click, and resets on new URL', async () => {
    const first = '<p><img src="https://cdn.example/a.png" alt="Logo"></p>';
    const second =
      '<p><img src="https://cdn.example/a.png" alt="Logo"><img src="https://tracker.example/p.png" alt="New"></p>';
    vi.mocked(api.inspectSignatureHtml).mockImplementation(async (html) => {
      if (html === first) return cleanInspection(first, { remoteImageUrls: ['https://cdn.example/a.png'] });
      if (html === second) {
        return cleanInspection(second, {
          remoteImageUrls: ['https://cdn.example/a.png', 'https://tracker.example/p.png'],
        });
      }
      return cleanInspection(html);
    });

    await render([gmail]);
    await act(async () => modeButton('html')?.click());
    await editHtmlSource(first);

    expect(previewFrame()?.getAttribute('data-allow-remote')).toBe('false');
    // Defense in depth: remote src is neutralized while blocked.
    expect(previewFrame()?.textContent).not.toContain('https://cdn.example/a.png');
    expect(remoteToggle()).not.toBeNull();

    await act(async () => remoteToggle()?.click());
    expect(previewFrame()?.getAttribute('data-allow-remote')).toBe('true');
    expect(previewFrame()?.textContent).toContain('https://cdn.example/a.png');
    // Logs count without leaking the URL itself.
    expect(useLogStore.getState().entries.some((e) => e.message.includes('https://cdn.example/a.png'))).toBe(false);

    // Pasting a new unapproved remote URL immediately revokes remote preview permission.
    await editHtmlSource(second);
    expect(previewFrame()?.getAttribute('data-allow-remote')).toBe('false');
    expect(previewFrame()?.textContent).not.toContain('https://tracker.example/p.png');
  });

  it('disables Save when inspection reports an image issue or oversized signature', async () => {
    vi.mocked(api.inspectSignatureHtml).mockImplementation(async (html) =>
      html.includes('wide')
        ? cleanInspection(html, { imageIssue: { code: 'tooWide', width: 1600, maxWidth: 1200 } })
        : cleanInspection(html),
    );
    await render([gmail]);
    await act(async () => modeButton('html')?.click());
    await editHtmlSource('<p><img src="data:image/png;base64,wide"></p>');

    expect(container.textContent).toContain('1600 px');
    expect(button('Save signature')?.disabled).toBe(true);
  });

  it('feeds sanitized HTML to the Visual editor when switching back from HTML mode', async () => {
    vi.mocked(api.inspectSignatureHtml).mockImplementation(async (html) =>
      html.includes('position:fixed')
        ? cleanInspection('<p>Safe</p>', { strippedStyles: ['position'] })
        : cleanInspection(html),
    );
    await render([gmail]);
    await act(async () => modeButton('html')?.click());
    await editHtmlSource('<p style="position:fixed">Safe</p>');

    await act(async () => modeButton('visual')?.click());
    expect(editor()?.value).toBe('<p>Safe</p>');
  });

  it('inserts an inline <img> at the cursor position when clicking Add image in HTML mode', async () => {
    await render([gmail]);
    await act(async () => modeButton('html')?.click());
    await editHtmlSource('<td></td>');
    const el = htmlSource();
    if (!el) throw new Error('HTML source textarea not rendered');
    el.setSelectionRange(4, 4);

    const input = container.querySelector<HTMLInputElement>('[data-testid="signature-image-input"]');
    if (!input) throw new Error('file input not rendered');
    Object.defineProperty(input, 'files', {
      configurable: true,
      value: [new File(['x'], 'icon.png', { type: 'image/png' })],
    });
    await act(async () => {
      input.dispatchEvent(new Event('change', { bubbles: true }));
    });

    expect(htmlSource()?.value).toBe(
      '<td><img src="data:image/png;base64,iVBORw0KGgo=" alt="icon.png" width="300" height="80"></td>',
    );
  });

  it('does not re-introduce unsanitized HTML when adding an image after switching HTML to Visual (H1)', async () => {
    const raw =
      '<table><tbody><tr><td style="background-image:url(https://tracker.example/p.png)">Hi</td></tr></tbody></table>';
    const sanitized = '<table><tbody><tr><td>Hi</td></tr></tbody></table>';
    vi.mocked(api.inspectSignatureHtml).mockImplementation(async (html) =>
      html === raw ? cleanInspection(sanitized, { strippedStyles: ['background-image'] }) : cleanInspection(html),
    );

    await render([gmail]);
    await act(async () => modeButton('html')?.click());
    await editHtmlSource(raw);
    await act(async () => modeButton('visual')?.click());
    expect(editor()?.value).toBe(sanitized);

    const input = container.querySelector<HTMLInputElement>('[data-testid="signature-image-input"]');
    if (!input) throw new Error('file input not rendered');
    Object.defineProperty(input, 'files', {
      configurable: true,
      value: [new File(['x'], 'logo.png', { type: 'image/png' })],
    });
    await act(async () => {
      input.dispatchEvent(new Event('change', { bubbles: true }));
    });

    expect(editor()?.value).not.toContain('tracker.example');
    expect(editor()?.value).toContain('data:image/png;base64,iVBORw0KGgo=');
  });

  it('prevents a stale inspection from switching to Visual if the HTML changed in flight (H4)', async () => {
    let resolveDelayed: ((value: SignatureInspection) => void) | null = null;
    vi.mocked(api.inspectSignatureHtml).mockImplementation((html) => {
      if (html === '<p>one</p>') {
        return new Promise<SignatureInspection>((resolve) => {
          resolveDelayed = resolve;
        });
      }
      return Promise.resolve(cleanInspection(html));
    });

    await render([gmail]);
    await act(async () => modeButton('html')?.click());

    const el = htmlSource();
    if (!el) throw new Error('HTML source textarea not rendered');
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    await act(async () => {
      setter?.call(el, '<p>one</p>');
      el.dispatchEvent(new Event('input', { bubbles: true }));
    });
    // Trigger switch to Visual before the debounced inspect finishes.
    await act(async () => {
      modeButton('visual')?.click();
    });
    expect(el.disabled).toBe(true);

    // Resolve the delayed inspection and confirm Visual opens cleanly with `<p>one</p>`.
    await act(async () => {
      resolveDelayed?.(cleanInspection('<p>one</p>'));
      await Promise.resolve();
    });
    expect(editor()?.value).toBe('<p>one</p>');
  });

  it('shows clear warnings for unresolved cid: images and stripped relative/unsafe URLs (H6)', async () => {
    vi.mocked(api.inspectSignatureHtml).mockImplementation(async (html) =>
      html.includes('cid:logo')
        ? cleanInspection(html, { unresolvedCidImages: true, strippedUrls: ['src'] })
        : cleanInspection(html),
    );

    await render([gmail]);
    await act(async () => modeButton('html')?.click());
    await editHtmlSource('<p><img src="cid:logo"><img src="logo.png"></p>');

    expect(container.textContent).toContain('cid:');
    expect(container.textContent).toContain('Unsafe or relative URLs (src)');
  });

  it('preserves unsaved signature edits and mode when switching accounts and clears them on save/discard', async () => {
    vi.mocked(api.getAccountSignature).mockImplementation(async (id) =>
      id === gmail.id ? stored(gmail.id, '<p>Gmail saved</p>') : stored(imap.id, '<p>IMAP saved</p>'),
    );
    vi.mocked(api.saveAccountSignature).mockImplementation(async (id, input) => ({
      accountId: id,
      ...input,
      updatedAt: 2,
    }));

    const selectAccount = async (emailPrefix: string) => {
      const trigger = container.querySelector<HTMLButtonElement>('[data-testid="signature-account-select"]');
      await act(async () => {
        trigger?.click();
      });
      const option = [...container.querySelectorAll<HTMLButtonElement>('button[role="option"]')].find((b) =>
        b.textContent?.startsWith(emailPrefix),
      );
      await act(async () => {
        option?.click();
        await Promise.resolve();
      });
    };

    await render([gmail, imap]);
    expect(editor()?.value).toBe('<p>Gmail saved</p>');

    // Switch Gmail to HTML mode and edit without saving.
    await act(async () => modeButton('html')?.click());
    await editHtmlSource('<p>Gmail unsaved edit</p>');

    // Switch to IMAP — Gmail's unsaved edit should be flagged in the banner and selector.
    await selectAccount(imap.email);
    expect(htmlSource()?.value).toBe('<p>IMAP saved</p>');
    const banner = container.querySelector('[data-testid="signature-other-unsaved"]');
    expect(banner?.textContent).toContain(gmail.email);

    // Jump back to Gmail via the banner button — unsaved HTML and HTML mode are intact.
    await act(async () => {
      banner?.querySelector('button')?.click();
      await Promise.resolve();
    });
    expect(htmlSource()?.value).toBe('<p>Gmail unsaved edit</p>');
    expect(button('Save signature')?.disabled).toBe(false);

    // Save Gmail, switch back to IMAP — unsaved banner is gone.
    await act(async () => {
      button('Save signature')?.click();
      await Promise.resolve();
    });
    await selectAccount(imap.email);
    expect(container.querySelector('[data-testid="signature-other-unsaved"]')).toBeNull();

    // Edit IMAP, switch to Gmail, switch back to IMAP and Discard — banner and edits clear.
    await editHtmlSource('<p>IMAP unsaved edit</p>');
    await selectAccount(gmail.email);
    expect(container.querySelector('[data-testid="signature-other-unsaved"]')?.textContent).toContain(imap.email);
    await selectAccount(imap.email);
    expect(htmlSource()?.value).toBe('<p>IMAP unsaved edit</p>');
    await act(async () => {
      button('Discard changes')?.click();
      await Promise.resolve();
    });
    expect(htmlSource()?.value).toBe('<p>IMAP saved</p>');
    await selectAccount(gmail.email);
    expect(container.querySelector('[data-testid="signature-other-unsaved"]')).toBeNull();
  });

  it('sets data-signature-scheme consistently for light theme, dark light-ink signatures, and already-dark signatures (C2, C4)', async () => {
    const prevScheme = useThemeStore.getState().scheme;
    try {
      // Light theme: Visual editor uses light email paper (overriding Settings' dark theme-chrome).
      useThemeStore.setState({ scheme: 'light' });
      vi.mocked(api.getAccountSignature).mockResolvedValue(
        stored(gmail.id, '<p style="color: rgb(31, 32, 33)">Alex Rivera</p>'),
      );
      await render([gmail]);
      expect(
        container.querySelector('[data-testid="signature-visual-container"]')?.getAttribute('data-signature-scheme'),
      ).toBe('light');

      // Dark theme + light-ink signature: inverts like EmailHtmlFrame.
      await act(async () => {
        useThemeStore.setState({ scheme: 'dark' });
      });
      expect(
        container.querySelector('[data-testid="signature-visual-container"]')?.getAttribute('data-signature-scheme'),
      ).toBe('dark-invert');

      // Dark theme + already-dark signature: stays dark without inversion, matching EmailHtmlFrame.
      await edit(
        '<table bgcolor="#111827"><tbody><tr><td style="background-color:#111827;color:#ffffff">Alex</td></tr></tbody></table>',
      );
      expect(
        container.querySelector('[data-testid="signature-visual-container"]')?.getAttribute('data-signature-scheme'),
      ).toBe('dark');
    } finally {
      useThemeStore.setState({ scheme: prevScheme });
    }
  });
});
