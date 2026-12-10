// "My own server" in the first-run wizard: an OpenAI-compatible server the
// user runs (Ollama, LM Studio, another), saved through the same provider as
// Settings → AI. The email index stays on this computer when the in-app
// runtime works here; a server on another machine needs the disclosure first.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, string>) => (params ? `${key}(${Object.values(params).join(',')})` : key),
  }),
}));
vi.mock('@/stores/overlayStore', () => ({ useOverlay: () => {} }));
const api = vi.hoisted(() => ({
  listOpenAiCompatibleModels: vi.fn(),
  setAiConfig: vi.fn(async () => {}),
  setPref: vi.fn(async () => {}),
  currentPlatform: vi.fn(() => 'macos'),
}));
vi.mock('@/lib/api', () => api);

import type { CatalogModel } from '@/types';
import { OwnServerForm } from './OwnServerForm';

const catalog = [
  { id: 'bundled-embed', kind: 'embedding', isLocal: true, recommended: true },
  { id: 'chat-model', kind: 'chat', isLocal: false, recommended: true },
] as CatalogModel[];

let container: HTMLDivElement;
let root: Root;
const onFinish = vi.fn();
const onUseAppAi = vi.fn();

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

function render(embeddedAvailable: boolean | null = true) {
  act(() =>
    root.render(
      <OwnServerForm
        catalog={catalog}
        embeddedAvailable={embeddedAvailable}
        disclosedHost={null}
        onFinish={onFinish}
        onUseAppAi={onUseAppAi}
      />,
    ),
  );
}

function button(text: string) {
  const found = [...container.querySelectorAll('button')].find((b) => b.textContent?.includes(text));
  if (!found) throw new Error(`button ${text} not rendered`);
  return found;
}

function input(testId: string) {
  const found = container.querySelector<HTMLInputElement>(`[data-testid="${testId}"]`);
  if (!found) throw new Error(`${testId} not rendered`);
  return found;
}

async function click(el: HTMLElement) {
  await act(async () => el.click());
}

async function type(el: HTMLInputElement, value: string) {
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
  await act(async () => {
    setValue?.call(el, value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

function savedServer() {
  return api.setAiConfig.mock.calls[0] as unknown as [
    string,
    string,
    string,
    null,
    number,
    boolean,
    undefined,
    Record<string, unknown>,
  ];
}

describe('OwnServerForm', () => {
  it('suggests the usual local servers with their /v1 path', async () => {
    render();
    await click(button('auth:onboarding.ownServer.presetLmStudio'));
    expect(input('own-server-url').value).toBe('http://localhost:1234/v1');
    await click(button('auth:onboarding.ownServer.presetOllama'));
    expect(input('own-server-url').value).toBe('http://localhost:11434/v1');
  });

  it('lists the models, adopts the URL that answered, and saves a local server without the disclosure', async () => {
    api.listOpenAiCompatibleModels.mockResolvedValue({
      baseUrl: 'http://localhost:8080/v1',
      models: [{ id: 'served-model', name: 'served-model' }],
    });
    render();
    await type(input('own-server-url'), 'http://localhost:8080');
    await click(button('auth:onboarding.ownServer.connect'));
    expect(input('own-server-url').value).toBe('http://localhost:8080/v1');

    await click(button('served-model'));
    await click(button('auth:onboarding.ownServer.saveAndStart'));

    const [provider, model, embedding, , contextWindow, , , server] = savedServer();
    expect([provider, model, embedding, contextWindow]).toEqual([
      'openai_compatible',
      'served-model',
      'bundled-embed',
      0,
    ]);
    expect(server).toMatchObject({
      baseUrl: 'http://localhost:8080/v1',
      embeddingSource: 'inapp',
      contextWindow: 0,
      disclosureAcceptedHost: null,
    });
    expect(api.setPref).toHaveBeenCalledWith('ai_enabled', 'true');
    expect(onFinish).toHaveBeenCalledTimes(1);
  });

  it('asks for the disclosure before saving a server on another machine', async () => {
    render();
    await type(input('own-server-url'), 'https://gpu.example.net/v1');
    await type(input('own-server-model'), 'typed-model');

    await click(button('auth:onboarding.ownServer.saveAndStart'));
    expect(api.setAiConfig).not.toHaveBeenCalled();

    await click(button('settings:server.disclosureConfirm'));
    expect(savedServer()[7]).toMatchObject({ disclosureAcceptedHost: 'gpu.example.net' });
    expect(onFinish).toHaveBeenCalledTimes(1);
  });

  it('lets the model be typed when the list fails, and offers the three ways out', async () => {
    api.listOpenAiCompatibleModels.mockRejectedValue(new Error('connection refused'));
    render();
    await type(input('own-server-url'), 'http://localhost:1234/v1');
    await click(button('auth:onboarding.ownServer.connect'));

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('connection refused');
    await click(button('auth:onboarding.ownServer.retry'));
    expect(api.listOpenAiCompatibleModels).toHaveBeenCalledTimes(2);
    await click(button('auth:onboarding.ownServer.useAppAi'));
    expect(onUseAppAi).toHaveBeenCalledTimes(1);
    await click(button('auth:onboarding.ownServer.continueWithoutAi'));
    expect(onFinish).toHaveBeenCalledTimes(1);
    expect(api.setPref).not.toHaveBeenCalled();

    await type(input('own-server-model'), 'typed-model');
    await click(button('auth:onboarding.ownServer.saveAndStart'));
    expect(savedServer()[1]).toBe('typed-model');
  });

  it('sends the email index to the server when the in-app runtime cannot run here', async () => {
    render(false);
    await type(input('own-server-url'), 'http://localhost:1234/v1');
    await type(input('own-server-model'), 'typed-model');

    await click(button('auth:onboarding.ownServer.saveAndStart'));

    expect(savedServer()[2]).toBe('');
    expect(savedServer()[7]).toMatchObject({ embeddingSource: 'server' });
  });

  it('keeps the form with the error when saving fails', async () => {
    api.setAiConfig.mockRejectedValueOnce(new Error('the server refused the key'));
    render();
    await type(input('own-server-url'), 'http://localhost:1234/v1');
    await type(input('own-server-model'), 'typed-model');

    await click(button('auth:onboarding.ownServer.saveAndStart'));

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('the server refused the key');
    expect(onFinish).not.toHaveBeenCalled();
  });
});
