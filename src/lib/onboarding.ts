// First-run wizard: which step comes when, and what to do at startup. Pure;
// `writeUndecided` is handed the writes it orders.
//
// The account comes first so the inbox fills while the user decides on AI;
// the AI comes last, and its model downloads in the background after the
// wizard ends.

import type { CatalogModel } from '@/types';

export type WizardStep = 'account' | 'layout' | 'aiChoice' | 'aiBackend';

/** What the user picked on the AI choice step; `null` before they pick. */
export type AiChoice = 'ai' | 'plain' | null;

export function wizardSteps(aiChoice: AiChoice): WizardStep[] {
  return aiChoice === 'plain' ? ['account', 'layout', 'aiChoice'] : ['account', 'layout', 'aiChoice', 'aiBackend'];
}

/** The step after `step`, or `null` when the wizard ends there. */
export function nextStep(step: WizardStep, aiChoice: AiChoice): WizardStep | null {
  const steps = wizardSteps(aiChoice);
  return steps[steps.indexOf(step) + 1] ?? null;
}

/** The step "Back" leads to, or `null` when the step has no "Back": the
 *  account and the layout are applied as soon as they are left, and the AI
 *  choice is the first step that still decides nothing. */
export function prevStep(step: WizardStep): WizardStep | null {
  return step === 'aiBackend' ? 'aiChoice' : null;
}

/** What startup does with the `onboarding_completed` preference:
 *  - `done`: the inbox;
 *  - `resume`: the wizard was started and not finished;
 *  - `upgradeMarkDone`: never written but accounts exist — a user upgrading
 *    from before the wizard; mark it done;
 *  - `fresh`: a new install; write "AI undecided" and open the wizard. */
export type OnboardingDecision = 'done' | 'resume' | 'upgradeMarkDone' | 'fresh';

export function decideOnboarding(pref: string | null, accountCount: number): OnboardingDecision {
  if (pref === 'true') return 'done';
  if (pref === 'false') return 'resume';
  return accountCount > 0 ? 'upgradeMarkDone' : 'fresh';
}

/** The "AI undecided" writes of a fresh install, before the wizard opens.
 *  AI goes off first, so no account synced during the wizard starts AI work
 *  without a model; the wizard is marked started second, so a failure or a
 *  quit between the two leaves its preference unset and the next launch is a
 *  fresh install again. */
export async function writeUndecided(
  setAiEnabled: (enabled: boolean) => Promise<void>,
  setPref: (key: string, value: string) => Promise<void>,
): Promise<void> {
  await setAiEnabled(false);
  await setPref('onboarding_completed', 'false');
}

/** Where a started wizard resumes: past the account once one is connected. */
export function firstStep(accountCount: number): WizardStep {
  return accountCount > 0 ? 'layout' : 'account';
}

/** The chat model the engine step marks when it opens. A fresh install
 *  reports the backend's fixed default as the configured model, so a
 *  configured model counts only when it is already on disk or the catalog
 *  does not know it; otherwise the model recommended for this machine wins. */
export function initialChatModel(catalog: CatalogModel[], configured: string): string {
  const known = catalog.find((m) => m.id === configured && m.kind === 'chat');
  if (configured && (!known || known.isLocal)) return configured;
  return catalog.find((m) => m.kind === 'chat' && m.recommended)?.id || configured;
}

/** The engine step's primary button for the chat model the user marked:
 *  start right away when it is on disk, or download it — in the background,
 *  after the wizard ends — and start. `null` when no catalog model is marked. */
export type PrimaryAction = { kind: 'start' } | { kind: 'download'; bytes: number };

export function primaryAction(catalog: CatalogModel[], selectedId: string): PrimaryAction | null {
  const model = catalog.find((m) => m.id === selectedId && m.kind === 'chat');
  if (!model) return null;
  return model.isLocal ? { kind: 'start' } : { kind: 'download', bytes: model.sizeBytes };
}
