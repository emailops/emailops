// One-session UI sweep of EmailOps through the embedded WebDriver.
// Usage: node sweep.mjs <run_dir>   (env TAURI_WEBDRIVER_PORT, default 4445)
// Writes <run_dir>/sweep/*.png and <run_dir>/sweep/results.json
import { remote } from 'webdriverio';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const runDir = process.argv[2];
// The demo DB of the instance under test, for the side effects a step must prove (a saved draft).
const db = path.join(fs.readFileSync(path.join(runDir, 'data_dir'), 'utf8').trim(), 'emailops.db');
const sql = (query) => { const txt = execFileSync('sqlite3', ['-cmd', '.timeout 5000', '-json', db, query], { encoding: 'utf8' }); return txt.trim() ? JSON.parse(txt) : []; };
const out = path.join(runDir, 'sweep'); fs.mkdirSync(out, { recursive: true });
const port = Number(process.env.TAURI_WEBDRIVER_PORT || 4445);
const b = await remote({ hostname: '127.0.0.1', port, path: '/', capabilities: {}, logLevel: 'error' });
const results = [];
const sleep = (ms) => new Promise(r => setTimeout(r, ms));
let n = 0;
async function shot(name) { const f = `${String(++n).padStart(2,'0')}-${name}.png`; await b.saveScreenshot(path.join(out, f)); return f; }
const js = (fn, ...a) => b.execute(fn, ...a);
const bodyText = () => js(() => document.body.innerText);
const rows = () => js(() => document.querySelectorAll('main div[role="button"], div[role="button"]').length);
const exists = async (sel) => (await b.$(sel)).isExisting();
const existsAny = async (sel) => (await b.$$(sel)).length > 0;
async function click(sel, t = 5000) { const el = await b.$(sel); await el.waitForClickable({ timeout: t }); await el.click(); }
async function clickFirst(sel, t = 5000) {
  const els = await b.$$(sel);
  if (!els.length) throw new Error(`element not found: ${sel}`);
  for (const el of els) {
    if (await el.isDisplayed().catch(() => false)) {
      await el.waitForClickable({ timeout: t });
      await el.click();
      return;
    }
  }
  await els[0].click();
}
async function type(sel, text) { const el = await b.$(sel); await el.click(); await el.setValue(text); }
async function enter() { await b.keys('Enter'); await js(() => { const el = document.activeElement; const f = el && el.closest ? el.closest('form') : null; if (f && el.tagName !== 'TEXTAREA') f.requestSubmit(); }); }
async function errorsOnScreen() {
  return js(() => {
    const t = document.body.innerText;
    const hits = [];
    for (const re of [/Something went wrong/i, /Uncaught/i, /TypeError/i, /ReferenceError/i, /undefined is not/i, /\[object Object\]/, /NaN/]) { const m = t.match(re); if (m) hits.push(m[0]); }
    return hits;
  });
}
async function step(feature, name, expect, fn) {
  const rec = { feature, step: name, expect, status: 'ok', detail: '', shot: null, t: new Date().toISOString().slice(11,19) };
  try {
    const detail = await fn();
    rec.detail = typeof detail === 'string' ? detail : JSON.stringify(detail);
    if (rec.detail.startsWith('FAIL:')) rec.status = 'fail';
    if (rec.detail.startsWith('SKIP:')) rec.status = 'skip';
  } catch (e) { rec.status = 'fail'; rec.detail = `FAIL: ${e.message.split('\n')[0]}`; }
  const errs = await errorsOnScreen().catch(() => []);
  if (errs.length) { rec.status = 'fail'; rec.detail += ` | error text on screen: ${errs.join(', ')}`; }
  rec.shot = await shot(name.replace(/[^a-z0-9]+/gi, '-').toLowerCase()).catch(() => null);
  results.push(rec); console.log(`${rec.status.toUpperCase().padEnd(4)} ${feature} / ${name}: ${rec.detail.slice(0, 140)}`);
}
const ok = (cond, good, bad) => cond ? good : `FAIL: ${bad}`;

// ---------- Arranque ----------
await step('Inbox', 'arranque en All accounts', 'con más de una cuenta, la app abre con All accounts seleccionada en la barra lateral', async () => {
  const selected = await js(() => [...document.querySelectorAll('nav li > div, aside li > div')].filter((d) => d.classList.contains('bg-primary-600')).map((d) => d.innerText.trim()));
  return ok(selected.some((s) => s.startsWith('All accounts')), 'All accounts seleccionada', `seleccionado: ${selected.join(', ') || 'nada'}`);
});
// The steps below read the work account's own inbox.
await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1500);

// ---------- Inbox ----------
await click('button=Inbox'); await sleep(1500);
// Switching account selects the Primary tab; the steps below start on All.
await js(() => document.querySelectorAll('[role="tab"]')[0]?.click()); await sleep(1500);
await step('Inbox', 'lista inicial', 'la bandeja de la cuenta demo muestra filas', async () => { const r = await rows(); return ok(r > 5, `${r} filas`, `solo ${r} filas`); });
await step('Inbox', 'pestañas de categoría', 'una cuenta IMAP no muestra las pestañas propias de Gmail; Primary deja fuera el correo de la categoría updates que All enseña', async () => {
  const labels = await js(() => [...document.querySelectorAll('[role="tab"]')].map((t) => t.innerText.trim().split('\n')[0]));
  const gmail = labels.filter((l) => ['Social', 'Updates', 'Forums', 'Promotions'].includes(l));
  const has = (who) => js((w) => [...document.querySelectorAll('div[role="button"]')].some((r) => r.innerText.includes(w)), who); const listed = () => has('GlitchTip');
  const tab = async (i) => { await js((n) => document.querySelectorAll('[role="tab"]')[n]?.click(), i); await sleep(1500); };
  const inAll = await listed(); await tab(1); const inPrimary = await listed();
  const nadia = (await has('Nadia Brunner')) && (await js(() => document.querySelectorAll('[role="tab"]')[1]?.getAttribute('aria-selected') === 'true')); await tab(0); const back = await listed();
  return ok(labels[0] === 'All' && labels[1] === 'Primary' && !gmail.length && inAll && !inPrimary && nadia && back, `pestañas: ${labels.join(', ')}; GlitchTip (updates) en All y no en Primary`, `pestañas=${labels.join()}, en All=${inAll}, en Primary=${inPrimary}, Primary activa y con Nadia Brunner=${nadia}, de vuelta en All=${back}`);
});
await step('Inbox', 'abrir hilo', 'clic en una fila abre el hilo con su asunto como H1 y botón Back', async () => {
  await click('//div[@role="button"][contains(., "Nadia Brunner")]'); await sleep(1500);
  const h1 = await js(() => [...document.querySelectorAll('h1')].map(h => h.textContent.trim()).join(' | '));
  return ok(/How do I add a new email account/.test(h1) && await exists('button=Back'), `H1: ${h1}`, `H1 inesperado: ${h1}`);
});
await step('Inbox', 'menú del hilo', 'los botones Reply, Reply All y AI Draft están presentes', async () => {
  // "Reply" is also a button of every open message: these three belong to the conversation.
  const have = await js((names) => { const seen = [...document.querySelectorAll('button:not([data-testid^="thread-message-"])')].filter((x) => x.offsetParent).map((x) => x.textContent.trim()); return names.filter((n) => seen.includes(n)); }, ['Reply', 'Reply All', 'AI Draft']);
  return ok(have.length === 3, have.join(', '), `faltan: ${['Reply','Reply All','AI Draft'].filter(x => !have.includes(x))}`);
});
await step('Inbox', 'volver con Back', 'Back devuelve a la lista', async () => { await click('button=Back'); await sleep(1200); return ok(await exists('h2*=Inbox') && !(await exists('h1*=How do I add')), 'lista visible', 'el hilo sigue abierto'); });
await step('Inbox', 'menú ⋮ de una fila', 'el menú de acciones de la fila abre con opciones', async () => {
  const btns = await b.$$('aria/More actions'); if (!btns.length) return 'FAIL: no hay botón "More actions"';
  await js(el => el.click(), btns[0]); await sleep(800);
  const t = await bodyText(); const items = ['Open in new tab', 'Chat about this thread', 'Block sender'].filter(i => t.includes(i));
  await b.keys('Escape'); await sleep(400);
  return ok(items.length >= 2, `opciones: ${items.join(', ')}`, `opciones visibles: ${items.join(', ') || 'ninguna'}`);
});

// ---------- Helpers de filas y avisos (paridad Gmail/Outlook) ----------
const toastText = () => js(() => document.querySelector('[data-testid="toast-stack"]')?.innerText.replace(/\n/g, ' | ') || '');
const closeToasts = async () => { await js(() => document.querySelectorAll('[data-testid="toast-stack"] button[aria-label="Close"]').forEach((x) => x.click())); await sleep(300); };
const clickToastAction = (label) => js((l) => { const x = [...document.querySelectorAll('[data-testid="toast-stack"] button')].find((y) => y.textContent.trim() === l); if (!x) return false; x.click(); return true; }, label);
async function waitToast(re, ms) { const t0 = Date.now(); while (Date.now() - t0 < ms) { const t = await toastText(); if (re.test(t)) return t; await sleep(400); } return null; }
const rowTexts = () => js(() => [...document.querySelectorAll('div[role="button"]')].map((r) => r.innerText.replace(/\n/g, ' ')));
const hasRow = async (text) => (await rowTexts()).some((t) => t.includes(text));
// Something inside the first row whose text includes `text`: returns null without the row/element, else its aria-pressed (or true) after an optional click.
const inRow = (text, sel, act = false) => js((s, q, a) => { const r = [...document.querySelectorAll('div[role="button"]')].find((x) => x.innerText.includes(s)); const el = r?.querySelector(q); if (!el) return null; if (a) el.click(); return el.getAttribute('aria-pressed') ?? true; }, text, sel, act);
const rowMenu = (text) => inRow(text, '[aria-label="More actions"]', true);
const menuItem = (label) => js((l) => { const x = [...document.querySelectorAll('button')].find((y) => y.textContent.trim() === l && y.offsetParent && !y.closest('[data-testid="bulk-toolbar"], nav, aside, [data-testid="toast-stack"]')); if (!x) return false; x.click(); return true; }, label);
const ids = (rows) => rows.map((r) => `'${String(r).replace(/'/g, "''")}'`).join(',');
const blur = () => js(() => document.activeElement?.blur());
// `aria/Close settings` resolves the accessible name over the whole DOM and can take 45 s with the signature editor open: use the title.
const closeSettings = async () => { await js(() => document.querySelector('button[title="Close settings"]')?.click()); await sleep(800); };

// ---------- Atajos de teclado ----------
await click('button=Inbox'); await sleep(1000);
await step('Atajos', '? abre la ayuda y Escape la cierra', 'con el foco fuera de un campo, «?» abre la lista de atajos por grupos y Escape la cierra', async () => {
  await blur(); await b.keys('?'); await sleep(800);
  const help = await js(() => { const h = document.querySelector('[data-testid="shortcut-help"]'); return h ? { groups: h.querySelectorAll('[data-testid="shortcut-group"]').length, text: h.innerText } : null; });
  await b.keys('Escape'); await sleep(600);
  const closed = !(await exists('[data-testid="shortcut-help"]'));
  return ok(help && help.groups >= 5 && /Next conversation/.test(help.text) && closed, `${help?.groups} grupos; cerrado con Escape`, `ayuda=${JSON.stringify(help && { groups: help.groups })}, cerrada=${closed}`);
});
const cursorRow = () => js(() => document.querySelector('[data-cursor="true"]')?.innerText.replace(/\n/g, ' ').slice(0, 80) ?? null);
await step('Atajos', 'j y k mueven el cursor', 'j baja el cursor de teclado a la fila siguiente y k lo devuelve', async () => {
  await blur();
  const c0 = await cursorRow(); await b.keys('j'); await sleep(400); const c1 = await cursorRow(); await b.keys('k'); await sleep(400); const c2 = await cursorRow();
  return ok(c0 && c1 && c1 !== c0 && c2 === c0, `${c0?.slice(0, 40)} → ${c1?.slice(0, 40)} → de vuelta`, `cursor: ${c0} → ${c1} → ${c2}`);
});
await step('Atajos', 's destaca la conversación del cursor', 's pone la estrella en la fila del cursor (y en la BD) y otra s la quita', async () => {
  await blur();
  const star = () => js(() => document.querySelector('[data-cursor="true"] [data-testid="star-toggle"]')?.getAttribute('aria-pressed') ?? null);
  const starredInDb = () => sql("SELECT COUNT(DISTINCT thread_id) AS n FROM emails WHERE account_id = 'demo-acct-work' AND is_starred = 1")[0]?.n;
  const row = await cursorRow(); if (!row) return 'FAIL: no hay fila con el cursor de teclado';
  if ((await star()) === 'true') return `FAIL: la fila del cursor ya estaba destacada: ${row}`;
  const base = starredInDb();
  await b.keys('s'); await sleep(1500); const on = await star(); const dbOn = starredInDb();
  await b.keys('s'); await sleep(1500); const off = await star(); const dbOff = starredInDb();
  return ok(on === 'true' && off === 'false' && dbOn === base + 1 && dbOff === base, `«${row.slice(0, 50)}»: estrella puesta y quitada; hilos destacados en BD ${base} → ${dbOn} → ${dbOff}`, `UI ${on} → ${off}, BD ${base} → ${dbOn} → ${dbOff}`);
});

// The open conversation's subject (the reading pane header; the app has other h1s).
const h1Text = () => js(() => document.querySelector('header h1')?.textContent.trim() || '');
const listRowTexts = () => js(() => [...document.querySelectorAll('div[role="button"]')].filter((r) => r.querySelector('[data-testid="row-select"]')).map((r) => r.innerText.replace(/\n/g, ' ')));
await step('Atajos', 'e archiva y abre la siguiente', 'con una conversación abierta, «e» la archiva y abre la siguiente de la lista (auto-avance por defecto); Undo la devuelve a la lista sin quitar la que se lee', async () => {
  await closeToasts(); await blur();
  const list = await listRowTexts(); if (list.length < 3) return `FAIL: la lista solo tiene ${list.length} filas`;
  await js(() => [...document.querySelectorAll('div[role="button"]')].filter((r) => r.querySelector('[data-testid="row-select"]'))[1].click()); await sleep(1500);
  const first = await h1Text(); if (!first || !list[1].includes(first)) return `FAIL: no se abrió la segunda fila (H1 «${first}»)`;
  await blur(); await b.keys('e'); await sleep(1500);
  const next = await h1Text(); const t = await toastText();
  const undone = await clickToastAction('Undo'); await sleep(1200);
  const stillOpen = await h1Text(); await closeToasts();
  if (await exists('button=Back')) { await click('button=Back'); await sleep(1000); }
  const back = (await listRowTexts()).some((r) => r.includes(first));
  return ok(next !== first && list[2].includes(next) && /Archived 1 conversation/.test(t) && undone && stillOpen === next && back,
    `«${first.slice(0, 40)}» archivada → abierta «${next.slice(0, 40)}»; Undo la devuelve a la lista`,
    `antes «${first}», después «${next}» (esperada la fila 3: ${list[2].slice(0, 60)}), aviso «${t}», undo=${undone}, abierta tras Undo «${stillOpen}», de vuelta=${back}`);
});
await step('Atajos', 'nada actúa con el menú ⋮ abierto', 'con el menú ⋮ de una fila abierto, «#», «e» y «j» no hacen nada (ni borran ni archivan ni mueven el cursor); Escape cierra el menú', async () => {
  await closeToasts(); await blur(); await sleep(1000);
  const before = await listRowTexts(); const cursor0 = await cursorRow();
  await js(() => [...document.querySelectorAll('div[role="button"]')].filter((r) => r.querySelector('[data-testid="row-select"]'))[2]?.querySelector('[aria-label="More actions"]')?.click()); await sleep(700);
  const menuOpen = /Block sender/.test(await bodyText()); if (!menuOpen) return 'FAIL: el menú ⋮ no se abrió';
  await b.keys('#'); await sleep(300); await b.keys('e'); await sleep(300); await b.keys('j'); await sleep(800);
  const after = await listRowTexts(); const t = await toastText(); const cursor1 = await cursorRow();
  await b.keys('Escape'); await sleep(500); const closed = !/Block sender/.test(await bodyText());
  // The list may grow (paging, a late refresh); no row may leave it.
  const left = before.filter((r) => !after.includes(r));
  return ok(!left.length && !/Deleted|Archived/.test(t) && cursor1 === cursor0 && closed,
    `ninguna fila salió de la lista, sin aviso, cursor quieto; Escape cerró el menú`,
    `filas que salieron: ${left.join(' // ').slice(0, 120) || 'ninguna'}, aviso «${t}», cursor ${cursor0} → ${cursor1}, menú cerrado=${closed}`);
});

