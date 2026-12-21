// How an email body is shown under each app theme: the pure planner behind
// EmailHtmlFrame. On the dark theme a message is shown dark whenever it can
// be — a message that ships its own dark styles uses them, a plain or
// light-designed one is adapted, and one that is already dark is left alone.

import { describe, expect, it } from 'vitest';

import { declaredBackgrounds, hasDarkSchemeRules, planEmailScheme, relativeLuminance } from './emailScheme';

const PLAIN = '<p>Hello,</p><p>see you Monday.</p>';
const DARK_TEXT_NO_BG = '<div style="color:#222;font-family:Arial"><p>Hello</p></div>';
const LIGHT_NEWSLETTER =
  '<table bgcolor="#ffffff"><tr><td style="background-color:#1e3a8a;color:#fff">Header</td></tr>' +
  '<tr><td bgcolor="#f3f4f6">Body</td></tr><tr><td style="background:#ffffff">Footer</td></tr></table>';
const DARK_NEWSLETTER =
  '<body bgcolor="#0b0b0b"><table style="background:#111111"><tr><td style="color:#eee">Hi</td></tr></table></body>';
const WITH_DARK_RULES =
  '<style>body{background:#fff;color:#111} @media (prefers-color-scheme: dark){body{background:#000;color:#eee}}</style><p>Hi</p>';

describe('relativeLuminance', () => {
  it.each([
    ['#ffffff', 1],
    ['#fff', 1],
    ['#000000', 0],
    ['white', 1],
    ['black', 0],
    ['rgb(255, 255, 255)', 1],
    // A translucent colour is what it shows over the white page behind it.
    ['rgba(0,0,0,0.5)', 0.21],
    ['rgb(0,0,0,.1)', 0.79],
    ['rgba(0, 0, 0, 10%)', 0.79],
    ['#0000001a', 0.78],
  ])('%s → %s', (color, expected) => {
    expect(relativeLuminance(color)).toBeCloseTo(expected, 2);
  });

  it('returns null for colours it cannot read', () => {
    expect(relativeLuminance('rgba(0,0,0,0)')).toBeNull();
    expect(relativeLuminance('transparent')).toBeNull();
    expect(relativeLuminance('url(x.png)')).toBeNull();
    expect(relativeLuminance('inherit')).toBeNull();
    expect(relativeLuminance('var(--x)')).toBeNull();
  });
});

describe('declaredBackgrounds', () => {
  it('finds bgcolor attributes, inline styles and style blocks', () => {
    expect(declaredBackgrounds(LIGHT_NEWSLETTER)).toEqual(['#ffffff', '#1e3a8a', '#f3f4f6', '#ffffff']);
    expect(declaredBackgrounds('<style>.x{background-color: rgb(1,2,3) !important}</style>')).toEqual(['rgb(1,2,3)']);
  });

  it('reads the colour out of a background shorthand with an image', () => {
    expect(declaredBackgrounds('<td style="background: #abcdef url(a.png) no-repeat">x</td>')).toEqual(['#abcdef']);
  });

  it('is empty for a plain message', () => {
    expect(declaredBackgrounds(PLAIN)).toEqual([]);
    expect(declaredBackgrounds(DARK_TEXT_NO_BG)).toEqual([]);
  });
});

describe('hasDarkSchemeRules', () => {
  it('is true only when a style block has a dark-scheme media rule', () => {
    expect(hasDarkSchemeRules(WITH_DARK_RULES)).toBe(true);
    expect(hasDarkSchemeRules(LIGHT_NEWSLETTER)).toBe(false);
    expect(hasDarkSchemeRules('<style>@media (prefers-color-scheme:light){p{color:#000}}</style>')).toBe(false);
  });
});

