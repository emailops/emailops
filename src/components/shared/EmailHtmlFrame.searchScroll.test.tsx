import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { initialThemeState, useThemeStore } from '@/stores/themeStore';
import { EmailHtmlFrame } from './EmailHtmlFrame';

describe('EmailHtmlFrame search match scroll expands iframe height first', () => {
  let scroller: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    useThemeStore.setState({ ...initialThemeState, isLoading: false });
    scroller = document.createElement('div');
    scroller.style.overflowY = 'auto';
    Object.defineProperty(scroller, 'clientHeight', { value: 400, configurable: true });
    Object.defineProperty(scroller, 'scrollHeight', { value: 1200, configurable: true });
    scroller.getBoundingClientRect = () => new DOMRect(0, 0, 600, 400);
    document.body.appendChild(scroller);
    root = createRoot(scroller);
  });

  afterEach(() => {
    act(() => root.unmount());
    scroller.remove();
    useThemeStore.setState({ ...initialThemeState });
  });

  it('applies the expanded iframe height synchronously on the DOM before calling scrollTo', async () => {
    await act(async () => {
      root.render(<EmailHtmlFrame html="<p>Short reply</p>" allowRemoteContent={false} />);
    });

    const iframe = scroller.querySelector('iframe') as HTMLIFrameElement;
    expect(iframe.style.height).toBe('40px');
    iframe.getBoundingClientRect = () => new DOMRect(0, 0, 600, Number.parseInt(iframe.style.height, 10) || 40);

    let heightWhenScrolled: string | null = null;
    scroller.scrollTo = vi.fn(() => {
      heightWhenScrolled = iframe.style.height;
    }) as unknown as typeof scroller.scrollTo;

    await act(async () => {
      window.dispatchEvent(
        new MessageEvent('message', {
          source: iframe.contentWindow,
          data: { __emailFrame: true, type: 'matches', count: 1, activeTop: 600, height: 1200 },
        }),
      );
    });

    expect(scroller.scrollTo).toHaveBeenCalledTimes(1);
    expect(heightWhenScrolled).toBe('1200px');
  });
});