await step('Inbox', 'copiar hilo como Markdown', 'el menú ⋮ de la fila de Marisol Vega copia el hilo entero al portapapeles como Markdown y la fila avisa «Thread copied»', async () => {
  if ((await rowMenu('Marisol Vega')) === null) return 'FAIL: la fila de Marisol Vega no tiene menú ⋮';
  await sleep(700);
  if (!(await menuItem('Copy to Markdown'))) { await b.keys('Escape'); return 'FAIL: el menú no ofrece «Copy to Markdown»'; }
  await sleep(1000);
  const notice = /Thread copied/.test(await bodyText());
  // The system clipboard, not the page's: the WebView refuses to read it back.
  const copied = execFileSync('pbpaste', { encoding: 'utf8' });
  const blocks = (copied.match(/^## \d+\. /gm) || []).length;
  return ok(notice && copied.startsWith('# ') && blocks >= 2, `aviso «Thread copied»; portapapeles con título y ${blocks} mensajes`,
    `aviso=${notice}, el portapapeles empieza por «${copied.slice(0, 40)}», mensajes=${blocks}`);
});

await step('Inbox', 'copiar hilo sin nombres', 'el menú ⋮ de la fila de Marisol Vega copia el hilo con siglas en vez de nombres y sin direcciones', async () => {
  if ((await rowMenu('Marisol Vega')) === null) return 'FAIL: la fila de Marisol Vega no tiene menú ⋮';
  await sleep(700);
  if (!(await menuItem('Copy to Markdown without names'))) { await b.keys('Escape'); return 'FAIL: el menú no ofrece «Copy to Markdown without names»'; }
  await sleep(1000);
  const copied = execFileSync('pbpaste', { encoding: 'utf8' });
  const named = /Marisol|Vega/.test(copied);
  const addressed = /[\w.+-]+@[\w-]+\.\w+/.test(copied);
  return ok(copied.startsWith('# ') && /^## 1\. MV — /m.test(copied) && !named && !addressed, 'portapapeles con «MV» como remitente, sin nombre ni direcciones',
    `empieza por «${copied.slice(0, 40)}», nombre=${named}, direcciones=${addressed}`);
});

// ---------- Organizar: estrella, archivo, selección múltiple, deshacer, posponer ----------
// ---------- Conversación: citas plegadas y acciones por mensaje ----------
// Marisol's three-message thread. No demo body quotes the message it answers, so the step appends a Gmail-style quote
// to the latest one and takes it out again: the chat evals read the same bodies.
const BUG_SUBJECT = "Production bug: orders stuck in 'processing'";
const bugThread = () => sql(`SELECT e.id, e.sender_email FROM emails e WHERE e.is_deleted = 0 AND e.account_id = 'demo-acct-work' AND e.thread_id = (SELECT thread_id FROM emails WHERE account_id = 'demo-acct-work' AND subject = ${ids([BUG_SUBJECT])} LIMIT 1) ORDER BY e.timestamp`);
const openBugThread = async () => { await click('button=Inbox'); await sleep(1000); await click('//div[@role="button"][contains(., "Marisol Vega")][contains(., "Production bug")]'); await sleep(1800); };
const leaveThread = async () => { if (await exists('button=Back')) { await click('button=Back'); await sleep(1000); } };
await step('Inbox', 'cita plegada en un hilo', 'el historial citado del último mensaje de un hilo sale plegado tras «···», con la respuesta a la vista, y el correo guardado no cambia', async () => {
  const last = bugThread().at(-1);
  if (!last) return 'FAIL: la BD demo no tiene el hilo de Marisol Vega';
  const original = sql(`SELECT body FROM email_bodies WHERE email_id = ${ids([last.id])}`)[0].body;
  const quote = '<div class="gmail_quote"><div class="gmail_attr">On Monday, Ulises wrote:</div><blockquote>VERIFY-QUOTED-HISTORY</blockquote></div>';
  sql(`UPDATE email_bodies SET body = ${ids([original + quote])} WHERE email_id = ${ids([last.id])}`);
  try {
    await openBugThread();
    // The frame is sandboxed without allow-same-origin, so its document is read from the srcdoc the app built.
    const r = await js(() => {
      const doc = [...document.querySelectorAll('[data-testid="conversation-messages"] iframe[title="Email content"]')].map((f) => f.getAttribute('srcdoc') || '').find((x) => x.includes('VERIFY-QUOTED-HISTORY'));
      if (!doc) return null;
      const page = new DOMParser().parseFromString(doc, 'text/html'); const d = page.querySelector('details.eo-quoted-thread');
      return { open: d?.open ?? null, pill: d?.querySelector('summary')?.textContent.trim() ?? null, quoteInside: !!d?.textContent.includes('VERIFY-QUOTED-HISTORY'), replyInside: !!d?.textContent.includes('moving again'), replyShown: (() => { d?.remove(); return page.body.textContent.includes('moving again'); })() };
    });
    const kept = sql(`SELECT body FROM email_bodies WHERE email_id = ${ids([last.id])}`)[0].body === original + quote;
    return ok(r && r.open === false && /^[·.…]+$/.test(r.pill || '') && r.quoteInside && !r.replyInside && r.replyShown && kept, `cita plegada tras «${r?.pill}»; la respuesta queda fuera del bloque y el cuerpo guardado sigue igual`, r ? `${JSON.stringify(r)}, cuerpo intacto=${kept}` : 'ningún mensaje abierto contiene la cita');
  } finally {
    sql(`UPDATE email_bodies SET body = ${ids([original])} WHERE email_id = ${ids([last.id])}`);
    await leaveThread();
  }
});
await step('Inbox', 'menú ⋮ de un mensaje', 'el último mensaje abierto tiene su Reply y un ⋮ con Reply, Reply all, Forward y Delete; Escape lo cierra y devuelve el foco al ⋮', async () => {
  const last = bugThread().at(-1); await openBugThread();
  const menu = `[data-testid="thread-message-menu-${last.id}"]`;
  if (!(await exists(menu)) || !(await exists(`[data-testid="thread-message-reply-${last.id}"]`))) return 'FAIL: el último mensaje no tiene Reply y ⋮ propios';
  await js((m) => document.querySelector(m).click(), menu); await sleep(500);
  const items = await js(() => [...document.querySelectorAll('[data-testid^="thread-message-action-"]')].map((x) => x.getAttribute('data-testid').replace('thread-message-action-', '')));
  const expanded = await js((m) => document.querySelector(m).getAttribute('aria-expanded'), menu);
  await b.keys('Escape'); await sleep(500);
  const after = await js((m) => ({ open: document.querySelectorAll('[data-testid^="thread-message-action-"]').length, focus: document.activeElement === document.querySelector(m) }), menu);
  return ok(items.join() === 'reply,replyAll,forward,delete' && expanded === 'true' && after.open === 0 && after.focus, `${items.join(', ')}; Escape lo cierra y el foco vuelve al ⋮`, `opciones=${items.join()}, aria-expanded=${expanded}, tras Escape=${JSON.stringify(after)}`);
});
await step('Inbox', 'responder a un mensaje concreto', 'Reply en el mensaje intermedio del hilo (el del propio usuario) apunta el panel de respuesta a ese mensaje, y Reply en el último mueve el mismo panel', async () => {
  const thread = bugThread(); const mine = thread.find((m) => m.sender_email === 'ulises@emailopslabs.dev'); const last = thread.at(-1);
  const reply = (id) => `[data-testid="thread-message-reply-${id}"]`;
  // The owner's own reply sits folded in the middle: unfold every older message first.
  await js(() => [...document.querySelectorAll('[data-testid="conversation-messages"] div.cursor-pointer')].forEach((x) => x.click())); await sleep(1200);
  if (!(await exists(reply(mine.id)))) return 'FAIL: el mensaje intermedio, ya desplegado, no tiene Reply propio';
  const scope = () => js(() => [...document.querySelectorAll('[data-testid="reply-scope"]')].map((x) => x.innerText.trim()));
  await js((q) => document.querySelector(q).click(), reply(mine.id)); await sleep(1200); const first = await scope();
  if (!(await exists(reply(last.id)))) return 'FAIL: el último mensaje perdió su Reply con el panel abierto';
  await js((q) => document.querySelector(q).click(), reply(last.id)); await sleep(1000); const second = await scope();
  return ok(first.length === 1 && second.length === 1 && /Ulises/.test(first[0]) && /Marisol/.test(second[0]), `«${first[0]}» → «${second[0]}», un solo panel`, `primero=${JSON.stringify(first)}, después=${JSON.stringify(second)}`);
});
await step('Inbox', 'borrar un mensaje y deshacer', 'Delete en el ⋮ de un mensaje lo quita del hilo con el aviso «Message deleted · Undo»; Undo lo devuelve, el borrado no llega a intentarse y la BD lo conserva', async () => {
  const last = bugThread().at(-1); const menu = `[data-testid="thread-message-menu-${last.id}"]`;
  await closeToasts(); await leaveThread(); await openBugThread();
  // Menu and item back to back: any scroll of the thread closes the menu.
  await js((m) => document.querySelector(m).click(), menu); await sleep(250);
  if (!(await js(() => { const x = document.querySelector('[data-testid="thread-message-action-delete"]'); x?.click(); return !!x; }))) return 'FAIL: el ⋮ no ofrece Delete';
  await sleep(500); const gone = !(await exists(menu)); const t = await toastText();
  const undone = await clickToastAction('Undo'); await sleep(1500);
  const back = await exists(menu);
  await sleep(7000); // past the undo window: no delete may reach the provider after Undo
  // Without credentials a delete that did fire is refused, so the DB keeps the message either way: the late toast is what tells.
  const late = await toastText();
  const deleted = sql(`SELECT is_deleted AS d FROM emails WHERE id = ${ids([last.id])}`)[0]?.d;
  await closeToasts(); await leaveThread();
  return ok(gone && /Message deleted/.test(t) && undone && back && deleted === 0 && !/Could not delete/.test(late), `aviso «${t}»; Undo lo devuelve; la BD lo conserva`, `quitado=${gone}, aviso «${t}», undo=${undone}, de vuelta=${back}, is_deleted=${deleted}, aviso tardío «${late}»`);
});

await step('Organizar', 'destacar desde la fila', 'la estrella de la fila de Nadia Brunner queda pulsada y la BD marca el hilo como destacado', async () => {
  const before = await inRow('Nadia Brunner', '[data-testid="star-toggle"]');
  if (before === null) return 'FAIL: la fila de Nadia Brunner no tiene estrella';
  if (before === 'true') { await inRow('Nadia Brunner', '[data-testid="star-toggle"]', true); await sleep(1200); }
  await inRow('Nadia Brunner', '[data-testid="star-toggle"]', true); await sleep(1500);
  const pressed = await inRow('Nadia Brunner', '[data-testid="star-toggle"]');
  const dbs = sql("SELECT MAX(is_starred) AS s FROM emails WHERE sender = 'Nadia Brunner'")[0]?.s;
  return ok(pressed === 'true' && dbs === 1, 'estrella pulsada; emails.is_starred = 1', `aria-pressed=${pressed}, BD is_starred=${dbs}`);
});
await step('Organizar', 'vista Starred', 'Starred lista el hilo recién destacado y el que la BD demo trae destacado (Corrected Larkspur Freight renewal quote)', async () => {
  await click('button*=Starred'); await sleep(1500);
  const h2 = await js(() => document.querySelector('h2')?.textContent.trim() || ''); const rows = await rowTexts();
  const want = ['Nadia Brunner', 'Corrected Larkspur Freight renewal quote'].filter((x) => !rows.some((r) => r.includes(x)));
  return ok(/^Starred/.test(h2) && !want.length, `${h2}: ${rows.length} filas`, `cabecera «${h2}», faltan: ${want.join(', ')} (¿BD demo sin la fixture destacada?)`);
});
await step('Organizar', 'quitar la estrella en Starred', 'quitar la estrella saca el hilo de Starred y de la BD; la fixture destacada se queda', async () => {
  await inRow('Nadia Brunner', '[data-testid="star-toggle"]', true); await sleep(1500);
  const rows = await rowTexts(); const dbs = sql("SELECT MAX(is_starred) AS s FROM emails WHERE sender = 'Nadia Brunner'")[0]?.s;
  const gone = !rows.some((r) => r.includes('Nadia Brunner')), kept = rows.some((r) => r.includes('Corrected Larkspur'));
  return ok(gone && kept && dbs === 0, 'fuera de Starred; BD is_starred = 0', `fuera=${gone}, fixture=${kept}, BD=${dbs}`);
});
await step('Organizar', 'vista Archive', 'una cuenta IMAP no muestra la vista Archive (archiva en su carpeta); con All accounts, Archive lista el correo archivado de la BD demo', async () => {
  await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1000);
  const imapHidden = !(await exists('button=Archive'));
  await click('button=All accounts'); await sleep(1500);
  if (!(await exists('button=Archive'))) { await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(800); return 'FAIL: sin entrada Archive con All accounts'; }
  await click('button=Archive'); await sleep(1500);
  const h2 = await js(() => document.querySelector('h2')?.textContent.trim() || ''); const has = await hasRow('Studio key handover confirmed');
  await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1000); await click('button=Inbox'); await sleep(1200);
  return ok(imapHidden && /^Archive/.test(h2) && has, `IMAP sin Archive; ${h2} con «Studio key handover confirmed»`, `IMAP oculta=${imapHidden}, cabecera «${h2}», fila archivada=${has}`);
});
await step('Organizar', 'selección múltiple', 'marcar dos casillas muestra la barra de acciones con «2 selected» y Archive, Snooze, Delete, Mark as unread, Star', async () => {
  await inRow('Kwame Boateng', '[data-testid="row-select"]', true); await inRow('GlitchTip', '[data-testid="row-select"]', true); await sleep(600);
  const bar = await js(() => { const t = document.querySelector('[data-testid="bulk-toolbar"]'); return t ? { text: t.innerText.replace(/\n/g, ' '), buttons: [...t.querySelectorAll('button')].map((x) => x.getAttribute('aria-label') || x.title || x.textContent.trim()) } : null; });
  if (!bar) return 'FAIL: no aparece la barra de acciones en bloque';
  const want = ['Archive', 'Snooze', 'Delete', 'Mark as unread', 'Star'].filter((x) => !bar.buttons.includes(x));
  return ok(/2 selected/.test(bar.text) && !want.length, `${bar.text.trim()}; ${bar.buttons.join(', ')}`, `texto «${bar.text}», faltan: ${want.join(', ')}`);
});
await step('Organizar', 'archivar en bloque y deshacer', 'Archive en la barra quita las dos filas con un aviso «Archived 2 conversations · Undo»; Undo las devuelve y la BD nunca las movió', async () => {
  const hit = await js(() => { const x = [...document.querySelectorAll('[data-testid="bulk-toolbar"] button')].find((y) => (y.getAttribute('aria-label') || y.title || y.textContent.trim()) === 'Archive'); if (!x) return false; x.click(); return true; });
  if (!hit) return 'FAIL: no hay Archive en la barra';
  await sleep(800);
  const gone = !(await hasRow('Kwame Boateng')) && !(await hasRow('GlitchTip')); const t = await toastText();
  const undone = await clickToastAction('Undo'); await sleep(1500);
  const back = (await hasRow('Kwame Boateng')) && (await hasRow('GlitchTip'));
  await sleep(7000); // past the 6 s window: nothing may reach the provider after Undo
  const mb = sql("SELECT DISTINCT mailbox FROM emails WHERE sender IN ('Kwame Boateng', 'GlitchTip')").map((r) => r.mailbox);
  const late = await toastText();
  return ok(gone && /Archived 2 conversations/.test(t) && undone && back && mb.join() === 'inbox' && !/Could not archive/.test(late), `aviso «${t}»; Undo devuelve las filas; BD: ${mb.join()}`, `quitadas=${gone}, aviso «${t}», undo=${undone}, de vuelta=${back}, BD=${mb.join()}, aviso tardío «${late}»`);
});
await step('Organizar', 'marcar en bloque como no leído', 'Mark as unread en la barra guarda los hilos elegidos en la BD al momento y el contador de la pestaña All sube; Mark as read lo deshace', async () => {
  const badge = () => js(() => Number(document.querySelector('[role="tablist"] [role="tab"]')?.querySelector('[data-testid="category-tab-unread-badge"]')?.textContent || 0));
  const unreadInDb = () => sql("SELECT COUNT(DISTINCT thread_id) AS n FROM emails WHERE sender IN ('Kwame Boateng', 'GlitchTip') AND account_id = 'demo-acct-work' AND mailbox = 'inbox' AND is_read = 0")[0].n;
  const pick = async () => { for (const who of ['Kwame Boateng', 'GlitchTip']) await inRow(who, '[data-testid="row-select"]', true); await sleep(500); };
  const press = (id) => js((q) => { const x = document.querySelector(`[data-testid="${q}"]`); x?.click(); return !!x; }, id);
  await closeToasts(); if (await exists('[data-testid="bulk-clear"]')) { await press('bulk-clear'); await sleep(400); }
  const n0 = unreadInDb(); const b0 = await badge();
  if (n0) return `FAIL: ${n0} de los dos hilos ya estaban sin leer`;
  try {
  await pick(); if (!(await press('bulk-mark-unread'))) return 'FAIL: no hay Mark as unread en la barra';
  await sleep(900); const n1 = unreadInDb(); await sleep(1500); const b1 = await badge();
  if (await exists('[data-testid="bulk-clear"]')) { await press('bulk-clear'); await sleep(400); }
  await pick(); await press('bulk-mark-read'); await sleep(2500); const n2 = unreadInDb(); const b2 = await badge();
  if (await exists('[data-testid="bulk-clear"]')) await press('bulk-clear');
  await sleep(400); await closeToasts();
  return ok(n1 === 2 && b1 === b0 + 2 && n2 === 0 && b2 === b0, `BD 0 → 2 → 0 hilos sin leer; contador ${b0} → ${b1} → ${b2}`, `BD ${n0} → ${n1} → ${n2}; contador ${b0} → ${b1} → ${b2}`);
  } finally { sql("UPDATE emails SET is_read = 1, read_push_pending_since = NULL WHERE sender IN ('Kwame Boateng', 'GlitchTip') AND account_id = 'demo-acct-work'"); }
});
await step('Organizar', 'archivar sin credenciales', 'archivar en la cuenta demo sin credenciales: tras la ventana de deshacer falla con un aviso visible y la fila vuelve a la bandeja (la BD no cambia)', async () => {
  await closeToasts();
  if (!(await rowMenu('GlitchTip'))) return 'FAIL: la fila de GlitchTip no tiene menú ⋮';
  await sleep(700);
  if (!(await menuItem('Archive'))) { await b.keys('Escape'); return 'FAIL: el menú ⋮ no ofrece Archive'; }
  await sleep(600); const gone = !(await hasRow('GlitchTip'));
  const err = await waitToast(/Could not archive 1 conversation/, 20000);
  await sleep(800); const back = await hasRow('GlitchTip');
  const mb = sql("SELECT DISTINCT mailbox FROM emails WHERE sender = 'GlitchTip'").map((r) => r.mailbox).join();
  await closeToasts();
  return ok(gone && !!err && back && mb === 'inbox', `aviso: ${err?.slice(0, 120)}; fila restaurada; BD inbox`, `quitada=${gone}, aviso=${err}, restaurada=${back}, BD=${mb}`);
});
const kwameThread = () => sql("SELECT DISTINCT thread_id FROM emails WHERE sender = 'Kwame Boateng' AND account_id = 'demo-acct-work'").map((r) => r.thread_id);
await step('Organizar', 'posponer desde el menú', 'Snooze en el menú ⋮ ofrece momentos predefinidos; elegir el primero saca el hilo de la bandeja y lo guarda en thread_snoozes', async () => {
  await closeToasts();
  if (!(await rowMenu('Kwame Boateng'))) return 'FAIL: la fila de Kwame Boateng no tiene menú ⋮';
  await sleep(700);
  if (!(await exists('[data-testid="row-snooze"]'))) { await b.keys('Escape'); return 'FAIL: el menú ⋮ no ofrece Snooze'; }
  await click('[data-testid="row-snooze"]'); await sleep(600);
  const presets = await js(() => [...document.querySelectorAll('[data-testid^="snooze-preset-"]')].map((x) => x.innerText.replace(/\n/g, ' ')));
  if (!presets.length) { await b.keys('Escape'); return 'FAIL: el selector no ofrece ningún momento'; }
  await js(() => document.querySelector('[data-testid^="snooze-preset-"]').click()); await sleep(1500);
  const t = await toastText(); const gone = !(await hasRow('Kwame Boateng'));
  const thr = kwameThread(); const rows = sql(`SELECT snoozed_until, woke_at FROM thread_snoozes WHERE thread_id IN (${ids(thr)})`);
  const future = rows.length === 1 && rows[0].snoozed_until > Date.now() / 1000 && rows[0].woke_at === null;
  await closeToasts();
  return ok(gone && future && /Snoozed until/.test(t), `«${presets[0]}»; aviso «${t.slice(0, 60)}»; thread_snoozes con hora futura`, `fuera=${gone}, BD=${JSON.stringify(rows)}, aviso «${t}»`);
});
await step('Organizar', 'vista Snoozed', 'Snoozed lista el hilo pospuesto con su marca «Snoozed until …»', async () => {
  await click('button*=Snoozed'); await sleep(1500);
  const has = await hasRow('Kwame Boateng'); const badge = await inRow('Kwame Boateng', '[data-testid="snooze-badge"]');
  return ok(has && badge !== null, 'hilo listado con su marca', `fila=${has}, marca=${badge}`);
});
await step('Organizar', 'quitar el aplazamiento', 'Unsnooze en el menú ⋮ saca el hilo de Snoozed, borra su fila de thread_snoozes y lo devuelve a la bandeja', async () => {
  if (!(await rowMenu('Kwame Boateng'))) return 'FAIL: la fila pospuesta no tiene menú ⋮';
  await sleep(700);
  if (!(await exists('[data-testid="row-unsnooze"]'))) { await b.keys('Escape'); return 'FAIL: el menú ⋮ no ofrece Unsnooze'; }
  await click('[data-testid="row-unsnooze"]'); await sleep(1500);
  const gone = !(await hasRow('Kwame Boateng'));
  const left = sql(`SELECT COUNT(*) AS n FROM thread_snoozes WHERE thread_id IN (${ids(kwameThread())})`)[0]?.n;
  await click('button=Inbox'); await sleep(1500); const back = await hasRow('Kwame Boateng');
  await closeToasts();
  return ok(gone && left === 0 && back, 'fuera de Snoozed; BD sin aplazamiento; de vuelta en Inbox', `fuera=${gone}, filas en BD=${left}, en Inbox=${back}`);
});

// ---------- Search ----------
await step('Búsqueda', 'consulta Ollama', 'filtra a la fila de Kwame Boateng', async () => {
  await type('input[placeholder^="Search…"]', 'Ollama'); await enter(); await sleep(1500);
  return ok(await rows() === 1 && await exists('//div[@role="button"][contains(., "Ollama")]'), '1 fila, Ollama', `${await rows()} filas`);
});
await step('Búsqueda', 'sin resultados', 'muestra "No emails match your search"', async () => {
  await type('input[placeholder^="Search…"]', 'zzzz-no-such-term'); await enter(); await sleep(1500);
  return ok((await bodyText()).includes('No emails match your search') && await rows() === 0, 'estado vacío correcto', 'no aparece el estado vacío');
});
await step('Búsqueda', 'limpiar', 'la ✕ vacía el cuadro y restaura la lista', async () => {
  await click('form:has(input[placeholder^="Search…"]) button'); await sleep(1500);
  const v = await js(() => document.querySelector('input[placeholder^="Search…"]').value);
  return ok(v === '' && await rows() > 5, `${await rows()} filas`, `valor "${v}", ${await rows()} filas`);
});

await step('Búsqueda', 'is:unread lista solo lo no leído', 'is:unread en el cuadro deja las conversaciones sin leer de la cuenta, las mismas que la BD, y limpiar devuelve la lista', async () => {
  const unread = sql("SELECT DISTINCT thread_id, subject FROM emails WHERE account_id = 'demo-acct-work' AND mailbox = 'inbox' AND is_read = 0 AND is_deleted = 0");
  if (!unread.length) return 'FAIL: la BD demo no tiene correo sin leer en la bandeja';
  await type('input[placeholder^="Search…"]', 'is:unread'); await enter(); await sleep(1500);
  const listed = await js(() => [...document.querySelectorAll('div[role="button"]')].filter((r) => r.querySelector('[data-testid="row-select"]')).map((r) => r.innerText.replace(/\n/g, ' ')));
  await click('form:has(input[placeholder^="Search…"]) button'); await sleep(1500);
  const after = await rows();
  const missing = unread.filter((u) => !listed.some((r) => r.includes(u.subject))).map((u) => u.subject);
  return ok(listed.length === unread.length && !missing.length && after > 5, `${listed.length} conversaciones sin leer, las de la BD; la lista vuelve a ${after} filas`,
    `${listed.length} filas para ${unread.length} hilos sin leer; faltan: ${missing.join(' // ')}; tras limpiar ${after} filas`);
});

// ---------- ⌘K: lugares además de correo ----------
const PALETTE = '//div[contains(@class, "fixed") and contains(@class, "inset-0")]//form//input';
const paletteRows = () => js(() => [...document.querySelectorAll('[data-testid="palette-row"]')].map((r) => ({ text: r.innerText.replace(/\n+/g, ' ').trim(), color: !!r.querySelector('[data-testid="palette-account-color"]') })));
const askPalette = async (q) => { if (!(await exists(PALETTE))) { await click('button*=Search emails'); await sleep(600); } await type(PALETTE, q); await sleep(700); return paletteRows(); };
const closePalette = async () => { await js(() => { const f = [...document.querySelectorAll('.fixed.inset-0 form')].find((x) => x.querySelector('input')); f?.querySelector('button[type="button"]')?.click(); }); await sleep(500); };
// After Enter: did the palette close by itself? A palette left open is closed here, and the step says so.
const paletteClosed = async () => { const closed = !(await exists(PALETTE)); if (!closed) await closePalette(); return closed; };
const workAccount = async () => { await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1500); };
const listQuery = () => js(() => document.querySelector('input[placeholder^="Search…"]')?.value ?? null);
const headerText = () => js(() => document.querySelector('h2')?.textContent.trim() || '');
await step('Búsqueda', '⌘K abre una vista', '«sen» en ⌘K pone Sent por encima de la fila «Search mail for», y Enter abre Sent sin escribir nada en el buscador', async () => {
  try {
  const found = await askPalette('sen');
  // Only the key: the palette runs the highlighted row itself, and a submitted form would search instead.
  await b.keys('Enter'); await sleep(1800);
  const h = await headerText(); const q = await listQuery(); const closed = await paletteClosed();
  return ok(closed && /^Sent/.test(found[0]?.text || '') && found.some((r) => /^Search mail for .sen.$/.test(r.text)) && /^Sent/.test(h) && !q, `${found.map((r) => r.text).join(' · ')}; Enter → «${h}»`, `filas=${JSON.stringify(found)}, cabecera «${h}», buscador «${q}», paleta cerrada=${closed}`);
  } finally { await closePalette(); await click('button=Inbox'); await sleep(1200); }
});
await step('Búsqueda', '⌘K cambia de cuenta', '«fast» pone primero la cuenta ulises@fastmail.com con su color, y Enter la deja como cuenta activa', async () => {
  const name = sql("SELECT name FROM accounts WHERE id = 'demo-acct-personal'")[0].name;
  try {
  const found = await askPalette('fast');
  await b.keys('Enter'); await sleep(1800);
  const h = await headerText(); const closed = await paletteClosed();
  return ok(closed && /ulises@fastmail\.com/.test(found[0]?.text || '') && found[0].color && h === `Inbox — ${name}`, `«${found[0]?.text}» con color; cabecera «${h}»`, `filas=${JSON.stringify(found)}, cabecera «${h}», paleta cerrada=${closed}`);
  } finally { await closePalette(); await workAccount(); }
});
await step('Búsqueda', '⌘K sigue buscando correo', 'un texto que no nombra ningún lugar deja solo la búsqueda, Enter la lleva al buscador de la lista; la sintaxis de búsqueda no ofrece ninguna fila y Enter la aplica igual', async () => {
  try {
  // Search syntax has no palette rows by design (`rankPalette`): an empty list alone proves nothing, so Enter must still run it.
  const syntax = await askPalette('-spam'); await enter(); await sleep(1800); const applied = await listQuery(); await closePalette();
  const found = await askPalette('Ollama');
  await b.keys('Enter'); await sleep(1800);
  const q = await listQuery(); const n = await rows(); const closed = await paletteClosed();
  const onlySearch = (list) => list.length === 1 && list.every((r) => /^Search mail for/.test(r.text));
  return ok(closed && onlySearch(found) && !syntax.length && applied === '-spam' && q === 'Ollama' && n === 1, `«${found[0]?.text}»; buscador «${q}», ${n} fila`, `Ollama=${JSON.stringify(found)}, -spam=${JSON.stringify(syntax)} aplicada como «${applied}», buscador «${q}», ${n} filas, paleta cerrada=${closed}`);
  } finally { await closePalette(); if (await listQuery()) { await click('form:has(input[placeholder^="Search…"]) button'); await sleep(1200); } }
});

