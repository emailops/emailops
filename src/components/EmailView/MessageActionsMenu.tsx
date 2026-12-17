import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { computeDropdownTop } from '@/lib/dropdownPosition';
import { useOverlay } from '@/stores/overlayStore';

export type MessageAction = 'reply' | 'replyAll' | 'forward' | 'delete';

interface MessageActionsMenuProps {
  emailId: string;
  /** Delete is left out for a message already in the Trash, or not yet at
   *  the provider (`canDeleteMessage`). */
  canDelete: boolean;
  /** Accessible name of the ⋮ button: names the message (sender, date). */
  label: string;
  onAction: (action: MessageAction) => void;
}

/**
 * The ⋮ of one message in the conversation: Reply, Reply all, Forward and
 * Delete for that message alone. A disclosure (a button that shows a list of
 * buttons): Tab walks the list, Escape or choosing closes it and gives the
 * focus back. Portalled with a fixed position like `EmailActionsMenu`, so it
 * closes when anything scrolls instead of floating away from its message.
 * Holds no store subscription: one is rendered per open message.
 */
export function MessageActionsMenu({ emailId, canDelete, label, onAction }: MessageActionsMenuProps) {
  const { t } = useTranslation(['inbox', 'compose']);
  const [open, setOpen] = useState(false);
  useOverlay(open);
  const [pos, setPos] = useState<{ top: number; right: number } | null>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const close = (focusButton: boolean) => {
    setOpen(false);
    if (focusButton) buttonRef.current?.focus();
  };

  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (!buttonRef.current?.contains(target) && !listRef.current?.contains(target)) setOpen(false);
    };
    // The global shortcuts stand down while the menu is open (useOverlay), so
    // Escape has to be handled here.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      setOpen(false);
      buttonRef.current?.focus();
    };
    const onScroll = () => setOpen(false);
    document.addEventListener('mousedown', onMouseDown);
    window.addEventListener('keydown', onKey);
    window.addEventListener('scroll', onScroll, true);
    window.addEventListener('resize', onScroll);
    return () => {
      document.removeEventListener('mousedown', onMouseDown);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', onScroll, true);
      window.removeEventListener('resize', onScroll);
    };
  }, [open]);

  // Placed below the button, then — before paint — flipped above it or
  // clamped so it never clips past the bottom of the window.
  useLayoutEffect(() => {
    if (!open) return;
    const anchor = buttonRef.current?.getBoundingClientRect();
    const menuHeight = listRef.current?.getBoundingClientRect().height;
    listRef.current?.querySelector<HTMLButtonElement>('button')?.focus();
    if (!anchor || !menuHeight) return;
    const top = computeDropdownTop({
      anchorTop: anchor.top,
      anchorBottom: anchor.bottom,
      menuHeight,
      viewportHeight: window.innerHeight,
    });
    setPos((p) => (p && p.top !== top ? { ...p, top } : p));
  }, [open]);

  const actions: { action: MessageAction; label: string }[] = [
    { action: 'reply', label: t('compose:reply') },
    { action: 'replyAll', label: t('compose:replyAll') },
    { action: 'forward', label: t('compose:forward') },
    ...(canDelete ? [{ action: 'delete' as const, label: t('inbox:messageActions.delete') }] : []),
  ];

  return (
    <>
      <button
        ref={buttonRef}
        type="button"
        data-testid={`thread-message-menu-${emailId}`}
        aria-label={label}
        title={label}
        aria-expanded={open}
        onClick={(e) => {
          e.stopPropagation();
          if (!open && buttonRef.current) {
            const rect = buttonRef.current.getBoundingClientRect();
            setPos({ top: rect.bottom + 4, right: window.innerWidth - rect.right });
          }
          setOpen(!open);
        }}
        className="p-1 text-gray-400 hover:text-gray-600 rounded hover:bg-gray-100 transition-colors"
      >
        <svg className="w-4 h-4" fill="currentColor" viewBox="0 0 20 20" aria-hidden="true">
          <path d="M10 6a2 2 0 110-4 2 2 0 010 4zM10 12a2 2 0 110-4 2 2 0 010 4zM10 18a2 2 0 110-4 2 2 0 010 4z" />
        </svg>
      </button>
      {open &&
        pos &&
        createPortal(
          // biome-ignore lint/a11y/noStaticElementInteractions: only stops clicks from reaching the message header
          // biome-ignore lint/a11y/useKeyWithClickEvents: as above; the buttons inside handle the keyboard
          <div
            ref={listRef}
            onClick={(e) => e.stopPropagation()}
            className="fixed z-50 min-w-40 rounded-lg border border-gray-200 bg-white py-1 shadow-lg"
            style={{ top: pos.top, right: pos.right }}
          >
            {actions.map(({ action, label: text }) => (
              <button
                key={action}
                type="button"
                data-testid={`thread-message-action-${action}`}
                onClick={(e) => {
                  e.stopPropagation();
                  close(true);
                  onAction(action);
                }}
                className={`block w-full px-3 py-1.5 text-left text-sm hover:bg-gray-100 ${
                  action === 'delete' ? 'text-red-600' : 'text-gray-700'
                }`}
              >
                {text}
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}
