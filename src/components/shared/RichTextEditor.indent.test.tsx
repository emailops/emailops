// The compose toolbar's indent buttons move the paragraph at the cursor one
// step right or left. What indenting does to the document (margins, lists,
// several paragraphs) is covered on the schema side
// (`composeEditorExtensions.test.ts`).

import type { Editor } from '@tiptap/react';
import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', () => ({ currentPlatform: () => 'macos' }));

import { initI18n } from '@/i18n';
import { RichTextEditor } from './RichTextEditor';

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

function editor(): Editor {
  const dom = container.querySelector('.ProseMirror') as (HTMLElement & { editor?: Editor }) | null;
  if (!dom?.editor) throw new Error('editor not found');
  return dom.editor;
}

function click(titleStart: string) {
  const button = [...container.querySelectorAll<HTMLButtonElement>('button')].find((b) =>
    b.title.startsWith(titleStart),
  );
  if (!button) throw new Error(`${titleStart} button not found`);
  act(() => button.click());
}

describe('RichTextEditor indentation', () => {
  it('indents and outdents the paragraph at the cursor from the toolbar', () => {
    act(() => root.render(<RichTextEditor value="<p>Hello</p>" onChange={() => {}} />));
    act(() => {
      editor().commands.setTextSelection(2);
    });

    click('Increase indent');
    expect(editor().getHTML()).toBe('<p style="margin-left: 40px;">Hello</p>');

    click('Decrease indent');
    expect(editor().getHTML()).toBe('<p>Hello</p>');
  });

  it('names the keyboard shortcut in the button title', () => {
    act(() => root.render(<RichTextEditor value="<p>Hello</p>" onChange={() => {}} />));
    const titles = [...container.querySelectorAll('button')].map((b) => b.title);
    expect(titles).toContain('Increase indent (⌘])');
    expect(titles).toContain('Decrease indent (⌘[)');
  });
});