// ---------- Categorías virtuales y chips de etiquetas ----------
const inboxTabs = () => js(() => [...document.querySelectorAll('[role="tablist"] [role="tab"]')].map((t) => ({ label: t.querySelectorAll('span')[1]?.textContent.trim() || t.innerText.trim(), badge: t.querySelector('[data-testid="category-tab-unread-badge"]')?.textContent ?? null, active: t.getAttribute('aria-selected') === 'true', disabled: t.disabled })));
const openInboxTab = async (label) => { const hit = await js((l) => { const t = [...document.querySelectorAll('[role="tablist"] [role="tab"]')].find((x) => [...x.querySelectorAll('span')].some((y) => y.textContent.trim() === l)); t?.click(); return !!t; }, label); await sleep(1500); return hit; };
const testClick = (id) => js((q) => { const x = document.querySelector(`[data-testid="${q}"]`); x?.click(); return !!x; }, id);
// Inbox threads of the work account with a tag on any live message outside Spam and Trash: the rule a category and a chip follow.
const taggedSubjects = (type, value) => sql(`SELECT DISTINCT e.subject FROM emails e WHERE e.account_id = 'demo-acct-work' AND e.mailbox = 'inbox' AND e.is_deleted = 0 AND e.thread_id IN (SELECT x.thread_id FROM emails x JOIN email_tags t ON t.email_id = x.id WHERE x.account_id = 'demo-acct-work' AND x.mailbox NOT IN ('spam', 'trash') AND x.is_deleted = 0 AND t.tag_type = ${ids([type])} AND lower(t.tag_value) = lower(${ids([value])}))`).map((r) => r.subject);
const VC_NAME = 'Verify complaints';
const storedCategories = () => JSON.parse(sql("SELECT value FROM user_preferences WHERE key = 'virtual_categories'")[0]?.value || '[]');
// Cancel only leaves the form, so a draft that failed to save takes a second press to close the manager.
const closeCategories = async () => { for (let i = 0; i < 3 && (await exists('[data-testid="modal-overlay"]')); i++) { await js(() => [...document.querySelectorAll('[data-testid="modal-overlay"] button')].find((x) => x.textContent.trim() === 'Close' || x.textContent.trim() === 'Cancel')?.click()); await sleep(600); } };
await step('Categorías virtuales', 'pestañas y contadores en IMAP', 'una cuenta IMAP muestra All, Primary y Newsletters (la que viene de serie), y el contador de All son las conversaciones sin leer de la BD', async () => {
  const tabs = await inboxTabs();
  const unread = sql("SELECT COUNT(DISTINCT e.thread_id) AS n FROM emails e WHERE e.account_id = 'demo-acct-work' AND e.mailbox = 'inbox' AND e.is_deleted = 0 AND EXISTS (SELECT 1 FROM emails u WHERE u.account_id = e.account_id AND u.thread_id = e.thread_id AND u.is_read = 0 AND u.is_deleted = 0) AND NOT EXISTS (SELECT 1 FROM thread_snoozes s WHERE s.account_id = e.account_id AND s.thread_id = e.thread_id AND s.woke_at IS NULL)")[0].n;
  return ok(tabs.map((t) => t.label).join() === 'All,Primary,Newsletters' && tabs[0].active && Number(tabs[0].badge || 0) === unread, `${tabs.map((t) => `${t.label}${t.badge ? ` (${t.badge})` : ''}`).join(', ')}; BD: ${unread} sin leer`, `pestañas=${JSON.stringify(tabs)}, BD=${unread} sin leer`);
});
await step('Categorías virtuales', '⌘K abre una categoría', '«news» en ⌘K pone Newsletters primero, y Enter deja activa su pestaña en la bandeja', async () => {
  try {
    const found = await askPalette('news'); await b.keys('Enter'); await sleep(1800);
    const closed = await paletteClosed(); const active = (await inboxTabs()).find((t) => t.active)?.label; const h = await headerText();
    return ok(closed && /^Newsletters/.test(found[0]?.text || '') && active === 'Newsletters' && /^Inbox/.test(h), `«${found[0].text}»; Enter → pestaña ${active}`, `filas=${JSON.stringify(found)}, pestaña activa=${active}, cabecera «${h}», paleta cerrada=${closed}`);
  } finally { await closePalette(); await openInboxTab('All'); }
});
await step('Categorías virtuales', 'categoría de una sola cuenta', 'con el tipo Company el campo sugiere las empresas del buzón; una categoría limitada a la cuenta de trabajo no sale en la otra, y en All accounts lista solo sus hilos bajo un aviso con el nombre de la cuenta', async () => {
  const NAME = 'Verify Lumen'; const want = taggedSubjects('company', 'lumenhealth'); if (!want.length) return 'FAIL: la BD demo no tiene hilos de lumenhealth';
  const account = sql("SELECT name FROM accounts WHERE id = 'demo-acct-work'")[0].name;
  try {
    await testClick('manage-virtual-categories-btn'); await sleep(900); await testClick('vc-new-btn'); await sleep(500);
    await type('[data-testid="vc-name-input"]', NAME);
    await testClick('vc-scope-selected-btn'); await sleep(400);
    for (const { id } of sql('SELECT id FROM accounts')) {
      const on = await js((q) => document.querySelector(`[data-testid="vc-account-checkbox-${q}"]`)?.checked, id);
      if (on !== (id === 'demo-acct-work')) await testClick(`vc-account-checkbox-${id}`);
    }
    await js(() => { const x = document.querySelector('select[data-testid="vc-tag-type-select"]'); Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(x, 'company'); x.dispatchEvent(new Event('change', { bubbles: true })); }); await sleep(400);
    await type('[data-testid="vc-tag-value-input"]', 'lumen'); await sleep(1500);
    const offered = await js(() => [...document.querySelectorAll('[data-testid^="vc-company-option-"]')].map((o) => o.textContent.trim()));
    await b.keys('Enter'); await sleep(400);
    await testClick('vc-save-btn'); await sleep(1200); await closeCategories();
    const saved = storedCategories().find((c) => c.name === NAME); if (!saved) return `FAIL: la categoría no se guardó; sugerencias: ${offered.join(', ')}`;
    await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@fastmail.com")]'); await sleep(1500);
    const elsewhere = (await inboxTabs()).some((t) => t.label === NAME);
    await click('button=All accounts'); await sleep(1500);
    if (!(await openInboxTab(NAME))) return 'FAIL: la categoría no aparece en All accounts';
    const banner = await js(() => document.querySelector('[data-testid="virtual-category-accounts-banner"]')?.innerText.replace(/\s+/g, ' ') || '');
    const listed = await listRowTexts(); const strange = listed.filter((r) => !want.some((x) => r.includes(x)));
    return ok(offered.includes('lumenhealth') && saved.accountIds.join() === 'demo-acct-work' && !elsewhere && banner.includes(account) && listed.length > 0 && !strange.length, `sugiere ${offered.join(', ')}; ausente en la otra cuenta; «${banner}» y ${listed.length} filas`,
      `sugerencias=${offered.join(', ')}, guardada=${JSON.stringify(saved)}, en la otra cuenta=${elsewhere}, aviso «${banner}», ${listed.length} filas, ajenas: ${strange.join(' // ').slice(0, 160)}`);
  } finally {
    await closeCategories(); await workAccount();
    const mine = storedCategories().find((c) => c.name === NAME);
    if (mine) { await testClick('manage-virtual-categories-btn'); await sleep(900); await testClick(`vc-delete-${mine.id}`); await sleep(1200); await closeCategories(); }
    await openInboxTab('All');
  }
});
await step('Categorías virtuales', 'crear una categoría', 'una categoría nueva con intent=complaint se guarda, lista solo los hilos de la BD con esa etiqueta, los saca de Primary y los deja en All', async () => {
  const want = taggedSubjects('intent', 'complaint'); if (!want.length) return 'FAIL: la BD demo no tiene hilos con intent=complaint';
  try {
  if (!(await testClick('manage-virtual-categories-btn'))) return 'FAIL: no hay botón para gestionar las categorías';
  await sleep(900); await testClick('vc-new-btn'); await sleep(500);
  await type('[data-testid="vc-name-input"]', VC_NAME); await type('[data-testid="vc-tag-value-input"]', 'complaint'); await sleep(300);
  await testClick('vc-add-tag-btn'); await sleep(300); await testClick('vc-save-btn'); await sleep(1200);
  const error = await js(() => document.querySelector('[data-testid="vc-error-banner"]')?.innerText || ''); await closeCategories();
  const saved = storedCategories().find((c) => c.name === VC_NAME);
  if (!saved) return `FAIL: la categoría no se guardó (${error || 'sin aviso'})`;
  if (!(await openInboxTab(VC_NAME))) return 'FAIL: la categoría no aparece como pestaña';
  const listed = await listRowTexts(); const strange = listed.filter((r) => !want.some((x) => r.includes(x)));
  await openInboxTab('Primary'); const primaryRows = await listRowTexts(); const primary = primaryRows.filter((r) => want.some((x) => r.includes(x)));
  const primaryOk = (await inboxTabs()).find((t) => t.label === 'Primary')?.active && primaryRows.some((r) => r.includes('Nadia Brunner'));
  await openInboxTab('All'); const all = (await listRowTexts()).filter((r) => want.some((x) => r.includes(x)));
  return ok(saved.hideFromPrimary === true && listed.length > 0 && listed.length <= want.length && !strange.length && primaryOk && !primary.length && all.length > 0, `${listed.length} filas en la pestaña, todas con la etiqueta; 0 en Primary, ${all.length} a la vista en All`,
    `guardada=${JSON.stringify(saved)}, ${listed.length} filas para ${want.length} asuntos, ajenas: ${strange.join(' // ').slice(0, 160)}, en Primary=${primary.length} de ${primaryRows.length} (activa y con Nadia Brunner: ${primaryOk}), en All=${all.length}`);
  } finally { await closeCategories(); await openInboxTab('All'); }
});
await step('Categorías virtuales', 'chips de etiquetas', 'el botón de filtro abre la barra de chips; marcar uno deja solo los hilos con esa etiqueta y ofrece «Save as tab», que abre el diálogo con ella puesta; Clear restaura la lista', async () => {
  try {
  const before = (await listRowTexts()).length; await testClick('inbox-tag-filter-toggle'); await sleep(900);
  const chip = await js(() => { const c = [...document.querySelectorAll('[data-testid^="tag-chip-"]')].find((x) => /^tag-chip-(topic|intent|company)-/.test(x.getAttribute('data-testid'))); if (!c) return null; const id = c.getAttribute('data-testid'); c.click(); return id; });
  if (!chip) return 'FAIL: la barra no ofrece ningún chip';
  await sleep(1500);
  const [, type_, value] = chip.match(/^tag-chip-([a-z]+)-(.+)$/); const want = taggedSubjects(type_, value);
  const listed = await listRowTexts(); const strange = listed.filter((r) => !want.some((x) => r.includes(x)));
  const pressed = await js((id) => document.querySelector(`[data-testid="${id}"]`)?.getAttribute('aria-pressed'), chip);
  await testClick('save-chips-as-tab-btn'); await sleep(900);
  const prefilled = await js(() => document.querySelector('[data-testid="vc-selected-tags"]')?.innerText.replace(/\s+/g, ' ') || ''); await closeCategories();
  await testClick('clear-tag-chips-btn'); await sleep(1500);
  // The open bar takes a row's height from the virtualized list: count again only once it is closed.
  await testClick('inbox-tag-filter-toggle'); await sleep(900); const after = (await listRowTexts()).length;
  return ok(pressed === 'true' && listed.length > 0 && !strange.length && prefilled.includes(value) && after === before, `${type_}=${value}: ${listed.length} filas, todas con la etiqueta; diálogo con «${prefilled}»; Clear → ${after} filas`,
    `${chip} pulsado=${pressed}, ${listed.length} filas, ajenas: ${strange.join(' // ').slice(0, 160)}, diálogo «${prefilled}», filas ${before} → ${after}`);
  } finally {
    await closeCategories(); await testClick('clear-tag-chips-btn'); await sleep(400);
    if (await existsAny('[data-testid^="tag-chip-"]')) await testClick('inbox-tag-filter-toggle');
  }
});
await step('Categorías virtuales', 'borrar la categoría', 'Delete en el gestor quita la categoría de la BD y su pestaña; Newsletters sigue', async () => {
  const mine = storedCategories().find((c) => c.name === VC_NAME); if (!mine) return 'SKIP: la categoría no llegó a crearse';
  await testClick('manage-virtual-categories-btn'); await sleep(900);
  await testClick(`vc-delete-${mine.id}`); await sleep(1200); await closeCategories(); await sleep(500);
  const names = storedCategories().map((c) => c.name); const tabs = (await inboxTabs()).map((t) => t.label);
  return ok(names.join() === 'Newsletters' && tabs.join() === 'All,Primary,Newsletters', `BD: ${names.join()}; pestañas ${tabs.join(', ')}`, `BD=${names.join()}, pestañas=${tabs.join()}`);
});

// ---------- Smart filters → cuadro de búsqueda (DECISIONS 2026-10-08) ----------
const searchValue = () => js(() => document.querySelector('input[placeholder^="Search…"]')?.value ?? null);
// First filter of a sidebar tag group (heading = the tag type), as { value, active }.
const firstSmartFilter = (group) => js((g) => {
  const h = [...document.querySelectorAll('nav h3')].find((x) => x.textContent.trim().toLowerCase() === g);
  const btn = h?.nextElementSibling?.querySelector('li > button');
  return btn ? { value: btn.querySelector('span.truncate')?.textContent.trim() || '', active: btn.className.includes('bg-primary-600') } : null;
}, group);
const smartFilterButton = (group, rightClick) => js((g, r) => {
  const h = [...document.querySelectorAll('nav h3')].find((x) => x.textContent.trim().toLowerCase() === g);
  const btn = h?.nextElementSibling?.querySelector('li > button');
  if (!btn) return false;
  if (r) btn.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 40, clientY: 40 }));
  else btn.click();
  return true;
}, group, rightClick);
const ensureTopicFilters = async () => {
  if (await firstSmartFilter('topic')) return true;
  await js(() => document.querySelector('button[title="Recalculate filters"]')?.click()); await sleep(4000);
  return Boolean(await firstSmartFilter('topic'));
};
await step('Búsqueda', 'smart filter escribe su consulta', 'un clic en un smart filter de topic pone tag:topic=<valor> en el cuadro, lo resalta y lista filas; un segundo clic vacía el cuadro', async () => {
  if (!(await ensureTopicFilters())) return 'FAIL: la barra lateral no muestra smart filters de topic (¿BD demo sin etiquetas?)';
  const { value } = await firstSmartFilter('topic');
  await smartFilterButton('topic', false); await sleep(1500);
  const q = await searchValue(); const active = (await firstSmartFilter('topic'))?.active; const r = await rows();
  await smartFilterButton('topic', false); await sleep(1500);
  const cleared = await searchValue(); const back = await rows();
  return ok(q === `tag:topic=${value}` && active && r > 0 && cleared === '' && back > 5,
    `«${q}», resaltado, ${r} filas; segundo clic: cuadro vacío, ${back} filas`,
    `cuadro «${q}» (esperado tag:topic=${value}), resaltado=${active}, ${r} filas; tras el segundo clic «${cleared}», ${back} filas`);
});
await step('Búsqueda', 'botón derecho añade el filtro a la búsqueda', 'con «invoice» en el cuadro, botón derecho → Add to search deja «invoice tag:topic=<valor>» y no resalta el filtro (la consulta ya no es solo él)', async () => {
  if (!(await ensureTopicFilters())) return 'FAIL: la barra lateral no muestra smart filters de topic';
  const { value } = await firstSmartFilter('topic');
  await type('input[placeholder^="Search…"]', 'invoice'); await enter(); await sleep(1500);
  await smartFilterButton('topic', true); await sleep(500);
  const added = await js(() => { const x = [...document.querySelectorAll('[role="menuitem"]')].find((y) => y.textContent.trim() === 'Add to search'); if (!x) return false; x.click(); return true; });
  await sleep(1500);
  const q = await searchValue(); const active = (await firstSmartFilter('topic'))?.active;
  await click('form:has(input[placeholder^="Search…"]) button'); await sleep(1200);
  return ok(added && q === `invoice tag:topic=${value}` && !active,
    `«${q}», filtro sin resaltar`,
    `menú=${added}, cuadro «${q}» (esperado «invoice tag:topic=${value}»), resaltado=${active}`);
});

