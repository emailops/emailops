import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Account } from '@/types';

const capturedClassificationProps = vi.fn();

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock('@/i18n', () => ({ useUiLanguage: () => ({ language: 'en', setLanguage: vi.fn(), options: [] }) }));
vi.mock('@/stores/aiStore', () => ({ useAiStore: () => ({ enabled: true, setEnabled: vi.fn() }) }));
vi.mock('@/components/shared/LanguageSelect', () => ({ LanguageSelect: () => null }));
vi.mock('@/components/shared/Select', () => ({ Select: () => null }));
vi.mock('./ClassificationSettings', () => ({
  ClassificationSettings: (props: { activeAccountId: string | null }) => {
    capturedClassificationProps(props);
    return null;
  },
}));
for (const m of [
  './AiDraftsSettings',
  './AiSearchSettings',
  './AiSettings',
  './AiTranslationSettings',
  './CalendarSettings',
  './JunkSettings',
  './LensesSettings',
  './MemorySettings',
  './PrivacySettings',
  './TasksSettings',
]) {
  vi.doMock(m, () => new Proxy({}, { get: () => () => null }));
}

import { SettingsDialog } from './SettingsDialog';

const accounts: Account[] = [
  {
    id: 'acc-1',
    provider: 'gmail',
    email: 'first@example.com',
    name: 'First',
    createdAt: 0,
    sortOrder: 0,
    enabled: true,
    syncFromTimestamp: null,
    color: 'blue',
  },
  {
    id: 'acc-2',
    provider: 'imap',
    email: 'second@example.com',
    name: 'Second',
    createdAt: 0,
    sortOrder: 1,
    enabled: true,
    syncFromTimestamp: null,
    color: 'emerald',
  },
];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  capturedClassificationProps.mockClear();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe('SettingsDialog classification rule prefill account selection', () => {
  it('targets the prefilled email account instead of falling back to the first account in All-accounts mode', () => {
    act(() => {
      root.render(
        <SettingsDialog
          initialTab="classification"
          activeAccountId="acc-1"
          accounts={accounts}
          classificationPrefill={{
            accountId: 'acc-2',
            senderEmail: 'news@sender.example.com',
            subject: 'Weekly digest',
            senderName: 'Digest',
          }}
          currentLayout="split"
          onChangeLayout={() => {}}
          sidebarDensity="comfortable"
          onChangeSidebarDensity={() => {}}
          tasksEnabled={false}
          onChangeTasksEnabled={() => {}}
          memoriesEnabled={false}
          onChangeMemoriesEnabled={() => {}}
          lensesEnabled={false}
          onChangeLensesEnabled={() => {}}
          onClose={() => {}}
        />,
      );
    });

    expect(capturedClassificationProps).toHaveBeenCalled();
    const { calls } = capturedClassificationProps.mock;
    const lastCall = calls[calls.length - 1]?.[0];
    expect(lastCall?.activeAccountId).toBe('acc-2');
  });
});
