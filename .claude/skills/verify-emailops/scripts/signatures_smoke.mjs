// Deep live smoke test for HTML signatures (#405) and linked inline images (#406).
// Drives the real desktop app (WKWebView + Rust IPC + demo SQLite DB) via WebDriver
// and captures screenshots + results.json + report.md under <run_dir>/signatures-smoke/.
//
// Usage:
//   bash .claude/skills/verify-emailops/scripts/verify.sh launch
//   node .claude/skills/verify-emailops/scripts/signatures_smoke.mjs [run_dir]
//   bash .claude/skills/verify-emailops/scripts/verify.sh cleanup
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { remote } from 'webdriverio';

const repo = path.resolve(path.dirname(new URL(import.meta.url).pathname), '../../../..');
const runDir =
  process.argv[2] ||
  (() => {
    const cur = path.join(repo, 'src-tauri/reports/verify/current');
    if (fs.existsSync(cur)) return fs.realpathSync(cur);
    throw new Error('Pass <run_dir> or launch the verify instance first (verify.sh launch)');
  })();

const out = path.join(runDir, 'signatures-smoke');
fs.mkdirSync(out, { recursive: true });
const dataDir = fs.readFileSync(path.join(runDir, 'data_dir'), 'utf8').trim();
const db = path.join(dataDir, 'emailops.db');
const port = Number(process.env.TAURI_WEBDRIVER_PORT || (fs.existsSync(path.join(runDir, 'wd_port')) ? fs.readFileSync(path.join(runDir, 'wd_port'), 'utf8').trim() : 4445));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const DOT_PNG =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

function sql(query) {
  const txt = execFileSync('sqlite3', ['-json', db, query], { encoding: 'utf8' });
  return txt.trim() ? JSON.parse(txt) : [];
}

const b = await remote({ hostname: '127.0.0.1', port, path: '/', capabilities: {}, logLevel: 'error' });
const js = (fn, ...args) => b.execute(fn, ...args);
const exists = async (sel) => (await b.$(sel)).isExisting();
async function click(sel, timeout = 5000) {
  const el = await b.$(sel);
  await el.waitForClickable({ timeout });
  await el.click();
}

const results = [];
let idx = 0;
async function shot(name) {
  const file = `${String(++idx).padStart(2, '0')}-${name.replace(/[^a-z0-9]+/gi, '-').toLowerCase()}.png`;
  await b.saveScreenshot(path.join(out, file));
  return file;
}

const ok = (cond, good, bad) => (cond ? good : `FAIL: ${bad}`);

async function step(name, expect, fn) {
  const rec = { step: name, expect, status: 'ok', detail: '', shot: null, t: new Date().toISOString().slice(11, 19) };
  try {
    const res = await fn();
    rec.detail = typeof res === 'string' ? res : JSON.stringify(res);
    if (rec.detail.startsWith('FAIL:')) rec.status = 'fail';
  } catch (err) {
    rec.status = 'fail';
    rec.detail = `FAIL: ${String(err?.message || err).split('\n')[0]}`;
  }
  rec.shot = await shot(name).catch(() => null);
  results.push(rec);
  console.log(`${rec.status.toUpperCase().padEnd(4)} ${name}: ${rec.detail.slice(0, 180)}`);
}

// ---------- UI helpers ----------
const signatureRow = (accountId = 'demo-acct-work') =>
  sql(`SELECT html, use_for_new, use_for_replies FROM account_signatures WHERE account_id = '${accountId}'`)[0] || null;

async function closeSettings() {
  if (await exists('aria/Close settings')) {
    await click('aria/Close settings');
    await sleep(600);
  }
}

async function openSettingsTab(tabLabel) {
  if (!(await exists('aria/Close settings'))) {
    await click('aria/Application settings');
    await sleep(1000);
  }
  await js((label) => {
    const btn = [...document.querySelectorAll('button')].filter((x) => x.textContent.includes(label)).pop();
    btn?.click();
  }, tabLabel);
  await sleep(900);
}

async function setTheme(label) {
  await openSettingsTab('Appearance');
  await js((target) => {
    const btn = [...document.querySelectorAll('button[role="radio"]')].find((b) =>
      b.textContent.trim().startsWith(target),
    );
    btn?.click();
  }, label);
  await sleep(700);
}

const getThemeState = () =>
  js(() => ({
    isDark: document.documentElement.classList.contains('dark'),
    scheme: document.documentElement.dataset.theme ?? null,
  }));