// ---------- Correo de verificación (scripts/generate_demo_db.py, insert_verification_fixtures) ----------
const SEARCH = 'input[placeholder^="Search…"]';
const clearSearch = async () => { await click('form:has(input[placeholder^="Search…"]) button'); await sleep(1200); };
await step('Búsqueda', 'correo en la papelera fuera de los resultados', 'buscar «Larkspur renewal» lista solo la corrección: el presupuesto que se envió a la papelera no aparece', async () => {
  // «renewal» leaves out the long-PDF contract, also from Larkspur.
  await type(SEARCH, 'Larkspur renewal'); await enter(); await sleep(1500);
  const found = await js(() => [...document.querySelectorAll('div[role="button"]')].map((r) => r.innerText.replace(/\n/g, ' | ').slice(0, 90)));
  return ok(found.length === 1 && /Corrected Larkspur Freight renewal quote/.test(found[0]), `1 fila: ${found[0]}`, `${found.length} filas: ${found.join(' // ') || 'ninguna (¿BD demo sin las fixtures de verificación?)'}`);
});
await step('Adjuntos', 'tipo peligroso pide confirmación', 'abrir un acceso directo (.webloc) guardado pide confirmación con su nombre y su tipo, y Cancel cierra sin abrir nada', async () => {
  await click('//div[@role="button"][contains(., "Corrected Larkspur Freight renewal quote")]'); await sleep(1500);
  const chip = 'button[title^="larkspur-client-portal.webloc"]';
  if (!(await exists(chip))) return 'FAIL: el correo no muestra el adjunto larkspur-client-portal.webloc';
  await click(chip); await sleep(1200);
  const text = await js(() => { const c = document.querySelector('[data-testid="cancel-open-attachment"]'); return c ? (c.closest('.fixed') || c.parentElement.parentElement).innerText : null; });
  if (text === null) return 'FAIL: no aparece el diálogo de confirmación';
  const named = text.includes('larkspur-client-portal.webloc') && /shortcut/i.test(text) && await exists('[data-testid="confirm-open-attachment"]');
  // Never "Open anyway": that hands the file to the OS.
  await click('[data-testid="cancel-open-attachment"]'); await sleep(800);
  const closed = !(await exists('[data-testid="cancel-open-attachment"]'));
  const opened = /Opening attachment 'larkspur-client-portal/.test(await bodyText());
  return ok(named && closed && !opened, 'diálogo con nombre y tipo; Cancel lo cierra', `nombre y tipo=${named}, cerrado=${closed}, abierto=${opened}; texto: ${text.replace(/\n/g, ' ').slice(0, 160)}`);
});
await step('Adjuntos', 'página web como el cuerpo de un correo', 'un adjunto HTML se abre dentro de la app como un correo: marco aislado, su imagen remota sin dirección y el aviso «Show images», sin diálogo ni aplicación externa', async () => {
  const chip = 'button[title^="larkspur-renewal-terms.html"]';
  if (!(await exists(chip))) return 'FAIL: el correo no muestra el adjunto larkspur-renewal-terms.html';
  await click(chip); await sleep(1500);
  const r = await js(() => {
    const frame = document.querySelector('iframe[title="Email content"]'); const doc = frame?.getAttribute('srcdoc') || '';
    return { sandbox: frame?.getAttribute('sandbox'), terms: doc.includes('renewal terms'), img: (doc.match(/<img[^>]*>/) || [''])[0], banner: /Remote images were blocked/.test(document.body.innerText),
      show: [...document.querySelectorAll('button')].some((x) => x.textContent.trim() === 'Show images' && x.offsetParent) };
  });
  const dialog = await exists('[data-testid="cancel-open-attachment"]');
  // Never "Show images": that would ask the sender's server for the picture.
  await js(() => document.querySelector('button[title="Close"]')?.click()); await sleep(800);
  return ok(r.sandbox === 'allow-scripts' && r.terms && r.img !== '' && !/\ssrc=/.test(r.img) && r.banner && r.show && !dialog, JSON.stringify(r), `${JSON.stringify(r)}, diálogo=${dialog}`);
});
const LARKSPUR = 'Corrected Larkspur Freight renewal quote';
const larkspurState = () => sql(`SELECT mailbox, MAX(is_starred) AS starred FROM emails WHERE subject = '${LARKSPUR}' GROUP BY mailbox`);
await step('Atajos', 'la ayuda emergente nombra la tecla', 'los botones de la conversación abierta muestran su atajo: «Archive (E)», «Delete thread (#)», «Reply (R)»', async () => {
  if (!(await exists(`//div[@role="button"][contains(., "${LARKSPUR}")]`))) return 'FAIL: la búsqueda «Larkspur» ya no lista la corrección';
  await click(`//div[@role="button"][contains(., "${LARKSPUR}")]`); await sleep(1500);
  const titles = await js(() => [...document.querySelectorAll('header button')].map((x) => x.title).filter(Boolean));
  const want = ['Archive (E)', 'Delete thread (#)', 'Reply (R)'].filter((x) => !titles.includes(x));
  return ok(!want.length, titles.filter((x) => /\(.+\)$/.test(x)).join(', '), `faltan: ${want.join(', ')}; títulos: ${titles.join(', ')}`);
});
await step('Atajos', 'nada actúa tras el visor de imágenes', 'con la imagen adjunta abierta en el visor, «#», «e», «s» y «j» no tocan la conversación de detrás; Escape cierra el visor', async () => {
  const chip = 'button[title^="larkspur-dock-photo.png"]';
  if (!(await exists(chip))) return 'FAIL: el correo no muestra la imagen larkspur-dock-photo.png (¿BD demo anterior al fixture? make demo-db)';
  const before = JSON.stringify(larkspurState()); const h0 = await h1Text();
  await click(chip); await sleep(1200);
  const open = await exists('img[alt="larkspur-dock-photo.png"]'); if (!open) return 'FAIL: no se abrió el visor de imágenes';
  await blur(); for (const k of ['#', 'e', 's', 'j']) { await b.keys(k); await sleep(300); } await sleep(1000);
  const after = JSON.stringify(larkspurState()); const t = await toastText(); const stillOpen = await exists('img[alt="larkspur-dock-photo.png"]');
  await b.keys('Escape'); await sleep(600); const closed = !(await exists('img[alt="larkspur-dock-photo.png"]'));
  return ok(stillOpen && after === before && !/Deleted|Archived|Snoozed/.test(t) && (await h1Text()) === h0 && closed,
    `visor abierto; BD ${after}; sin aviso; Escape lo cierra`, `visor=${stillOpen}, BD ${before} → ${after}, aviso «${t}», cerrado=${closed}`);
});
await step('Atajos', 'nada actúa tras Ajustes', 'con Ajustes abierto sobre la conversación, «#», «e» y «s» no la tocan', async () => {
  const before = JSON.stringify(larkspurState()); const h0 = await h1Text();
  await click('aria/Application settings'); await sleep(1200);
  await blur(); for (const k of ['#', 'e', 's']) { await b.keys(k); await sleep(300); } await sleep(1000);
  const after = JSON.stringify(larkspurState()); const t = await toastText();
  await closeSettings();
  const h1 = await h1Text();
  if (await exists('button=Back')) { await click('button=Back'); await sleep(800); }
  return ok(after === before && !/Deleted|Archived|Snoozed/.test(t) && h1 === h0, `BD ${after}; sin aviso; la conversación sigue abierta`, `BD ${before} → ${after}, aviso «${t}», H1 «${h0}» → «${h1}»`);
});
await step('Inbox', 'imágenes remotas bloqueadas', 'un correo con una imagen remota muestra el aviso y «Show images», y el cuerpo se pinta sin la URL de la imagen', async () => {
  await type(SEARCH, 'Harborlight'); await enter(); await sleep(1500);
  if (!(await exists('//div[@role="button"][contains(., "Harborlight Weekly")]'))) { await clearSearch(); return 'FAIL: no hay correo de Harborlight Weekly (¿BD demo sin las fixtures de verificación?)'; }
  await click('//div[@role="button"][contains(., "Harborlight Weekly")]'); await sleep(1500);
  const r = await js(() => {
    const doc = document.querySelector('iframe[title="Email content"]')?.getAttribute('srcdoc') || '';
    return { banner: /Remote images were blocked/.test(document.body.innerText), show: [...document.querySelectorAll('button')].some((x) => x.textContent.trim() === 'Show images'),
      img: (doc.match(/<img[^>]*>/) || [''])[0], imgSrc: (doc.match(/img-src[^";]*/) || [''])[0] };
  });
  // Never "Show images": that would ask the sender's server for the picture.
  await click('button=Back'); await sleep(800); await clearSearch();
  return ok(r.banner && r.show && r.img !== '' && !/\ssrc=/.test(r.img) && !/https?:/.test(r.imgSrc), JSON.stringify(r), JSON.stringify(r));
});
await step('Junk', 'chip en la bandeja', 'el aviso que el usuario marcó como no deseado lleva su chip «phishing» en la fila; el aviso legítimo del mismo proveedor no', async () => {
  await type(SEARCH, 'Tessellate'); await enter(); await sleep(1500);
  const found = await js(() => [...document.querySelectorAll('div[role="button"]')].map((r) => ({ subject: r.innerText.replace(/\n/g, ' | ').slice(0, 200), chip: r.querySelector('span[title^="junk:"]')?.title || null })));
  await clearSearch();
  const marked = found.find((r) => /payment failed, plan suspended/.test(r.subject)), genuine = found.find((r) => /plan renews in March/.test(r.subject));
  return ok(!!marked && !!genuine && marked.chip === 'junk: phishing' && genuine.chip === null, `marcado: ${marked?.chip}; legítimo: sin chip`, JSON.stringify(found));
});

// ---------- Remitentes: darse de baja y bloquear (boletín de la BD demo con List-Unsubscribe) ----------
const HARBOR = 'news@harborlight-weekly.example';
const dialogWith = (re) => js((r) => { const d = [...document.querySelectorAll('[role="dialog"], .fixed')].find((x) => new RegExp(r).test(x.innerText.trim())); return d ? d.innerText : null; }, re);
const dialogButton = (re, label) => js((r, l) => { const d = [...document.querySelectorAll('[role="dialog"], .fixed')].find((x) => new RegExp(r).test(x.innerText.trim())); const x = d && [...d.querySelectorAll('button')].filter((y) => y.textContent.trim() === l).pop(); if (!x) return false; x.click(); return true; }, re, label);
await step('Remitentes', 'Unsubscribe: diálogo y Cancel', 'el boletín con List-Unsubscribe-Post ofrece Unsubscribe; el diálogo explica la petición de un clic a harborlight-weekly.example y Cancel lo cierra sin pedir nada', async () => {
  await type(SEARCH, 'Harborlight'); await enter(); await sleep(1500);
  if (!(await exists('//div[@role="button"][contains(., "Harborlight Weekly")]'))) { await clearSearch(); return 'FAIL: no hay correo de Harborlight Weekly (¿BD demo sin las fixtures de verificación?)'; }
  await click('//div[@role="button"][contains(., "Harborlight Weekly")]'); await sleep(1500);
  if (!(await exists('[data-testid="unsubscribe-button"]'))) { await click('button=Back'); await clearSearch(); return 'FAIL: el correo no ofrece Unsubscribe (¿sin cabeceras List-Unsubscribe en email_headers?)'; }
  await click('[data-testid="unsubscribe-button"]'); await sleep(1000);
  const text = await dialogWith('^Unsubscribe from');
  // Never "Unsubscribe": that would POST to the sender's host.
  await dialogButton('^Unsubscribe from', 'Cancel'); await sleep(800);
  const closed = !(await exists('[data-testid="unsubscribe-confirm"]'));
  const stored = sql('SELECT COUNT(*) AS n FROM sender_unsubscribes')[0]?.n;
  return ok(!!text && /harborlight-weekly\.example/.test(text) && /request/.test(text) && closed && stored === 0, 'diálogo de un clic con el host del remitente; Cancel lo cierra; sender_unsubscribes vacío', `diálogo=${text?.replace(/\n/g, ' ').slice(0, 160)}, cerrado=${closed}, filas=${stored}`);
});
await step('Remitentes', 'bloquear remitente', 'Block sender en el menú ⋮ pide confirmación; al confirmar se guarda el bloqueo y, sin credenciales, el aviso dice que el correo existente no se pudo mover (se queda en la bandeja marcado como no deseado aquí)', async () => {
  await closeToasts(); await click('button=Back'); await sleep(1000);
  if (!(await rowMenu('Harborlight Weekly'))) return 'FAIL: la fila del boletín no tiene menú ⋮';
  await sleep(700);
  if (!(await exists('[data-testid="menu-block-sender"]'))) { await b.keys('Escape'); return 'FAIL: el menú ⋮ no ofrece Block sender'; }
  await click('[data-testid="menu-block-sender"]'); await sleep(1000);
  const text = await dialogWith(`^Block ${HARBOR}`);
  if (!text) return 'FAIL: no aparece el diálogo «Block …?»';
  await click('[data-testid="sender-block-confirm"]');
  const t = await waitToast(/Blocked news@harborlight-weekly\.example/, 10000);
  const blocked = sql(`SELECT COUNT(*) AS n FROM blocked_senders WHERE account_id = 'demo-acct-work' AND address = '${HARBOR}'`)[0]?.n;
  const mail = sql(`SELECT e.mailbox, j.user_override FROM emails e LEFT JOIN email_junk j ON j.email_id = e.id WHERE e.sender_email = '${HARBOR}'`);
  await closeToasts();
  return ok(blocked === 1 && /could not be moved: 1/.test(t || '') && mail.length === 1 && mail[0].mailbox === 'inbox' && mail[0].user_override === 'junk',
    `aviso «${t}»; blocked_senders 1; el correo sigue en inbox marcado junk`, `aviso «${t}», bloqueos=${blocked}, correo=${JSON.stringify(mail)}`);
});
await step('Remitentes', 'aviso de remitente bloqueado en el hilo', 'abrir un correo del remitente bloqueado muestra el aviso con Unblock', async () => {
  await click('//div[@role="button"][contains(., "Harborlight Weekly")]'); await sleep(1500);
  const banner = await js(() => document.querySelector('[data-testid="blocked-sender-banner"]')?.innerText.replace(/\n/g, ' ') || null);
  await click('button=Back'); await sleep(800); await clearSearch();
  return ok(!!banner && /Unblock/.test(banner), banner, 'no aparece el aviso de remitente bloqueado');
});
await step('Remitentes', 'Ajustes → Junk: lista y desbloqueo', 'Blocked senders lista el remitente; Unblock (con «devolver su correo») lo quita de la lista y de la BD y olvida la marca de no deseado que dejó el bloqueo', async () => {
  await click('aria/Application settings'); await sleep(1200);
  await js(() => [...document.querySelectorAll('button')].filter((x) => x.textContent.includes('Junk')).pop()?.click()); await sleep(1200);
  const list = await js(() => document.querySelector('[data-testid="blocked-senders"]')?.innerText || '');
  if (!list.includes(HARBOR)) { await closeSettings(); return `FAIL: Blocked senders no lista ${HARBOR}: ${list.replace(/\n/g, ' ').slice(0, 120)}`; }
  await js(() => [...document.querySelectorAll('[data-testid="blocked-senders"] button')].find((x) => x.textContent.trim() === 'Unblock')?.click()); await sleep(1000);
  if (!(await dialogButton(`^Unblock ${HARBOR}`, 'Unblock'))) { await closeSettings(); return 'FAIL: no aparece el diálogo «Unblock …?»'; }
  const t = await waitToast(/Unblocked/, 10000); await sleep(600);
  const after = await js(() => document.querySelector('[data-testid="blocked-senders"]')?.innerText || '');
  const blocked = sql(`SELECT COUNT(*) AS n FROM blocked_senders WHERE address = '${HARBOR}'`)[0]?.n;
  const mark = sql(`SELECT j.user_override FROM emails e LEFT JOIN email_junk j ON j.email_id = e.id WHERE e.sender_email = '${HARBOR}'`)[0]?.user_override ?? null;
  await closeToasts(); await closeSettings();
  return ok(!!t && !after.includes(HARBOR) && blocked === 0 && mark === null, `aviso «${t}»; lista vacía; BD sin bloqueo ni marca junk`, `aviso «${t}», en lista=${after.includes(HARBOR)}, bloqueos=${blocked}, marca=${mark}`);
});

// ---------- Cuentas ----------
await step('Cuentas', 'cambiar a fastmail', 'la lista cambia a la cuenta personal', async () => {
  await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@fastmail.com")]'); await sleep(1500);
  const h2 = await js(() => document.querySelector('h2')?.textContent.trim());
  return ok(/Inbox/.test(h2 || ''), `${h2}, ${await rows()} filas`, `cabecera: ${h2}`);
});
await step('Cuentas', 'All accounts', 'la vista unificada mezcla en una lista hilos de más de una cuenta', async () => {
  // The list is virtualized: how many rows fit says nothing, whose they are does.
  await click('button=All accounts'); await sleep(1500); const listed = await listRowTexts();
  const inboxes = sql("SELECT DISTINCT account_id AS a, subject AS s FROM emails WHERE mailbox = 'inbox' AND is_deleted = 0");
  const only = (acct) => { const other = new Set(inboxes.filter((x) => x.a !== acct).map((x) => x.s)); return inboxes.filter((x) => x.a === acct && !other.has(x.s)).map((x) => x.s); };
  const seen = [...new Set(inboxes.map((x) => x.a))].filter((acct) => only(acct).some((s) => listed.some((r) => r.includes(s))));
  return ok(seen.length > 1, `${listed.length} filas a la vista, de ${seen.join(' y ')}`, `${listed.length} filas, solo de: ${seen.join(', ') || 'ninguna cuenta'}`);
});
await step('Cuentas', 'volver a la cuenta de trabajo', 'la cuenta demo-acct-work vuelve a estar seleccionada', async () => { await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1200); return `${await rows()} filas`; });
await step('Cuentas', 'estrella en GitHub', 'el botón de estrella junto a Feedback abre un diálogo de confirmación; Cancel lo cierra sin abrir el navegador', async () => {
  await click('aria/Star on GitHub'); await sleep(600);
  const dialog = await js(() => document.querySelector('[role="dialog"]')?.innerText || '');
  if (!/Support EmailOps with a star on GitHub/.test(dialog)) return `FAIL: diálogo: ${dialog.slice(0, 80)}`;
  if (!/github\.com\/emailops\/emailops/.test(dialog)) return `FAIL: el diálogo no nombra el repositorio`;
  await click('button=Cancel'); await sleep(400);
  return ok(!(await exists('[role="dialog"]')), 'diálogo con el repositorio, cerrado con Cancel', 'el diálogo sigue abierto tras Cancel');
});
await step('Cuentas', 'donar', 'el botón de donar junto a la estrella abre un diálogo con GitHub Sponsors y Mollie; Cancel lo cierra sin abrir el navegador; la etiqueta Feedback de la misma fila no se corta', async () => {
  const label = await js(() => { const t = document.querySelector('[aria-label="Donate"]')?.parentElement.querySelector('.truncate'); return t ? { text: t.textContent, fits: t.scrollWidth <= t.clientWidth } : null; });
  if (!label?.fits) return `FAIL: la etiqueta de la fila del botón de donar se corta: ${JSON.stringify(label)}`;
  await click('aria/Donate'); await sleep(600);
  const dialog = await js(() => document.querySelector('[role="dialog"]')?.innerText || '');
  if (!/Support EmailOps development/.test(dialog)) return `FAIL: diálogo: ${dialog.slice(0, 80)}`;
  if (!/GitHub Sponsors/.test(dialog) || !/Mollie/.test(dialog)) return `FAIL: el diálogo no ofrece GitHub Sponsors y Mollie`;
  await click('button=Cancel'); await sleep(400);
  return ok(!(await exists('[role="dialog"]')), 'diálogo con GitHub Sponsors y Mollie, cerrado con Cancel', 'el diálogo sigue abierto tras Cancel');
});

await step('Atajos', 'Modal retiene el foco y Escape lo cierra', 'al abrir un diálogo el foco entra en él, Tab desde el último control vuelve al primero, Escape lo cierra y el foco vuelve al botón que lo abrió', async () => {
  await js(() => document.querySelector('[aria-label="Star on GitHub"]').focus());
  await click('aria/Star on GitHub'); await sleep(700);
  const inside = () => js(() => !!document.activeElement?.closest('[data-testid="modal-overlay"]'));
  const moved = await inside();
  const wrapped = await js(() => { const all = [...document.querySelectorAll('[data-testid="modal-overlay"] button')]; all[all.length - 1].focus(); return all.length; });
  await b.keys('Tab'); await sleep(250);
  const first = await js(() => document.activeElement === document.querySelector('[data-testid="modal-overlay"] button'));
  await b.keys('Escape'); await sleep(600);
  const closed = !(await exists('[data-testid="modal-overlay"]'));
  const back = await js(() => document.activeElement?.getAttribute('aria-label'));
  if (!closed) await js(() => [...document.querySelectorAll('[data-testid="modal-overlay"] button')].find((x) => x.textContent.trim() === 'Cancel')?.click());
  return ok(moved && wrapped > 1 && first && closed && back === 'Star on GitHub', `foco dentro; Tab vuelve al primero de ${wrapped}; Escape cierra; foco en «${back}»`, `foco dentro=${moved}, Tab al primero=${first}, cerrado=${closed}, foco en «${back}»`);
});

// ---------- Otras vistas ----------
if (!(await exists('button=Spam'))) { await click('button=Other Views'); await sleep(800); }
const optional = {};
for (const view of ['Tag Board', 'Attachments', 'Drafts', 'Scheduled', 'Sent', 'Starred', 'Snoozed', 'Calendar', 'Spam', 'Deleted', 'Contacts', 'Dashboard', 'Tasks', 'Lenses', 'Memory']) {
  await step('Vistas', view, `la vista ${view} abre sin errores y con contenido`, async () => {
    const sel = `button*=${view}`;
    if (!(await exists(sel))) return optional[view] ? `SKIP: ${optional[view]}` : `FAIL: no hay entrada "${view}" en la barra lateral`;
    await click(sel); await sleep(1800);
    if (view === 'Calendar') {
      // La entrada abre la agenda en el dock derecho; la cuadrícula completa
      // está en el botón de expandir de su cabecera.
      if (!(await exists('[data-testid="calendar-panel"]'))) return 'FAIL: el panel de calendario no se abre';
      await click('button[aria-label="Open full calendar"]'); await sleep(1800);
    }
    const t = (await js(() => (document.querySelector('main') || document.body).innerText)).replace(/\s+/g, ' ').trim();
    const h2 = await js(() => document.querySelector('h2')?.textContent.trim() || '');
    if (['Sent', 'Spam', 'Deleted', 'Drafts', 'Attachments'].includes(view) && h2 && !new RegExp(view, 'i').test(h2) && /Inbox/.test(h2)) return `FAIL: la cabecera dice "${h2}" en la vista ${view}`;
    return ok(t.length > 20, t.slice(0, 120), `vista casi vacía: "${t.slice(0, 60)}"`);
  });
}

// ---------- Lenses: gráfico y correo junto a la tabla ----------
// The fixture Lens "Renewal quotes" has one live row (the 4200 EUR correction); the trashed quote's row stays out.
const LENS = 'Renewal quotes';
const lensChart = () => { const v = sql(`SELECT chart_json AS c FROM lenses WHERE name = '${LENS}'`)[0]?.c; return v ? JSON.parse(v) : null; };
const pressButton = (label, scope = 'body') => js((l, q) => { const x = [...(document.querySelector(q)?.querySelectorAll('button') ?? [])].find((y) => y.textContent.trim() === l && y.offsetParent); x?.click(); return !!x; }, label, scope);
const setSelect = (label, value) => js((l, v) => { const x = document.querySelector(`select[aria-label="${l}"]`); if (!x || ![...x.options].some((o) => o.value === v)) return false; Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value').set.call(x, v); x.dispatchEvent(new Event('change', { bubbles: true })); return true; }, label, value);
await step('Lenses', 'gráfico de una lens', 'Chart dibuja sobre la tabla las filas por mes; al medir la suma de Quote (EUR) la barra vale lo que la BD, y el gráfico se guarda con la lens; Remove chart lo quita', async () => {
  await click('button*=Lenses'); await sleep(1500);
  const openLens = await js((n) => { const x = [...document.querySelectorAll('main button, main [role="button"], aside button, nav button')].find((y) => y.textContent.includes(n)); x?.click(); return !!x; }, LENS);
  if (!openLens) return `FAIL: la vista Lenses no lista «${LENS}»`;
  try {
  await sleep(1500); await testClick('lens-chart-button'); await sleep(1500);
  const panel = () => js(() => { const p = document.querySelector('[data-testid="lens-chart-panel"]'); return p ? { text: p.innerText.replace(/\s+/g, ' '), bars: p.querySelectorAll('[data-testid="lens-chart-bar-fill"]').length } : null; });
  const count = await panel();
  if (!(await exists('select[aria-label="Measure"]'))) await pressButton('Edit', '[data-testid="lens-chart-panel"]');
  await sleep(600); const summed = await setSelect('Measure', 'sum:quote_eur'); await sleep(1500);
  const sum = await panel(); const saved = lensChart();
  await pressButton('Remove chart', '[data-testid="lens-chart-panel"]'); await sleep(1200);
  const left = await exists('[data-testid="lens-chart-panel"]'); const dropped = lensChart() === null;
  return ok(/Rows per month/.test(count?.text || '') && /Total: 1\b/.test(count.text) && count.bars === 1 && summed && /Total: 4[.,\s]?200\b/.test(sum?.text || '') && saved?.aggregate === 'sum' && !left && dropped, `«${count?.text.slice(0, 60)}» → «${sum?.text.slice(0, 80)}»; guardado y quitado`,
    `recuento=${JSON.stringify(count)}, suma elegida=${summed}, suma=${JSON.stringify(sum)}, BD=${JSON.stringify(saved)}, sigue=${left}, quitado de la BD=${dropped}`);
  } finally { if (await exists('[data-testid="lens-chart-panel"]')) { await pressButton('Remove chart', '[data-testid="lens-chart-panel"]'); await sleep(1200); } sql(`UPDATE lenses SET chart_json = NULL WHERE name = '${LENS}'`); }
});
await step('Lenses', 'abrir el correo de una fila', 'clic en el asunto de una fila abre el correo junto a la tabla, que sigue a la vista con la fila marcada; «Open in the inbox» lo pasa a la bandeja', async () => {
  const hit = await js(() => { const x = document.querySelector('table button[title]:has(.truncate)'); x?.click(); return x?.innerText.split('\n')[0] ?? null; });
  if (!hit) return 'FAIL: la tabla no tiene filas que abrir';
  await sleep(1800);
  const r = await js(() => ({ h1: document.querySelector('header h1')?.textContent.trim() || '', table: !!document.querySelector('table')?.offsetParent, selected: document.querySelectorAll('table tr[aria-selected="true"]').length }));
  const moved = await js(() => { const x = document.querySelector('button[title="Open in the inbox"]'); x?.click(); return !!x; }); await sleep(1800);
  const inbox = await js(() => ({ h1: document.querySelector('header h1')?.textContent.trim() || '', table: !!document.querySelector('table th')?.offsetParent }));
  // Back from the thread must land on the inbox list, not on the Lens.
  // With the display asleep the window paints no frames, and the list learns it is visible again up to a few seconds late.
  await leaveThread(); await b.waitUntil(async () => (await listRowTexts()).length > 0, { timeout: 8000 }).catch(() => {});
  const list = { h2: await headerText(), rows: (await listRowTexts()).length };
  return ok(r.h1 === hit && r.table && r.selected === 1 && moved && inbox.h1 === hit && !inbox.table && /^Inbox/.test(list.h2) && list.rows > 0, `«${hit}» junto a la tabla y después en la bandeja`, `fila «${hit}», al lado=${JSON.stringify(r)}, botón=${moved}, en la bandeja=${JSON.stringify(inbox)}, al volver=${JSON.stringify(list)}`);
});

// ---------- Attachments con All accounts ----------
await step('Adjuntos', 'todas las cuentas', 'con All accounts la lista reúne los adjuntos de las dos cuentas, cada fila con su cuenta; Select all con el chip invoice marca todos los de la BD; View Email abre el correo de la otra cuenta sin salir de All accounts', async () => {
  const total = sql("SELECT COUNT(*) AS n FROM attachments a, json_each(a.tags_json) t WHERE t.value = 'invoice'")[0].n;
  const mine = sql("SELECT filename, subject FROM attachments WHERE account_id = 'demo-acct-personal' ORDER BY email_timestamp DESC LIMIT 1")[0];
  try {
    await click('button=All accounts'); await sleep(1500); await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "Attachments")]'); await sleep(1800);
    await pressButton('invoice', 'main'); await sleep(1200);
    const chips = await js(() => [...new Set([...document.querySelectorAll('[data-testid="attachment-account-chip"]')].map((c) => c.textContent.trim()))]);
    await js(() => [...document.querySelectorAll('label')].find((l) => /^Select all$/.test(l.textContent.trim()))?.querySelector('input').click()); await sleep(1000);
    const picked = await js(() => [...document.querySelectorAll('label')].map((l) => l.textContent.trim()).find((x) => /^\d+ selected$/.test(x)) || '');
    await js((f) => [...document.querySelectorAll('main span.truncate')].find((x) => x.textContent.trim() === f)?.click(), mine.filename); await sleep(1500);
    const pressed = await pressButton('View Email'); await sleep(1800);
    const h1 = await js(() => document.querySelector('header h1')?.textContent.trim() || ''); await leaveThread(); const h2 = await headerText();
    return ok(chips.length === 2 && picked === `${total} selected` && pressed && h1 === mine.subject && /All accounts/.test(h2), `cuentas: ${chips.join(', ')}; ${picked}; «${h1}» y después «${h2}»`, `cuentas=${chips.join(', ')}, marcados «${picked}» de ${total}, View Email=${pressed}, correo «${h1}» (esperado «${mine.subject}»), cabecera «${h2}»`);
  } finally { await leaveThread(); await workAccount(); await click('button=Inbox'); await sleep(1200); }
});

// ---------- Contacts detail & Dashboard panels (PERF-02, PERF-04, FE-05) ----------
await step('Contactos', 'contact detail opens with counts', 'clicking a contact row opens the detail panel with Received, Sent, Total, and Compose email without errors', async () => {
  await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "Contacts")]'); await sleep(1500);
  const firstRow = await js(() => {
    const r = document.querySelector('[data-testid="contact-row"]');
    if (!r) return null;
    r.click();
    return r.innerText.replace(/\s+/g, ' ').trim();
  });
  if (!firstRow) return 'FAIL: no contact rows rendered in Contacts view';
  await sleep(1200);
  const detail = await js(() => {
    const btn = document.querySelector('button[aria-label="Close contact detail"], button[aria-label*="Close"]');
    const panel = btn?.closest('div.w-96') || document.querySelector('main');
    return panel ? panel.innerText.replace(/\s+/g, ' ').trim() : '';
  });
  const hasStats = /Received/i.test(detail) && /Sent/i.test(detail) && /Total/i.test(detail) && /Compose email/i.test(detail);
  await js(() => document.querySelector('div.w-96 button')?.click()); await sleep(400);
  return ok(hasStats, `opened detail for "${firstRow.slice(0, 60)}"`, `missing expected detail fields in "${detail.slice(0, 160)}"`);
});

await step('Dashboard', 'localized subtitle and panels load cleanly', 'Dashboard renders localized polling subtitle, queues, disk usage, and demo accounts without load errors', async () => {
  await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "Dashboard")]'); await sleep(1800);
  const text = (await js(() => (document.querySelector('main') || document.body).innerText)).replace(/\s+/g, ' ').trim();
  const hasSubtitle = /Polls every \d+s\./.test(text);
  const hasSections = /Background queues/i.test(text) && /Disk usage/i.test(text) && /Accounts/i.test(text);
  const hasAccount = /ulises@emailopslabs\.dev/.test(text);
  const hasError = /Failed to load dashboard/i.test(text);
  return ok(hasSubtitle && hasSections && hasAccount && !hasError, 'subtitle, queues, storage, and accounts rendered cleanly', `subtitle=${hasSubtitle}, sections=${hasSections}, account=${hasAccount}, error=${hasError}; text="${text.slice(0, 180)}"`);
});

