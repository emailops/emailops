# Inbox: open and close a thread

The inbox lists the selected account's threads newest first, one row per thread with
sender, subject snippet, tags and date. Clicking a row replaces the list with the thread
(subject as H1, messages below, Reply / Reply All / AI Draft toolbar); **Back** returns to
the list.

## Sub-features

- `inbox.list` rows render sender + subject for the selected account; the body preview after the subject is plain text, with no HTML entities (`&#39;`, `&iacute;`): the Gmail and IMAP syncs decode them, and a one-time startup repair decodes the snippets stored before.
- `inbox.categories` the Primary/Social/Updates/Forums/Promotions tabs filter the list.
- `inbox.open` clicking a row shows the thread with its subject as the page H1.
- `inbox.close` Back hides the thread and shows the list again.
- `inbox.copy-thread` the row's ⋮ menu → **Copy to Markdown** puts the whole conversation on the clipboard (title, message count, one numbered block per message with sender, date, new content and attachment names) and the row shows "Thread copied". **Copy to Markdown without names** copies the same text with each sender and recipient replaced by their initials and no addresses. The open email's toolbar carries the same ⋮ menu.
- `inbox.unread` the header's **All / Unread** toggle lists only conversations with an unread message (flat views: unread messages), in every mailbox view and sidebar filter; hidden during a free-text search.
- `inbox.quote-collapse` in a thread, the earlier mail quoted inside a message is folded behind `···` (`details.eo-quoted-thread` in the message's frame); a click opens it, and a search inside the thread opens it when the active match is in it. Standalone messages, forwards and replies written between the quoted lines stay open.
- `inbox.dark-scheme` on the dark theme a light email is adapted (dark canvas, luminance inverted) and one designed dark is left alone, whatever its buttons, header band or logo swap (`src/lib/emailScheme.ts`).
- `inbox.message-actions` every open message of a thread (the latest included; none on folded messages) has a **Reply** button (`[data-testid=thread-message-reply-<id>]`, icon only under 24rem) and a ⋮ (`[data-testid=thread-message-menu-<id>]`, `aria-expanded`) whose items `[data-testid=thread-message-action-<reply|replyAll|forward|delete>]` act on that message. The menu is a disclosure: Tab walks it, Escape or choosing closes it and returns the focus to ⋮; it closes on scroll and resize. No Delete on a message in the Trash or a `local-sent-*` copy. Delete hides the message during the undo window (`organize.undo`); the conversation's only message deletes the conversation. The one reply panel follows the message it answers (see `compose.reply-message`); when that message disappears it falls back to the latest and says so.
- `inbox.columns` the folder sidebar and (split view) the email list resize from the line on their right edge: drag, arrows / Home / End, double-click for the default; a column stops growing when the reading pane reaches 320 px; when the right dock opens or the window narrows, a widened column gives its extra width back (list first, down to its default) and gets it back when the dock closes; a drag saves once, on release; the widths survive a relaunch.

## How to get to it (user POV)

- Sidebar → Views → **Inbox** (default view after launch).
- With more than one account the app opens on **All accounts**; with one, on that account.
- Clicking an account in the sidebar switches the list to that account; **All accounts** merges them.
- A row's ⋮ menu also offers "Open in new tab", "Chat about this thread" and "Copy to Markdown" (the whole conversation on the clipboard, for pasting into another app).
- The list header's **All | Unread** segmented control (`role="radiogroup"`, aria `Show all or only unread emails`).

## Driving it with verify.sh

Preconditions: baseline; account `demo-acct-work` selected (default). `R=$(readlink src-tauri/reports/verify/current)`.

- List renders → `$V wd find 'button=Inbox'` prints one match and `$V wd find '//div[@role="button"][contains(., "Nadia Brunner")]'` prints the first demo row (*How do I add a new email account in EmailOps?*).
- Open → `$V wd shot "$R/inbox-open-before.png"`, `$V wd click '//div[@role="button"][contains(., "Nadia Brunner")]'`, `$V wd shot "$R/inbox-open-after.png"` → `$V wd find 'h1*=How do I add a new email account'` prints the subject and `$V wd exists 'button=Back'` prints `present`.
- Close → `$V wd click 'button=Back'`, `$V wd shot "$R/inbox-close-after.png"` → `$V wd exists 'h1*=How do I add a new email account'` prints `absent` and `$V wd exists 'h2*=Inbox'` prints `present`.
- Categories → `$V wd click 'button=Promotions'` → the row set in `$V wd find 'div[role="button"]'` differs from the Primary one; `$V wd click 'button=Primary'` restores it.
- Remote images → search `Harborlight`, open *Harborlight Weekly: shipping notes* → the page says *Remote images were blocked to protect your privacy.* with **Show images** and **Always trust this sender**; `$V wd js 'document.querySelector("iframe[title=\\"Email content\\"]").getAttribute("srcdoc").match(/<img[^>]*>/)[0]'` prints the `<img>` without its `src`, and the frame's CSP allows only `img-src data: blob: cid:`. Do not click **Show images** (it asks the sender's server). Confirmed live on 30/09/2026.

