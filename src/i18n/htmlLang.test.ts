import i18n from 'i18next';
import { describe, expect, it } from 'vitest';

import { htmlLangFor, initI18n } from './index';

describe('htmlLangFor', () => {
  it('names the Simplified script for Chinese and the code otherwise', () => {
    expect(htmlLangFor('zh')).toBe('zh-Hans');
    expect(htmlLangFor('es')).toBe('es');
  });
});

describe('<html lang>', () => {
  it('follows the UI language from boot and on every change', async () => {
    await initI18n('zh');
    expect(document.documentElement.lang).toBe('zh-Hans');
    await i18n.changeLanguage('fr');
    expect(document.documentElement.lang).toBe('fr');
    await initI18n('de');
    expect(document.documentElement.lang).toBe('de');
  });
});
