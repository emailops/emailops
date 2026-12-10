// The engine step's primary button ends the wizard without waiting for the
// chat model: it starts the download (when the model is not on disk), saves
// the config, turns AI on and finishes. A download that cannot even start
// saves nothing; a save that fails after the download started keeps the step,
// and pressing again asks for the download again (the backend ignores a
// second request for a model already downloading).

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// Stable identity: `t` is a dependency of the step's mount effect.
const translate = (key: string, vars?: Record<string, string>) =>
  vars ? `${key}(${Object.values(vars).join(',')})` : key;
vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: translate }),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }));
vi.mock('@tauri-apps/plugin-shell', () => ({ open: vi.fn(() => Promise.resolve()) }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn(() => Promise.resolve(null)) }));

const { addLog } = vi.hoisted(() => ({ addLog: vi.fn() }));
vi.mock('@/stores/logStore', () => ({
  useLogStore: (selector: (s: { addLog: typeof addLog }) => unknown) => selector({ addLog }),
}));

const calls: string[] = [];
const api = vi.hoisted(() => ({
  getAiConfig: vi.fn(),
  detectAiCapability: vi.fn(() => Promise.resolve({ embeddedAiAvailable: true })),
  listCatalogModels: vi.fn(),
  startModelDownload: vi.fn(),
  setAiConfig: vi.fn(),
  setPref: vi.fn(),
  currentPlatform: vi.fn(() => 'macos'),
}));
vi.mock('@/lib/api', () => api);

import { StepAiBackend } from './StepAiBackend';

const NOTHING = { model: null, embeddingModel: null };
const embed = { id: 'embed', kind: 'embedding', recommended: true, isLocal: true, sizeBytes: 1 };
function chat(id: string, isLocal: boolean, recommended = false) {
  return {
    id,
    displayName: id,
    kind: 'chat',
    recommended,
    isLocal,
    isLinked: false,
    sizeBytes: 5_700_000_000,
    minRamGb: 8,
    license: 'apache-2.0',
  };
}

describe('StepAiBackend — the primary button', () => {
  let container: HTMLDivElement;
  let root: Root;
  const onFinish = vi.fn();

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    calls.length = 0;
    api.getAiConfig.mockResolvedValue({
      provider: 'llamacpp',
      model: '',
      embeddingModel: '',
      remembered: { llamacpp: NOTHING, ollama: NOTHING, openrouter: NOTHING },
      server: {
        baseUrl: null,
        embeddingSource: 'server',
        contextWindow: 0,
        embeddingBatchSize: 8,
        disclosedHost: null,
      },
    });
    api.startModelDownload.mockImplementation(async () => {
      calls.push('startModelDownload');
    });
    api.setAiConfig.mockImplementation(async () => {
      calls.push('setAiConfig');
    });
    api.setPref.mockImplementation(async (key: string, value: string) => {
      calls.push(`setPref:${key}=${value}`);
    });
    container = document.createElement('div');
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  const settle = () => act(async () => new Promise((resolve) => setTimeout(resolve, 0)));

  async function mount(catalog: unknown[]) {
    api.listCatalogModels.mockResolvedValue(catalog);
    await act(async () => {
      root.render(<StepAiBackend onBack={() => {}} onFinish={onFinish} />);
    });
    await settle();
  }

  function primary(): HTMLButtonElement {
    const found = container.querySelector<HTMLButtonElement>('[data-testid="ai-backend-primary"]');
    if (!found) throw new Error('primary button not rendered');
    return found;
  }

  async function press() {
    await act(async () => primary().click());
    await settle();
  }

  it('offers to download the recommended model with its size', async () => {
    await mount([chat('big', false, true), embed]);
    expect(primary().textContent).toBe('auth:onboarding.aiBackend.downloadAndStart(5.7 GB)');
  });

  it('marks the recommended model over the default a fresh install reports', async () => {
    // A fresh install reports the backend's fixed default as the configured
    // model; it is not on disk, so the recommendation must win.
    api.getAiConfig.mockResolvedValue({
      provider: 'llamacpp',
      model: 'small',
      embeddingModel: 'embed',
      remembered: { llamacpp: { model: 'small', embeddingModel: 'embed' }, ollama: NOTHING, openrouter: NOTHING },
      server: {
        baseUrl: null,
        embeddingSource: 'server',
        contextWindow: 0,
        embeddingBatchSize: 8,
        disclosedHost: null,
      },
    });
    await mount([
      { ...chat('small', false), sizeBytes: 3_000_000_000 },
      { ...chat('big', false, true), sizeBytes: 22_400_000_000 },
      embed,
    ]);
    expect(primary().textContent).toBe('auth:onboarding.aiBackend.downloadAndStart(22.4 GB)');
  });

  it('starts right away with a model already on disk', async () => {
    await mount([chat('big', true, true), embed]);
    expect(primary().textContent).toBe('auth:onboarding.aiBackend.start');

    await press();

    expect(calls).toEqual(['setAiConfig', 'setPref:ai_enabled=true']);
    expect(onFinish).toHaveBeenCalledTimes(1);
  });

  it('starts the download, saves, turns AI on and finishes without waiting', async () => {
    await mount([chat('big', false, true), embed]);

    await press();

    expect(calls).toEqual(['startModelDownload', 'setAiConfig', 'setPref:ai_enabled=true']);
    expect(api.startModelDownload).toHaveBeenCalledWith('big');
    expect(api.setAiConfig.mock.calls[0].slice(0, 3)).toEqual(['llamacpp', 'big', 'embed']);
    expect(onFinish).toHaveBeenCalledTimes(1);
  });

  it('lets any row be chosen, also one not on disk', async () => {
    await mount([chat('big', false, true), chat('small', false), embed]);
    const pick = container.querySelector<HTMLButtonElement>('[data-testid="choose-model-small"]');
    await act(async () => pick?.click());

    await press();

    expect(api.startModelDownload).toHaveBeenCalledWith('small');
  });

  it('saves nothing when the download cannot start', async () => {
    api.startModelDownload.mockRejectedValue(new Error('Not enough disk space'));
    await mount([chat('big', false, true), embed]);

    await press();

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Not enough disk space');
    expect(api.setAiConfig).not.toHaveBeenCalled();
    expect(api.setPref).not.toHaveBeenCalled();
    expect(onFinish).not.toHaveBeenCalled();
  });

  it('keeps the step when saving fails after the download started, and asks again on retry', async () => {
    api.setAiConfig.mockRejectedValueOnce(new Error('database is locked'));
    await mount([chat('big', false, true), embed]);

    await press();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('database is locked');
    expect(onFinish).not.toHaveBeenCalled();

    await press();
    expect(api.startModelDownload).toHaveBeenCalledTimes(2);
    expect(onFinish).toHaveBeenCalledTimes(1);
  });

  it('keeps the step when AI cannot be turned on', async () => {
    api.setPref.mockRejectedValue(new Error('database is locked'));
    await mount([chat('big', true, true), embed]);

    await press();

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('database is locked');
    expect(onFinish).not.toHaveBeenCalled();
  });

  it('no longer offers Ollama: the own-server card covers it', async () => {
    await mount([chat('big', true, true), embed]);
    expect(container.textContent).not.toContain('auth:onboarding.aiBackend.ollamaTitle');
    expect(container.textContent).toContain('auth:onboarding.aiBackend.ownServerTitle');
  });
});