// ---------- Calendario: día completo ----------
// Stored as the providers give it: the UTC midnights of the date, the end exclusive. Written here because it needs
// today's date and the grid, and removed afterwards: the chat evals read the demo calendar.
const ALL_DAY = 'Verification all-day event';
const dayEvents = () => js((title) => [...document.querySelectorAll(`button[title^="${title}"]`)].map((x) => { const r = x.getBoundingClientRect(); return { x: r.left + r.width / 2, title: x.title }; }), ALL_DAY);
await step('Calendario', 'evento de día completo en su fecha', 'un evento de día completo de hoy sale una sola vez, en la columna de hoy, sin pasar al día siguiente, en la semana y en el mes; su detalle dice All day y Escape lo cierra', async () => {
  const today = new Date(); const start = Date.UTC(today.getFullYear(), today.getMonth(), today.getDate()) / 1000; const now = Math.floor(Date.now() / 1000);
  sql(`INSERT OR REPLACE INTO calendar_events (id, account_id, provider_event_id, calendar_id, title, description, location, start_time, end_time, is_all_day, timezone, organizer, attendees_json, status, created_at, updated_at)
       VALUES ('verify-all-day', 'demo-acct-calendar', 'verify-all-day', 'demo-cal-work', '${ALL_DAY}', '', '', ${start}, ${start + 86400}, 1, NULL, 'ulises.emailopslabs@gmail.com', '[]', 'confirmed', ${now}, ${now})`);
  try {
    await click('button=Inbox'); await sleep(600);
    await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises.emailopslabs@gmail.com")]'); await sleep(1500);
    await click('button*=Calendar'); await sleep(1800);
    await click('button[aria-label="Open full calendar"]'); await sleep(2000);
    await click('button=Week'); await sleep(1200); await click('button=Today'); await sleep(1000);
    const weekday = today.toLocaleDateString('en-US', { weekday: 'short' });
    const column = await js((wanted) => { const h = [...document.querySelectorAll('[data-testid="time-grid"] *')].find((x) => x.children.length <= 2 && x.textContent.replace(/\s+/g, ' ').trim() === wanted); if (!h) return null; const r = h.getBoundingClientRect(); return { left: r.left, right: r.right }; }, `${weekday} ${today.getDate()}`);
    if (!column) return `FAIL: la semana no muestra la columna de hoy (${weekday} ${today.getDate()})`;
    const week = await dayEvents();
    const inColumn = week.length === 1 && week[0].x >= column.left - 1 && week[0].x <= column.right + 1;
    await click('button=Month'); await sleep(1200);
    const month = await dayEvents();
    await click('button=Week'); await sleep(1000);
    await js((title) => document.querySelector(`button[title^="${title}"]`)?.click(), ALL_DAY); await sleep(900);
    const eventDialog = () => js((title) => [...document.querySelectorAll('.fixed')].find((d) => d.innerText.includes(title))?.innerText.replace(/\n+/g, ' | ') || '', ALL_DAY);
    const detail = await eventDialog();
    await b.keys('Escape'); await sleep(700);
    const closed = !(await eventDialog());
    return ok(inColumn && month.length === 1 && /All day/.test(detail) && detail.includes(String(today.getDate())) && closed, `una vez en ${weekday} ${today.getDate()} (semana) y una vez en el mes; detalle «${detail.slice(0, 80)}»; Escape lo cierra`,
      `semana ${JSON.stringify(week)}, columna ${JSON.stringify(column)}, mes ${month.length}, detalle «${detail.slice(0, 120)}», cerrado=${closed}`);
  } finally {
    sql("DELETE FROM calendar_events WHERE id = 'verify-all-day'");
    await js((title) => [...document.querySelectorAll('.fixed')].find((d) => d.innerText.includes(title))?.querySelector('button[title="Close"]')?.click(), ALL_DAY); await sleep(600);
    await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1200);
  }
});

// ---------- Calendario: importar .ics ----------
// The demo Gmail account owns a calendar, so the toolbar button shows. The file picker is native (not drivable), so
// the step stops at the empty dialog: it must offer "Choose file…", import nothing and close with Cancel.
await step('Calendario', 'importar .ics: botón y diálogo vacío', 'la vista completa del calendario de la cuenta Gmail demo ofrece «Import .ics»; su diálogo pide elegir un archivo, no ofrece importar nada y Cancel lo cierra', async () => {
  try {
    await click('button=Inbox'); await sleep(600);
    await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises.emailopslabs@gmail.com")]'); await sleep(1500);
    await click('button*=Calendar'); await sleep(1800);
    await click('button[aria-label="Open full calendar"]'); await sleep(2000);
    if (!(await exists('button=Import .ics'))) return 'FAIL: no hay botón «Import .ics» en la barra del calendario de la cuenta Gmail demo';
    await click('button=Import .ics'); await sleep(900);
    const dialog = () => js(() => [...document.querySelectorAll('.fixed')].find((d) => d.innerText.includes('Import calendar file'))?.innerText.replace(/\n+/g, ' | ') || '');
    const text = await dialog();
    const hasChoose = /Choose file/.test(text) && /Choose an \.ics file to see what it contains/.test(text);
    const hasFreePathInput = await js(() => {
      const d = [...document.querySelectorAll('.fixed')].find((x) => x.innerText.includes('Import calendar file'));
      return Boolean(d?.querySelector('input[type="text"], input:not([type])'));
    });
    const importButton = /Import \d+ events?/.test(text) ? (await js(() => [...document.querySelectorAll('button')].find((x) => /^Import \d+ events?$/.test(x.textContent.trim()))?.disabled)) : null;
    await click('button=Cancel'); await sleep(700);
    const closed = !(await dialog());
    return ok(hasChoose && !hasFreePathInput && importButton !== false && closed, `diálogo «${text.slice(0, 100)}» (sin input de ruta); Cancel lo cierra`, `elegir=${hasChoose}, inputRuta=${hasFreePathInput}, importar deshabilitado=${importButton}, cerrado=${closed}, texto «${text.slice(0, 160)}»`);
  } finally {
    await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1200);
  }
});

// ---------- EO Docs ----------
const DOC_TITLE = 'Verification document';
const docRow = () => sql(`SELECT id, status, length(state) AS size FROM shared_docs WHERE title = '${DOC_TITLE}'`)[0] || null;
await step('EO Docs', 'crear y abrir un documento', 'New crea el documento, que se abre en el editor, y lo escrito se guarda en shared_docs', async () => {
  await click('button=Inbox'); await sleep(600);
  if (!(await exists('[data-testid="sidebar-documents"]'))) return 'FAIL: no hay entrada EO Docs en la barra lateral';
  await click('[data-testid="sidebar-documents"]'); await sleep(1500);
  await click('[data-testid="shared-doc-new"]'); await sleep(600);
  await type('[data-testid="shared-doc-new-title"]', DOC_TITLE); await sleep(200);
  await click('[data-testid="shared-doc-create"]'); await sleep(1800);
  const created = docRow(); if (!created) return 'FAIL: el documento no llegó a shared_docs';
  const listed = await js((t) => [...document.querySelectorAll('[data-testid^="shared-doc-row-"]')].some((r) => r.innerText.includes(t)), DOC_TITLE);
  await (await b.$('[data-testid="shared-doc-editor"]')).click(); await sleep(200);
  await js(() => document.execCommand('insertText', false, 'Plain text in the document. ')); await sleep(1500);
  const saved = docRow(); const text = await js(() => document.querySelector('[data-testid="shared-doc-editor"]')?.innerText || '');
  return ok(listed && created.status === 'active' && /Plain text/.test(text) && saved.size > created.size, `documento activo; ${created.size} → ${saved.size} bytes de estado`, `listado=${listed}, fila=${JSON.stringify(saved)}, texto «${text.slice(0, 60)}»`);
});
await step('EO Docs', 'enlace e imagen de otra persona', 'pegar un enlace con target propio lo deja sin target, que el plugin de shell abriría por su cuenta, y una imagen remota no conserva su dirección; en una versión de solo lectura el enlace pide confirmación con la dirección real y Cancel no abre nada', async () => {
  if (!(await exists('[data-testid="shared-doc-editor"]'))) return 'FAIL: el editor no está abierto';
  const pasted = await js(() => { const ed = document.querySelector('[data-testid="shared-doc-editor"]'); const dt = new DataTransfer();
    dt.setData('text/html', '<a href="https://example.com/terms" target="_self">the terms</a> <img src="https://images.example.com/header.png" alt="header">'); dt.setData('text/plain', 'the terms');
    ed.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })); const a = ed.querySelector('a'); return { href: a?.getAttribute('href'), target: a?.getAttribute('target'), remoteImages: ed.querySelectorAll('img[src^="http"]').length }; });
  await sleep(1500);
  await click('[data-testid="shared-doc-history-toggle"]'); await sleep(1500);
  if (!(await exists('[data-testid^="shared-doc-version-"]'))) return `FAIL: el historial no tiene versiones (${JSON.stringify(pasted)})`;
  await js(() => document.querySelector('[data-testid^="shared-doc-version-"]').click()); await sleep(1200);
  const readOnly = await js(() => document.querySelector('[data-testid="shared-doc-editor"]')?.getAttribute('contenteditable'));
  await js(() => document.querySelector('[data-testid="shared-doc-editor"] a')?.click()); await sleep(800);
  const dialog = await js(() => document.querySelector('[data-testid="external-link-open"]')?.closest('.fixed').innerText.replace(/\n+/g, ' | ') || null);
  // Never "Open in browser": that hands the address to the OS.
  await js(() => [...(document.querySelector('[data-testid="external-link-open"]')?.closest('.fixed').querySelectorAll('button') ?? [])].find((x) => x.textContent.trim() === 'Cancel')?.click()); await sleep(600);
  const closed = !(await exists('[data-testid="external-link-open"]'));
  return ok(pasted.href === 'https://example.com/terms' && pasted.target === null && pasted.remoteImages === 0 && readOnly === 'false' && /https:\/\/example\.com\/terms/.test(dialog || '') && closed,
    `${JSON.stringify(pasted)}; diálogo «${dialog}»`, `${JSON.stringify(pasted)}, solo lectura=${readOnly}, diálogo=${dialog}, cerrado=${closed}`);
});
await step('EO Docs', 'borrar un documento', 'Delete pide confirmación, quita el documento de la lista y de shared_docs', async () => {
  if (!docRow()) return 'FAIL: no hay documento que borrar';
  await click('[data-testid="shared-doc-delete"]'); await sleep(700);
  await click('[data-testid="delete-doc-confirm"]'); await sleep(1200);
  const listed = await js((t) => [...document.querySelectorAll('[data-testid^="shared-doc-row-"]')].some((r) => r.innerText.includes(t)), DOC_TITLE);
  return ok(!listed && !docRow(), 'fuera de la lista y de la BD', `listado=${listed}, fila=${JSON.stringify(docRow())}`);
});

// ---------- Tag Board ----------
await click('button=Tag Board'); await sleep(1800);
await step('Tag Board', 'bloques', 'hay bloques con hilos', async () => { const r = await rows(); return ok(r > 0, `${r} filas en bloques`, 'sin filas'); });
await step('Tag Board', 'rango Today', 'con Today quedan menos filas (el correo demo no es de hoy) y All time las restaura', async () => {
  const before = await rows(); if (!(await exists('button=Today'))) return 'FAIL: no hay botón Today';
  await click('button=Today'); await sleep(1500); const today = await rows();
  await click('button=All time'); await sleep(1500); const back = await rows();
  return ok(today < before && back === before, `${before} → ${today} → ${back}`, `${before} → ${today} → ${back}`);
});
await step('Tag Board', 'buscar tag', 'Search tags… filtra los bloques', async () => {
  if (!(await exists('input[placeholder^="Search tags"]'))) return 'FAIL: no hay cuadro Search tags';
  const before = await rows(); await type('input[placeholder^="Search tags"]', 'codeberg'); await sleep(1500); const after = await rows();
  await type('input[placeholder^="Search tags"]', ''); await sleep(800);
  return ok(after <= before && after > 0, `${before} → ${after} filas`, `${before} → ${after} filas`);
});
await step('Tag Board', 'abrir hilo desde un bloque', 'clic en una fila abre el hilo en el panel central', async () => {
  const first = await js(() => document.querySelector('main div[role="button"]')?.textContent.trim().slice(0, 60));
  await click('(//main//div[@role="button"])[1]'); await sleep(1500);
  const h1s = await js(() => [...document.querySelectorAll('h1')].map(h => h.textContent.trim()).filter(t => !/^(EmailOps|Tag Board)$/.test(t)));
  const closeBtn = await b.$('main [aria-label="Close"], main button[title="Close"]');
  if (await closeBtn.isExisting()) await closeBtn.click(); else await b.keys('Escape');
  await sleep(800);
  return ok(h1s.length > 0, `hilo abierto: ${h1s[0]}`, `sin panel de lectura tras pulsar "${first}"`);
});
await step('Tag Board', 'barra de herramientas visible', 'con el panel de chat abierto, "Group by", el buscador de tags y el rango caben en el ancho disponible', async () => {
  const r = await js(() => {
    const pane = document.querySelector('h1') && [...document.querySelectorAll('h1')].find(h => h.textContent.trim() === 'Tag Board');
    const company = [...document.querySelectorAll('button')].find(b => b.textContent.trim() === 'Company');
    const search = document.querySelector('input[placeholder^="Search tags"]');
    if (!pane || !company || !search) return { missing: true };
    const p = pane.getBoundingClientRect(), c = company.getBoundingClientRect(), s = search.getBoundingClientRect();
    return { paneLeft: Math.round(p.left), companyLeft: Math.round(c.left), searchLeft: Math.round(s.left), width: window.innerWidth };
  });
  if (r.missing) return 'FAIL: no encuentro la barra de herramientas del Tag Board';
  const clipped = r.companyLeft < r.paneLeft - 1 || r.searchLeft < r.paneLeft - 1;
  return ok(!clipped, JSON.stringify(r), `controles recortados por la izquierda: ${JSON.stringify(r)}`);
});

