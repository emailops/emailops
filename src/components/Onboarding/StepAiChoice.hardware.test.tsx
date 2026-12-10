// The first-run wizard pairs "N GB+ RAM" with a disk figure. The disk figure
// is the download of the chat model recommended for this machine — the one
// the engine step pre-selects — and falls back to the least demanding model
// when none is recommended. Choosing only reports the choice: the wizard
// writes `ai_enabled`.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { StepAiChoice } from './StepAiChoice';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, string>) =>
      params
        ? `${key}(${Object.entries(params)
            .map(([k, v]) => `${k}=${v}`)
            .join(',')})`
        : key,
  }),
}));
vi.mock('@/components/DataLocation/DataLocationLine', () => ({ DataLocationLine: () => null }));
const api = vi.hoisted(() => ({ listCatalogModels: vi.fn() }));
vi.mock('@/lib/api', () => ({
  listCatalogModels: api.listCatalogModels,
  detectAiCapability: vi.fn(async () => ({
    appleSilicon: true,
    localAiCapable: true,
    embeddedAiAvailable: true,
    totalRamGb: 16,
    minRamGbForLocalAi: 8,
    minDownloadBytesForLocalAi: 3_013_027_808,
    os: 'macos',
    arch: 'aarch64',
  })),
}));

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function hardwareLine() {
  return [...container.querySelectorAll('p')]
    .map((p) => p.textContent ?? '')
    .find((s) => s.startsWith('auth:onboarding.aiChoice.useAiHardware'));
}

const chat = (sizeBytes: number, recommended: boolean) => ({ kind: 'chat', sizeBytes, recommended });

describe('StepAiChoice hardware line', () => {
  it('shows the download of the model recommended for this computer', async () => {
    api.listCatalogModels.mockResolvedValue([chat(3_013_027_808, false), chat(5_700_000_000, true)]);
    await act(async () => {
      root.render(<StepAiChoice onChoose={async () => {}} />);
    });
    expect(hardwareLine()).toContain('auth:onboarding.aiChoice.useAiHardware(');
    expect(hardwareLine()).toContain('minRam=8');
    expect(hardwareLine()).toContain('disk=5.7');
  });

  it("falls back to the smallest chat model's download when none is recommended", async () => {
    api.listCatalogModels.mockResolvedValue([chat(3_013_027_808, false)]);
    await act(async () => {
      root.render(<StepAiChoice onChoose={async () => {}} />);
    });
    expect(hardwareLine()).toContain('auth:onboarding.aiChoice.useAiHardwareSmallest(');
    expect(hardwareLine()).toContain('minDisk=3.0');
  });
});

describe('StepAiChoice continue', () => {
  function continueButton() {
    return [...container.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('auth:onboarding.aiChoice.continue'),
    );
  }

  it('reports the recommended choice', async () => {
    api.listCatalogModels.mockResolvedValue([]);
    const onChoose = vi.fn(async () => {});
    await act(async () => {
      root.render(<StepAiChoice onChoose={onChoose} />);
    });

    await act(async () => continueButton()?.click());

    expect(onChoose).toHaveBeenCalledWith('ai');
  });

  it('stays on the step with the error when the choice cannot be saved', async () => {
    api.listCatalogModels.mockResolvedValue([]);
    await act(async () => {
      root.render(<StepAiChoice onChoose={async () => Promise.reject(new Error('locked'))} />);
    });

    await act(async () => continueButton()?.click());

    expect(container.querySelector('[role="alert"]')?.textContent).toContain('locked');
    expect(continueButton()?.disabled).toBe(false);
  });
});
