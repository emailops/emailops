/**
 * Rich text editor used by all three compose surfaces (ComposeModal,
 * ComposeTabView, ReplyCompose).
 *
 * Built on Tiptap (ProseMirror). Supports:
 *   - bold / italic / underline / strike
 *   - bullet + ordered lists
 *   - block quote
 *   - indent / outdent (a left margin, or nesting in a list)
 *   - links (with prompt-based UI)
 *   - font family (email-safe stacks) and font size, written as inline styles
 *   - inline images via paste / drag-drop (stored as data: URLs in the
 *     editor; converted to cid: + attachments by `prepareOutgoingHtml`
 *     just before send)
 *   - other pasted or dropped files handed to `onAttachFiles`, so the
 *     composer attaches them
 *
 * It also carries, without any toolbar for them, the tables and inline
 * styles of a draft written in the provider's own web client, so editing
 * and sending that draft from here does not flatten it. The schema lives in
 * `@/lib/composeEditorExtensions`.
 *
 * The editor outputs HTML via `getHTML()`. The parent owns the string in
 * state and passes it back as `value`. We deliberately do NOT echo every
 * keystroke back as `value` from parent → editor (that fights ProseMirror's
 * selection); the editor is the source of truth while focused, and we only
 * reset its content when `value` changes externally (e.g. AI draft arrived).
 */

import { NodeSelection } from '@tiptap/pm/state';
import type { EditorView } from '@tiptap/pm/view';
import { type Editor, EditorContent, useEditor, useEditorState } from '@tiptap/react';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Select } from '@/components/shared/Select';
import { currentPlatform } from '@/lib/api';
import { composeEditorExtensions, serializeDocHtml, styleProperty } from '@/lib/composeEditorExtensions';
import { formatShortcut } from '@/lib/platform';

export interface RichTextEditorProps {
  /** HTML content. The editor is updated when this changes externally. */
  value: string;
  onChange: (html: string) => void;
  placeholder?: string;
  disabled?: boolean;
  /** Extra classes for the editor's contenteditable surface. */
  contentClassName?: string;
  /**
   * Gets the pasted or dropped files that are not images (those go inline).
   * Without it, such a paste keeps the browser's default.
   */
  onAttachFiles?: (files: File[]) => void;
}

export function RichTextEditor({
  value,
  onChange,
  placeholder,
  disabled = false,
  contentClassName,
  onAttachFiles,
}: RichTextEditorProps) {
  // The editor keeps the handlers it was created with; read the latest one.
  const attachRef = useRef(onAttachFiles);
  attachRef.current = onAttachFiles;

  const editor = useEditor({
    extensions: composeEditorExtensions,
    content: value,
    editable: !disabled,
    onUpdate({ editor }) {
      onChange(serializeDocHtml(editor.state.doc, editor.schema));
    },
    editorProps: {
      attributes: {
        class: [
          'prose prose-sm max-w-none overflow-x-auto focus:outline-none min-h-[120px] px-3 py-2',
          contentClassName ?? '',
        ].join(' '),
        ...(placeholder ? { 'data-placeholder': placeholder } : {}),
      },
      // A paste with files (a Finder copy) takes them all, so the file names
      // that come with them as text are not typed into the body.
      handlePaste(view, event) {
        const { images, others } = splitFiles(event.clipboardData?.files);
        if (images.length === 0 && (others.length === 0 || !attachRef.current)) return false;
        insertImages(view, images);
        if (others.length > 0) attachRef.current?.(others);
        return true;
      },
      // A drop without images is the composer's (`useFileDrop`), which
      // attaches it; one with images is the editor's, so it hands on the rest.
      handleDrop(view, event) {
        const { images, others } = splitFiles(event.dataTransfer?.files);
        if (images.length === 0) return false;
        insertImages(view, images);
        if (others.length > 0) attachRef.current?.(others);
        return true;
      },
    },
  });

  // When the parent updates `value` externally (e.g. AI draft replaces the
  // placeholder), reset the editor content. We compare against the current
  // editor HTML to avoid loops with our own onUpdate callback.
  const lastExternalValue = useRef(value);
  useEffect(() => {
    if (!editor) return;
    if (value === lastExternalValue.current) return;
    lastExternalValue.current = value;
    if (serializeDocHtml(editor.state.doc, editor.schema) !== value) {
      editor.commands.setContent(value, { emitUpdate: false });
    }
  }, [editor, value]);

  // Not an edit: Tiptap's `setEditable` emits `update` by default, which
  // handed the parent the editor's re-serialised HTML on mount, so opening a
  // draft looked like a change and was saved.
  useEffect(() => {
    if (!editor) return;
    editor.setEditable(!disabled, false);
  }, [editor, disabled]);

  if (!editor) {
    return <div className="w-full rounded-lg border border-gray-300 bg-white min-h-[120px] animate-pulse" />;
  }

  return (
    <div className="min-w-0 max-w-full rounded-lg border border-gray-300 bg-white focus-within:border-primary-500 focus-within:ring-2 focus-within:ring-primary-100">
      <Toolbar editor={editor} disabled={disabled} />
      <EditorContent editor={editor} />
    </div>
  );
}

