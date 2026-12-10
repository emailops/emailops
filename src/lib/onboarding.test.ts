import { describe, expect, it, vi } from 'vitest';
import type { CatalogModel } from '@/types';
import {
  decideOnboarding,
  firstStep,
  nextStep,
  prevStep,
  primaryAction,
  wizardSteps,
  writeUndecided,
} from './onboarding';

describe('decideOnboarding', () => {
  it.each([
    ['true', 0, 'done'],
    ['true', 2, 'done'],
    ['false', 1, 'resume'],
    ['false', 0, 'resume'],
    [null, 1, 'upgradeMarkDone'],
    [null, 0, 'fresh'],
  ] as const)('pref %s with %i accounts → %s', (pref, accounts, expected) => {
    expect(decideOnboarding(pref, accounts)).toBe(expected);
  });

  /** Anything but the two written values counts as never written. */
  it('treats an unknown value as no value', () => {
    expect(decideOnboarding('', 0)).toBe('fresh');
    expect(decideOnboarding('yes', 3)).toBe('upgradeMarkDone');
  });
});

describe('firstStep', () => {
  it('resumes after the account once one is connected', () => {
    expect(firstStep(0)).toBe('account');
    expect(firstStep(1)).toBe('layout');
  });
});

describe('wizard steps', () => {
  it('puts the account first and the AI last', () => {
    expect(wizardSteps('ai')).toEqual(['account', 'layout', 'aiChoice', 'aiBackend']);
    expect(wizardSteps(null)).toEqual(['account', 'layout', 'aiChoice', 'aiBackend']);
  });

  it('drops the engine step when the user goes without AI', () => {
    expect(wizardSteps('plain')).toEqual(['account', 'layout', 'aiChoice']);
  });

  it('walks forward to the engine with AI and ends at the choice without it', () => {
    expect(nextStep('account', null)).toBe('layout');
    expect(nextStep('layout', null)).toBe('aiChoice');
    expect(nextStep('aiChoice', 'ai')).toBe('aiBackend');
    expect(nextStep('aiChoice', 'plain')).toBeNull();
    expect(nextStep('aiBackend', 'ai')).toBeNull();
  });

  /** The account and layout are already applied when they are left, so only
   *  the engine step goes back, to the choice. */
  it('goes back only from the engine step', () => {
    expect(prevStep('account')).toBeNull();
    expect(prevStep('layout')).toBeNull();
    expect(prevStep('aiChoice')).toBeNull();
    expect(prevStep('aiBackend')).toBe('aiChoice');
  });
});

describe('primaryAction', () => {
  function chat(id: string, isLocal: boolean): CatalogModel {
    return { id, kind: 'chat', isLocal, sizeBytes: 5_700_000_000 } as CatalogModel;
  }

  it('starts right away with a model on disk', () => {
    expect(primaryAction([chat('a', true)], 'a')).toEqual({ kind: 'start' });
  });

  it('announces the download size of a model not on disk', () => {
    expect(primaryAction([chat('a', true), chat('b', false)], 'b')).toEqual({ kind: 'download', bytes: 5_700_000_000 });
  });

  it('offers nothing when no catalog chat model is marked', () => {
    expect(primaryAction([chat('a', false)], '')).toBeNull();
    expect(primaryAction([{ ...chat('e', true), kind: 'embedding' }], 'e')).toBeNull();
  });
});

describe('writeUndecided', () => {
  /** A failure or a quit between the two writes leaves the wizard preference
   *  unset, so the next launch is a fresh install again — never a wizard
   *  marked started with AI still on. */
  it('turns AI off before it marks the wizard started', async () => {
    const writes: string[] = [];
    await writeUndecided(
      async (enabled) => {
        writes.push(`ai_enabled=${enabled}`);
      },
      async (key, value) => {
        writes.push(`${key}=${value}`);
      },
    );
    expect(writes).toEqual(['ai_enabled=false', 'onboarding_completed=false']);
  });

  it('does not mark the wizard started when AI cannot be turned off', async () => {
    const setPref = vi.fn(async () => {});
    await expect(writeUndecided(async () => Promise.reject(new Error('locked')), setPref)).rejects.toThrow('locked');
    expect(setPref).not.toHaveBeenCalled();
  });
});
