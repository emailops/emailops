import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { LanguageSelect } from '@/components/shared/LanguageSelect';
import { useUiLanguage } from '@/i18n';
import { type AiChoice, nextStep, prevStep, type WizardStep, wizardSteps } from '@/lib/onboarding';
import { useAiStore } from '@/stores/aiStore';
import { useOverlay } from '@/stores/overlayStore';
import type { InboxLayout } from '@/types';
import { StepAddAccount } from './StepAddAccount';
import { StepAiBackend } from './StepAiBackend';
import { StepAiChoice } from './StepAiChoice';
import { StepLayout } from './StepLayout';

/**
 * First-run onboarding wizard.
 *
 * Shown by App.tsx while the `onboarding_completed` preference is not
 * `'true'`. A fresh install writes `ai_enabled=false` ("AI undecided") and
 * `onboarding_completed=false` before it opens, so closing the app midway
 * resumes the wizard — past the account once one is connected.
 *
 * Steps (`src/lib/onboarding.ts`): account → layout → AI choice → engine.
 * The account comes first so the inbox fills while the user decides on AI.
 * "Without AI" ends the wizard at the choice; the engine step's primary
 * button ends it too, and its model downloads in the background afterwards.
 * Only the engine step goes back, to the choice.
 */
interface OnboardingWizardProps {
  currentLayout: InboxLayout;
  onChangeLayout: (layout: InboxLayout) => void;
  onComplete: () => Promise<void> | void;
  initialStep: WizardStep;
  /** The "AI undecided" writes of a fresh install failed: no account can be
   *  connected until `onRetrySetup` succeeds. */
  setupError: string | null;
  onRetrySetup: () => void;
}

export function OnboardingWizard({
  currentLayout,
  onChangeLayout,
  onComplete,
  initialStep,
  setupError,
  onRetrySetup,
}: OnboardingWizardProps) {
  useOverlay();
  const [step, setStep] = useState<WizardStep>(initialStep);
  // The AI choice lives here, not in `ai_enabled`: that preference is written
  // once, by "Without AI" or by the engine step once its config is saved.
  const [aiChoice, setAiChoice] = useState<AiChoice>(null);

  const advance = (from: WizardStep, choice: AiChoice = aiChoice) => {
    const next = nextStep(from, choice);
    if (next) setStep(next);
    else void onComplete();
  };

  const choose = async (choice: 'ai' | 'plain') => {
    setAiChoice(choice);
    if (choice === 'plain') await useAiStore.getState().setEnabled(false);
    advance('aiChoice', choice);
  };

  const back = (from: WizardStep) => {
    const prev = prevStep(from);
    if (prev) setStep(prev);
  };

  return (
    <div className="fixed inset-0 z-[100] flex items-center justify-center bg-gray-50/95 p-6">
      <div className="bg-white border border-gray-200 rounded-xl shadow-2xl w-full max-w-2xl flex flex-col max-h-[90vh] overflow-hidden">
        <Header step={step} steps={wizardSteps(aiChoice)} />
        <div className="flex-1 overflow-y-auto px-8 py-6">
          {step === 'account' && (
            <StepAddAccount onNext={() => advance('account')} setupError={setupError} onRetrySetup={onRetrySetup} />
          )}
          {step === 'layout' && (
            <StepLayout
              currentLayout={currentLayout}
              onChangeLayout={onChangeLayout}
              onNext={() => advance('layout')}
            />
          )}
          {step === 'aiChoice' && <StepAiChoice onChoose={choose} />}
          {step === 'aiBackend' && (
            <StepAiBackend onBack={() => back('aiBackend')} onFinish={() => void onComplete()} />
          )}
        </div>
      </div>
    </div>
  );
}

function Header({ step, steps }: { step: WizardStep; steps: WizardStep[] }) {
  const { t } = useTranslation(['auth']);
  const titles: Record<WizardStep, string> = {
    account: t('auth:onboarding.wizard.title.account'),
    layout: t('auth:onboarding.wizard.title.layout'),
    aiChoice: t('auth:onboarding.wizard.title.aiChoice'),
    aiBackend: t('auth:onboarding.wizard.title.aiBackend'),
  };
  const displayIdx = Math.max(0, steps.indexOf(step)) + 1;
  return (
    <div className="px-8 py-5 border-b border-gray-200 flex items-center justify-between">
      <div>
        <div className="text-xs uppercase tracking-wider text-gray-500">
          {t('auth:onboarding.wizard.stepOf', { current: displayIdx, total: steps.length })}
        </div>
        <h1 className="text-xl font-semibold text-gray-900 mt-0.5">{titles[step]}</h1>
      </div>
      <div className="flex items-center gap-4">
        <LanguagePicker />
        <StepIndicator step={step} steps={steps} />
      </div>
    </div>
  );
}

/**
 * First-run language picker. The UI language is auto-detected from the OS
 * locale on boot; this lets a new user override it before going any further.
 * Persists to the `ui_language` SQLite preference via `useUiLanguage`.
 */
function LanguagePicker() {
  const { t } = useTranslation(['common']);
  const { language, setLanguage } = useUiLanguage();
  return (
    <LanguageSelect
      ariaLabel={t('common:language.selectLabel')}
      value={language}
      onChange={(next) => void setLanguage(next)}
      size="xs"
    />
  );
}

function StepIndicator({ step, steps }: { step: WizardStep; steps: WizardStep[] }) {
  const currentIdx = steps.indexOf(step);
  return (
    <div className="flex items-center gap-1.5">
      {steps.map((n, idx) => (
        <div
          key={n}
          data-testid="wizard-step-dot"
          className={`h-1.5 w-6 rounded-full ${idx <= currentIdx ? 'bg-primary-500' : 'bg-gray-200'}`}
        />
      ))}
    </div>
  );
}