/**
 * Fonts every mail client can show, each with fallbacks for a recipient who
 * lacks it. The label is the font's own name, so it is not translated.
 */
const FONTS = [
  { label: 'Arial', value: 'Arial, Helvetica, sans-serif' },
  { label: 'Courier New', value: "'Courier New', Courier, monospace" },
  { label: 'Garamond', value: 'Garamond, serif' },
  { label: 'Georgia', value: 'Georgia, serif' },
  { label: 'Tahoma', value: 'Tahoma, sans-serif' },
  { label: 'Times New Roman', value: "'Times New Roman', Times, serif" },
  { label: 'Trebuchet MS', value: "'Trebuchet MS', sans-serif" },
  { label: 'Verdana', value: 'Verdana, sans-serif' },
];

/** Sizes offered by the picker, in px (the label is the number alone). */
const FONT_SIZES = ['10', '12', '14', '16', '18', '20', '24', '32'].map((px) => ({ label: px, value: `${px}px` }));

/**
 * Text colours offered by the picker. Each reads on the white page a message
 * renders on (contrast 4.5:1 or more), so none is one the paste filter
 * (`dropUnreadableColors`) would drop.
 */
const TEXT_COLORS = [
  { key: 'grey', value: 'rgb(107, 114, 128)' },
  { key: 'red', value: 'rgb(220, 38, 38)' },
  { key: 'orange', value: 'rgb(194, 65, 12)' },
  { key: 'green', value: 'rgb(21, 128, 61)' },
  { key: 'blue', value: 'rgb(37, 99, 235)' },
  { key: 'purple', value: 'rgb(124, 58, 237)' },
] as const;

/** A 16 px line icon for a toolbar button; the button's title names it. */
function toolbarIcon(paths: ReactNode): ReactNode {
  return (
    <svg
      className="block w-4 h-4"
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {paths}
    </svg>
  );
}

const ICONS = {
  bulletList: toolbarIcon(
    <>
      <path d="M6.5 4h7M6.5 8h7M6.5 12h7" />
      <path d="M3 4h.01M3 8h.01M3 12h.01" strokeWidth={2.5} />
    </>,
  ),
  orderedList: toolbarIcon(
    <path d="M7 4.5h6.5M7 11.5h6.5M2.5 3 4 2v4M2.5 10a1.25 1.25 0 0 1 2.5 0c0 1.25-2.5 1.75-2.5 3h2.5" />,
  ),
  link: toolbarIcon(
    <path d="M7 9a2.5 2.5 0 0 0 3.5 0l2-2a2.5 2.5 0 0 0-3.5-3.5l-.5.5M9 7a2.5 2.5 0 0 0-3.5 0l-2 2a2.5 2.5 0 0 0 3.5 3.5l.5-.5" />,
  ),
  /** A T struck through: the usual mark for clearing formatting. */
  clearFormatting: toolbarIcon(<path d="M3 3h10M8 3v10M2.5 13.5l11-11" />),
  /** Lines with an arrow pointing into or out of the margin. */
  indent: toolbarIcon(<path d="M7 4h6.5M7 8h6.5M7 12h6.5M2.5 5.5 4.5 8l-2 2.5" />),
  outdent: toolbarIcon(<path d="M7 4h6.5M7 8h6.5M7 12h6.5M4.5 5.5 2.5 8l2 2.5" />),
};

/** The value of `property` at the cursor if the picker offers it, else '' (the default). */
function offered(style: string | null, property: string, options: readonly { value: string }[]): string {
  const current = styleProperty(style, property);
  return options.some((option) => option.value === current) ? (current as string) : '';
}