- Unread → `$V wd click 'button=Unread'` → `$V wd js '[...document.querySelectorAll("[role=radio]")].map(b=>b.textContent+":"+b.getAttribute("aria-checked")).join(",")'` prints `"All:false,Unread:true"`; `$V wd js 'document.querySelectorAll("div[role=button]").length'` prints the unread thread count of the view (6 in `demo-acct-work`'s inbox on a fresh demo DB: Nadia Brunner, Marisol Vega, Juan Ramírez, two BorgBase, Hetzner) and the list ends in *No more emails*. Open the Nadia Brunner row and go **Back**: the row is still listed, now read. `$V wd click 'button=All'` restores the full list.
- Unread on a filter → type `tag:priority=urgent` in the list search + Enter → the toggle is `present` and Unread/All list 1/2 rows; type a plain word (`invoice`) instead → `$V wd exists '[role="radiogroup"]'` prints `absent`.

### `inbox.columns`

Preconditions: baseline. The demo DB ships `inbox_layout = full-width`: switch to **Split view** in Settings → Appearance first and put **Full-width list** back at the end. The handles are `[role=separator]` labelled *Resize the folder list* and *Resize the email list* (the third one, *Resize chat panel*, is the right dock's). Measure with `getBoundingClientRect().width` of `aside.theme-chrome`, the list handle's `previousElementSibling` and `[data-reading-pane]`.

1. Keyboard → focus a handle and dispatch `keydown` `End` / `ArrowLeft` (`$V wd js`). With the right dock open on the 1200 px demo window the reading pane is 180 px, already under 320: End leaves the width alone, ArrowLeft takes 16 px off and saves it.
2. Drag → close the dock (`Close chat panel`), then in three `$V wd js` calls (React needs a turn between them): `pointerdown` on the handle (`new PointerEvent(…, { clientX, button: 0, pointerId: 1, isPrimary: true })`), a series of `pointermove` on `window`, `pointerup` on `window`. Between the moves and the release, `sqlite3 .emailops-demo-data/emailops.db "SELECT value FROM user_preferences WHERE key='layout.list_width'"` still prints the old width and `[data-testid=column-resize-drag-capture]` exists; after the release the row holds the new width and the layer is gone. `__TAURI_INTERNALS__.invoke` is read-only, so the database read is the way to see that a drag writes once.
3. Floor → drag or End until the column stops: `[data-reading-pane]` is exactly 320 px wide; a sidebar drag with the pane at 320 does not move; with room left the sidebar stops at its 420 px maximum.
4. Double-click → `pointerdown` + `pointerup` without moving (no capture layer appears), then a `dblclick` on the handle: the widths go back to 256 / 384.
5. `$V cleanup`, `$V launch` → the handles' `aria-valuenow` show the saved widths.
6. Dock reopened → with the dock closed, End on both handles (sidebar first); then open the dock (`Open chat` in the list header or the rail): the list's `aria-valuenow` drops to 384 before the sidebar's moves, neither goes below its default (256 / 384), the reading pane keeps `max(320, what the defaults leave)` px and the list is not clipped (its right edge ≤ the pane's left edge). The `layout.*_width` rows keep the widened values; closing the dock brings them back.

Live run 17/11/2026 (T-0064, PR #134 takeover): steps 1–5 passed (pane 180 → End no-op; drag 368 → 584 with the DB at 368 mid-drag; pane 320 at every stop; sidebar capped at 420; double-click 256 / 384; 420 / 420 after relaunch); evidence in `src-tauri/reports/verify/20261117-084349/`. Not covered by the floor in that run: reopening the dock (or narrowing the window) after widening the columns left the pane at 0 px and clipped the list's right edge by about 20 px; `fitColumns` (step 6) fixed it afterwards. The wheel handoff over a wide email has no live check: cua-driver's scroll sends keys, not wheel events; the bridge tests in `EmailHtmlFrame.zoom.test.ts` cover it.

Live run 14/10/2026 (T-0014): Unread proven on the work inbox (6 rows), the unified inbox (4 rows under the Primary tab), a `tag:` filter (1 vs 2) and Sent (0 vs 12); opening a thread kept it listed; evidence in `src-tauri/reports/verify/20261014-155030/`.

Live run 11/09/2026: open and close proven on the *Nadia Brunner* and *Marisol Vega · Production bug* rows; evidence in `src-tauri/reports/verify/20260911-141357/`.

### `inbox.message-actions`

Preconditions: baseline. T4 = the first demo thread with at least 3 messages from different senders, found with a read-only query (`sqlite3 .emailops-demo-data/emailops.db "SELECT thread_id, count(*), count(DISTINCT sender_email) FROM emails WHERE is_deleted=0 GROUP BY thread_id HAVING count(*)>=3 AND count(DISTINCT sender_email)>=2 LIMIT 1"`); T1 = a one-message thread. Open T4 and click *Show N more messages* to unfold the middle.

1. Buttons → every expanded message has `thread-message-reply-<id>` and `thread-message-menu-<id>`; a folded one has neither.
2. Menu → click a ⋮: `aria-expanded="true"`, the four items render in `document.body`, the focus is on the first; Escape (`wd keys Escape`) closes it and `document.activeElement` is the ⋮.
3. Reply on a middle message → the panel's `[data-testid=reply-scope]` names that message's sender and date; Reply on the latest moves the same panel (one `reply-scope` in the DOM), text kept.
4. Delete a middle message → it leaves the thread at once and a toast *Message deleted · Undo* appears; **Undo** brings it back. Without Undo the demo's credential-less account refuses after the window: toast *Could not delete the message: …*, the message comes back.
5. Narrow pane → with the right dock open (reading pane 180 px) the Reply buttons are icon only and nothing is clipped.

Live run 17/12/2026 (task-292): steps 1–5 passed on *Re: Production bug: orders stuck in 'processing'* (3 messages, nothing folded behind *Show N more*; expand the two older ones by clicking their rows inside the reading pane, not every `div.border-b.cursor-pointer`, which also matches list rows). Delete → *Message deleted · Undo*, Undo brought it back and no refusal followed; left alone, the window closed into *Could not delete the message: Authentication required — please sign in again.* with the message back. Step 5 was checked by setting the message's `@container` to 300 px (`style.width`): the Reply label goes (`display: none`), the icon stays inside. Evidence in `src-tauri/reports/verify/20261217-124322/`. The sweep covers steps 1–4 (`Inbox/menú ⋮ de un mensaje`, `Inbox/responder a un mensaje concreto`, `Inbox/borrar un mensaje y deshacer`); step 5 is by hand.

## Gotchas

- The message ⋮ closes on any scroll (capture listener), including a scroll of the thread caused by a refresh: in the 17/12 run one `wd click` on an item after `wd click` on ⋮ found the menu closed. Open it and click the item with `wd js` calls back to back.
- The 6-second undo window is shorter than a few `wd` round trips: click Undo in the call right after Delete.

- Rows are thread rows: a thread with replies shows only its latest message's subject (`Re: …`); match on sender + a subject fragment, not on the exact original subject.
- The reading pane's exit is **Back** (`button=Back`, title "Back to inbox"), not a Close button; "Close chat panel" belongs to the chat panel.
- Opening a thread did **not** flip `is_read` on an older unread message of that thread in the live run; do not use `emails.is_read` as this feature's side-effect proof without first checking what the app marks.
- Off-Space window (`document.visibilityState` is `hidden`): the toggle's `transition-colors` never finishes, so a screenshot can show the old option highlighted while `aria-checked` is already right. Read `aria-checked`, not the colour.
- An empty Unread list says *No unread emails* only when no sync is running: *Syncing emails...* wins, and on the demo instance the credential-less accounts can keep a sync up for a while (Sent stayed on it in the 14/10 run).
- The list is virtualised; a row far down needs a scroll (`$V wd js 'document.querySelector("[data-virtual-list], main").scrollBy(0, 800)'` or cua-driver `scroll`) before it is clickable.

| Case | Test kind |
|---|---|
| list queries, thread order, soft delete, mailbox state, redownload | unit (`db::emails::*`, `services::emails::*`) |
| HTML sanitising, remote content blocking (images, background images, media) | unit + vitest (`util::html`, `emailFormatting`, `EmailHtmlFrame.*`, `EmailPreviewById.*`) |
| list preview without HTML entities: decoder, Gmail and IMAP snippets, one-time repair of stored ones | unit (`util::html::decodes_*`, `sync::gmail::*snippet*`, `sync::imap::*snippet*`, `db::emails::snippets`) |
| stale responses, auto-select, navigation | vitest (`emailStore.*`, `Inbox.*`) |
| quoted history: every client's markup, forwards, interleaved replies, plain text, search inside a fold | vitest (`src/lib/emailQuoteCollapse`, `EmailBody.quoteCollapse`, `EmailHtmlFrame.search`) + e2e (`Inbox/cita plegada en un hilo`; the click inside the sandboxed frame is by hand) |
| light or dark design under the dark theme | vitest (`src/lib/emailScheme`); e2e n/a: the plan is a pure function of the HTML |
| per-message buttons and ⋮ menu (disclosure, focus, overlay count, no Delete in Trash / local sent copy), delete routing, hidden while pending, panel retarget | vitest (`MessageActionsMenu`, `ThreadEmailItem.actions`, `EmailView.messageActions`, `composerSession`) |
| unread filter: list + count + filters SQL, thread-level read dot, toggle, refetch | unit (`db::emails::crud` / `search` / `mailbox_state` `*unread*`, `services::emails::list_tests`) + vitest (`emailStore.unreadOnly`, `useEmails`, `Inbox.unreadToggle`) |
| lists, threads, read state, deletes against the in-memory DB | integration (`*email*`, `*thread*`, `*mailbox*`, `mark_as_read_*`) |
| email command arguments | contract (`src/lib/apiContract/inbox.api.test.ts`) |
| list, open, back, row menu, remote images blocked, Sent / Spam / Deleted / Attachments views | e2e (`Inbox/*`, `Vistas/*`) |
| column widths: limits, reading-pane floor, fit to a shrinking space, drag saved once, keyboard, double-click | vitest (`src/lib/columnResize`, `ColumnResizeHandle`, `useColumnSpace`) |
| eval | n/a: reading mail has no model reply of its own; questions about an open thread are chat evals (`thread_*`) |