const setHtmlSource = (val) =>
  js((v) => {
    const ta = document.querySelector('[data-testid="signature-html-source"]');
    if (!ta) return false;
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    setter?.call(ta, v);
    ta.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  }, val);

const clickSignaturesButton = (label) =>
  js((l) => {
    const btn = [...document.querySelectorAll('[data-testid="signatures-settings"] button')].find(
      (b) => b.textContent.trim() === l,
    );
    if (!btn || btn.disabled) return false;
    btn.click();
    return true;
  }, label);

const isSignaturesButtonDisabled = (label) =>
  js((l) => {
    const btn = [...document.querySelectorAll('[data-testid="signatures-settings"] button')].find(
      (b) => b.textContent.trim() === l,
    );
    return btn ? btn.disabled : null;
  }, label);

async function selectSignatureAccount(emailPrefix) {
  const switched = await js((prefix) => {
    const ctrl = document.querySelector('[data-testid="signature-account-select"]');
    if (!ctrl) return false;
    if (ctrl.tagName === 'SELECT') {
      const opt = [...ctrl.options].find((o) => o.textContent.startsWith(prefix));
      if (!opt) return false;
      const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')?.set;
      setter?.call(ctrl, opt.value);
      ctrl.dispatchEvent(new Event('change', { bubbles: true }));
      return true;
    }
    ctrl.click();
    return 'popup';
  }, emailPrefix);
  if (switched === 'popup') {
    await sleep(300);
    await js((prefix) => {
      const opt = [...document.querySelectorAll('button[role="option"]')].find((b) =>
        b.textContent.trim().startsWith(prefix),
      );
      opt?.click();
    }, emailPrefix);
  }
  await sleep(900);
}

async function closeCompose() {
  if (await exists('button=Cancel')) {
    await click('button=Cancel');
    await sleep(600);
  }
  if (await exists('input[placeholder^="Email subject"]')) {
    await b.keys('Escape');
    await sleep(500);
  }
}

const pickSignatureImage = (kind) =>
  js((k) => {
    const input = document.querySelector('[data-testid="signature-image-input"]');
    if (!input) return false;
    const deliver = (file) => {
      const dt = new DataTransfer();
      dt.items.add(file);
      input.files = dt.files;
      input.dispatchEvent(new Event('change', { bubbles: true }));
    };
    if (k === 'svg') {
      deliver(new File(['<svg xmlns="http://www.w3.org/2000/svg"><script>x()</script></svg>'], 'logo.svg', { type: 'image/svg+xml' }));
      return true;
    }
    const c = document.createElement('canvas');
    c.width = 1600;
    c.height = 200;
    const g = c.getContext('2d');
    g.fillStyle = '#2b6cb0';
    g.fillRect(0, 0, 1600, 200);
    c.toBlob((blob) => deliver(new File([blob], 'wide-logo.png', { type: 'image/png' })), 'image/png');
    return true;
  }, kind);

const initialTheme = await getThemeState();

const RICH_SIGNATURE =
  '<table cellpadding="0" cellspacing="0" border="0" style="border-collapse:collapse">' +
  '<tbody><tr>' +
  `<td valign="middle" style="vertical-align:middle;padding:0px 14px 0px 0px"><a href="https://example.com/brand" style="text-decoration:none"><img src="${DOT_PNG}" width="60" height="60" alt="Acme" style="display:block;width:60px;height:60px;border-radius:13px"></a></td>` +
  '<td width="2" bgcolor="#f3a85c" style="width:2px;background-color:rgb(243,168,92);font-size:0px;line-height:0"><div>&nbsp;</div></td>' +
  '<td valign="middle" style="vertical-align:middle;padding:0px 0px 0px 14px">' +
  '<div style="font-size:18px;letter-spacing:1.5px;text-transform:uppercase;color:rgb(31,32,33)">Alex Rivera</div>' +
  '<div style="font-size:12px;color:rgb(156,92,27);text-transform:uppercase">Principal Engineer</div>' +
  `<div><a href="https://example.com/one" style="text-decoration:none;color:rgb(31,32,33)"><img src="${DOT_PNG}" width="16" height="16" alt="One"></a> ` +
  `<a href="https://example.com/two" style="text-decoration:none;color:rgb(31,32,33)"><img src="${DOT_PNG}" width="16" height="16" alt="Two"></a> ` +
  '<a href="tel:+15550100" style="color:rgb(95,87,79);text-decoration:none">+1 555 0100</a> · ' +
  '<a href="mailto:alex@example.com" style="color:rgb(95,87,79);text-decoration:none">alex@example.com</a></div>' +
  '</td></tr></tbody></table>';