/** Return the `link` mark attrs on a selected inline `image` node, if any. */
function selectedImageLinkAttrs(editor: Editor): Record<string, unknown> | null {
  const { selection } = editor.state;
  if (!(selection instanceof NodeSelection) || selection.node.type.name !== 'image') return null;
  const linkMark = selection.node.marks.find((m) => m.type.name === 'link');
  return linkMark ? { ...linkMark.attrs } : null;
}

/** Normalize a URL entered in the link popover; return null for disallowed or relative inputs. */
export function normalizePopoverLinkUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === '') return '';
  // Reject relative paths, protocol-relative URLs, and in-document fragments
  // (`UrlRelative::Deny` strips them on save/send).
  if (trimmed.startsWith('/') || trimmed.startsWith('#') || trimmed.startsWith('?')) return null;
  // Bare email address -> `mailto:` (exclude `:` and `/` so `mailto:` and
  // `https://...@handle` URLs are never misclassified as bare addresses).
  if (/^[^\s@:/]+@[^\s@:/]+\.[^\s@:/]+$/.test(trimmed)) return `mailto:${trimmed}`;
  // Host with explicit port (e.g. `localhost:3000`, `example.com:8080/x`) -> not a URL scheme.
  if (/^localhost:\d+(?:[/?#]|$)/i.test(trimmed)) return `http://${trimmed}`;
  if (/^[a-z0-9-]+(?:\.[a-z0-9-]+)+:\d+(?:[/?#]|$)/i.test(trimmed)) return `https://${trimmed}`;
  const schemeMatch = /^([a-z][a-z0-9+.-]*):/i.exec(trimmed);
  if (schemeMatch) {
    const scheme = schemeMatch[1].toLowerCase();
    return scheme === 'http' || scheme === 'https' || scheme === 'mailto' || scheme === 'tel' ? trimmed : null;
  }
  return `https://${trimmed}`;
}

interface ToolbarProps {
  editor: Editor;
  disabled: boolean;
}

function Toolbar({ editor, disabled }: ToolbarProps) {
  const { t } = useTranslation(['common', 'compose']);
  // The editor does not re-render on every transaction, so the toolbar
  // subscribes to the formatting at the cursor (or across the selection) and
  // every control follows it. A font or size not in the pickers (one a
  // webmail draft carried) shows as the default.
  const format = useEditorState({
    editor,
    selector: ({ editor }) => {
      const style = (editor.getAttributes('textStyle').style as string | null) ?? null;
      const isImageNodeSelected =
        editor.state.selection instanceof NodeSelection && editor.state.selection.node.type.name === 'image';
      const linkActive = isImageNodeSelected ? selectedImageLinkAttrs(editor) !== null : editor.isActive('link');
      return {
        bold: editor.isActive('bold'),
        italic: editor.isActive('italic'),
        underline: editor.isActive('underline'),
        strike: editor.isActive('strike'),
        bulletList: editor.isActive('bulletList'),
        orderedList: editor.isActive('orderedList'),
        blockquote: editor.isActive('blockquote'),
        link: linkActive,
        font: offered(style, 'font-family', FONTS),
        size: offered(style, 'font-size', FONT_SIZES),
        color: offered(style, 'color', TEXT_COLORS),
      };
    },
  });
  // `window.prompt` is unreliable in the Tauri webview (and ugly in any
  // case), so the Link button toggles an inline popover instead.
  const [linkPopoverOpen, setLinkPopoverOpen] = useState(false);
  const [linkUrl, setLinkUrl] = useState('');
  const [linkError, setLinkError] = useState<string | null>(null);
  const linkInputRef = useRef<HTMLInputElement | null>(null);
  // When opening the link popover on an inline image `NodeSelection`, capture
  // its exact position so focusing the URL input never collapses or bleeds the
  // link onto adjacent icons or text.
  const selectedImageRangeRef = useRef<{ from: number; to: number } | null>(null);

  // Focus the URL input when the popover opens. We avoid the `autoFocus`
  // attribute (a11y lint blocks it because it can disorient screen readers);
  // imperatively focusing only on the open transition keeps the lint happy
  // while preserving the expected UX.
  useEffect(() => {
    if (linkPopoverOpen) {
      linkInputRef.current?.focus();
    }
  }, [linkPopoverOpen]);

  const closeLinkPopover = () => {
    selectedImageRangeRef.current = null;
    setLinkError(null);
    setLinkPopoverOpen(false);
  };

  const openLinkPopover = () => {
    setLinkError(null);
    const { selection } = editor.state;
    if (selection instanceof NodeSelection && selection.node.type.name === 'image') {
      selectedImageRangeRef.current = { from: selection.from, to: selection.to };
      const attrs = selectedImageLinkAttrs(editor);
      setLinkUrl(typeof attrs?.href === 'string' ? attrs.href : '');
    } else {
      selectedImageRangeRef.current = null;
      const prev = (editor.getAttributes('link').href as string | undefined) ?? '';
      setLinkUrl(prev);
    }
    setLinkPopoverOpen(true);
  };

  const setOrUnsetLinkOnSelectedImage = (url: string): boolean => {
    const range = selectedImageRangeRef.current;
    if (!range) return false;
    const node = editor.state.doc.nodeAt(range.from);
    if (node?.type.name !== 'image') return false;
    const linkType = editor.schema.marks.link;
    if (!linkType) return false;
    const tr = editor.state.tr;
    if (url === '') {
      tr.removeMark(range.from, range.to, linkType);
    } else {
      const existing = node.marks.find((m) => m.type === linkType);
      tr.addMark(range.from, range.to, linkType.create({ ...(existing?.attrs ?? {}), href: url }));
    }
    editor.view.dispatch(tr);
    editor.view.focus();
    return true;
  };

  const applyLink = () => {
    const normalized = normalizePopoverLinkUrl(linkUrl);
    if (normalized === null) {
      setLinkError(t('compose:invalidLinkUrl'));
      return;
    }
    if (setOrUnsetLinkOnSelectedImage(normalized)) {
      closeLinkPopover();
      return;
    }
    if (normalized === '') {
      editor.chain().focus().extendMarkRange('link').unsetLink().run();
    } else {
      editor.chain().focus().extendMarkRange('link').setLink({ href: normalized }).run();
    }
    closeLinkPopover();
  };

  const removeLink = () => {
    if (setOrUnsetLinkOnSelectedImage('')) {
      closeLinkPopover();
      return;
    }
    editor.chain().focus().extendMarkRange('link').unsetLink().run();
    closeLinkPopover();
  };

  // Tooltip modifier: ⌘ on macOS, Ctrl elsewhere. (The surrounding tooltip text
  // is still hardcoded English, as it is for every other button in this
  // toolbar — that predates this change and is tracked separately.)
  const platform = currentPlatform();

  const btn = (label: ReactNode, title: string, active: boolean, onClick: () => void, enabled = true) => (
    <button
      type="button"
      title={title}
      onClick={onClick}
      disabled={disabled || !enabled}
      className={`px-1.5 py-1 rounded text-xs font-medium border transition-colors disabled:opacity-40 disabled:cursor-not-allowed ${
        active
          ? 'bg-primary-100 text-primary-700 border-primary-200'
          : 'bg-white text-gray-700 border-transparent hover:bg-gray-100'
      }`}
    >
      {label}
    </button>
  );

  return (
    <div className="relative flex flex-wrap items-center gap-0.5 px-2 py-1.5 border-b border-gray-200 bg-gray-50 rounded-t-lg">
      {btn('B', `Bold (${formatShortcut(platform, 'B')})`, format.bold, () =>
        editor.chain().focus().toggleBold().run(),
      )}
      {btn('I', `Italic (${formatShortcut(platform, 'I')})`, format.italic, () =>
        editor.chain().focus().toggleItalic().run(),
      )}
      {btn('U', `Underline (${formatShortcut(platform, 'U')})`, format.underline, () =>
        editor.chain().focus().toggleUnderline().run(),
      )}
      {btn('S', 'Strikethrough', format.strike, () => editor.chain().focus().toggleStrike().run())}
      <span className="w-px h-4 bg-gray-300 mx-0.5" />
      {btn(ICONS.bulletList, 'Bullet list', format.bulletList, () => editor.chain().focus().toggleBulletList().run())}
      {btn(ICONS.orderedList, 'Numbered list', format.orderedList, () =>
        editor.chain().focus().toggleOrderedList().run(),
      )}
      {btn('❝', 'Quote', format.blockquote, () => editor.chain().focus().toggleBlockquote().run())}
      {btn(ICONS.outdent, `${t('compose:outdent')} (${formatShortcut(platform, '[')})`, false, () =>
        editor.chain().focus().outdent().run(),
      )}
      {btn(ICONS.indent, `${t('compose:indent')} (${formatShortcut(platform, ']')})`, false, () =>
        editor.chain().focus().indent().run(),
      )}
      <span className="w-px h-4 bg-gray-300 mx-0.5" />
      {btn(ICONS.link, 'Insert link', format.link || linkPopoverOpen, openLinkPopover)}
      <span className="w-px h-4 bg-gray-300 mx-0.5" />
      <Select
        value={format.font}
        options={[{ value: '', label: t('compose:defaultFont') }, ...FONTS]}
        onChange={(value) =>
          value ? editor.chain().focus().setFontFamily(value).run() : editor.chain().focus().unsetFontFamily().run()
        }
        ariaLabel={t('compose:font')}
        disabled={disabled}
        size="xs"
      />
      <Select
        value={format.size}
        options={[{ value: '', label: t('compose:defaultFontSize') }, ...FONT_SIZES]}
        onChange={(value) =>
          value ? editor.chain().focus().setFontSize(value).run() : editor.chain().focus().unsetFontSize().run()
        }
        ariaLabel={t('compose:fontSize')}
        disabled={disabled}
        size="xs"
      />
      <Select
        value={format.color}
        options={[
          { value: '', label: t('compose:defaultColor') },
          ...TEXT_COLORS.map(({ key, value }) => ({ value, label: t(`compose:colors.${key}`) })),
        ]}
        onChange={(value) =>
          value ? editor.chain().focus().setColor(value).run() : editor.chain().focus().unsetColor().run()
        }
        ariaLabel={t('compose:textColor')}
        disabled={disabled}
        size="xs"
      />
      <span className="w-px h-4 bg-gray-300 mx-0.5" />
      {btn(ICONS.clearFormatting, t('compose:clearFormatting'), false, () =>
        editor.chain().focus().clearFormatting().run(),
      )}

      {linkPopoverOpen && (
        <div className="absolute top-full left-2 z-20 mt-1 flex flex-col gap-1 rounded-lg border border-gray-200 bg-white p-1.5 shadow-lg">
          <div className="flex items-center gap-1">
            <input
              type="url"
              ref={linkInputRef}
              value={linkUrl}
              onChange={(e) => {
                setLinkUrl(e.target.value);
                if (linkError) setLinkError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  applyLink();
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  closeLinkPopover();
                }
              }}
              placeholder="https://example.com" // i18n-ignore: example URL the user replaces with their own link
              className="w-64 rounded border border-gray-300 px-2 py-1 text-xs outline-none focus:border-primary-500"
            />
            <button
              type="button"
              onClick={applyLink}
              className="rounded bg-primary-600 px-2 py-1 text-xs font-medium text-white hover:bg-primary-700"
            >
              Apply
            </button>
            {format.link && (
              <button
                type="button"
                onClick={removeLink}
                className="rounded border border-gray-300 px-2 py-1 text-xs font-medium text-gray-700 hover:bg-gray-100"
              >
                Remove
              </button>
            )}
            <button
              type="button"
              onClick={closeLinkPopover}
              className="rounded px-1.5 py-1 text-xs text-gray-400 hover:bg-gray-100 hover:text-gray-700"
              title={t('common:actions.close')}
            >
              ×
            </button>
          </div>
          {linkError && (
            <p role="alert" className="text-xs text-red-600 px-0.5">
              {linkError}
            </p>
          )}
        </div>
      )}
    </div>
  );
}

function readFileAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

/** The images among `files`, which go inline, and the rest. */
function splitFiles(files: FileList | null | undefined): { images: File[]; others: File[] } {
  const all = Array.from(files ?? []);
  return {
    images: all.filter((f) => f.type.startsWith('image/')),
    others: all.filter((f) => !f.type.startsWith('image/')),
  };
}

function insertImages(view: EditorView, images: File[]) {
  for (const file of images) {
    void readFileAsDataUrl(file).then((dataUrl) => {
      if (view.isDestroyed) return;
      // Do not inherit marks (such as a surrounding Link mark) onto a pasted/dropped image.
      view.dispatch(
        view.state.tr.replaceSelectionWith(
          view.state.schema.nodes.image.create({ src: dataUrl, alt: file.name }),
          false,
        ),
      );
    });
  }
}
