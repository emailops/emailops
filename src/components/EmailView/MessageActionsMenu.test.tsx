// The ⋮ menu of one message in the conversation: Reply, Reply all, Forward and
// Delete for that message, usable from the keyboard, never folding the
// message it sits in.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));

import { useOverlayStore } from '@/stores/overlayStore';
import { MessageActionsMenu } from './MessageActionsMenu';

let container: HTMLDivElement;
let root: Root;
const onAction = vi.fn();
const onParentClick = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render(canDelete = true) {
  act(() => {
    root.render(
      // biome-ignore lint/a11y/noStaticElementInteractions: stands in for the message header the menu sits in
      // biome-ignore lint/a11y/useKeyWithClickEvents: as above
      <div onClick={onParentClick}>
        <MessageActionsMenu emailId="m2" canDelete={canDelete} label="More actions" onAction={onAction} />
      </div>,
    );
  });
}

const trigger = () => container.querySelector<HTMLButtonElement>('[data-testid="thread-message-menu-m2"]');
const item = (action: string) =>
  document.body.querySelector<HTMLButtonElement>(`[data-testid="thread-message-action-${action}"]`);

function press(key: string) {
  act(() => {
    window.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));
  });
}

describe('MessageActionsMenu', () => {
  it('opens on click with the focus on its first action', () => {
    render();
    act(() => trigger()?.click());

    expect(trigger()?.getAttribute('aria-expanded')).toBe('true');
    expect(item('reply')).not.toBeNull();
    expect(document.activeElement).toBe(item('reply'));
  });

  it('names the button and lists Reply, Reply all, Forward and Delete', () => {
    render();
    expect(trigger()?.getAttribute('aria-label')).toBe('More actions');
    act(() => trigger()?.click());

    expect(['reply', 'replyAll', 'forward', 'delete'].map((a) => item(a)?.textContent)).toEqual([
      'compose:reply',
      'compose:replyAll',
      'compose:forward',
      'inbox:messageActions.delete',
    ]);
  });

  it('closes on Escape and gives the focus back to its button', () => {
    render();
    act(() => trigger()?.click());

    press('Escape');

    expect(item('reply')).toBeNull();
    expect(trigger()?.getAttribute('aria-expanded')).toBe('false');
    expect(document.activeElement).toBe(trigger());
  });

  it('runs the chosen action, closes, and gives the focus back', () => {
    render();
    act(() => trigger()?.click());

    act(() => item('forward')?.click());

    expect(onAction).toHaveBeenCalledWith('forward');
    expect(item('reply')).toBeNull();
    expect(document.activeElement).toBe(trigger());
  });

  it('leaves Delete out when the message cannot be deleted', () => {
    render(false);
    act(() => trigger()?.click());

    expect(item('reply')).not.toBeNull();
    expect(item('delete')).toBeNull();
  });

  it('never folds the message it sits in', () => {
    render();
    act(() => trigger()?.click());
    act(() => item('reply')?.click());

    expect(onParentClick).not.toHaveBeenCalled();
  });

  it('holds the keyboard shortcuts back while open', () => {
    render();
    act(() => trigger()?.click());
    expect(useOverlayStore.getState().count).toBe(1);

    press('Escape');
    expect(useOverlayStore.getState().count).toBe(0);
  });

  it('closes when the conversation scrolls under it', () => {
    render();
    act(() => trigger()?.click());

    act(() => {
      window.dispatchEvent(new Event('scroll'));
    });

    expect(item('reply')).toBeNull();
  });
});
