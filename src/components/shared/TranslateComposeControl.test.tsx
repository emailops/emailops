import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

type Handler = (event: { payload: unknown }) => void;

const eventMock = vi.hoisted(() => ({
  handlers: {} as Record<string, Handler>,
  listen: vi.fn(),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: eventMock.listen,
}));

const apiMock = vi.hoisted(() => ({
  translateComposeText: vi.fn(),
}));
vi.mock('@/lib/api', () => apiMock);

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { language: 'en' },
  }),
}));

import { useAiStore } from '@/stores/aiStore';
import { useTranslationEnabledStore } from '@/stores/featureToggleStore';
import { TranslateComposeControl } from './TranslateComposeControl';

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  useAiStore.setState({ enabled: true });
  useTranslationEnabledStore.setState({ enabled: true, isLoading: false });
  eventMock.handlers = {};
  eventMock.listen.mockReset();
  apiMock.translateComposeText.mockReset();
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe('TranslateComposeControl', () => {
  it('applies compose-translated even when the event arrives before translateComposeText resolves', async () => {
    eventMock.listen.mockImplementation((name: string, handler: Handler) => {
      eventMock.handlers[name] = handler;
      return Promise.resolve(() => {});
    });
    apiMock.translateComposeText.mockImplementationOnce(async () => {
      eventMock.handlers['compose-translated']({
        payload: { requestId: 'req-fast', text: 'Hola mundo' },
      });
      return 'req-fast';
    });

    const onApply = vi.fn();
    await act(async () => {
      root.render(<TranslateComposeControl bodyHtml="<p>Hello world</p>" onApply={onApply} fixedTargetCode="es" />);
    });

    const btn = container.querySelector('button');
    expect(btn).not.toBeNull();
    await act(async () => {
      btn?.click();
    });

    expect(onApply).toHaveBeenCalledWith('<p>Hola mundo</p>');
    expect(btn?.disabled).toBe(false);
  });

  it('calls unlisten immediately if unmounted before listen() resolves', async () => {
    let resolveListen!: (fn: () => void) => void;
    const unlisten = vi.fn();
    eventMock.listen.mockImplementationOnce(
      () =>
        new Promise<() => void>((res) => {
          resolveListen = res;
        }),
    );

    await act(async () => {
      root.render(<TranslateComposeControl bodyHtml="<p>Hello</p>" onApply={vi.fn()} fixedTargetCode="es" />);
    });
    act(() => root.unmount());

    await act(async () => {
      resolveListen(unlisten);
    });

    expect(unlisten).toHaveBeenCalledTimes(1);
  });
});
