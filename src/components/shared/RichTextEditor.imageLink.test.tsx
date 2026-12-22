// Editing hyperlinks on inline images in RichTextEditor (#406):
// selecting an image (`NodeSelection`) lets the toolbar Link popover view,
// add, edit, or remove its link without bleeding onto adjacent icons or text.

import { NodeSelection } from '@tiptap/pm/state';
import type { Editor } from '@tiptap/react';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', () => ({ currentPlatform: () => 'macos' }));

import { initI18n } from '@/i18n';
import { normalizePopoverLinkUrl, RichTextEditor } from './RichTextEditor';

const rect = { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0, toJSON: () => ({}) };
Range.prototype.getClientRects ??= () => Object.assign([], { item: () => null }) as unknown as DOMRectList;
Range.prototype.getBoundingClientRect ??= () => rect as DOMRect;

const PNG_A = 'data:image/png;base64,AAAA';
const PNG_B = 'data:image/png;base64,BBBB';

let container: HTMLDivElement;
let root: Root;

beforeAll(async () => {
  await initI18n('en');
});

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function getEditor(): Editor {
  const dom = container.querySelector('.ProseMirror') as (HTMLElement & { editor?: Editor }) | null;
  if (!dom?.editor) throw new Error('editor not found');
  return dom.editor;
}

function selectImageAtIndex(ed: Editor, index: number) {
  let seen = 0;
  let targetPos = -1;
  ed.state.doc.descendants((node, pos) => {
    if (node.type.name === 'image') {
      if (seen === index) targetPos = pos;
      seen += 1;
    }
  });
  if (targetPos === -1) throw new Error(`image #${index} not found`);
  act(() => {
    ed.view.dispatch(ed.state.tr.setSelection(NodeSelection.create(ed.state.doc, targetPos)));
  });
}

function linkButton(): HTMLButtonElement {
  const btn = container.querySelector<HTMLButtonElement>('button[title="Insert link"]');
  if (!btn) throw new Error('Insert link button not found');
  return btn;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event('input', { bubbles: true }));
}

describe('RichTextEditor — image links (#406)', () => {
  it('edits the link on one selected icon without altering the adjacent linked icon', () => {
    let latestHtml = '';
    const initial =
      `<p><a href="https://example.com/same" style="text-decoration: none;"><img src="${PNG_A}" alt="A"></a>` +
      `<a href="https://example.com/same"><img src="${PNG_B}" alt="B"></a></p>`;

    act(() => {
      root.render(<RichTextEditor value={initial} onChange={(html) => (latestHtml = html)} />);
    });

    const ed = getEditor();
    selectImageAtIndex(ed, 0);

    act(() => linkButton().click());
    const input = container.querySelector<HTMLInputElement>('input[type="url"]');
    expect(input?.value).toBe('https://example.com/same');

    act(() => {
      if (input) setInputValue(input, 'https://example.com/updated');
    });
    const applyBtn = Array.from(container.querySelectorAll('button')).find((b) => b.textContent === 'Apply');
    act(() => applyBtn?.click());

    const body = new DOMParser().parseFromString(`<body>${latestHtml}</body>`, 'text/html').body;
    const links = Array.from(body.querySelectorAll('a'));
    expect(links.map((a) => a.getAttribute('href'))).toEqual([
      'https://example.com/updated',
      'https://example.com/same',
    ]);
    // Preserves the existing inline style on the updated link mark.
    expect(links[0].getAttribute('style')).toBe('text-decoration: none;');
  });

  it('removes the link from a selected icon without touching neighboring links', () => {
    let latestHtml = '';
    const initial =
      `<p><a href="https://example.com/text">Text</a>` +
      `<a href="https://example.com/icon"><img src="${PNG_A}" alt="Icon"></a></p>`;

    act(() => {
      root.render(<RichTextEditor value={initial} onChange={(html) => (latestHtml = html)} />);
    });

    selectImageAtIndex(getEditor(), 0);
    act(() => linkButton().click());
    const removeBtn = Array.from(container.querySelectorAll('button')).find((b) => b.textContent === 'Remove');
    expect(removeBtn).toBeDefined();
    act(() => removeBtn?.click());

    const body = new DOMParser().parseFromString(`<body>${latestHtml}</body>`, 'text/html').body;
    expect(body.querySelectorAll('a')).toHaveLength(1);
    expect(body.querySelector('a')?.getAttribute('href')).toBe('https://example.com/text');
    expect(body.querySelector('img')?.closest('a')).toBeNull();
  });

  it('rejects javascript: URLs entered in the link popover', () => {
    let latestHtml = '';
    const initial = `<p><img src="${PNG_A}" alt="Icon"></p>`;

    act(() => {
      root.render(<RichTextEditor value={initial} onChange={(html) => (latestHtml = html)} />);
    });

    selectImageAtIndex(getEditor(), 0);
    act(() => linkButton().click());
    const input = container.querySelector<HTMLInputElement>('input[type="url"]');
    act(() => {
      if (input) setInputValue(input, 'javascript:alert(1)');
    });
    const applyBtn = Array.from(container.querySelectorAll('button')).find((b) => b.textContent === 'Apply');
    act(() => applyBtn?.click());

    expect(latestHtml).toBe('');
    expect(getEditor().getHTML()).not.toContain('javascript:');
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('https://');
  });

  it('normalizes email addresses, host:port, and tel: links while rejecting fragments and unsafe schemes', () => {
    expect(normalizePopoverLinkUrl('ana@example.com')).toBe('mailto:ana@example.com');
    expect(normalizePopoverLinkUrl('mailto:ana@example.com')).toBe('mailto:ana@example.com');
    expect(normalizePopoverLinkUrl('https://medium.com/@ana.example')).toBe('https://medium.com/@ana.example');
    expect(normalizePopoverLinkUrl('https://www.google.com/maps/@40.4,-3.7,15z')).toBe(
      'https://www.google.com/maps/@40.4,-3.7,15z',
    );
    expect(normalizePopoverLinkUrl('https://e.com/?to=a@b.com')).toBe('https://e.com/?to=a@b.com');
    expect(normalizePopoverLinkUrl('example.com:8080/x')).toBe('https://example.com:8080/x');
    expect(normalizePopoverLinkUrl('localhost:3000')).toBe('http://localhost:3000');
    expect(normalizePopoverLinkUrl('tel:+34600000000')).toBe('tel:+34600000000');
    expect(normalizePopoverLinkUrl('https://example.com')).toBe('https://example.com');
    expect(normalizePopoverLinkUrl('#top')).toBeNull();
    expect(normalizePopoverLinkUrl('javascript:alert(1)')).toBeNull();
  });
});
