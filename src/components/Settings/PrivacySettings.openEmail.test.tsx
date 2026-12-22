// Settings opens over the inbox, so the email behind it stays mounted: changing
// the remote-content setting has to reach it without reopening the email.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));
vi.mock('@tauri-apps/plugin-shell', () => ({ open: vi.fn(async () => {}) }));
vi.mock('./TrustedSendersSection', () => ({ TrustedSendersSection: () => null }));
vi.mock('@/components/shared/EmailHtmlFrame', () => ({
  EmailHtmlFrame: ({ html }: { html: string }) => <div data-testid="frame" data-html={html} />,
}));

const prefs = new Map<string, string>();
vi.mock('@/lib/api', () => ({
  hasMainPassword: vi.fn(async () => false),
  getPref: vi.fn(async (key: string) => prefs.get(key) ?? null),
  setPref: vi.fn(async (key: string, value: string) => void prefs.set(key, value)),
  isSenderTrusted: vi.fn(async () => false),
}));

import { EmailBody } from '@/components/EmailView/EmailBody';
import { PrivacySettings } from './PrivacySettings';

const IMAGE = 'https://images.example.test/hero.png';
let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  prefs.clear();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

it('applies the remote-content setting to the email already open', async () => {
  await act(async () => {
    root.render(
      <>
        <EmailBody html={`<img src="${IMAGE}">`} accountId="a1" senderEmail="news@sender.example.test" />
        <PrivacySettings />
      </>,
    );
  });
  const shownHtml = () => container.querySelector('[data-testid="frame"]')?.getAttribute('data-html');
  const hasBanner = () => container.textContent?.includes('inbox:emailView.remoteImagesBlocked');
  const toggle = async () => {
    const button = [...container.querySelectorAll<HTMLButtonElement>('button[role="switch"]')].find((b) =>
      b.closest('div.flex')?.textContent?.includes('settings:privacy.allowRemoteToggle'),
    );
    if (!button) throw new Error('remote toggle not rendered');
    await act(async () => button.click());
  };
  expect(hasBanner()).toBe(true);

  await toggle();
  expect(shownHtml()).toContain(IMAGE);
  expect(hasBanner()).toBe(false);

  await toggle();
  expect(shownHtml()).not.toContain(IMAGE);
  expect(hasBanner()).toBe(true);
});
