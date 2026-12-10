# Chat with the inbox

The chat panel is docked on the right of the inbox and answers questions about the
selected account's mail with the local model, listing the emails it used as sources.
With a thread open, the panel grounds the answer in that thread (chip "USING AS CONTEXT").

## Sub-features

- `chat.panel` "Close chat panel" hides it; the inbox header's single chat button re-docks it (labelled "Open chat panel" while closed, "New chat" while open). The sidebar **Chat** entry opens the full-screen view.
- `chat.ask` typing a question and pressing Send streams an answer.
- `chat.sources` the answer lists sources; each has an "Open email" action.
- `chat.showInList` below the sources, "Show in email list" (`data-testid="chat-show-in-list"`) fills the inbox search box with `id:` operators for the emails the answer cites (`[n]` markers and `email://` links, not every retrieved source) and filters the list to them.
- `chat.new` "New chat" starts an empty conversation.
- `chat.persist` conversations and messages are written to `chat_conversations` / `chat_messages`.
- `chat.viewContext` every turn from the panel carries what is on screen (`view/<mode>`, `settings/<tab>`, or `form/<id>` plus that form's values), so "esto"/"aquí" resolve. Validated backend-side; an unknown token is dropped, never prompted.
- `chat.fillForm` a request to CREATE something the app has a form for ("crea una lens de facturas con importe y fecha") gets the query planner's `{"form": "<id>"}` verdict: no retrieval, no tool loop, one focused completion fills the fields and the real form opens **non-blocking** with them in it. The user saves it; the chat never writes.
- `chat.starters` an empty conversation (panel and full view) lists suggested requests (`data-testid="chat-starter"`): today, the newest thread where someone else wrote last ("Unanswered: …"), a recent correspondent (someone other than the unanswered one when possible), a recent thread, this week and "Write a draft", then "Something else…" (`chat-starter-other`). They come from inbox mail of the last 30 days in the chat's categories, in threads the user also wrote in (`get_chat_starters`, no model call). In the docked panel, while the open thread's context chip is armed, the list is about that thread instead: "Summarise this thread", "What do they need from me here?" and "Draft a reply" (fills the input). Clicking sends; "Write a draft" fills the input; "Something else…" focuses it and keeps its text; ↑/↓ move between rows.
- `chat.draftContext` with a compose tab active or an inline reply / reply-all open, the panel shows a draft chip above the input (subject · "new email" / "thread + your reply" / "your reply", USING AS CONTEXT) and each turn carries the draft (subject, To, Cc, the user's text without the signature) as read-only context. The chip is a toggle: off, it stays muted with "Use the draft you are writing as context" and the thread chip comes back. While any composer is open the backend refuses `generate_email_draft` (trace: `generate_email_draft (refused: draft open)`). Forwards and the compose modal never offer a draft.
- `chat.modelNotReady` with AI on and the configured chat model not on disk, the panel and the full view show `data-testid="ai-not-ready-notice"` above a disabled input (starters disabled too): the download's percentage while it runs, **Resume** for an interrupted one, a download button with the size when it never started, or a pointer to Settings → AI when the model is not in the catalog. It follows `get_chat_model_status` and the `model-download-progress` events.
- `chat.wrongAnswer` every finished answer offers "This answer isn't right" (`data-testid="chat-mark-wrong"`). It asks for the reason first (`chat-wrong-reason` / `chat-wrong-submit`), then runs an ordinary corrective turn; the rejected answer stays in the conversation marked (`chat-rejected-note`).

## How to get to it (user POV)

- Open by default on the right. Sidebar → AI Features → **Chat**, or the header's chat icon (`Open full chat view`) for the full-screen view.
- From a thread row's ⋮ menu: "Chat about this thread".

## Driving it with verify.sh

Preconditions: baseline; AI enabled (`make cli-demo ARGS="doctor --json"` shows `aiEnabled: true`); no other process holding most of the GPU memory. Handles confirmed present on 11/09/2026: `aria/Close chat panel`, `aria/New chat`, `button=Send`, `aria/Open full chat view`, textarea placeholder `Ask about your emails…`.

- Draft as context (driven live 12/11/2026, sweep step `Chat/borrador como contexto`) → `$V wd click 'button=Compose'`, `$V wd type 'input[placeholder^="Email subject"]' 'Q3 plan'`, `$V wd click 'button[title="Open in tab"]'`, then type into the tab's editor with `document.execCommand("insertText", …)` on the visible `.ProseMirror` (tiptap ignores a value written into the DOM; `wd js` takes one expression, wrap statements in an IIFE). The chips are `button[aria-pressed]`: `$V wd js '[...document.querySelectorAll("button[aria-pressed]")].map(b=>b.innerText)'` prints `Q3 plan · new email USING AS CONTEXT`. Clicking it switches it off (`aria-pressed="false"`, `USE THE DRAFT AS CONTEXT`) with the subject still drawn (`span.font-medium` wider than 0). An inline reply with text on a demo thread shows `Re: … · thread + your reply` and no thread chip; switching it off brings the thread chip back. Discard the tab with **Discard** twice (button, then the dialog's).

- Ask → `$V wd type 'textarea[placeholder^="Ask about your emails"]' 'Which clients are asking about Ollama?'`, `$V wd click 'button=Send'`, then poll `$V wd find '*=Sources'` every 5 s for up to 60 s and `$V wd shot "$R/chat-answer.png"` → `$V wd find '*=Ollama'` prints lines from the answer.
- Persisted → `sqlite3 .emailops-demo-data/emailops.db "select count(*) from chat_messages where role='assistant'"` grew by one versus before the drive.
- Show in list → after an answer, `$V wd text '[data-testid="chat-show-in-list"]'` ("Show in email list" for one cited email), `$V wd click '[data-testid="chat-show-in-list"]'` → `$V wd js 'document.querySelector("input[placeholder^=\\"Search…\\"]").value'` prints `id:demo_…` and the list holds only the cited rows. Live run 17/09/2026: the Ollama question cites one of 9 sources → one row (Kwame Boateng).
- A link in an answer → the sweep seeds a turn with SQL (`Chat/enlace del chat pide confirmación`), opens it in the full chat view and clicks the link → `[data-testid="external-link-open"]` shows the real address with the focus on **Cancel**; Escape closes it. Never click **Open in browser**.
- New chat → `$V wd click 'aria/New chat'` → `$V wd exists '*=Sources'` prints `absent`.
- Starters → `$V wd click 'aria/New chat'`, then `$V wd js '[...document.querySelectorAll("[data-testid=chat-starter],[data-testid=chat-starter-other]")].map(b=>b.textContent)'` prints six rows, including "What has Marisol Vega written to me?" and "Summarise “Mobile nav overlapping the footer”" on the demo persona. `$V wd click 'button*=Write a draft'` → `$V wd js 'document.querySelector("textarea").value'` prints `"Write a draft for "`; `$V wd click '[data-testid="chat-starter-other"]'` → `document.activeElement.tagName` is `TEXTAREA`. Driven live 22/10/2026 in the panel and the full view.
- Close / reopen → `$V wd click 'aria/Close chat panel'` → `$V wd exists 'button=Send'` prints `absent`; `$V wd click 'aria/Open chat panel'` brings it back.
- Fill a form → ask "crea una lens para seguir las facturas de mis proveedores con el importe, la fecha y el proveedor", then poll `$V wd exists '[data-testid="lens-create-name"]'` for up to 120 s. `$V wd js 'document.querySelector("[data-testid=\"lens-create-name\"]").value'` prints the name the model wrote; `$V wd js '[...document.querySelectorAll("[data-testid=\"lens-create-column-key\"]")].filter(i=>i.value.trim()).length'` prints how many columns it filled (≥2 for that request).
- Chat still usable behind the form → with the form open, `$V wd js 'const t=document.querySelector("textarea[placeholder^=\"Ask about your emails\"]"),r=t.getBoundingClientRect();document.elementFromPoint(r.left+r.width/2,r.top+r.height/2)===t'` prints `true`. This is the whole point of `nonBlocking`: a normal modal would sit on top and swallow the click.
- Wrong answer → after an answer, `$V wd click '[data-testid="chat-mark-wrong"]'` → `$V wd js 'document.querySelector("[data-testid=\"chat-wrong-submit\"]").disabled'` prints `true` (no reason yet). Type a reason into `[data-testid="chat-wrong-reason"]`, click submit → `$V wd exists '[data-testid="chat-rejected-note"]'` prints `present` and the reason appears as a new user turn.

## Gotchas

- First answer loads the model: allow up to 60 s and poll rather than sleeping blind; the textarea shows "Waiting for reply…" while streaming.
- The developer's own instance may hold a 35B model in GPU memory; a demo answer then fails or crawls. Check `<run>/app.log` for `Decode Error` / out-of-memory and report it as unreachable, not as a chat bug.
- The CLI path (`make cli-demo ARGS="chat '…' --json --trace"`) is the cheaper cross-check for answer content; the UI proof is for the panel, streaming and sources rendering.
- Chat searches the categories shown under the input ("Search: Primary, Updates" by default).
- The form-fill step needs Lenses enabled (`lenses_enabled`); with the feature off the planner still routes to the form but the Lenses view is not reachable, so the sweep step reports SKIP rather than FAIL.
- An open form is a hint, never a gate: with "Crear Lens" on screen an ordinary mailbox question must still be answered from the mailbox. That boundary is pinned by `an_open_form_does_not_hijack_a_mailbox_question` in the planner eval, not by the sweep — it is cheaper to measure there.
- The mailbox starters depend on the demo dates: they only show when the demo DB holds mail from the last 30 days that the persona replied to (`ensure_demo_db.sh` regenerates it relative to today). With none, only the fixed rows show — that is the designed fallback, not a failure.
- In a backgrounded window the "Write a draft" prefill may leave focus on the button: the input takes focus in a `requestAnimationFrame`, which WebKit throttles off-screen. Assert the textarea value, not the focus.
- "This answer isn't right" runs a NEW turn; it never replaces the rejected bubble. A sweep step that asserts the old answer disappeared is wrong.
- `chat.modelNotReady` is not in the sweep: the demo instance has its chat model on disk. `AiNotReadyNotice.test.tsx` and `ChatPanel.modelNotReady.test.tsx` (panel and full view, input and starters disabled) cover it; to see it live, point a throwaway data dir at a catalog model that is not downloaded and do not press its download button.
