// The wizard asks for the account first and the AI last: the inbox fills
// while the user decides, and the model downloads after the wizard ends.
// Only the engine step goes back; "Without AI" and the engine's primary
// button both end the wizard.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { WizardStep } from '@/lib/onboarding';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
const api = vi.hoisted(() => ({ setPref: vi.fn(async () => {}) }));
vi.mock('@/lib/api', () => api);
vi.mock('@/components/shared/LanguageSelect', () => ({ LanguageSelect: () => null }));
vi.mock('@/i18n', () => ({ useUiLanguage: () => ({ language: 'en', setLanguage: vi.fn() }) }));
vi.mock('./StepAddAccount', () => ({
  StepAddAccount: ({ onNext }: { onNext: () => void }) => (
    <button type="button" data-testid="account-next" onClick={onNext} />
  ),
}));
vi.mock('./StepLayout', () => ({
  StepLayout: ({ onNext }: { onNext: () => void }) => (
    <button type="button" data-testid="layout-next" onClick={onNext} />
  ),
}));
vi.mock('./StepAiChoice', () => ({
  StepAiChoice: ({ onChoose }: { onChoose: (choice: 'ai' | 'plain') => Promise<void> }) => (
    <>
      <button type="button" data-testid="choose-ai" onClick={() => void onChoose('ai')} />
      <button type="button" data-testid="choose-plain" onClick={() => void onChoose('plain')} />
    </>
  ),
}));
vi.mock('./StepAiBackend', () => ({
  StepAiBackend: ({ onBack, onFinish }: { onBack: () => void; onFinish: () => void }) => (
    <>
      <button type="button" data-testid="backend-back" onClick={onBack} />
      <button type="button" data-testid="backend-finish" onClick={onFinish} />
    </>
  ),
}));

import { useAiStore } from '@/stores/aiStore';
import { OnboardingWizard } from './OnboardingWizard';

let container: HTMLDivElement;
let root: Root;
const onComplete = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  useAiStore.setState({ enabled: false });
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

function render(initialStep: WizardStep) {
  act(() =>
    root.render(
      <OnboardingWizard
        currentLayout="split"
        onChangeLayout={() => {}}
        onComplete={onComplete}
        initialStep={initialStep}
        setupError={null}
        onRetrySetup={() => {}}
      />,
    ),
  );
}

async function click(testId: string) {
  const el = container.querySelector<HTMLButtonElement>(`[data-testid="${testId}"]`);
  if (!el) throw new Error(`${testId} is not on screen`);
  await act(async () => el.click());
}

function title() {
  return container.querySelector('h1')?.textContent;
}

describe('OnboardingWizard', () => {
  it('goes account → layout → AI choice → engine, and the engine ends it', async () => {
    render('account');
    expect(title()).toBe('auth:onboarding.wizard.title.account');

    await click('account-next');
    expect(title()).toBe('auth:onboarding.wizard.title.layout');
    await click('layout-next');
    expect(title()).toBe('auth:onboarding.wizard.title.aiChoice');
    await click('choose-ai');
    expect(title()).toBe('auth:onboarding.wizard.title.aiBackend');
    expect(onComplete).not.toHaveBeenCalled();

    await click('backend-finish');
    expect(onComplete).toHaveBeenCalledTimes(1);
  });

  it('ends at the AI choice without AI, turning it off', async () => {
    render('aiChoice');

    await click('choose-plain');

    expect(api.setPref).toHaveBeenCalledWith('ai_enabled', 'false');
    expect(onComplete).toHaveBeenCalledTimes(1);
  });

  /** Choosing AI decides nothing yet: the engine step saves it. */
  it('does not turn AI on when the user picks it', async () => {
    render('aiChoice');

    await click('choose-ai');

    expect(api.setPref).not.toHaveBeenCalled();
  });

  it('resumes where it was left and goes back only from the engine step', async () => {
    render('layout');
    expect(title()).toBe('auth:onboarding.wizard.title.layout');
    await click('layout-next');
    await click('choose-ai');

    await click('backend-back');

    expect(title()).toBe('auth:onboarding.wizard.title.aiChoice');
  });

  it('counts the steps the user will see', async () => {
    render('account');
    expect(container.textContent).toContain('auth:onboarding.wizard.stepOf');
    expect(container.querySelectorAll('[data-testid="wizard-step-dot"]')).toHaveLength(4);
  });
});