describe('planEmailScheme', () => {
  it('on the light theme every message renders light, as designed', () => {
    for (const html of [PLAIN, DARK_TEXT_NO_BG, LIGHT_NEWSLETTER, DARK_NEWSLETTER, WITH_DARK_RULES]) {
      expect(planEmailScheme(html, 'light')).toEqual({ canvas: 'light', invert: false, darkRules: 'drop' });
    }
  });

  it('on the dark theme a message with its own dark styles uses them', () => {
    expect(planEmailScheme(WITH_DARK_RULES, 'dark')).toEqual({ canvas: 'dark', invert: false, darkRules: 'force' });
  });

  it('on the dark theme a plain message is adapted (inverted on a dark canvas)', () => {
    expect(planEmailScheme(PLAIN, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
    expect(planEmailScheme(DARK_TEXT_NO_BG, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('on the dark theme a light design is adapted', () => {
    expect(planEmailScheme(LIGHT_NEWSLETTER, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('on the dark theme a design that is already dark is left alone', () => {
    expect(planEmailScheme(DARK_NEWSLETTER, 'dark')).toEqual({ canvas: 'dark', invert: false, darkRules: 'drop' });
  });

  it('judges by the typical background, not the first one', () => {
    const darkHeaderLightBody =
      '<table><tr><td bgcolor="#000000">Header</td></tr><tr><td bgcolor="#ffffff">A</td></tr>' +
      '<tr><td bgcolor="#ffffff">B</td></tr></table>';
    expect(planEmailScheme(darkHeaderLightBody, 'dark').invert).toBe(true);
  });

  it('reads translucent overlays as the light page they tint, not as black', () => {
    const lightPageWithOverlays =
      '<div style="background:rgb(0,0,0,.1)">a</div><div style="background:rgb(0,0,0,.1)">b</div>' +
      '<div style="background-color:rgba(0,0,0,.1)">c</div><a style="background-color:#155dff">Open</a>';
    expect(planEmailScheme(lightPageWithOverlays, 'dark').invert).toBe(true);
  });

  it('treats unreadable background values as absent', () => {
    expect(planEmailScheme('<td style="background: url(a.png)">x</td>', 'dark').invert).toBe(true);
  });

  it('adapts a transparent-canvas newsletter with dark text and a dark CTA button', () => {
    // Reproduces the newsletter layout that paints no page background, styles
    // its copy in dark grey, and has a single dark CTA button. Without
    // checking text colour and container surfaces, the lone button tricked the
    // planner into leaving dark grey text un-inverted over the dark canvas.
    const newsletter =
      '<body style="font-kerning: auto">' +
      '<h1 style="color: rgb(54, 55, 55)">Title</h1>' +
      '<p style="color: rgb(54, 55, 55)">First paragraph.</p>' +
      '<p style="color: rgb(119, 119, 119)">Secondary note.</p>' +
      '<div style="background-color: transparent">' +
      '<a style="background-color: #2f00e4; color: #ffffff">Subscribe</a>' +
      '</div></body>';
    expect(planEmailScheme(newsletter, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('adapts a plain message whose only coloured element is a dark button', () => {
    const plainWithButton =
      '<p>Please confirm your email address.</p>' + '<a style="background-color: #0b57d0; color: #ffffff">Confirm</a>';
    expect(planEmailScheme(plainWithButton, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('adapts a light body even when multiple dark buttons or badges outnumber it', () => {
    const lightBodyDarkButtons =
      '<body style="background-color: #f0f5f9">' +
      '<p style="color: #222222">Update</p>' +
      '<table><tr><td style="background-color: #1e3a8a; color: #fff">Action 1</td></tr>' +
      '<tr><td style="background-color: #1e3a8a; color: #fff">Action 2</td></tr>' +
      '<tr><td style="background-color: #111827; color: #fff">Action 3</td></tr></table></body>';
    expect(planEmailScheme(lightBodyDarkButtons, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('adapts a light body with default text and multiple dark table-cell buttons', () => {
    const lightBodyDefaultText =
      '<body bgcolor="#ffffff">' +
      '<p>Choose an option below.</p>' +
      '<table><tr><td bgcolor="#0b57d0"><a style="color:#fff">Accept</a></td>' +
      '<td bgcolor="#374151"><a style="color:#fff">Decline</a></td></tr></table></body>';
    expect(planEmailScheme(lightBodyDefaultText, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('ignores a dark-scheme media rule that only loads a tracking pixel or swaps a logo', () => {
    const pixelOnly =
      '<style>@media (prefers-color-scheme: dark) { #t::before { content: url("https://example.com/px"); } }</style>' +
      '<p style="color: #222222">Newsletter body</p>';
    expect(hasDarkSchemeRules(pixelOnly)).toBe(false);
    expect(planEmailScheme(pixelOnly, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });

    const logoSwapOnly =
      '<style>@media (prefers-color-scheme: dark) { .dark-logo { display: inline !important; } .light-logo { display: none !important; } }</style>' +
      '<p style="color: #333333">Newsletter body</p>';
    expect(hasDarkSchemeRules(logoSwapOnly)).toBe(false);
    expect(planEmailScheme(logoSwapOnly, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('keeps a genuinely dark design un-inverted even when it has a hidden dark preheader', () => {
    const darkWithPreheader =
      '<body style="background-color: #0c0c0c">' +
      '<div style="display: none; color: #333333">Hidden preview</div>' +
      '<table style="background: #141414"><tr><td style="color: #eeeeee">Hello</td></tr>' +
      '<tr><td style="color: #d1d5db">World</td></tr></table></body>';
    expect(planEmailScheme(darkWithPreheader, 'dark')).toEqual({ canvas: 'dark', invert: false, darkRules: 'drop' });
  });

  it('keeps a genuinely dark design un-inverted when it declares no text colour', () => {
    const darkNoText =
      '<body bgcolor="#0b0b0b"><table style="background: #111111"><tr><td>Hello</td></tr></table></body>';
    expect(planEmailScheme(darkNoText, 'dark')).toEqual({ canvas: 'dark', invert: false, darkRules: 'drop' });
  });

  it('keeps a dark body with light and muted-grey copy un-inverted when light accent cards tie the background count', () => {
    const darkBodyLightCards =
      '<body style="background-color: #0c0c0c">' +
      '<table style="background: #1c1c1c"><tr>' +
      '<td style="color: #f0f0f0"><span style="color: #999999">Meta</span><span style="color: #999999">Date</span></td>' +
      '</tr></table>' +
      '<div style="background-color: #f9fafb; color: #111111">Card 1</div>' +
      '<div style="background-color: #ffffff; color: #111111">Card 2</div>' +
      '</body>';
    expect(planEmailScheme(darkBodyLightCards, 'dark')).toEqual({ canvas: 'dark', invert: false, darkRules: 'drop' });
  });

  it('ignores @media (prefers-color-scheme: dark) text inside body copy, code blocks, or HTML comments', () => {
    const codeSnippet =
      '<p style="color:#222">Tip: add <code>@media (prefers-color-scheme: dark) { body { color: #fff; } }</code></p>';
    expect(hasDarkSchemeRules(codeSnippet)).toBe(false);
    expect(planEmailScheme(codeSnippet, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });

    const commented =
      '<!-- <style>@media (prefers-color-scheme: dark) { body { background: #000; color: #fff; } }</style> -->' +
      '<p style="color:#222">Hello</p>';
    expect(hasDarkSchemeRules(commented)).toBe(false);
    expect(planEmailScheme(commented, 'dark')).toEqual({ canvas: 'dark', invert: true, darkRules: 'drop' });
  });

  it('does not read colour names out of url(...) paths and reads colours after quoted url(...)', () => {
    const pixelWithColorNameInUrl =
      '<style>@media (prefers-color-scheme: dark) { #t { background: url(https://example.com/black-friday/px.gif); } }</style>' +
      '<p style="color:#222">Newsletter</p>';
    expect(hasDarkSchemeRules(pixelWithColorNameInUrl)).toBe(false);
    expect(planEmailScheme(pixelWithColorNameInUrl, 'dark')).toEqual({
      canvas: 'dark',
      invert: true,
      darkRules: 'drop',
    });

    const quotedUrlWithDarkBg =
      '<style>@media (prefers-color-scheme: dark) { body { background: url("bg.png") #111111; } }</style>' +
      '<p>Dark-aware</p>';
    expect(hasDarkSchemeRules(quotedUrlWithDarkBg)).toBe(true);
    expect(planEmailScheme(quotedUrlWithDarkBg, 'dark')).toEqual({
      canvas: 'dark',
      invert: false,
      darkRules: 'force',
    });
  });

  it('reads body background from <style> blocks and ignores dark text inside light accent cards on a dark body', () => {
    const cssDarkBody =
      '<style>body { background: #0c0c0c; color: #eeeeee; }</style>' +
      '<div style="background: #1c1c1c; color: #f0f0f0">Dark content</div>' +
      '<div style="background: #ffffff; color: #111111">Promo card</div>' +
      '<div style="background: #f9fafb; color: #111111">Promo card 2</div>';
    expect(planEmailScheme(cssDarkBody, 'dark')).toEqual({ canvas: 'dark', invert: false, darkRules: 'drop' });
  });

  it('keeps a dark newsletter un-inverted when dark text sits inside a descendant of a white promo card', () => {
    // Probe A: dark outer tables with light copy plus a single white promo cell
    // whose child <p> elements carry dark text (not on the <td> itself).
    const darkWithWhiteCardDescendants =
      '<table bgcolor="#0c0c0c"><tr><td style="color: #eeeeee">Hero</td></tr></table>' +
      '<table bgcolor="#1c1c1c"><tr><td style="color: #d1d5db">Section 1</td></tr></table>' +
      '<table bgcolor="#1c1c1c"><tr><td bgcolor="#ffffff">' +
      '<p style="color: #111111">Promo title</p>' +
      '<p style="color: #333333">Promo body 1</p>' +
      '<p style="color: #333333">Promo body 2</p>' +
      '</td></tr></table>';
    expect(planEmailScheme(darkWithWhiteCardDescendants, 'dark')).toEqual({
      canvas: 'dark',
      invert: false,
      darkRules: 'drop',
    });
  });

  it('keeps a class-styled dark email un-inverted when a single inline dark text colour appears', () => {
    // Probe B: <style> declares dark body and light class copy; one inline
    // dark colour must not discard the <style> rules.
    const classStyledDark =
      '<style>body { background: #000000; } .t { color: #dddddd; }</style>' +
      '<body><div class="t">Paragraph 1</div><div class="t">Paragraph 2</div>' +
      '<table><tr><td style="color: #222222">Footnote</td></tr></table></body>';
    expect(planEmailScheme(classStyledDark, 'dark')).toEqual({
      canvas: 'dark',
      invert: false,
      darkRules: 'drop',
    });
  });

  it('adapts a light body whose dark CTA cell wraps a white <span> label and <style> sets dark body copy', () => {
    const lightBodyStyleCopyDarkSpan =
      '<style>body { color: #222222; }</style>' +
      '<body bgcolor="#ffffff"><p>Hello</p>' +
      '<table><tr><td bgcolor="#1e3a8a"><span style="color: #ffffff">CTA 1</span></td></tr>' +
      '<tr><td bgcolor="#1e3a8a"><span style="color: #ffffff">CTA 2</span></td></tr></table></body>';
    expect(planEmailScheme(lightBodyStyleCopyDarkSpan, 'dark')).toEqual({
      canvas: 'dark',
      invert: true,
      darkRules: 'drop',
    });
  });

  it('still adapts a centered white newsletter framed by a dark outer body when there is no light copy', () => {
    const whiteCardOnDarkBackdrop =
      '<body bgcolor="#111111"><table bgcolor="#ffffff"><tr><td>' +
      '<p style="color: #333333">Newsletter paragraph 1</p>' +
      '<p style="color: #333333">Newsletter paragraph 2</p>' +
      '</td></tr></table></body>';
    expect(planEmailScheme(whiteCardOnDarkBackdrop, 'dark')).toEqual({
      canvas: 'dark',
      invert: true,
      darkRules: 'drop',
    });
  });

  it('adapts a transparent-canvas email with a dark header band even when white nav items outnumber body paragraphs', () => {
    // Probe H2: dark header band is the only declared background and carries 3
    // white nav links, while the single dark-grey paragraph sits on the unpainted canvas.
    const darkBandSparseBody =
      '<table bgcolor="#111111"><tr>' +
      '<td style="color: #ffffff">Home</td>' +
      '<td style="color: #ffffff">Docs</td>' +
      '<td style="color: #ffffff">Pricing</td>' +
      '</tr></table>' +
      '<p style="color: #444444">Short update on the transparent canvas.</p>';
    expect(planEmailScheme(darkBandSparseBody, 'dark')).toEqual({
      canvas: 'dark',
      invert: true,
      darkRules: 'drop',
    });
  });
});