// ---------- Compose ----------
// The docked chat panel also has a "Send" button; scope to the composer.
// The modal root is the fixed overlay around the subject field; `body` would also match a `:has()` query.
const composeSend = () => js(() => { const m = document.querySelector('input[placeholder^="Email subject"]')?.closest('.fixed, [role="dialog"]'); const b = m && [...m.querySelectorAll('button')].find((x) => x.textContent.trim() === 'Send'); return b ? { disabled: b.disabled } : null; });
const clickComposeSend = () => js(() => { const m = document.querySelector('input[placeholder^="Email subject"]')?.closest('.fixed, [role="dialog"]'); const b = m && [...m.querySelectorAll('button')].find((x) => x.textContent.trim() === 'Send'); if (!b) return false; b.click(); return true; });
// ---------- Firmas (Ajustes → Signatures, y su inserción en el compositor) ----------
const SIGNATURE = 'Ulises Demo · verification signature';
const signatureRow = () => sql("SELECT html, use_for_new FROM account_signatures WHERE account_id = 'demo-acct-work'")[0] || null;
async function openSignaturesTab() {
  await click('aria/Application settings'); await sleep(1200);
  await js(() => [...document.querySelectorAll('button')].filter((x) => x.textContent.includes('Signatures')).pop()?.click()); await sleep(1200);
}
const saveSignature = () => js(() => { const x = [...document.querySelectorAll('[data-testid="signatures-settings"] button')].find((y) => y.textContent.trim() === 'Save signature'); if (!x) return false; x.click(); return true; });
await click('button=Inbox'); await sleep(800);
await step('Firmas', 'guardar firma', 'en Ajustes → Signatures se escribe una firma para la cuenta de trabajo y «Save signature» la guarda en account_signatures', async () => {
  await openSignaturesTab();
  const editor = await js(() => { const ed = document.querySelector('[data-testid="signatures-settings"] [contenteditable="true"]'); if (!ed) return false; ed.focus(); document.execCommand('selectAll'); document.execCommand('delete'); return true; });
  if (!editor) { await closeSettings(); return 'FAIL: la pestaña Signatures no tiene editor'; }
  await js((t) => document.execCommand('insertText', false, t), SIGNATURE); await sleep(400);
  if (!(await saveSignature())) { await closeSettings(); return 'FAIL: no hay botón «Save signature»'; }
  await sleep(1500);
  const saved = await js(() => /Signature saved/.test(document.querySelector('[data-testid="signatures-settings"]')?.innerText || ''));
  const row = signatureRow();
  await closeSettings();
  return ok(saved && row?.html.includes(SIGNATURE) && row.use_for_new === 1, `«Signature saved»; BD: ${row?.html}`, `guardada=${saved}, BD=${JSON.stringify(row)}`);
});
await step('Firmas', 'firma en un mensaje nuevo', 'Compose abre con la firma de la cuenta ya insertada en el cuerpo; Cancel lo cierra sin dejar borrador', async () => {
  await click('button=Compose'); await sleep(1800);
  const sig = await js(() => document.querySelector('[contenteditable="true"] [data-emailops-signature]')?.innerText.trim() || null);
  if (await exists('button=Cancel')) { await click('button=Cancel'); await sleep(800); }
  if (await exists('input[placeholder^="Email subject"]')) { await b.keys('Escape'); await sleep(600); }
  return ok(sig === SIGNATURE, `firma insertada: «${sig}»`, `firma en el cuerpo: ${JSON.stringify(sig)}`);
});
// Feeds the hidden «Add image» input a file built in the page (WebDriver cannot pick files from a dialog).
const pickSignatureImage = (kind) => js((k) => {
  const input = document.querySelector('[data-testid="signature-image-input"]'); if (!input) return false;
  const deliver = (file) => { const dt = new DataTransfer(); dt.items.add(file); input.files = dt.files; input.dispatchEvent(new Event('change', { bubbles: true })); };
  if (k === 'svg') { deliver(new File(['<svg xmlns="http://www.w3.org/2000/svg"><script>x()</script></svg>'], 'verify-logo.svg', { type: 'image/svg+xml' })); return true; }
  const c = document.createElement('canvas'); c.width = 1600; c.height = 200; const g = c.getContext('2d'); g.fillStyle = '#2b6cb0'; g.fillRect(0, 0, 1600, 200);
  c.toBlob((blob) => deliver(new File([blob], 'verify-wide-logo.png', { type: 'image/png' })), 'image/png'); return true;
}, kind);
await step('Firmas', 'imagen no válida', '«Add image» con un SVG muestra el motivo (solo PNG, JPEG, GIF o WebP) y no toca la firma', async () => {
  await openSignaturesTab();
  if (!(await exists('[data-testid="signature-add-image"]'))) { await closeSettings(); return 'FAIL: no hay botón «Add image»'; }
  const before = await js(() => document.querySelector('[data-testid="signatures-settings"] [contenteditable="true"]')?.innerHTML || '');
  if (!(await pickSignatureImage('svg'))) { await closeSettings(); return 'FAIL: no hay selector de archivo'; }
  await sleep(1200);
  const text = await js(() => document.querySelector('[data-testid="signatures-settings"]')?.innerText || '');
  const after = await js(() => document.querySelector('[data-testid="signatures-settings"] [contenteditable="true"]')?.innerHTML || '');
  return ok(/PNG, JPEG, GIF or WebP/.test(text) && after === before, 'aviso de tipo no admitido; firma sin cambios', `aviso=${/PNG, JPEG, GIF or WebP/.test(text)}, firma cambiada=${after !== before}`);
});
await step('Firmas', 'imagen aceptada y reducida', 'un PNG de 1600 px se reduce a 600 px, entra en la firma y «Save signature» la guarda como data:image/png', async () => {
  await pickSignatureImage('png'); await sleep(2500);
  const width = await js(() => document.querySelector('[data-testid="signatures-settings"] [contenteditable="true"] img:not(.ProseMirror-separator)')?.naturalWidth ?? null);
  if (!(await saveSignature())) { await closeSettings(); return 'FAIL: no hay botón «Save signature»'; }
  await sleep(1500);
  const row = signatureRow(); await closeSettings();
  return ok(width === 600 && /<img[^>]+src="data:image\/png;base64,/.test(row?.html || ''), `imagen de ${width} px guardada en account_signatures`, `ancho=${width}, BD=${(row?.html || '').slice(0, 120)}`);
});
const setSignatureHtml = (val) => js((v) => {
  const ta = document.querySelector('[data-testid="signature-html-source"]');
  if (!ta) return false;
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
  setter?.call(ta, v);
  ta.dispatchEvent(new Event('input', { bubbles: true }));
  return true;
}, val);
await step('Firmas', 'modo HTML, vista previa e iconos enlazados', 'en modo HTML se guarda una tabla con dos iconos enlazados, se ve la vista previa y los enlaces sobreviven al abrir Compose', async () => {
  const dot = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
  const htmlSig = `<table><tbody><tr><td><a href="https://example.com/one"><img src="${dot}" width="16" height="16" alt="One"></a></td><td><a href="https://example.com/two"><img src="${dot}" width="16" height="16" alt="Two"></a></td></tr></tbody></table>`;
  await openSignaturesTab();
  await click('[data-testid="signature-mode-html"]'); await sleep(400);
  if (!(await setSignatureHtml(htmlSig))) { await closeSettings(); return 'FAIL: falta el textarea HTML de firmas'; }
  await sleep(700);
  const hasPreview = await js(() => Boolean(document.querySelector('[data-testid="signatures-settings"] iframe[title="Signature preview"]')));
  if (!(await saveSignature())) { await closeSettings(); return 'FAIL: no hay botón «Save signature»'; }
  await sleep(1500);
  await closeSettings();
  await click('button=Compose'); await sleep(1800);
  const hrefs = await js(() => [...document.querySelectorAll('[contenteditable="true"] [data-emailops-signature] a img:not(.ProseMirror-separator)')].map((img) => img.closest('a')?.getAttribute('href')));
  if (await exists('button=Cancel')) { await click('button=Cancel'); await sleep(800); }
  if (await exists('input[placeholder^="Email subject"]')) { await b.keys('Escape'); await sleep(600); }
  return ok(hasPreview && hrefs.length === 2 && hrefs[0] === 'https://example.com/one' && hrefs[1] === 'https://example.com/two', `preview=${hasPreview}, enlaces=${hrefs.join(', ')}`, `preview=${hasPreview}, hrefs=${JSON.stringify(hrefs)}`);
});
await step('Firmas', 'borrar la firma', 'vaciar el editor y guardar deja la firma vacía (el estado de partida de la BD demo)', async () => {
  await openSignaturesTab();
  // HTML mode clears a root <table> signature cleanly (WebKit execCommand selectAll+delete leaves the table in place).
  await click('[data-testid="signature-mode-html"]'); await sleep(400);
  if (!(await setSignatureHtml(''))) { await closeSettings(); return 'FAIL: falta el textarea HTML de firmas'; }
  await sleep(400);
  await saveSignature(); await sleep(1500);
  const row = signatureRow();
  await closeSettings();
  return ok(row !== null && row.html === '', 'firma vacía en la BD', `BD=${JSON.stringify(row)}`);
});
await click('button=Inbox'); await sleep(1200);
await step('Compose', 'abrir', 'el modal de redacción aparece con To, Subject y cuerpo', async () => {
  await click('button=Compose'); await sleep(1500);
  const f = await js(() => [...document.querySelectorAll('input,textarea,[contenteditable=true]')].map(i => i.placeholder || i.getAttribute('aria-label') || i.tagName));
  return ok(f.some(x => /subject/i.test(x)), `campos: ${f.join(', ')}`, `campos: ${f.join(', ')}`);
});
await step('Compose', 'sin avisos de tiptap', 'abrir el editor no registra extensiones duplicadas', async () => {
  const log = fs.readFileSync(path.join(runDir, 'app.log'), 'utf8');
  const n = (log.match(/Duplicate extension names/g) || []).length;
  return ok(n === 0, 'sin avisos', `${n} aviso(s) "Duplicate extension names" en app.log`);
});
await step('Compose', 'sangría', 'Increase indent aparta el párrafo del margen y Decrease indent lo devuelve', async () => {
  const body = await b.$('[contenteditable="true"]'); await body.click(); await sleep(300);
  const margin = () => js(() => { const p = document.querySelector('[contenteditable="true"] p, [contenteditable="true"] div'); return p ? parseFloat(getComputedStyle(p).marginLeft) : null; });
  const press = (name) => js((n) => { const x = document.querySelector(`button[title^="${n}"]`); if (!x) return false; x.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true })); x.click(); return true; }, name);
  const m0 = await margin(); const inc = await press('Increase indent'); await sleep(400); const m1 = await margin();
  const dec = await press('Decrease indent'); await sleep(400); const m2 = await margin();
  return ok(inc && dec && m1 > m0 && m2 === m0, `margen ${m0} → ${m1} → ${m2} px`, `botones=${inc}/${dec}, margen ${m0} → ${m1} → ${m2}`);
});
await step('Compose', 'Send deshabilitado sin destinatario', 'Send está deshabilitado hasta que hay un destinatario', async () => {
  const d = (await composeSend())?.disabled;
  return ok(d === true, 'Send deshabilitado', `Send habilitado sin destinatario (disabled=${d})`);
});
await step('Compose', 'recipient autocomplete suggests real contacts across keystrokes', 'typing a prefix in To shows matching demo correspondents across repeated keystrokes', async () => {
  await type('input[placeholder^="Add recipients"]', 'nad'); await sleep(600);
  await type('input[placeholder^="Add recipients"]', 'nadi'); await sleep(600);
  const suggestions = await js(() => {
    const dialog = document.querySelector('input[placeholder^="Add recipients"]')?.closest('.fixed, [role="dialog"]');
    return dialog ? dialog.innerText : '';
  });
  const matched = /nadia/i.test(suggestions);
  await type('input[placeholder^="Add recipients"]', ''); await sleep(300);
  return ok(matched, 'Nadia suggestion rendered on repeated keystrokes', `expected Nadia suggestion, got: "${suggestions.replace(/\s+/g, ' ').slice(0, 160)}"`);
});
await step('Compose', 'rellenar', 'To, Subject y cuerpo aceptan texto y Send se habilita', async () => {
  await type('input[placeholder^="Add recipients"]', 'someone@example.com'); await sleep(400);
  // Commit the chip with a keydown on the field itself: within one WebDriver session the
  // server's `keys` does not always reach the element that was just typed into.
  await js(() => { const i = document.querySelector('input[placeholder^="Add recipients"]'); i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true })); }); await sleep(500);
  await type('input[placeholder^="Email subject"]', 'Verification run');
  // A contenteditable (tiptap/ProseMirror) ignores a value written straight into the DOM; execCommand produces the
  // DOM mutations + input events the editor listens to, like real typing does.
  const body = await b.$('[contenteditable="true"]'); await body.click(); await sleep(200);
  await js(() => document.execCommand('insertText', false, 'hello from the verifier')); await sleep(800);
  const v = await js(() => { const box = document.querySelector('input[placeholder^="Email subject"]')?.closest('.fixed, [role="dialog"]'); return { subject: document.querySelector('input[placeholder^="Email subject"]')?.value, body: document.querySelector('[contenteditable="true"]')?.innerText, chip: !!box && box.innerText.includes('someone@example.com') }; });
  v.sendDisabled = (await composeSend())?.disabled;
  return ok(v.subject === 'Verification run' && /hello from the verifier/.test(v.body || '') && v.sendDisabled === false, JSON.stringify(v), JSON.stringify(v));
});
// ---------- Envío: deshacer el envío y envío programado (outbox local) ----------
// Send no longer sends straight away: the message waits in the outbox for the undo window (10 s by default).
const outboxRows = (subject) => sql(`SELECT id, origin, status, send_at, created_at, last_error FROM outbox WHERE subject = ${ids([subject])} ORDER BY created_at DESC, rowid DESC`);
const subjectValue = () => js(() => document.querySelector('input[placeholder^="Email subject"]')?.value ?? null);
async function fillCompose(subject, body) {
  await click('button=Compose'); await sleep(1500);
  await type('input[placeholder^="Add recipients"]', 'someone@example.com'); await sleep(400);
  await js(() => { const i = document.querySelector('input[placeholder^="Add recipients"]'); i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true })); }); await sleep(500);
  await type('input[placeholder^="Email subject"]', subject);
  const ed = await b.$('[contenteditable="true"]'); await ed.click(); await sleep(200);
  await js((t) => document.execCommand('insertText', false, t), body); await sleep(800);
}
const sendButton = (suffix = '') => js((s) => { const x = [...document.querySelectorAll('[data-testid]')].find((y) => /^(compose|compose-tab|reply)-send$/.test(y.getAttribute('data-testid'))); if (!x) return null; const el = s ? document.querySelector(`[data-testid="${x.getAttribute('data-testid')}${s}"]`) : x; if (!el) return null; el.click(); return x.getAttribute('data-testid'); }, suffix);
await step('Envío', 'enviar y deshacer', 'Send cierra el compositor y deja el mensaje en el outbox con un aviso «Sending… · Undo»; Undo lo retira (cancelled) y reabre el compositor con el asunto y el texto', async () => {
  const subject = 'Verification run';
  if (!(await sendButton())) return 'FAIL: no hay botón Send en el compositor';
  const t = await waitToast(/Sending/, 5000);
  const closed = (await subjectValue()) === null;
  const queued = outboxRows(subject)[0];
  const window = queued ? queued.send_at - queued.created_at : null;
  if (!(await clickToastAction('Undo'))) return `FAIL: sin Undo en el aviso (aviso «${t}», en cola=${JSON.stringify(queued)})`;
  await sleep(2000);
  const after = outboxRows(subject)[0];
  const reopened = await subjectValue(); const text = await js(() => document.querySelector('[contenteditable="true"]')?.innerText || '');
  return ok(!!t && closed && queued?.origin === 'undo' && window > 0 && after?.id === queued.id && after.status === 'cancelled' && reopened === subject && /hello from the verifier/.test(text),
    `aviso «${t}»; en cola ${window} s; Undo → cancelled y compositor reabierto`, `aviso=${t}, cerrado=${closed}, cola=${JSON.stringify(queued)}, después=${JSON.stringify(after)}, asunto=${reopened}`);
});
await step('Envío', 'programar envío', 'el desplegable de Send ofrece «Schedule send» con momentos y la nota de que la app debe estar abierta; elegir uno cierra el compositor y guarda el mensaje como programado a esa hora', async () => {
  const subject = 'Verification run';
  const id = await sendButton('-schedule'); if (!id) return 'FAIL: el compositor no tiene el desplegable de Send';
  await sleep(600);
  const menu = await js((i) => document.querySelector(`[data-testid="${i}-schedule-menu"]`)?.innerText.replace(/\n/g, ' | ') || '', id);
  const preset = await js(() => { const x = document.querySelector('[data-testid*="-send-preset-"]'); if (!x) return null; const label = x.innerText.replace(/\n/g, ' '); x.click(); return label; });
  if (!preset) return `FAIL: sin momentos en el menú: ${menu}`;
  const t = await waitToast(/Scheduled for/, 5000); await sleep(500);
  const row = outboxRows(subject)[0];
  return ok(/Schedule send/.test(menu) && /must be open/.test(menu) && !!t && (await subjectValue()) === null && row?.origin === 'scheduled' && row.status === 'scheduled' && row.send_at > Date.now() / 1000,
    `«${preset}»; aviso «${t}»; outbox scheduled`, `menú «${menu.slice(0, 120)}», aviso=${t}, fila=${JSON.stringify(row)}`);
});
await step('Envío', 'vista Scheduled y borrar', 'Scheduled lista el mensaje con su hora; Delete lo quita con un aviso con Undo y la fila del outbox queda cancelled', async () => {
  await closeToasts(); await click('[data-testid="sidebar-scheduled"]'); await sleep(1500);
  const rows = await js(() => [...document.querySelectorAll('[data-testid="scheduled-row"]')].map((r) => r.innerText.replace(/\n/g, ' | ')));
  const mine = rows.find((r) => r.includes('Verification run'));
  if (!mine) return `FAIL: Scheduled no lista el mensaje: ${rows.join(' // ') || 'vacía'}`;
  await js(() => { const r = [...document.querySelectorAll('[data-testid="scheduled-row"]')].find((x) => x.innerText.includes('Verification run')); r.querySelector('[data-testid="scheduled-delete"]').click(); }); await sleep(1500);
  const t = await toastText(); const left = await js(() => [...document.querySelectorAll('[data-testid="scheduled-row"]')].some((r) => r.innerText.includes('Verification run')));
  const status = outboxRows('Verification run')[0]?.status;
  await closeToasts();
  return ok(/Sends/.test(mine) && /Scheduled message deleted/.test(t) && /Undo/.test(t) && !left && status === 'cancelled', `«${mine.slice(0, 80)}»; aviso «${t}»; BD cancelled`, `fila «${mine}», aviso «${t}», sigue=${left}, BD=${status}`);
});
await click('button=Inbox'); await sleep(1000);
await step('Compose', 'enviar sin credenciales', 'Send en la cuenta demo sin credenciales: al acabar la ventana de deshacer el envío falla con un aviso visible, el outbox queda failed con el error y Scheduled lo muestra «Not sent»; Delete lo retira', async () => {
  const subject = 'Verification run (no credentials)';
  await fillCompose(subject, 'hello from the verifier');
  if (!(await sendButton())) return 'FAIL: no hay botón Send en el compositor';
  const err = await waitToast(/could not be sent/i, 30000);
  const row = outboxRows(subject)[0];
  await closeToasts(); await click('[data-testid="sidebar-scheduled"]'); await sleep(1500);
  const shown = await js((s) => [...document.querySelectorAll('[data-testid="scheduled-row"]')].find((r) => r.innerText.includes(s))?.innerText.replace(/\n/g, ' | ') || null, subject);
  await js((s) => [...document.querySelectorAll('[data-testid="scheduled-row"]')].find((r) => r.innerText.includes(s))?.querySelector('[data-testid="scheduled-delete"]')?.click(), subject); await sleep(1200);
  const cleaned = outboxRows(subject)[0]?.status;
  await closeToasts(); await click('button=Inbox'); await sleep(800);
  return ok(!!err && row?.status === 'failed' && /Authentication required/.test(row.last_error || '') && /Not sent/.test(shown || '') && cleaned === 'cancelled',
    `aviso: ${err?.slice(0, 110)}; outbox failed; Scheduled «Not sent»; borrado`, `aviso=${err}, fila=${JSON.stringify(row)}, Scheduled=${shown}, tras borrar=${cleaned}`);
});
// ---------- Compose: pestañas, archivos y el borrador del chat ----------
// Feeds the composer's hidden file input a file built in the page (WebDriver cannot pick files from a dialog).
const attachToComposer = (name) => js((n) => { const box = document.querySelector('input[placeholder^="Email subject"]')?.closest('.fixed'); const input = box?.querySelector('input[type="file"]'); if (!input) return false; const dt = new DataTransfer(); dt.items.add(new File(['synthetic verification file'], n, { type: 'text/plain' })); input.files = dt.files; input.dispatchEvent(new Event('change', { bubbles: true })); return true; }, name);
const composerState = () => js(() => {
  const subject = document.querySelector('input[placeholder^="Email subject"]');
  const shown = !!subject && getComputedStyle(subject).visibility === 'visible';
  return { subject: subject?.value ?? null, shown, body: [...document.querySelectorAll('[contenteditable="true"]')].find((e) => getComputedStyle(e).visibility === 'visible')?.innerText.trim() ?? null,
    file: [...document.querySelectorAll('*')].some((e) => e.children.length === 0 && e.textContent.trim() === 'verify-notes.txt' && getComputedStyle(e).visibility === 'visible'),
    confirm: [...document.querySelectorAll('[data-testid="modal-overlay"]')].map((d) => d.innerText.replace(/\n+/g, ' | ')).join(' // '), tabs: [...document.querySelectorAll('[role="tab"]')].map((t) => t.innerText.trim()) };
});
const dialogAction = (label) => js((l) => { const x = [...document.querySelectorAll('[data-testid="modal-overlay"] button')].find((y) => y.textContent.trim() === l); if (!x) return false; x.click(); return true; }, label);
const COMPOSE_TAB = 'Verification run in a tab';
const firstRow = () => js(() => { const r = [...document.querySelectorAll('div[role="button"]')].find((x) => x.querySelector('[data-testid="row-select"]')); r?.click(); return r ? r.innerText.replace(/\n/g, ' ').slice(0, 60) : null; });
// Since the draft stores its files (#292), closing asks only for what the draft cannot hold: a file still being
// stored, or an EO Doc, which goes out only with the email. A stored file closes at once and stays in the draft.
const draftFiles = (subject) => sql(`SELECT a.filename FROM drafts d JOIN draft_attachments a ON a.draft_id = d.id WHERE d.subject = '${subject}'`).map((r) => r.filename);
const COMPOSE_DOC = 'Verification compose document';
// One EO Doc per account: the picker lists the composer's account, whichever the earlier steps left selected.
const composeDocs = () => sql(`SELECT id, account_id FROM shared_docs WHERE title = '${COMPOSE_DOC}'`);
// Escape reaches the composer's close only from outside the body: the editor handles an Escape typed into it.
const escapeComposer = async () => { await js(() => document.activeElement?.blur()); await b.keys('Escape'); };
// A step that fails with the composer still open would block every step after it: close it, without asking.
const closeComposer = async () => {
  if ((await subjectValue()) === null) return;
  await js(() => [...(document.querySelector('input[placeholder^="Email subject"]')?.closest('.fixed')?.querySelectorAll('button') ?? [])].find((x) => x.textContent.trim() === 'Cancel')?.click());
  await sleep(700); await dialogAction('Close'); await sleep(900);
};
const dropComposeDocs = () => js(async (docs) => { for (const d of docs) await window.__TAURI_INTERNALS__.invoke('delete_shared_doc', { accountId: d.account_id, docId: d.id }); }, composeDocs());
await step('Compose', 'cerrar con archivos guardados', 'con un archivo ya guardado, Escape cierra el compositor sin preguntar y el borrador conserva el texto y el archivo', async () => {
  const subject = 'Verification run closed with a file';
  await click('button=Inbox'); await sleep(800);
  await fillCompose(subject, 'a draft that keeps its file');
  if (!(await attachToComposer('verify-notes.txt'))) return 'FAIL: el compositor no tiene selector de archivos';
  await sleep(2000);
  const held = await composerState();
  await escapeComposer(); await sleep(1500);
  const gone = await composerState(); const files = draftFiles(subject);
  await closeComposer();
  sql(`DELETE FROM drafts WHERE subject = '${subject}'`);
  return ok(held.file && !gone.confirm && gone.subject === null && files.includes('verify-notes.txt'), `cerrado sin preguntar; borrador con ${files.join(', ')}`,
    `antes ${JSON.stringify(held)}, tras Escape ${JSON.stringify(gone)}, archivos del borrador ${JSON.stringify(files)}`);
});
await step('Compose', 'cerrar con un EO Doc pregunta', 'con un EO Doc adjunto, Escape pide confirmación; otro Escape cierra solo esa pregunta y el compositor sigue con el documento; Cancel vuelve a preguntar y Close lo cierra', async () => {
  const accounts = sql('SELECT id FROM accounts WHERE enabled = 1').map((r) => r.id);
  await js(async (ids, title) => { for (const id of ids) await window.__TAURI_INTERNALS__.invoke('create_shared_doc', { accountId: id, kind: 'doc', title }); }, accounts, COMPOSE_DOC);
  try {
    await click('button=Inbox'); await sleep(800);
    await click('button=Compose'); await sleep(1500);
    await click('[data-testid="compose-attach"]'); await sleep(400);
    await click('[data-testid="compose-attach-eodocs"]'); await sleep(1200);
    const picked = await js(() => { const box = document.querySelector('[data-testid="eodocs-attach-submit"]')?.closest('.fixed'); const doc = box && [...box.querySelectorAll('li')].find((l) => l.innerText.includes('Verification compose document'))?.querySelector('input[type="checkbox"]'); if (!doc) return false; doc.click(); box.querySelector('[data-testid="eodocs-attach-consent"]').click(); return true; });
    if (!picked) return 'FAIL: el selector de EO Docs no lista el documento sembrado';
    await sleep(300); await click('[data-testid="eodocs-attach-submit"]'); await sleep(900);
    const attached = await js(() => [...document.querySelectorAll('*')].some((e) => e.children.length === 0 && e.textContent.includes('Verification compose document') && getComputedStyle(e).visibility === 'visible'));
    await escapeComposer(); await sleep(700); const asked = await composerState();
    await b.keys('Escape'); await sleep(700); const under = await composerState();
    await js(() => [...(document.querySelector('input[placeholder^="Email subject"]')?.closest('.fixed').querySelectorAll('button') ?? [])].find((x) => x.textContent.trim() === 'Cancel')?.click()); await sleep(700);
    const again = await composerState();
    const closedBy = await dialogAction('Close'); await sleep(900); const gone = await composerState();
    return ok(attached && /Close without your files/.test(asked.confirm) && asked.subject !== null && !under.confirm && under.subject !== null && /Close without your files/.test(again.confirm) && closedBy && gone.subject === null,
      'Escape pregunta; el segundo solo cierra la pregunta; Cancel pregunta; Close cierra', `adjunto=${attached}, 1.º ${JSON.stringify(asked)}, 2.º ${JSON.stringify(under)}, Cancel ${JSON.stringify(again)}, Close=${closedBy}, ${JSON.stringify(gone)}`);
  } finally {
    await closeComposer().catch(() => {}); await dropComposeDocs();
  }
});
await step('Compose', 'la pestaña conserva texto y archivos', 'un mensaje pasado a pestaña lleva asunto, cuerpo y archivo; al abrir una conversación queda detrás y al volver sigue igual', async () => {
  sql(`DELETE FROM drafts WHERE subject = '${COMPOSE_TAB}'`);
  await fillCompose(COMPOSE_TAB, 'half a sentence');
  await attachToComposer('verify-notes.txt'); await sleep(1000);
  await js(() => [...document.querySelectorAll('button')].find((x) => x.title === 'Open in tab')?.click()); await sleep(1800);
  const inTab = await composerState();
  const opened = await firstRow(); await sleep(1500);
  const behind = await composerState(); const thread = await h1Text();
  // The inbox's category tabs share the role: pick the message's own tab by its subject.
  await js((t) => [...document.querySelectorAll('[role="tab"]')].find((x) => x.textContent.includes(t))?.click(), COMPOSE_TAB); await sleep(1000);
  const back = await composerState();
  const same = (x) => x.subject === COMPOSE_TAB && /half a sentence/.test(x.body || '') && x.file && x.shown;
  return ok(same(inTab) && !!opened && !behind.shown && thread !== '' && same(back), `pestaña «${back.tabs.join(', ')}»; detrás de «${thread.slice(0, 40)}»; texto y archivo intactos`, `en pestaña ${JSON.stringify(inTab)}, detrás ${JSON.stringify(behind)}, hilo «${thread}», al volver ${JSON.stringify(back)}`);
});
await step('Compose', 'cerrar una pestaña con archivos guardados', 'la × de la barra de pestañas cierra sin preguntar una pestaña cuyos archivos ya están guardados, y el borrador queda en Drafts con su texto y su archivo', async () => {
  await js(() => document.querySelector('[aria-label="Close tab"]')?.click()); await sleep(1200);
  const gone = await composerState();
  const draft = sql(`SELECT COUNT(*) AS n FROM drafts WHERE subject = '${COMPOSE_TAB}'`)[0]?.n; const files = draftFiles(COMPOSE_TAB);
  sql(`DELETE FROM drafts WHERE subject = '${COMPOSE_TAB}'`);
  return ok(!gone.confirm && !gone.tabs.includes(COMPOSE_TAB) && draft === 1 && files.includes('verify-notes.txt'), `pestaña cerrada sin preguntar; borrador con ${files.join(', ')}`,
    `${JSON.stringify(gone)}, borradores=${draft}, archivos ${JSON.stringify(files)}`);
});
await step('Compose', 'Discard en una pestaña borra el borrador', 'Discard en una pestaña pregunta, cierra la pestaña y quita el borrador que el autoguardado ya había escrito', async () => {
  const subject = 'Verification run discarded in a tab';
  sql(`DELETE FROM drafts WHERE subject = '${subject}'`);
  await fillCompose(subject, 'hello from the verifier'); await sleep(1200);
  await js(() => [...document.querySelectorAll('button')].find((x) => x.title === 'Open in tab')?.click()); await sleep(1500);
  const saved = sql(`SELECT COUNT(*) AS n FROM drafts WHERE subject = '${subject}'`)[0]?.n;
  await js(() => { const box = document.querySelector('input[placeholder^="Email subject"]').closest('.absolute'); [...box.querySelectorAll('button')].find((x) => x.textContent.trim() === 'Discard')?.click(); }); await sleep(800);
  const asked = await composerState();
  const hit = await dialogAction('Discard'); await sleep(1200);
  const left = sql(`SELECT COUNT(*) AS n FROM drafts WHERE subject = '${subject}'`)[0]?.n; const after = await composerState();
  return ok(saved === 1 && /Discard/.test(asked.confirm) && hit && left === 0 && !after.tabs.includes(subject), 'pregunta; pestaña cerrada; borrador fuera de la BD', `guardado=${saved}, pregunta «${asked.confirm}», confirmado=${hit}, quedan ${left}, ${JSON.stringify(after.tabs)}`);
});
// A turn the chat answered: a reply draft with its pill and a link to somewhere else. Written here, as the app's own
// chat tool leaves them, because sending the reply consumes the draft and the next run needs it again.
const CHAT_DRAFT = 'verify-chat-draft', CHAT_CONV = 'verify-chat-conv', CHAT_TITLE = 'Verification chat draft';
const nadia = () => sql("SELECT id, subject, sender_email FROM emails WHERE sender = 'Nadia Brunner'")[0];
const replyDrafts = (emailId) => sql(`SELECT id FROM drafts WHERE email_id = ${ids([emailId])}`).map((r) => r.id);
await step('Chat', 'enlace del chat pide confirmación', 'un enlace en una respuesta del chat no navega: abre el diálogo con la dirección real y el foco en Cancel, y Escape lo cierra sin abrir nada', async () => {
  const mail = nadia(); if (!mail) return 'FAIL: no hay correo de Nadia Brunner';
  const now = Math.floor(Date.now() / 1000);
  sql(`INSERT OR REPLACE INTO drafts (id, email_id, account_id, to_addresses_json, subject, body, ai_generated, status, created_at, updated_at) VALUES ('${CHAT_DRAFT}', ${ids([mail.id])}, 'demo-acct-work', ${ids([JSON.stringify([mail.sender_email])])}, ${ids([`Re: ${mail.subject}`])}, 'Hi Nadia, a reply the chat wrote.', 1, 'draft', ${now}, ${now})`);
  sql(`INSERT OR REPLACE INTO chat_conversations (id, account_id, title, created_at, updated_at) VALUES ('${CHAT_CONV}', 'demo-acct-work', '${CHAT_TITLE}', ${now}, ${now})`);
  sql(`INSERT OR REPLACE INTO chat_messages (id, conversation_id, role, content, created_at, referenced_draft_ids) VALUES ('verify-chat-msg', '${CHAT_CONV}', 'assistant', 'The reply is ready: [Reply to Nadia](draft://${CHAT_DRAFT}). The [terms](https://example.com/chat-terms) are online.', ${now}, '["${CHAT_DRAFT}"]')`);
  // The conversation list is read when the account changes.
  await click('button=Inbox'); await sleep(600);
  await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@fastmail.com")]'); await sleep(1200); await click('//nav[@data-testid="sidebar-nav"]//button[contains(., "ulises@emailopslabs.dev")]'); await sleep(1200);
  await click('button=Chat'); await sleep(1500);
  const opened = await js((t) => { const x = [...document.querySelectorAll('aside button')].find((y) => y.textContent.trim() === t); x?.click(); return !!x; }, CHAT_TITLE);
  if (!opened) return 'FAIL: la conversación sembrada no aparece en la lista';
  await sleep(1500);
  const clicked = await js(() => { const a = [...document.querySelectorAll('main a')].find((x) => x.textContent.trim() === 'terms'); a?.click(); return !!a; }); await sleep(800);
  const dialog = await js(() => document.querySelector('[data-testid="external-link-open"]')?.closest('.fixed').innerText.replace(/\n+/g, ' | ') || null);
  const focused = await js(() => document.activeElement?.textContent.trim());
  // Never "Open in browser": that hands the address to the OS.
  await b.keys('Escape'); await sleep(600);
  const closed = !(await exists('[data-testid="external-link-open"]'));
  return ok(clicked && /https:\/\/example\.com\/chat-terms/.test(dialog || '') && focused === 'Cancel' && closed, `diálogo «${dialog}»; foco en Cancel; Escape lo cierra`, `enlace=${clicked}, diálogo=${dialog}, foco=${focused}, cerrado=${closed}`);
});
await step('Compose', 'la respuesta de un borrador del chat no deja borrador', 'la píldora abre la respuesta con el texto del chat; lo que se escribe guarda ese mismo borrador, no otro; al enviar el borrador desaparece y sin credenciales el mensaje queda como fallido en el outbox', async () => {
  const mail = nadia();
  // `make verify` runs the chat evals first, and their drafts stay on the demo mail: only this reply's count.
  const others = replyDrafts(mail.id).filter((id) => id !== CHAT_DRAFT);
  const mine = () => replyDrafts(mail.id).filter((id) => !others.includes(id));
  const pill = await js(() => { const x = document.querySelector('button[title^="Re-open draft"]'); x?.click(); return !!x; });
  if (!pill) return 'FAIL: la respuesta del chat no muestra la píldora del borrador';
  await sleep(2500);
  const body = await js(() => [...document.querySelectorAll('[contenteditable="true"]')].map((e) => e.innerText).join(' '));
  await (await b.$('[contenteditable="true"]')).click(); await sleep(200);
  await js(() => document.execCommand('insertText', false, 'One more line. ')); await sleep(1800);
  const whileEditing = mine();
  if (!(await sendButton())) return 'FAIL: no hay botón Send en la respuesta';
  const t = await waitToast(/Sending/, 5000);
  const queued = mine();
  const err = await waitToast(/could not be sent/i, 30000);
  const after = mine();
  await closeToasts();
  const subject = `Re: ${mail.subject}`;
  const failed = outboxRows(subject)[0];
  // Leave the demo DB as it was: the failed message through its Delete, the conversation behind a new chat.
  await click('[data-testid="sidebar-scheduled"]'); await sleep(1500);
  await js((s) => [...document.querySelectorAll('[data-testid="scheduled-row"]')].find((r) => r.innerText.includes(s))?.querySelector('[data-testid="scheduled-delete"]')?.click(), subject); await sleep(1200);
  await closeToasts();
  await click('button=Chat'); await sleep(1200); await click('button=New chat'); await sleep(800);
  sql(`DELETE FROM chat_messages WHERE conversation_id = '${CHAT_CONV}'; DELETE FROM chat_conversations WHERE id = '${CHAT_CONV}'`);
  await click('button=Inbox'); await sleep(800);
  return ok(/Hi Nadia, a reply the chat wrote/.test(body) && whileEditing.join() === CHAT_DRAFT && !!t && queued.length === 0 && !!err && after.length === 0 && failed?.status === 'failed',
    `un solo borrador (${whileEditing.join()}) mientras se escribe; ninguno al enviar; outbox ${failed?.status}`, `cuerpo «${body.slice(0, 60)}», al escribir ${JSON.stringify(whileEditing)}, aviso=${t}, en cola ${JSON.stringify(queued)}, error=${err}, después ${JSON.stringify(after)}, outbox=${JSON.stringify(failed)}`);
});
await step('Compose', 'cerrar y borrador', 'al cancelar, el borrador aparece en Drafts (los borradores se guardan automáticamente)', async () => {
  await fillCompose('Verification run', 'hello from the verifier');
  if (await exists('button=Cancel')) { await click('button=Cancel'); await sleep(800); for (const c of ['button=Discard', 'button=Keep', 'button=Save draft']) if (await exists(c)) { await click(c === 'button=Discard' ? 'button=Keep' : c).catch(() => {}); break; } }
  if (await exists('[role="dialog"]')) { await b.keys('Escape'); await sleep(800); }
  await click('button=Drafts'); await sleep(1500);
  const t = await bodyText();
  return ok(t.includes('Verification run'), 'borrador listado', 'el borrador "Verification run" no aparece en Drafts');
});
await step('Compose', 'descartar borrador', 'Continue editing + Discard elimina el borrador', async () => {
  if (!(await bodyText()).includes('Verification run')) return 'SKIP: no hay borrador que descartar (ver paso anterior)';
  // Delete every draft this run created, through the row's own "Delete draft" button.
  for (let i = 0; i < 30; i++) {
    const clicked = await js(() => { const row = [...document.querySelectorAll('[data-testid="draft-row"]')].find((r) => /Verification run|hello from the verifier/.test(r.textContent)); const btn = row?.querySelector('button[title="Delete draft"]'); if (btn) { btn.click(); return true; } return false; });
    if (!clicked) break; await sleep(1200);
    for (const c of ['button=Delete', 'button=Discard', 'button=OK', 'button=Confirm', 'button=Yes']) if (await exists(c)) { await click(c); await sleep(800); break; }
  }
  await click('button=Inbox'); await sleep(600); await click('button=Drafts'); await sleep(1200);
  return ok(!/Verification run|hello from the verifier/.test(await bodyText()), 'borradores del run eliminados', 'el borrador sigue en Drafts');
});
await step('Compose', 'borrador con tabla', 'abrir un borrador con una tabla la conserva en el editor; editar una celda guarda el borrador con la tabla intacta', async () => {
  const draftHtml = () => sql("SELECT body_html FROM drafts WHERE subject = 'Milestone dates (table)'")[0]?.body_html ?? null;
  const opened = await js(() => { const row = [...document.querySelectorAll('[data-testid="draft-row"]')].find((r) => /Milestone dates \(table\)/.test(r.textContent)); const b = row && [...row.querySelectorAll('button')].find((x) => (x.title || x.textContent.trim()) === 'Continue editing'); if (!b) return false; b.click(); return true; });
  if (!opened) return 'FAIL: no hay borrador «Milestone dates (table)» en Drafts (¿BD demo sin las fixtures de verificación?)';
  await sleep(1500);
  const table = () => js(() => { const t = document.querySelector('[contenteditable="true"] table'); return t ? { rows: t.querySelectorAll('tr').length, cells: [...t.querySelectorAll('th,td')].map((c) => c.textContent) } : null; });
  const waitSaved = async (want) => { for (let i = 0; i < 20; i++) { const h = draftHtml() || ''; if (h.includes('(tbc)') === want) return h; await sleep(500); } return draftHtml() || ''; };
  const closeTab = async () => { await js(() => [...document.querySelectorAll('button')].find((x) => x.getAttribute('aria-label') === 'Close tab')?.click()); await sleep(800); };
  const before = await table();
  if (!before || before.rows !== 3 || before.cells.join('|') !== 'Milestone|Date|M6|14 March|M7|28 March') { await closeTab(); return `FAIL: el editor no muestra la tabla del borrador: ${JSON.stringify(before)}`; }
  // Caret at the end of a cell, then typed text: the DOM mutations the editor listens to.
  await js(() => { const ed = document.querySelector('[contenteditable="true"]'); const cell = [...ed.querySelectorAll('td')].find((c) => c.textContent === '14 March'); ed.focus(); const r = document.createRange(); r.selectNodeContents(cell.querySelector('p') || cell); r.collapse(false); const sel = getSelection(); sel.removeAllRanges(); sel.addRange(r); document.execCommand('insertText', false, ' (tbc)'); });
  const edited = await table();
  const saved = await waitSaved(true);
  // Put the draft back as it was, so the next run starts from the same text.
  await js(() => { for (let i = 0; i < ' (tbc)'.length; i++) document.execCommand('delete'); });
  const restored = await waitSaved(false);
  await closeTab();
  const kept = edited?.rows === 3 && edited.cells[3] === '14 March (tbc)';
  const savedOk = saved.includes('14 March (tbc)') && (saved.match(/<tr>/g) || []).length === 3 && saved.includes('<th');
  return ok(kept && savedOk && !restored.includes('(tbc)') && restored.includes('<table>'), 'tabla de 3 filas en el editor y en el borrador guardado tras editar una celda',
    `editor=${JSON.stringify(edited)}, guardado con tabla=${savedOk}, restaurado=${!restored.includes('(tbc)')}`);
});

