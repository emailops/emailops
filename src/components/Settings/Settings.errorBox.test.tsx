// Every Settings panel shows a failure in the shared InlineError box, which
// screen readers announce through its `alert` role. The whole API fails here,
// so each panel is found by what it says when it cannot load.

import { act, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/api', async (importOriginal) => {
  const real = await importOriginal<Record<string, unknown>>();
  return Object.fromEntries(
    Object.entries(real).map(([name, value]) => [
      name,
      typeof value === 'function'
        ? vi.fn(async () => {
            throw new Error('db locked');
          })
        : value,
    ]),
  );
});
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

import { initI18n } from '@/i18n';
import * as api from '@/lib/api';
import type { Account } from '@/types';
import { AiSettings } from './AiSettings';
import { UsageSummary } from './AiSettings/UsageSummary';
import { BackupsSection } from './BackupsSection';
import { CalendarSettings } from './CalendarSettings';
import { ClassificationSettings } from './ClassificationSettings';
import { McpSettings } from './McpSettings';
import { NotificationsSettings } from './NotificationsSettings';
import { PrivacySettings } from './PrivacySettings';
import { PromptEditorBlock } from './PromptEditorBlock';
import { SignaturesSettings } from './SignaturesSettings';

const account = { id: 'g1', email: 'ana@example.com', provider: 'gmail', enabled: true } as Account;

let container: HTMLDivElement;
let root: Root;

beforeAll(async () => {
  await initI18n('en');
});

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const render = (panel: ReactElement) => act(async () => root.render(panel));
const alerts = () => [...container.querySelectorAll('[role="alert"]')].map((el) => el.textContent);

describe('Settings error box', () => {
  const panels: [string, ReactElement][] = [
    ['AiSettings', <AiSettings key="p" />],
    ['UsageSummary', <UsageSummary key="p" />],
    ['BackupsSection', <BackupsSection key="p" />],
    ['CalendarSettings', <CalendarSettings key="p" />],
    ['ClassificationSettings', <ClassificationSettings key="p" activeAccountId="g1" />],
    ['McpSettings', <McpSettings key="p" />],
    ['NotificationsSettings', <NotificationsSettings key="p" accounts={[account]} />],
    ['PrivacySettings', <PrivacySettings key="p" />],
    ['PromptEditorBlock', <PromptEditorBlock key="p" promptId="chat" />],
    ['SignaturesSettings', <SignaturesSettings key="p" accounts={[account]} />],
  ];

  it.each(panels)('%s announces why it could not load', async (_name, panel) => {
    await render(panel);
    expect(alerts()).toEqual([expect.stringMatching(/db locked|could not/i)]);
  });

  it('PromptEditorBlock announces why it could not save', async () => {
    vi.mocked(api.listPrompts).mockResolvedValueOnce([
      {
        id: 'chat',
        label: 'Chat',
        description: '',
        category: 'chat',
        advanced: false,
        defaultTemplate: 'Hi',
        currentTemplate: 'Hi',
        isOverridden: true,
        variables: [],
      },
    ]);
    await render(<PromptEditorBlock promptId="chat" />);
    expect(alerts()).toEqual([]);

    const textarea = container.querySelector('textarea');
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    await act(async () => {
      setter?.call(textarea, 'Hello');
      textarea?.dispatchEvent(new Event('input', { bubbles: true }));
    });
    const save = [...container.querySelectorAll('button')].find((b) => b.textContent === 'Save');
    await act(async () => save?.click());

    expect(alerts()).toEqual([expect.stringContaining('db locked')]);
  });
});
