// Settings opens over the inbox, so the email behind it stays mounted: changing
// the remote-content setting has to reach it without reopening the email.

import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }),
}));
vi.mock('@tauri-apps/plugin-shell', () => ({ open: vi.fn(async () => {}) }));
vi.mock('@/components/shared/EmailHtmlFrame', () => ({
  EmailHtmlFrame: ({ html }: { html: string }) => <div data-testid="frame" data-html={html} />,
}));

// One stable array: a fresh one per render would reload the section forever.
vi.mock('@/stores/accountStore', () => {
  const state = { accounts: [{ id: 'a1', email: 'me@example.test' }] };
  return { useAccountStore: (selector: (s: typeof state) => unknown) => selector(state) };
});

const prefs = new Map<string, string>();
const trusted = new Set<string>();
vi.mock('@/lib/api', () => ({
  hasMainPassword: vi.fn(async () => false),
  getPref: vi.fn(async (key: string) => prefs.get(key) ?? null),
  setPref: vi.fn(async (key: string, value: string) => void prefs.set(key, value)),
  isSenderTrusted: vi.fn(async (_account: string, sender: string) => trusted.has(sender)),
  listTrustedSenders: vi.fn(async () => [...trusted]),
  addTrustedSender: vi.fn(async (_account: string, sender: string) => void trusted.add(sender)),
  removeTrustedSender: vi.fn(async (_account: string, sender: string) => void trusted.delete(sender)),
}));

import { EmailBody } from '@/components/EmailView/EmailBody';
import { PrivacySettings } from './PrivacySettings';

const SENDER = 'news@sender.example.test';
const IMAGE = 'https://images.example.test/hero.png';
let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  prefs.clear();
  trusted.clear();
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function openSettingsOverAnEmail() {
  await act(async () => {
    root.render(
      <>
        <EmailBody html={`<img src="${IMAGE}">`} accountId="a1" senderEmail={SENDER} />
        <PrivacySettings />
      </>,
    );
  });
}

const shownHtml = () => container.querySelector('[data-testid="frame"]')?.getAttribute('data-html');
const hasBanner = () => container.textContent?.includes('inbox:emailView.remoteImagesBlocked');

it('applies the remote-content setting to the email already open', async () => {
  await openSettingsOverAnEmail();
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

it('blocks the images of the email already open when its sender is revoked', async () => {
  trusted.add(SENDER);
  await openSettingsOverAnEmail();
  expect(shownHtml()).toContain(IMAGE);

  await act(async () => container.querySelector<HTMLButtonElement>(`button[data-sender="${SENDER}"]`)?.click());

  expect(shownHtml()).not.toContain(IMAGE);
  expect(hasBanner()).toBe(true);
});

it('shows the images of every open email of a sender once it is trusted', async () => {
  await act(async () => {
    root.render(
      <>
        <EmailBody html={`<p>1</p><img src="${IMAGE}">`} accountId="a1" senderEmail={SENDER} />
        <EmailBody html={`<p>2</p><img src="${IMAGE}">`} accountId="a1" senderEmail={SENDER} />
        <EmailBody html={`<p>3</p><img src="${IMAGE}">`} accountId="a1" senderEmail="other@sender.example.test" />
      </>,
    );
  });
  const showsImage = () =>
    [...container.querySelectorAll('[data-testid="frame"]')].map((f) => f.getAttribute('data-html')?.includes(IMAGE));
  expect(showsImage()).toEqual([false, false, false]);

  const trust = [...container.querySelectorAll('button')].find((b) => b.textContent === 'inbox:emailView.trustSender');
  await act(async () => trust?.click());

  expect(showsImage()).toEqual([true, true, false]);
});