// ---------- Settings ----------
await step('Ajustes', 'abrir', 'el diálogo de ajustes abre con sus pestañas', async () => {
  await click('aria/Application settings'); await sleep(1500);
  const t = await bodyText(); const tabs = ['Appearance', 'AI Backend & Models', 'AI Classification', 'Privacy & Security', 'Junk'].filter(x => t.includes(x));
  return ok(tabs.length >= 4, `pestañas: ${tabs.join(', ')}`, `pestañas visibles: ${tabs.join(', ')}`);
});
// A tab whose preference the allowlist refuses ("managed by the app") or whose call the lock refuses shows the
// error in its panel. Tabs that fall back to a default without saying so are covered by the contract test
// `src/lib/apiContract/ajustes.api.test.ts` (every key the frontend reads or writes is on the Rust allowlist).
// `__TAURI_INTERNALS__.invoke` is read-only, so the calls themselves cannot be watched from the page.
for (const tab of ['AI Backend', 'AI Classification', 'AI Tasks', 'AI Memory', 'AI Lenses', 'AI Drafts', 'AI Translation', 'AI Search', 'AI Skills', 'External tools', 'EO Docs', 'Privacy', 'Data & Backups', 'Junk', 'Signatures', 'Notifications', 'Calendar', 'About', 'Appearance']) {
  await step('Ajustes', `pestaña ${tab}`, `la pestaña ${tab} queda marcada, renderiza contenido propio y no muestra un rechazo de la lista de preferencias o del bloqueo`, async () => {
    // The sidebar has "Calendar" and "EO Docs" view buttons behind the modal that `button*=` would hit first. The
    // settings dialog is portalled after the sidebar, so the last matching button in DOM order is the tab.
    const hit = await js((label) => { const b = [...document.querySelectorAll('button')].filter((x) => x.textContent.includes(label)).pop(); if (!b) return false; b.click(); return true; }, tab);
    if (!hit) return `FAIL: no hay pestaña ${tab}`;
    await sleep(1200);
    // The panel is the dialog's column beside the tab rail; the rail alone lists every tab name.
    const view = await js((label) => {
      const box = document.querySelector('button[title="Close settings"]')?.closest('.theme-chrome');
      if (!box) return null;
      const panel = [...box.children].find((c) => c.tagName !== 'ASIDE');
      const active = [...box.querySelectorAll('aside nav button')].find((b) => b.className.includes('border-primary-500'));
      return { text: (panel?.innerText ?? '').replace(/\s+/g, ' '), active: active?.textContent ?? '' };
    }, tab);
    if (!view) return 'FAIL: el diálogo de Ajustes no está abierto';
    const bad = [];
    if (!view.active.includes(tab)) bad.push(`pestaña marcada: «${view.active.slice(0, 40)}»`);
    if (view.text.length <= 100) bad.push(`panel casi vacío (${view.text.length} caracteres)`);
    const refused = view.text.match(/[^.]*(managed by the app|Application is locked)[^.]*/);
    if (refused) bad.push(`rechazo visible: «${refused[0].trim().slice(0, 160)}»`);
    return ok(bad.length === 0, view.text.slice(0, 100), bad.join('; '));
  });
}
// ---------- Herramientas externas (Ajustes → External tools) ----------
// A loopback MCP server in this process (JSON-RPC over HTTP POST, one `get_weather` tool) stands in for another
// app. The step registers it, lists and enables its tool, checks that a remote host asks before anything is stored,
// renames the server and removes it, so the demo DB ends as it started.
await step('Herramientas externas', 'registrar, activar, renombrar y quitar', 'un servidor MCP local se registra sin aviso, sus herramientas aparecen con «Refresh tools» y se activan en mcp_tools; un host remoto pide confirmación y «Cancel» no guarda nada; renombrar conserva la herramienta activada; «Remove» lo borra', async () => {
  const http = await import('node:http');
  const methods = [];
  const server = http.createServer((req, res) => {
    let raw = '';
    req.on('data', (c) => { raw += c; });
    req.on('end', () => {
      const send = (code, obj, headers = {}) => { res.writeHead(code, { ...(obj ? { 'Content-Type': 'application/json' } : {}), ...headers }); res.end(obj ? JSON.stringify(obj) : ''); };
      if (req.method !== 'POST') return send(200);
      let msg; try { msg = JSON.parse(raw); } catch { return send(400, { error: 'bad json' }); }
      methods.push(msg.method);
      if (msg.id === undefined || msg.id === null) return send(202);
      if (msg.method === 'initialize') return send(200, { jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'verify-fixture', version: '1' } } }, { 'Mcp-Session-Id': 'verify' });
      if (msg.method === 'tools/list') return send(200, { jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'get_weather', description: 'Returns the current weather for a city.', inputSchema: { type: 'object', properties: { city: { type: 'string' } }, required: ['city'] } }] } });
      return send(200, { jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: 'method not found' } });
    });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const url = `http://127.0.0.1:${server.address().port}/mcp`;
  const tid = (id) => `[data-testid="${id}"]`;
  const fill = async (id, v) => { const el = await b.$(tid(id)); await el.waitForExist({ timeout: 5000 }); await el.click(); await el.clearValue(); await el.setValue(v); };
  const rowsOf = () => sql("SELECT s.name, s.host, t.name AS tool, t.enabled FROM mcp_servers s LEFT JOIN mcp_tools t ON t.server_id = s.id WHERE s.name IN ('verify-fixture', 'verify-weather', 'verify-remote')");
  try {
    if (rowsOf().length) return `FAIL: la BD demo ya tiene un servidor verify-* de una ejecución anterior: ${JSON.stringify(rowsOf())}`;
    await js(() => [...document.querySelectorAll('button')].filter((x) => x.textContent.includes('External tools')).pop()?.click()); await sleep(1200);
    await fill('mcp-name', 'verify-fixture'); await fill('mcp-url', url); await click(tid('mcp-add')); await sleep(2000);
    const askedForLoopback = await exists(tid('mcp-disclosure'));
    const added = await exists(tid('mcp-refresh-verify-fixture'));
    if (!added) return `FAIL: el servidor local no aparece en la lista (aviso=${askedForLoopback}, error=${await js(() => document.querySelector('[data-testid="mcp-error"]')?.innerText ?? null)})`;
    await click(tid('mcp-refresh-verify-fixture')); await sleep(2500);
    const toggle = tid('mcp-tool-toggle-verify-fixture-get_weather');
    const listed = await exists(toggle);
    if (listed) { await click(toggle); await sleep(1500); }
    const enabled = rowsOf().find((r) => r.tool === 'get_weather')?.enabled === 1;
    const urlInList = await js((u) => document.body.innerText.includes(u), url);
    await fill('mcp-name', 'verify-remote'); await fill('mcp-url', 'https://mcp.example.invalid/mcp'); await click(tid('mcp-add')); await sleep(1200);
    const askedForRemote = await exists(tid('mcp-disclosure'));
    if (askedForRemote) { await click(tid('mcp-disclosure-cancel')); await sleep(800); }
    const remoteStored = rowsOf().some((r) => r.name === 'verify-remote');
    await click(tid('mcp-edit-verify-fixture')); await sleep(1000);
    const editUrl = await js(() => document.querySelector('[data-testid="mcp-edit-url"]')?.value ?? null);
    await fill('mcp-edit-name', 'verify-weather'); await click(tid('mcp-edit-save')); await sleep(1800);
    const renamed = rowsOf().find((r) => r.name === 'verify-weather');
    const uiError = await js(() => document.querySelector('[data-testid="mcp-error"]')?.innerText ?? null);
    await shot('herramientas-externas');
    if (await exists(tid('mcp-remove-verify-weather'))) { await click(tid('mcp-remove-verify-weather')); await sleep(1500); }
    const left = rowsOf();
    const good = !askedForLoopback && listed && enabled && !urlInList && askedForRemote && !remoteStored && editUrl === url
      && renamed?.tool === 'get_weather' && renamed?.enabled === 1 && !uiError && left.length === 0 && methods.includes('tools/list');
    return ok(good, `local sin aviso, get_weather activada, remoto con aviso y sin guardar, renombrado con la herramienta activada, quitado; el servidor recibió ${[...new Set(methods)].join(', ')}`,
      `aviso local=${askedForLoopback}, listada=${listed}, activada=${enabled}, URL en la lista=${urlInList}, aviso remoto=${askedForRemote}, remoto guardado=${remoteStored}, URL al editar=${editUrl}, renombrado=${JSON.stringify(renamed)}, error=${uiError}, restos=${JSON.stringify(left)}, métodos=${methods.join(',')}`);
  } finally {
    // Never leave a fixture server registered in the demo DB, whatever failed above.
    for (const name of ['verify-fixture', 'verify-weather']) { if (await exists(tid(`mcp-remove-${name}`))) { await click(tid(`mcp-remove-${name}`)).catch(() => {}); await sleep(800); } }
    server.close();
  }
});
// ---------- Notificaciones (Ajustes → Notifications) ----------
await step('Notificaciones', 'los ajustes persisten', 'cambiar «Only when EmailOps is not focused», una cuenta y el contenido a «Hide content» se guarda en user_preferences y sobrevive a cerrar y reabrir Ajustes; después se dejan como estaban', async () => {
  const UNF = 'Only when EmailOps is not focused', ACC = 'Notify for ulises@fastmail.com';
  const tab = async () => { await js(() => [...document.querySelectorAll('button')].filter((x) => x.textContent.includes('Notifications')).pop()?.click()); await sleep(1200); };
  const sw = (l, act) => js((label, a) => { const x = [...document.querySelectorAll('button')].find((y) => y.getAttribute('aria-label') === label && y.offsetParent); if (!x) return null; if (a) x.click(); return x.getAttribute('aria-checked'); }, l, act);
  const radio = (v, act) => js((val, a) => { const r = [...document.querySelectorAll('input[name="notification-content"]')].find((x) => x.value === val); if (!r) return null; if (a) r.click(); return r.checked; }, v, act);
  const prefs = () => Object.fromEntries(sql("SELECT key, value FROM user_preferences WHERE key LIKE 'notifications.new_mail.%'").map((r) => [r.key, r.value]));
  await tab();
  const start = { unf: await sw(UNF), acc: await sw(ACC), hidden: await radio('hidden') };
  if (start.unf === null || start.acc === null || start.hidden === null) return `FAIL: faltan controles en Notifications: ${JSON.stringify(start)}`;
  await sw(UNF, true); await sleep(600); await sw(ACC, true); await sleep(600); await radio(start.hidden ? 'preview' : 'hidden', true); await sleep(800);
  const saved = prefs();
  await closeSettings(); await click('aria/Application settings'); await sleep(1200); await tab();
  const reopened = { unf: await sw(UNF), acc: await sw(ACC), hidden: await radio('hidden') };
  await sw(UNF, true); await sleep(600); await sw(ACC, true); await sleep(600); await radio(start.hidden ? 'hidden' : 'preview', true); await sleep(800);
  const restored = prefs();
  const flipped = reopened.unf !== start.unf && reopened.acc !== start.acc && reopened.hidden !== start.hidden;
  const inDb = saved['notifications.new_mail.only_unfocused'] === String(start.unf !== 'true') && saved['notifications.new_mail.account:demo-acct-personal'] === String(start.acc !== 'true') && saved['notifications.new_mail.content'] === (start.hidden ? 'preview' : 'hidden');
  const back = restored['notifications.new_mail.only_unfocused'] === String(start.unf === 'true') && restored['notifications.new_mail.content'] === (start.hidden ? 'hidden' : 'preview');
  return ok(flipped && inDb && back, `guardado ${JSON.stringify(saved)}; persiste al reabrir; restaurado`, `inicio=${JSON.stringify(start)}, reabierto=${JSON.stringify(reopened)}, BD=${JSON.stringify(saved)}, restaurado=${JSON.stringify(restored)}`);
});
// ---------- IA: proveedores y modelos (dentro de Ajustes → AI Backend) ----------
// Elegir una pestaña de proveedor solo cambia el formulario; nada se guarda sin «Save», que ningún paso pulsa.
const settingsBox = () => js(() => { const d = document.querySelector('button[title="Close settings"]')?.closest('.fixed'); if (!d) return null;
  return { text: d.innerText, fields: [...d.querySelectorAll('input,select')].map((i) => ({ tag: i.tagName, type: i.type, label: i.getAttribute('aria-label'), placeholder: i.placeholder, value: i.value, options: i.tagName === 'SELECT' ? [...i.options].map((o) => o.textContent) : null })) }; });