const ALREADY_DARK_SIGNATURE =
  '<table bgcolor="#111827" style="background-color:#111827;border-collapse:collapse">' +
  '<tbody><tr><td bgcolor="#111827" style="background-color:#111827;padding:12px;color:#ffffff">' +
  '<p style="color:#ffffff;font-weight:600">Alex Rivera · Dark Card</p>' +
  '</td></tr></tbody></table>';

try {
  // Start clean on demo-acct-work
  sql("DELETE FROM account_signatures WHERE account_id = 'demo-acct-work'");

  // 1. HTML mode: rich 3-column signature, live preview, save & DB verification
  await step(
    'HTML mode: rich 3-column signature, preview & save',
    '3-column table with linked PNGs, 2px divider, tel:, mailto:, border-radius & text-transform previews cleanly without warnings and saves intact',
    async () => {
      await openSettingsTab('Signatures');
      await click('[data-testid="signature-mode-html"]');
      await sleep(300);
      if (!(await setHtmlSource(RICH_SIGNATURE))) return 'FAIL: HTML textarea missing';
      await sleep(700);
      const preview = await js(() => {
        const iframe = document.querySelector('[data-testid="signatures-settings"] iframe[title="Signature preview"]');
        const warnings = document.querySelector('[data-testid="signature-warnings"]')?.innerText ?? null;
        return {
          hasIframe: Boolean(iframe),
          srcdocLen: iframe?.getAttribute('srcdoc')?.length ?? 0,
          warnings,
        };
      });
      if (!(await clickSignaturesButton('Save signature'))) return 'FAIL: Save signature disabled or missing';
      await sleep(1200);
      const row = signatureRow();
      const html = row?.html ?? '';
      const good =
        preview.hasIframe &&
        preview.srcdocLen > 100 &&
        preview.warnings === null &&
        html.includes('https://example.com/brand') &&
        html.includes('https://example.com/one') &&
        html.includes('https://example.com/two') &&
        html.includes('tel:+15550100') &&
        html.includes('mailto:alex@example.com') &&
        html.includes('border-radius') &&
        html.includes('text-transform');
      return ok(
        good,
        `preview ok (${preview.srcdocLen} chars), 0 warnings, DB preserved all links & styles`,
        `preview=${JSON.stringify(preview)}, html=${html.slice(0, 260)}`,
      );
    },
  );

  // 2. HTML -> Visual round-trip & editing a single linked image via the Link popover (#406)
  await step(
    'HTML -> Visual round-trip & edit linked image URL',
    '3-column table and all 3 linked images survive HTML -> Visual; updating one image link via toolbar popover updates only that href in DB',
    async () => {
      await click('[data-testid="signature-mode-visual"]');
      await sleep(900);
      const visualState = await js(() => {
        const root = document.querySelector('[data-testid="signatures-settings"] [contenteditable="true"]');
        if (!root) return null;
        const cells = root.querySelectorAll('table tr > td').length;
        const linked = [...root.querySelectorAll('a img:not(.ProseMirror-separator)')].map((img) => ({
          alt: img.getAttribute('alt'),
          href: img.closest('a')?.getAttribute('href'),
        }));
        return { cells, linked };
      });
      // Focus the first linked image (brand logo) and open the Insert link popover
      await click('[data-testid="signatures-settings"] [contenteditable="true"] img[alt="Acme"]');
      await sleep(300);
      await click('[data-testid="signatures-settings"] button[title="Insert link"]');
      await sleep(400);
      const updated = await js(() => {
        const input = document.querySelector('[data-testid="signatures-settings"] input[placeholder*="https://"]');
        if (!input) return { ok: false, reason: 'no link input' };
        const beforeVal = input.value;
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
        setter?.call(input, 'https://example.com/brand-updated');
        input.dispatchEvent(new Event('input', { bubbles: true }));
        const applyBtn = [...document.querySelectorAll('[data-testid="signatures-settings"] button')].find(
          (b) => b.textContent.trim() === 'Apply',
        );
        applyBtn?.click();
        return { ok: Boolean(applyBtn), beforeVal };
      });
      await sleep(600);
      await clickSignaturesButton('Save signature');
      await sleep(1200);
      const row = signatureRow();
      const html = row?.html ?? '';
      const good =
        visualState?.cells === 3 &&
        visualState.linked.length === 3 &&
        updated.ok &&
        updated.beforeVal === 'https://example.com/brand' &&
        html.includes('https://example.com/brand-updated') &&
        html.includes('https://example.com/one') &&
        html.includes('https://example.com/two');
      return ok(
        good,
        `3 cells, 3 linked images, popover prefilled "${updated.beforeVal}" -> saved brand-updated while keeping sibling links`,
        `visual=${JSON.stringify(visualState)}, updated=${JSON.stringify(updated)}, html=${html.slice(0, 260)}`,
      );
    },
  );

  // 3. Pre-save sanitizer warnings (non-blocking)
  await step(
    'Sanitizer diagnostics (tags, attrs, styles, URLs, cid:)',
    'Unsafe markup shows amber warning with Details listing stripped tags/attrs/styles/URLs + cid: notice, preview strips script, Save stays enabled',
    async () => {
      await click('[data-testid="signature-mode-html"]');
      await sleep(400);
      const dirtyHtml =
        '<style>.x{color:red}</style><script>alert(1)</script>' +
        '<p onclick="evil()" style="position:fixed;display:none;color:rgb(31,32,33)">' +
        '<a href="javascript:alert(1)">Bad</a><img src="cid:logo"><img src="logo.png">Hello</p>';
      await setHtmlSource(dirtyHtml);
      await sleep(700);
      const diag = await js(() => {
        const box = document.querySelector('[data-testid="signature-warnings"]');
        const details = box?.querySelector('details');
        if (details) details.open = true;
        const iframe = document.querySelector('[data-testid="signatures-settings"] iframe[title="Signature preview"]');
        return {
          text: box?.innerText ?? '',
          srcdocHasScript: (iframe?.getAttribute('srcdoc') ?? '').includes('alert(1)'),
        };
      });
      const saveDisabled = await isSignaturesButtonDisabled('Save signature');
      const t = diag.text;
      const good =
        /script/.test(t) &&
        /style/.test(t) &&
        /onclick/.test(t) &&
        /position/.test(t) &&
        /display/.test(t) &&
        /cid:/.test(t) &&
        /href|src/.test(t) &&
        !diag.srcdocHasScript &&
        saveDisabled === false;
      return ok(
        good,
        'all diagnostic buckets shown, preview sanitized, Save enabled',
        `saveDisabled=${saveDisabled}, srcdocHasScript=${diag.srcdocHasScript}, text=${t.slice(0, 260)}`,
      );
    },
  );

  // 4. Blocking pre-save errors (bad base64 & >512 KB cap)
  await step(
    'Blocking pre-save errors (bad base64 & >512 KB)',
    'Invalid base64 image and oversized >512 KB HTML show red blocking alert and disable Save signature',
    async () => {
      await setHtmlSource('<p><img src="data:image/png;base64,!!!not-base64!!!"></p>');
      await sleep(700);
      const badB64Msg = await js(() => document.querySelector('[data-testid="signature-blocking-feedback"]')?.innerText ?? '');
      const badB64Disabled = await isSignaturesButtonDisabled('Save signature');

      await setHtmlSource(`<p>${'x'.repeat(525 * 1024)}</p>`);
      await sleep(500);
      const bigMsg = await js(() => document.querySelector('[data-testid="signature-blocking-feedback"]')?.innerText ?? '');
      const bigDisabled = await isSignaturesButtonDisabled('Save signature');

      const good =
        /base64/i.test(badB64Msg) &&
        badB64Disabled === true &&
        /512 KB/i.test(bigMsg) &&
        bigDisabled === true;
      return ok(
        good,
        `bad base64 blocked ("${badB64Msg.slice(0, 60)}"), >512 KB blocked ("${bigMsg.slice(0, 60)}")`,
        `badB64=(${badB64Disabled}, "${badB64Msg}"), big=(${bigDisabled}, "${bigMsg}")`,
      );
    },
  );

  // 5. Remote images blocked by default + per-session toggle + reset on URL change
  await step(
    'Remote images blocked by default, toggle, and reset on URL change',
    'Remote image is neutralized in preview srcdoc by default, loads when toggled, and resets back to blocked when URL changes',
    async () => {
      const url1 = 'https://example.invalid/logo-v1.png';
      const url2 = 'https://example.invalid/logo-v2.png';
      await setHtmlSource(`<p><img src="${url1}" width="60" height="60" alt="Remote"></p>`);
      await sleep(700);
      const before = await js((u) => {
        const iframe = document.querySelector('[data-testid="signatures-settings"] iframe[title="Signature preview"]');
        const toggle = document.querySelector('[data-testid="signature-toggle-remote-preview"]');
        return {
          srcdocHasUrl: (iframe?.getAttribute('srcdoc') ?? '').includes(u),
          toggleText: toggle?.textContent?.trim() ?? null,
        };
      }, url1);
      await click('[data-testid="signature-toggle-remote-preview"]');
      await sleep(400);
      const afterToggle = await js((u) => {
        const iframe = document.querySelector('[data-testid="signatures-settings"] iframe[title="Signature preview"]');
        const toggle = document.querySelector('[data-testid="signature-toggle-remote-preview"]');
        return {
          srcdocHasUrl: (iframe?.getAttribute('srcdoc') ?? '').includes(u),
          toggleText: toggle?.textContent?.trim() ?? null,
        };
      }, url1);
      await setHtmlSource(`<p><img src="${url2}" width="60" height="60" alt="Remote"></p>`);
      await sleep(700);
      const afterUrlChange = await js((u) => {
        const iframe = document.querySelector('[data-testid="signatures-settings"] iframe[title="Signature preview"]');
        const toggle = document.querySelector('[data-testid="signature-toggle-remote-preview"]');
        return {
          srcdocHasUrl: (iframe?.getAttribute('srcdoc') ?? '').includes(u),
          toggleText: toggle?.textContent?.trim() ?? null,
        };
      }, url2);
      const good =
        !before.srcdocHasUrl &&
        /Load remote/i.test(before.toggleText || '') &&
        afterToggle.srcdocHasUrl &&
        /Hide remote/i.test(afterToggle.toggleText || '') &&
        !afterUrlChange.srcdocHasUrl &&
        /Load remote/i.test(afterUrlChange.toggleText || '');
      return ok(
        good,
        'blocked by default -> toggled on -> auto-reset on new URL',
        `before=${JSON.stringify(before)}, afterToggle=${JSON.stringify(afterToggle)}, afterUrlChange=${JSON.stringify(afterUrlChange)}`,
      );
    },
  );

  // 6. Add image in HTML mode: SVG refused + 1600px PNG downscaled & inserted at cursor
  await step(
    'Add image in HTML mode (SVG refusal + cursor insertion)',
    'SVG shows top error banner without mutating HTML; 1600x200 PNG downscales to width="600" height="75" and inserts at caret position',
    async () => {
      await setHtmlSource('<p>BEFORE</p><p>AFTER</p>');
      await sleep(400);
      await pickSignatureImage('svg');
      await sleep(700);
      const svgBanner = await js(() => document.querySelector('[data-testid="signature-error-banner"]')?.innerText ?? '');
      const htmlAfterSvg = await js(() => document.querySelector('[data-testid="signature-html-source"]')?.value ?? '');

      // Place caret right between </p> and <p>AFTER</p> (offset 13)
      await js(() => {
        const ta = document.querySelector('[data-testid="signature-html-source"]');
        ta.focus();
        ta.setSelectionRange(13, 13);
      });
      await pickSignatureImage('png');
      await sleep(2200);
      const htmlAfterPng = await js(() => document.querySelector('[data-testid="signature-html-source"]')?.value ?? '');
      const imgIdx = htmlAfterPng.indexOf('<img ');
      const beforeIdx = htmlAfterPng.indexOf('BEFORE');
      const afterIdx = htmlAfterPng.indexOf('AFTER');
      const good =
        /PNG, JPEG, GIF or WebP/.test(svgBanner) &&
        htmlAfterSvg === '<p>BEFORE</p><p>AFTER</p>' &&
        imgIdx > beforeIdx &&
        imgIdx < afterIdx &&
        htmlAfterPng.includes('width="600"') &&
        htmlAfterPng.includes('height="75"') &&
        htmlAfterPng.includes('data:image/png;base64,');
      return ok(
        good,
        `SVG refused, 600x75 PNG inserted at caret (offset ${imgIdx} between BEFORE and AFTER)`,
        `svgBanner="${svgBanner}", imgIdx=${imgIdx}, before=${beforeIdx}, after=${afterIdx}, snippet=${htmlAfterPng.slice(0, 180)}`,
      );
    },
  );

  // 7. Visual paste: WebKit computed-style noise + Windows CF_HTML orphan <td> + styled <a> + plain Acme.ai
  await step(
    'Visual paste: CF_HTML orphan <td>, WebKit noise, styled <a> & plain brand',
    'Real paste in Visual mode preserves 3-col table, strips WebKit noise (0 sanitizer warnings), preserves styled <a>, and does not linkify Acme.ai',
    async () => {
      await setHtmlSource('');
      await sleep(400);
      await click('[data-testid="signature-mode-visual"]');
      await sleep(700);
      const cfHtml =
        '<html><body><!--StartFragment-->' +
        `<td valign="middle" style="vertical-align:middle;padding:0px 14px 0px 0px;-webkit-text-stroke-width:0px;orphans:2;widows:2;cursor:pointer;filter:none;font-variant-caps:normal;word-spacing:0px"><a href="https://acme.example/" style="text-decoration-line:none;text-decoration-style:initial;text-decoration-thickness:initial;outline:none"><img src="${DOT_PNG}" width="60" height="60" alt="Acme" style="display:block;width:60px;height:60px;border-radius:13px;outline:none"></a></td>` +
        '<td width="2" bgcolor="#f3a85c" style="width:2px;background-color:rgb(243,168,92)"><div>&nbsp;</div></td>' +
        '<td valign="middle" style="vertical-align:middle;padding:0px 0px 0px 14px">' +
        '<div style="color:rgb(31,32,33)">Alex Rivera</div>' +
        '<div style="color:rgb(31,32,33)">Acme<span style="color:rgb(156,92,27)">.ai</span></div>' +
        '<div><a href="https://acme.example/" style="font-weight:600;color:rgb(31,32,33);text-decoration-line:none;text-decoration-style:initial">acme.example</a></div>' +
        '</td><!--EndFragment--></body></html>';
      await js((html) => {
        const ed = document.querySelector('[data-testid="signatures-settings"] [contenteditable="true"]');
        ed.focus();
        const dt = new DataTransfer();
        dt.setData('text/html', html);
        dt.setData('text/plain', 'Alex Rivera Acme.ai acme.example');
        ed.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt }));
      }, cfHtml);
      await sleep(900);
      const check = await js(() => {
        const ed = document.querySelector('[data-testid="signatures-settings"] [contenteditable="true"]');
        const cells = ed?.querySelectorAll('table tr > td') ?? [];
        const links = [...(ed?.querySelectorAll('a') ?? [])];
        const siteLink = links.find((a) => a.textContent.trim() === 'acme.example');
        const warnings = document.querySelector('[data-testid="signature-warnings"]')?.innerText ?? null;
        return {
          cellCount: cells.length,
          dividerWidth: cells[1]?.getAttribute('width') ?? null,
          dividerBg: cells[1]?.getAttribute('bgcolor') ?? null,
          siteHref: siteLink?.getAttribute('href') ?? null,
          siteStyle: siteLink?.getAttribute('style') ?? null,
          brandLinked: links.some((a) => a.textContent.includes('Acme.ai')),
          warnings,
        };
      });
      const good =
        check.cellCount === 3 &&
        check.dividerWidth === '2' &&
        check.dividerBg === '#f3a85c' &&
        check.siteHref === 'https://acme.example/' &&
        /text-decoration:\s*none/i.test(check.siteStyle || '') &&
        !check.brandLinked &&
        check.warnings === null;
      return ok(
        good,
        '3-column table kept, 0 sanitizer warnings, styled <a> preserved, Acme.ai unlinked',
        JSON.stringify(check),
      );
    },
  );

  // 8. Per-account unsaved draft preservation across account switches (switch back + discard)
  await step(
    'Per-account unsaved drafts survive account switches & clear on discard',
    'Unsaved HTML edit on work account stays preserved when switching to personal account, banner jumps back, Discard clears it',
    async () => {
      await click('[data-testid="signature-mode-html"]');
      await sleep(300);
      await setHtmlSource('<p>Unsaved work draft across switch</p>');
      await sleep(400);
      await selectSignatureAccount('ulises@fastmail.com');
      const onPersonal = await js(() => ({
        banner: document.querySelector('[data-testid="signature-other-unsaved"]')?.innerText ?? null,
        hasJumpBtn: Boolean(document.querySelector('[data-testid="signature-other-unsaved"] button')),
      }));
      await js(() => document.querySelector('[data-testid="signature-other-unsaved"] button')?.click());
      await sleep(800);
      const backOnWork = await js(() => document.querySelector('[data-testid="signature-html-source"]')?.value ?? null);
      await clickSignaturesButton('Discard changes');
      await sleep(600);
      await selectSignatureAccount('ulises@fastmail.com');
      const afterDiscardBanner = await js(
        () => document.querySelector('[data-testid="signature-other-unsaved"]')?.innerText ?? null,
      );
      await selectSignatureAccount('ulises@emailopslabs.dev');
      const good =
        Boolean(onPersonal.banner?.includes('ulises@emailopslabs.dev')) &&
        onPersonal.hasJumpBtn &&
        backOnWork === '<p>Unsaved work draft across switch</p>' &&
        afterDiscardBanner === null;
      return ok(
        good,
        'banner shown on personal -> jumped back with exact HTML -> cleared after Discard',
        `onPersonal=${JSON.stringify(onPersonal)}, backOnWork=${JSON.stringify(backOnWork)}, afterDiscard=${JSON.stringify(afterDiscardBanner)}`,
      );
    },
  );

  // 9. Theme parity (Light vs Dark) for light-ink signature in Settings Visual + Compose
  await step(
    'Theme parity: light-ink signature in Light and Dark themes (C2)',
    'Light theme renders Settings Visual on white canvas; Dark theme adapts both Settings Visual and Compose [data-emailops-signature] via invert without white card',
    async () => {
      // Save RICH_SIGNATURE on demo-acct-work first
      await openSettingsTab('Signatures');
      await click('[data-testid="signature-mode-html"]');
      await sleep(300);
      await setHtmlSource(RICH_SIGNATURE);
      await sleep(500);
      await clickSignaturesButton('Save signature');
      await sleep(1000);

      // Light theme check
      await setTheme('Light');
      await openSettingsTab('Signatures');
      await click('[data-testid="signature-mode-visual"]');
      await sleep(700);
      const lightCheck = await js(() => {
        const container = document.querySelector('[data-testid="signature-visual-container"]');
        const ed = container?.querySelector('.signature-visual-editor');
        return {
          scheme: container?.getAttribute('data-signature-scheme') ?? null,
          bg: ed ? getComputedStyle(ed).backgroundColor : null,
        };
      });

      // Dark theme check (Settings Visual + Compose)
      await setTheme('Dark');
      await openSettingsTab('Signatures');
      await click('[data-testid="signature-mode-visual"]');
      await sleep(700);
      const darkVisual = await js(() => {
        const container = document.querySelector('[data-testid="signature-visual-container"]');
        const ed = container?.querySelector('.signature-visual-editor');
        return {
          scheme: container?.getAttribute('data-signature-scheme') ?? null,
          filter: ed ? getComputedStyle(ed).filter : null,
        };
      });
      await closeSettings();
      await click('button=Compose');
      await sleep(1400);
      const darkCompose = await js(() => {
        const sig = document.querySelector('[contenteditable="true"] [data-emailops-signature]');
        const linked = [...(sig?.querySelectorAll('a img:not(.ProseMirror-separator)') ?? [])].map((img) =>
          img.closest('a')?.getAttribute('href'),
        );
        return {
          darkAttr: sig?.getAttribute('data-signature-dark') ?? null,
          filter: sig ? getComputedStyle(sig).filter : null,
          cells: sig?.querySelectorAll('table tr > td').length ?? 0,
          linked,
        };
      });
      await closeCompose();
      const good =
        lightCheck.scheme === 'light' &&
        lightCheck.bg === 'rgb(255, 255, 255)' &&
        darkVisual.scheme === 'dark-invert' &&
        /invert/.test(darkVisual.filter || '') &&
        darkCompose.darkAttr === 'invert' &&
        /invert/.test(darkCompose.filter || '') &&
        darkCompose.cells === 3 &&
        darkCompose.linked.length === 3;
      return ok(
        good,
        `light=${lightCheck.scheme}/${lightCheck.bg}; dark Visual=${darkVisual.scheme}; dark Compose=${darkCompose.darkAttr} (3 cells, 3 linked imgs)`,
        `light=${JSON.stringify(lightCheck)}, darkVisual=${JSON.stringify(darkVisual)}, darkCompose=${JSON.stringify(darkCompose)}`,
      );
    },
  );

  // 10. Dark theme parity for already-dark signature (C4)
  await step(
    'Dark theme parity: already-dark signature is NOT inverted (C4)',
    'Already-dark signature gets data-signature-scheme="dark" in Settings Visual and data-signature-dark="native" in Compose (no CSS invert)',
    async () => {
      await openSettingsTab('Signatures');
      await click('[data-testid="signature-mode-html"]');
      await sleep(300);
      await setHtmlSource(ALREADY_DARK_SIGNATURE);
      await sleep(500);
      await clickSignaturesButton('Save signature');
      await sleep(1000);
      await click('[data-testid="signature-mode-visual"]');
      await sleep(700);
      const darkVisual = await js(() => {
        const container = document.querySelector('[data-testid="signature-visual-container"]');
        const ed = container?.querySelector('.signature-visual-editor');
        return {
          scheme: container?.getAttribute('data-signature-scheme') ?? null,
          filter: ed ? getComputedStyle(ed).filter : null,
        };
      });
      await closeSettings();
      await click('button=Compose');
      await sleep(1400);
      const darkCompose = await js(() => {
        const sig = document.querySelector('[contenteditable="true"] [data-emailops-signature]');
        return {
          darkAttr: sig?.getAttribute('data-signature-dark') ?? null,
          filter: sig ? getComputedStyle(sig).filter : null,
        };
      });
      await closeCompose();
      const good =
        darkVisual.scheme === 'dark' &&
        (darkVisual.filter === 'none' || !/invert/.test(darkVisual.filter || '')) &&
        darkCompose.darkAttr === 'native' &&
        (darkCompose.filter === 'none' || !/invert/.test(darkCompose.filter || ''));
      return ok(
        good,
        `Visual=${darkVisual.scheme} (filter=${darkVisual.filter}), Compose=${darkCompose.darkAttr} (filter=${darkCompose.filter})`,
        `darkVisual=${JSON.stringify(darkVisual)}, darkCompose=${JSON.stringify(darkCompose)}`,
      );
    },
  );

  // 11. Compose plain-text paste auto-link regression check (C1)
  await step(
    'Compose plain-text & HTML URL paste auto-linking (C1)',
    'Plain-text paste links bare domain, https:// URL, and email address; HTML paste links unlinked https:// URL',
    async () => {
      await click('button=Compose');
      await sleep(1200);
      const check = await js(() => {
        const ed = document.querySelector('[contenteditable="true"]');
        if (!ed) return null;
        ed.focus();
        const dt1 = new DataTransfer();
        dt1.setData('text/plain', 'See Acme.ai at https://example.com/a and ana@example.com');
        ed.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt1 }));
        const dt2 = new DataTransfer();
        dt2.setData('text/html', '<p>Raw https://example.com/from-html</p>');
        dt2.setData('text/plain', 'Raw https://example.com/from-html');
        ed.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData: dt2 }));
        const hrefs = [...ed.querySelectorAll('a')].map((a) => a.getAttribute('href'));
        return { hrefs };
      });
      await closeCompose();
      const hrefs = check?.hrefs ?? [];
      const good =
        hrefs.includes('https://example.com/a') &&
        hrefs.includes('mailto:ana@example.com') &&
        hrefs.includes('https://example.com/from-html') &&
        hrefs.some((h) => /acme\.ai/i.test(h || ''));
      return ok(good, `linked: ${hrefs.join(', ')}`, `hrefs=${JSON.stringify(hrefs)}`);
    },
  );

  // 12. Clean up: restore initial theme and clear signature
  await step(
    'Clean up: clear signature and restore initial theme',
    'Clearing in HTML mode empties account_signatures.html and restores the original theme',
    async () => {
      await openSettingsTab('Signatures');
      await click('[data-testid="signature-mode-html"]');
      await sleep(300);
      await setHtmlSource('');
      await sleep(400);
      await clickSignaturesButton('Save signature');
      await sleep(1000);
      const row = signatureRow();
      await setTheme(initialTheme.isDark ? 'Dark' : 'Light');
      await closeSettings();
      return ok(row !== null && row.html === '', 'demo signature cleared & theme restored', `row=${JSON.stringify(row)}`);
    },
  );
} finally {
  await b.deleteSession().catch(() => {});
  fs.writeFileSync(path.join(out, 'results.json'), JSON.stringify(results, null, 2));
  const passed = results.filter((r) => r.status === 'ok').length;
  const failed = results.filter((r) => r.status === 'fail').length;
  const lines = [
    `# Signatures Smoke Report`,
    '',
    `- **Passed:** ${passed}/${results.length}`,
    `- **Failed:** ${failed}`,
    '',
    '| # | Check | Status | Detail | Screenshot |',
    '|---|---|---|---|---|',
    ...results.map(
      (r, i) =>
        `| ${i + 1} | ${r.step} | ${r.status.toUpperCase()} | ${r.detail.replace(/\|/g, '\\|').slice(0, 140)} | ${r.shot ?? ''} |`,
    ),
    '',
  ];
  fs.writeFileSync(path.join(out, 'report.md'), lines.join('\n'));
  console.log(`\nSignatures smoke summary: ${passed}/${results.length} passed, ${failed} failed -> ${path.join(out, 'report.md')}`);
  if (failed > 0) process.exitCode = 1;
}
