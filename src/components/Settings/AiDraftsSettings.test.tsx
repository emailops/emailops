// "Show the AI Draft button" is its own preference beside "Enable AI Drafts":
// on until the user turns it off, and of no use while AI drafts are off.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', () => ({
  getPref: vi.fn(),
  setPref: vi.fn(async () => {}),
}));

import { initI18n } from '@/i18n';
import * as api from '@/lib/api';
import { AiDraftsSettings } from './AiDraftsSettings';

let container: HTMLDivElement;
let root: Root;

beforeAll(async () => {
  await initI18n('en');
});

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

async function open(prefs: Record<string, string>) {
  vi.mocked(api.getPref).mockImplementation(async (key) => prefs[key] ?? null);
  await act(async () => root.render(<AiDraftsSettings />));
}

const switches = () => [...container.querySelectorAll<HTMLButtonElement>('[role="switch"]')];
const showButton = () => switches()[1];

async function save() {
  const button = [...container.querySelectorAll('button')].find((b) => b.textContent === 'Save');
  await act(async () => button?.click());
}

describe('AiDraftsSettings: Show the AI Draft button', () => {
  it('is on until the user turns it off', async () => {
    await open({});
    expect(showButton().getAttribute('aria-label')).toBe('Show the AI Draft button');
    expect(showButton().getAttribute('aria-checked')).toBe('true');
  });

  it('saves its own preference and leaves AI drafts on', async () => {
    await open({});
    await act(async () => showButton().click());
    await save();
    expect(api.setPref).toHaveBeenCalledWith('ai_draft_button_visible', 'false');
    expect(api.setPref).toHaveBeenCalledWith('ai_drafts_enabled', 'true');
  });

  it('shows the saved choice', async () => {
    await open({ ai_draft_button_visible: 'false' });
    expect(showButton().getAttribute('aria-checked')).toBe('false');
  });

  it('cannot be changed while AI drafts are off', async () => {
    await open({ ai_drafts_enabled: 'false' });
    expect(showButton().disabled).toBe(true);
    await act(async () => switches()[0].click());
    expect(showButton().disabled).toBe(false);
  });
});