const providerTab = (label) => js((l) => { const b = [...document.querySelectorAll('button')].find((x) => x.textContent.trim().startsWith(l) && x.querySelector('div')); if (!b) return false; b.click(); return true; }, label);
await step('IA', 'pestaña OpenRouter', 'OpenRouter ofrece el modelo de chat ya relleno con el predeterminado, el selector de Embeddings con «None» y los recomendados primero, y el presupuesto de contexto; no ofrece «Keep model loaded»', async () => {
  await js(() => [...document.querySelectorAll('button')].filter((x) => x.textContent.includes('AI Backend')).pop()?.click()); await sleep(1200);
  // With a key the tab asks OpenRouter for its model list. `verify.sh launch` starts the instance without one; refuse to go on if it has one anyway.
  const hasKey = await js(async () => (await window.__TAURI_INTERNALS__.invoke('get_ai_config')).hasApiKey);
  if (hasKey) return 'FAIL: la instancia tiene una clave de OpenRouter; no se abre la pestaña para no llamar al proveedor remoto';
  if (!(await providerTab('OpenRouter'))) return 'FAIL: no hay pestaña OpenRouter en AI Backend';
  await sleep(1200);
  const box = await settingsBox(); if (!box) return 'FAIL: el diálogo de Ajustes no está abierto';
  const chat = box.fields.find((f) => f.type === 'text' && f.placeholder.startsWith('e.g.'));
  const embed = box.fields.find((f) => f.label === 'Embedding Model');
  const budget = box.fields.find((f) => f.label === 'Context budget (tokens)');
  const recommended = (embed?.options || []).slice(1).filter((o) => /— recommended/.test(o)).length;
  const firstOther = (embed?.options || []).slice(1).findIndex((o) => !/— recommended/.test(o));
  const problems = [];
  if (!chat || !/^[a-z0-9.-]+\/[a-z0-9.:-]+$/i.test(chat.value)) problems.push(`modelo de chat sin predeterminado (${chat?.value})`);
  if (!embed || embed.options[0] !== 'None — keyword search only') problems.push(`primera opción de Embeddings: ${embed?.options?.[0]}`);
  if (recommended < 2 || (firstOther !== -1 && firstOther < recommended)) problems.push(`recomendados=${recommended}, primera no recomendada en ${firstOther}`);
  if (embed && embed.value !== '') problems.push(`Embeddings preseleccionado: ${embed.value}`);
  if (!budget || !(Number(budget.value) > 0)) problems.push(`presupuesto de contexto: ${budget?.value}`);
  if (/Keep model loaded/.test(box.text)) problems.push('«Keep model loaded» visible en OpenRouter');
  return ok(!problems.length, `chat ${chat?.value}; Embeddings: None + ${recommended} recomendados; presupuesto ${budget?.value}; sin Keep model loaded`, problems.join('; '));
});
await step('IA', 'pestaña In-app', 'al volver a In-app aparece «Keep model loaded» y desaparece el presupuesto de contexto; el proveedor guardado no ha cambiado', async () => {
  if (!(await providerTab('In-app'))) return 'FAIL: no hay pestaña In-app en AI Backend';
  await sleep(1200);
  const box = await settingsBox(); if (!box) return 'FAIL: el diálogo de Ajustes no está abierto';
  const saved = sql("SELECT value FROM user_preferences WHERE key = 'ai_provider'")[0]?.value;
  const keep = /Keep model loaded \(minutes\)/.test(box.text), budget = /Context budget/.test(box.text);
  return ok(keep && !budget && saved === 'llamacpp', `Keep model loaded visible; proveedor guardado: ${saved}`, `keepAlive=${keep}, presupuesto=${budget}, proveedor guardado=${saved}`);
});
await step('Ajustes', 'Escape cierra el diálogo', 'como en el resto de modales, Escape cierra Ajustes', async () => {
  await b.keys('Escape'); await sleep(800);
  return ok(!(await exists('aria/Close settings')), 'cerrado con Escape', 'Escape no cierra el diálogo de Ajustes (el resto de modales sí)');
});
await step('Ajustes', 'cerrar', 'el botón Close settings cierra el diálogo', async () => {
  if (await exists('aria/Close settings')) await click('aria/Close settings');
  await sleep(1000); return ok(!(await exists('aria/Close settings')), 'cerrado', 'el diálogo sigue abierto');
});

await step('IA', 'barra de Logs', 'la barra de estado muestra el backend como texto y solo ofrece cambiar el modelo: el backend se cambia en Ajustes', async () => {
  const bar = await js(() => { const label = document.querySelector('[data-testid="ai-backend"]'); if (!label) return null; const box = label.parentElement;
    return { backend: label.textContent.trim(), tag: label.tagName, selects: [...box.querySelectorAll('select')].map((x) => ({ label: x.getAttribute('aria-label'), options: [...x.options].map((o) => o.value) })) }; });
  if (!bar) return 'FAIL: la barra de Logs no muestra el backend (data-testid="ai-backend")';
  const providerNames = /^(llamacpp|ollama|openrouter|Embedded|Ollama|OpenRouter)$/;
  const backendSelect = bar.selects.some((x) => x.options.some((o) => providerNames.test(o)));
  const modelOnly = bar.selects.length === 1 && bar.selects[0].label === 'AI Model';
  return ok(bar.backend === 'Embedded' && bar.tag === 'SPAN' && !backendSelect && modelOnly, `backend «${bar.backend}» como texto; selector: ${bar.selects.map((x) => x.label).join(', ')}`, JSON.stringify(bar));
});

// ---------- Skills (encendido por defecto) ----------
// Enciende el interruptor si hacía falta, comprueba la entrada y la vista, y lo
// deja como estaba: la BD demo es compartida con el resto de capas.
const skillsSwitch = (action) => js((act) => {
  const sw = [...document.querySelectorAll('[role=switch]')].filter((e) => e.offsetParent).find((e) => {
    let r = e.parentElement; for (let i = 0; i < 4 && r && !/Enable skills/.test(r.innerText); i++) r = r.parentElement;
    return /Enable skills/.test(r?.innerText || '');
  });
  if (!sw) return null;
  if (act === 'click') sw.click();
  return sw.getAttribute('aria-checked');
}, action);
const openSkillsTab = async () => {
  await click('aria/Application settings'); await sleep(1200);
  await js(() => { const t = [...document.querySelectorAll('button')].filter((x) => x.textContent.includes('AI Skills')).pop(); t?.click(); });
  await sleep(1000);
};
let skillsWasOn = null;
await step('Skills', 'activar', 'con «Enable skills» encendido aparece Skills en la barra lateral', async () => {
  await openSkillsTab();
  skillsWasOn = (await skillsSwitch('read')) === 'true';
  if (skillsWasOn === null) return 'FAIL: no hay interruptor «Enable skills» en Ajustes → AI Skills';
  if (!skillsWasOn) await skillsSwitch('click');
  await sleep(800); await click('aria/Close settings'); await sleep(1000);
  return ok(await exists('[data-testid="sidebar-skills"]'), 'entrada Skills visible', 'no aparece Skills en la barra lateral');
});
await step('Skills', 'vista', 'la vista Skills abre con la lista y el botón New', async () => {
  if (!(await exists('[data-testid="sidebar-skills"]'))) return 'FAIL: no hay entrada Skills';
  await click('[data-testid="sidebar-skills"]'); await sleep(1500);
  return ok(await exists('[data-testid="skill-new"]'), 'lista y New visibles', 'la vista no muestra New');
});
await step('Skills', 'incluidas', 'una skill incluida sale apagada, su texto se lee antes de encenderla, y Edit a copy crea una skill editable', async () => {
  const name = 'inbox-triage';
  const id = (t) => `[data-testid="${t}"]`;
  if (!(await exists(id(`bundled-row-${name}`)))) return `FAIL: no aparece ${name} entre las incluidas`;
  const attr = () => js((s) => document.querySelector(s)?.getAttribute('aria-checked'), id(`bundled-toggle-${name}`));
  const wasOff = (await attr()) === 'false';
  await click(id(`bundled-row-${name}`)); await sleep(800);
  const text = await js((s) => document.querySelector(s)?.textContent || '', id('bundled-text'));
  const readOnly = !(await exists(id('skill-editor'))) && !(await exists(id('skill-save')));
  await click(id(`bundled-toggle-${name}`)); await sleep(800);
  const turnedOn = (await attr()) === 'true';
  await click(id(`bundled-toggle-${name}`)); await sleep(800);
  await click(id('bundled-copy')); await sleep(1200);
  const copied = await js((s) => document.querySelector(s)?.value || '', id('skill-editor'));
  const copyOff = await js((s) => document.querySelector(s)?.getAttribute('aria-checked'), id(`skill-toggle-${name}`));
  const replaced = !(await exists(id(`bundled-toggle-${name}`)));
  // La copia se borra: la BD demo y su carpeta son compartidas con otras capas.
  await click(id('skill-delete')); await sleep(400);
  await click(id('skill-delete-confirm')); await sleep(1000);
  return ok(wasOff && /^---\nname: inbox-triage/.test(text) && readOnly && turnedOn && /name: inbox-triage/.test(copied) && copyOff === 'false' && replaced,
    'apagada, texto de solo lectura, encendido propio y copia editable que sigue apagada',
    `apagada: ${wasOff}; texto: ${text.length}; solo lectura: ${readOnly}; encendida: ${turnedOn}; copia: ${copied.length}, interruptor ${copyOff}; sustituida: ${replaced}`);
});
if (skillsWasOn === false) { await openSkillsTab(); await skillsSwitch('click'); await sleep(800); await click('aria/Close settings'); await sleep(800); }

// ---------- Chat (último: carga el modelo) ----------
await click('button=Inbox'); await sleep(1000);
await step('Chat', 'panel visible', 'el panel de chat está acoplado con su cuadro de texto y Send', async () => {
  if (!(await exists('button=Send'))) { if (await exists('button=Chat')) { await click('button=Chat'); await sleep(1200); } }
  return ok(await exists('textarea[placeholder^="Ask about your emails"]') && await exists('button=Send'), 'panel listo', 'sin panel de chat');
});
await step('Chat', 'pregunta y respuesta', 'una pregunta recibe respuesta con fuentes en menos de 120 s', async () => {
  const before = await bodyText();
  await type('textarea[placeholder^="Ask about your emails"]', 'Which clients are asking about Ollama?'); await click('button=Send');
  let t = '', got = false; const t0 = Date.now();
  // Done when the bubble shows its sources footer ("1 source used" / "N sources used" / "Sources") or its token count, and nothing is still streaming.
  while (Date.now() - t0 < 120000) { await sleep(5000); t = await bodyText(); if ((/sources? used|Sources|tokens/i.test(t.replace(before, ''))) && !/Waiting for reply/.test(t)) { got = true; break; } }
  const secs = Math.round((Date.now() - t0) / 1000);
  const answer = t.split('\n').filter(l => /Ollama|Kwame/.test(l) && !before.includes(l)).slice(0, 3).join(' / ');
  return ok(got, `${secs} s; ${answer || 'respuesta sin mención explícita a Ollama'}`, `sin respuesta tras ${secs} s`);
});
await step('Chat', 'nuevo chat', 'New chat vacía la conversación', async () => { await click('aria/New chat'); await sleep(1200); return ok(!/sources? used|Sources/i.test(await bodyText()), 'conversación nueva', 'la respuesta anterior sigue visible'); });
await step('Chat', 'cerrar y reabrir', 'Close chat panel oculta el panel y "Open chat panel" en la cabecera del inbox lo vuelve a acoplar', async () => {
  if (!(await existsAny('aria/Close chat panel'))) { await click('button=Inbox'); await sleep(1000); }
  // The docked state is a persisted pref (`chat_panel_open`), so a previous run can leave it closed: dock it first.
  if (!(await existsAny('aria/Close chat panel')) && (await existsAny('aria/Open chat panel'))) { await clickFirst('aria/Open chat panel'); await sleep(1200); }
  if (!(await existsAny('aria/Close chat panel'))) return 'FAIL: el panel acoplado no está visible desde el inbox ni se puede acoplar desde la cabecera';
  await clickFirst('aria/Close chat panel'); await sleep(1000); const closed = !(await exists('button=Send'));
  if (!(await existsAny('aria/Open chat panel'))) return `FAIL: sin botón "Open chat panel" tras cerrar (cerrado=${closed})`;
  await clickFirst('aria/Open chat panel'); await sleep(1200);
  return ok(closed && await exists('button=Send'), 'cerrado y reabierto desde la cabecera', closed ? 'no se reabrió' : 'no se cerró');
});

await step('Chat', 'borrador como contexto', 'una pestaña de redacción con texto muestra el chip «asunto · new email»; desactivado sigue a la vista con su asunto (el texto de restaurar no lo aplasta) y vuelve a activarse; descartar la pestaña lo quita', async () => {
  // The chip lives in the docked panel, beside the inbox's compose tabs: an earlier step can
  // leave the full-screen Chat view instead, where no compose tab is shown.
  if (!(await existsAny('aria/Close chat panel'))) { await click('button=Inbox'); await sleep(1000); }
  if (!(await existsAny('aria/Close chat panel')) && (await existsAny('aria/Open chat panel'))) { await clickFirst('aria/Open chat panel'); await sleep(1200); }
  if (!(await existsAny('aria/Close chat panel'))) return 'FAIL: no hay panel de chat acoplado en el que mirar el chip';
  const subject = 'Verifier draft context';
  // The chip of the draft on screen: its state and how wide its subject is drawn.
  const chip = () => js((s) => { const c = [...document.querySelectorAll('button[aria-pressed]')].find((x) => x.innerText.includes('new email') && x.innerText.includes(s)); const t = c?.querySelector('span.font-medium'); return c ? { pressed: c.getAttribute('aria-pressed'), subjectWidth: Math.round(t.getBoundingClientRect().width) } : null; }, subject);
  const toggle = () => js((s) => { [...document.querySelectorAll('button[aria-pressed]')].find((x) => x.innerText.includes('new email') && x.innerText.includes(s))?.click(); }, subject);
  await click('button=Compose'); await sleep(1500);
  await type('input[placeholder^="Email subject"]', subject);
  await click('button[title="Open in tab"]'); await sleep(2000);
  // The tab's editor: the one not hidden behind another tab. execCommand is what tiptap hears as typing.
  await js(() => { const ed = [...document.querySelectorAll('.ProseMirror')].find((e) => e.getBoundingClientRect().width > 0 && getComputedStyle(e.closest('.absolute') || e).visibility !== 'hidden' && !e.innerText.trim()); ed.focus(); document.execCommand('insertText', false, 'Synthetic text for the verifier.'); }); await sleep(1500);
  const on = await chip();
  await toggle(); await sleep(800); const off = await chip();
  await toggle(); await sleep(800); const back = await chip();
  await js(() => [...document.querySelectorAll('button')].filter((x) => x.offsetParent && x.textContent.trim() === 'Discard').pop()?.click()); await sleep(1000);
  await js(() => [...document.querySelectorAll('[role=dialog] button, .fixed button')].filter((x) => x.offsetParent && x.textContent.trim() === 'Discard').pop()?.click()); await sleep(1500);
  const gone = (await chip()) === null;
  const v = { on, off, back, gone };
  return ok(on?.pressed === 'true' && off?.pressed === 'false' && off.subjectWidth >= 40 && back?.pressed === 'true' && gone, JSON.stringify(v), JSON.stringify(v));
});

// ---------- Chat → formularios (después del chat: reusa el modelo ya cargado) ----------
// Cubre las tres piezas nuevas de una sola pasada por la UI real: el veredicto `form` del
// query planner, el efecto FillForm que abre "Crear Lens" ya relleno, y el contrato de que
// el panel de chat sigue visible Y utilizable mientras el formulario está abierto.
await step('Chat/Formularios', 'rellenar Crear Lens desde el chat', 'pedir una lens abre el formulario con nombre y columnas ya puestos en menos de 120 s', async () => {
  if (!(await exists('button=Send'))) { if (await existsAny('aria/Open chat panel')) { await clickFirst('aria/Open chat panel'); await sleep(1200); } }
  if (!(await exists('button=Send'))) return 'FAIL: no hay panel de chat desde el que pedirlo';
  await type('textarea[placeholder^="Ask about your emails"]', 'crea una lens para seguir las facturas de mis proveedores con el importe, la fecha y el proveedor');
  await click('button=Send');
  const t0 = Date.now(); let opened = false;
  while (Date.now() - t0 < 120000) {
    await sleep(5000);
    if (await exists('[data-testid="lens-create-name"]')) { opened = true; break; }
  }
  const secs = Math.round((Date.now() - t0) / 1000);
  if (!opened) return `FAIL: el formulario no se abrió tras ${secs} s`;
  const name = await js(() => document.querySelector('[data-testid="lens-create-name"]')?.value || '');
  const cols = await js(() => document.querySelectorAll('[data-testid="lens-create-column-key"]').length);
  const filledCols = await js(() => [...document.querySelectorAll('[data-testid="lens-create-column-key"]')].filter(i => i.value.trim()).length);
  return ok(name.trim().length > 0 && filledCols >= 2,
    `${secs} s; nombre "${name}", ${filledCols}/${cols} columnas con clave`,
    `nombre "${name}", ${filledCols}/${cols} columnas con clave`);
});
await step('Chat/Formularios', 'el chat sigue visible y usable', 'con el formulario abierto el panel de chat se ve y acepta otro mensaje', async () => {
  if (!(await exists('[data-testid="lens-create-name"]'))) return 'SKIP: el formulario no está abierto';
  // Visible: el diálogo no bloqueante se aparta del dock en vez de taparlo.
  const sendVisible = await js(() => {
    const btns = [...document.querySelectorAll('button')].filter(x => x.textContent.trim() === 'Send');
    if (!btns.length) return false;
    const r = btns[0].getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  });
  if (!sendVisible) return 'FAIL: el botón Send del chat no está visible con el formulario abierto';
  // Usable: sin trampa de puntero — lo que hay bajo el cursor en el cuadro de texto ES el cuadro de texto.
  const reachable = await js(() => {
    const ta = document.querySelector('textarea[placeholder^="Ask about your emails"]');
    if (!ta) return false;
    const r = ta.getBoundingClientRect();
    const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    return !!top && (top === ta || ta.contains(top));
  });
  return ok(reachable, 'panel visible y el cuadro de texto recibe el puntero', 'algo tapa el cuadro de texto del chat');
});
await step('Chat/Formularios', 'cerrar sin guardar', 'Cancel cierra el formulario sin crear la lens', async () => {
  if (!(await exists('[data-testid="lens-create-name"]'))) return 'SKIP: el formulario no está abierto';
  await click('button=Cancel'); await sleep(1000);
  return ok(!(await exists('[data-testid="lens-create-name"]')), 'formulario cerrado', 'el formulario sigue abierto');
});

// ---------- Chat → respuesta incorrecta ----------
await step('Chat', 'marcar respuesta incorrecta', 'el botón pide el motivo antes de reintentar y no reintenta en vacío', async () => {
  if (!(await exists('[data-testid="chat-mark-wrong"]'))) return 'SKIP: no hay respuesta terminada que marcar';
  await click('[data-testid="chat-mark-wrong"]'); await sleep(600);
  if (!(await exists('[data-testid="chat-wrong-reason"]'))) return 'FAIL: no pide el motivo';
  const disabled = await js(() => document.querySelector('[data-testid="chat-wrong-submit"]')?.disabled);
  return ok(disabled === true, 'pide el motivo y el botón está inhabilitado en vacío', `botón habilitado sin motivo (disabled=${disabled})`);
});
await step('Chat', 'reintento correctivo', 'con un motivo escrito, reintentar marca la respuesta y lanza un turno nuevo', async () => {
  if (!(await exists('[data-testid="chat-wrong-reason"]'))) return 'SKIP: el cuadro de motivo no está abierto';
  await type('[data-testid="chat-wrong-reason"]', 'faltan facturas de este mes');
  await click('[data-testid="chat-wrong-submit"]'); await sleep(3000);
  const marked = await exists('[data-testid="chat-rejected-note"]');
  const asked = (await bodyText()).includes('faltan facturas de este mes');
  return ok(marked && asked, 'respuesta marcada y motivo enviado como turno nuevo',
    `marcada=${marked}, motivo en la conversación=${asked}`);
});

fs.writeFileSync(path.join(out, 'results.json'), JSON.stringify(results, null, 2));
const fails = results.filter(r => r.status === 'fail').length;
console.log(`\n${results.length} pasos, ${fails} fallos → ${out}`);
await b.deleteSession().catch(() => {});
