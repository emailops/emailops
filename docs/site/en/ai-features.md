---
title: 'AI features'
description: 'Chat with your mailbox, generate replies, classify mail, extract tasks — all running on a model you control.'
weight: 40
nav:
  choosing-a-backend: settings/ai
  openai-compatible-server: settings/ai
  the-model-catalog: settings/ai
  performance-knobs: settings/ai
  chat-with-your-mailbox: view/chat
  ai-drafts: settings/aidrafts
  classification: settings/classification
  tag-board: view/tagboard
  semantic-search: settings/aisearch
  translation: settings/aitranslation
  tasks: settings/tasks
  memory: settings/memory
  lenses: settings/lenses
  turning-it-all-off: settings/ai
---

<!-- claim:ai-intro-1 -->
Every AI feature below runs through whichever backend you selected, and each one can be
turned off individually. With the default in-app backend, no prompt or email ever leaves
your machine.

## Choosing a backend {#choosing-a-backend}

<!-- claim:ai-choosing-backend-1 -->
**Settings → AI Backend & Models** controls where inference happens:

- **In-app** — an embedded llama.cpp runtime. Nothing to install and no daemon; once
  the model is downloaded, answering makes no network traffic. This is the default. It uses your GPU automatically where there is one —
  Metal on Apple Silicon, Vulkan on Windows and Linux — and the CPU where there is not. On a
  Mac it requires Apple Silicon (M1 or newer); on an Intel Mac it stays unavailable. <!-- claim:ai-choosing-backend-2 -->
- **Ollama** — an Ollama server you already run at `http://localhost:11434`. Useful
  if you keep a shared model library. Note that on an Intel Mac it gets no GPU acceleration
  either, so it will be slow. <!-- claim:ai-choosing-backend-3 -->
- **OpenRouter (remote)** — a paid cloud API. Requires an API key, supports a monthly budget
  cap, and sends email content to a third party — so it stays off unless you enable it. Its
  panel shows what the current period has spent against that cap, with **Start a new period**
  to reset the count. <!-- claim:ai-choosing-backend-4 -->
- **OpenAI-compatible** — a server you already run that speaks the OpenAI API: LM Studio,
  vLLM, llama.cpp's `llama-server`, LiteLLM or a proxy. Chat goes to that server and, unless
  you choose otherwise, so does the email index; see
  [an OpenAI-compatible server](#openai-compatible-server). <!-- claim:ai-choosing-backend-5 -->

### An OpenAI-compatible server {#openai-compatible-server}

<!-- claim:ai-openai-compatible-1 -->
Enter the **Server URL** — for example `http://localhost:1234/v1` for LM Studio or
`http://localhost:8080/v1` for `llama-server` — and an API key only if the server asks for
one. **Load models** lists the models the server serves; you can also type a model id.
**Test** sends one short request to the server you typed before anything is saved. The key is
kept in the system keychain, apart from the OpenRouter key, and **Remove the saved key**
deletes it.

<!-- claim:ai-openai-compatible-2 -->
Plain `http://` is accepted only for this computer (`localhost`, `127.0.0.1`, `::1`). A server
on another machine needs `https://`, even on your home or office network, and a URL with a
user name or password in it is refused. To reach a machine on your network without https,
forward its port with an SSH tunnel (`ssh -L 8080:localhost:8080 <host>`) or reach it over
Tailscale, so it appears on `localhost`, and use the `http://localhost` URL.

<!-- claim:ai-openai-compatible-3 -->
Saving a server that is not on this computer first asks you to confirm that the text of your
emails, your chat questions and your drafts will be sent to it, and that EmailOps cannot control
what that server keeps or trains on. It asks again whenever the URL moves to another host.

<!-- claim:ai-openai-compatible-4 -->
**Email index (Embeddings)** picks where semantic search computes the Embeddings of your mail:
**This server** (the default, so your mail goes to one place), the
**In-app model (on this computer)** (offered only where the in-app backend can run) or
**OpenRouter**, which brings back the monthly budget and
**Zero data retention only** controls for it. An embedding model on the server is checked when
you save, and one that returns no vectors the index can hold is refused. Changing it rebuilds
the index, after asking.

<!-- claim:ai-openai-compatible-chunks -->
With **This server**, **Chunks per Embeddings request** (1 to 64, default 1) sets how many pieces
of email text go in one request to the server, so a large mailbox is indexed in fewer requests.
If the server refuses a request that carries several, its chunks are sent again one at a time and
the Logs panel says so.

<!-- claim:ai-openai-compatible-5 -->
**Context size (tokens)** tells EmailOps how much the model can read at once. Leave it at 0 to
use what the server reports: vLLM, LM Studio and `llama-server` say how much context they loaded
the model with. A size set here is capped by the one the server reports; when the server says
nothing, chat uses the size set here, or assumes 8192. Replies wait up to five minutes for their first word while a local server reads a
long prompt, and reasoning that a model writes inline is left out of the answer. EmailOps asks the server to skip a
reasoning model's thinking on its short internal calls; vLLM and `llama-server` honour that, LM
Studio does not, so with a reasoning model there turn its thinking off in the model's settings.

<!-- claim:ai-openai-compatible-6 -->
Test and Save show the context size chat will use and where it comes from, and warn when it is
below 16384 tokens, where chat works cut down. LM Studio loads a model on demand with the context
length saved for that model, so raise it there, not only here. A request that is still longer
than the server accepts fails with a message that says so.

### The model catalog {#the-model-catalog}

<!-- claim:ai-choosing-backend-model-catalog-1 -->
The in-app backend downloads models from a curated catalog, each pinned to a verified
checksum:

<!-- generated:model-catalog -->
| Model | Download size | Memory EmailOps asks for |
|---|---|---|
| Qwen 3.5 4B | ~3.0 GB | 8 GB |
| Qwen 3.5 4B Q8 | ~4.6 GB | 12 GB |
| Qwen 3.5 9B | ~5.7 GB | 16 GB |
| Gemma 4 12B Instruct | ~6.7 GB | 16 GB |
| Qwen 3.5 27B | ~17.6 GB | 24 GB |
| Qwen 3.6 35B A3B | ~22.4 GB | 32 GB |
| Nomic Embed Text v1.5 *(embeddings, bundled)* | ~84 MB | 1 GB |
<!-- /generated:model-catalog -->

<!-- claim:ai-choosing-backend-model-catalog-2 -->
The right-hand column is the memory EmailOps asks for before it offers a model — a
deliberately generous margin, not what the model uses. Measured peak while answering, at the
context size a 16 GB Mac gets: about 3.7 GB for Qwen 3.5 4B, 4.3 GB for its 8-bit build,
5.6 GB for Qwen 3.5 9B and 7.1 GB for Gemma 4 12B. **Which** memory it has to fit in depends
on your hardware:

- **Apple Silicon** — unified memory, shared between CPU and GPU, reached through Metal.
  Compare the figure against your Mac's total memory. <!-- claim:ai-choosing-backend-model-catalog-3 -->
- **A GPU on Windows or Linux** — the card's **VRAM**, not your system RAM, reached through
  Vulkan. An 8 GB card runs the 8 GB row and nothing above it, however much RAM the machine
  has. <!-- claim:ai-choosing-backend-model-catalog-4 -->
- **No GPU** — system RAM, on the CPU. It works; it is just slower. <!-- claim:ai-choosing-backend-model-catalog-5 -->

<!-- claim:ai-choosing-backend-model-catalog-6 -->
One model carries a
**Recommended** badge, chosen for the machine you are on: EmailOps looks at your system memory
and, if you have a discrete graphics card, at its memory too, then suggests the largest model
that fits comfortably. A laptop and a workstation will therefore see different suggestions.
Bigger models answer better and run slower, so the badge is a starting point rather than a
rule. Full requirements are in [Installation](../installation/#with-local-ai).

### Performance knobs {#performance-knobs}

- **Keep model loaded** — how long the model stays resident between turns (default 30
  minutes). Higher values skip the slow reload; `0` evicts it immediately and frees the
  memory for other apps. <!-- claim:ai-choosing-backend-performance-knobs-1 -->
- **Context window** — how many tokens the model can attend to per turn. Larger fits more
  retrieved email, and costs more memory — this is the knob to turn down first when a model
  only just fits. <!-- claim:ai-choosing-backend-performance-knobs-2 -->
- **Thinking mode** — chain-of-thought reasoning on supported models. Slower, more accurate,
  and you can show or hide the reasoning trace. <!-- claim:ai-choosing-backend-performance-knobs-3 -->
- **Limit AI processing** — caps what embedding and classification cover: every email of
  an account up to an email limit (1000 by default), and for larger accounts only mail
  newer than a day limit (365 days by default). <!-- claim:ai-choosing-backend-performance-knobs-4 -->

## Chat with your mailbox {#chat-with-your-mailbox}

<!-- claim:ai-chat-mailbox-1 -->
Ask questions in natural language — *"what did the lawyer say about the contract?"*,
*"summarise this thread"*, *"who still owes me an answer?"* — and get an answer with the
source emails cited. Answers stream in as they are generated. **Show in email list**, under
an answer, puts exactly the emails it cites into the email list, so you can open and work
through them.

<!-- claim:ai-chat-mailbox-2 -->
Chat lives in a resizable panel docked to the right of the inbox, so you can keep reading
while you ask; there is also a full-page view for longer sessions. With an email open the
panel offers that thread as context via a removable chip: questions about that email are
answered from the thread, while a question about the rest of your mailbox (*"what came in
today?"*) still searches it. That context applies to a single question and is never saved
onto the conversation, so you can move between emails inside one chat.

<!-- claim:ai-chat-mailbox-16 -->
With a PDF or a Word document (.docx) open in a tab, or selected in **Attachments**, the chip
offers that document instead, and chat answers from its text. A new conversation then suggests
**Summarise this document**, **Key points, dates and amounts** and **Ask about this document**. A
document too long for the model's context window is read in parts, and the answer is built from
notes on every part.

<!-- claim:ai-chat-mailbox-18 -->
While you write an email in a compose tab, or a reply or reply-all under the open email, the
chip offers that draft instead: its subject, recipients and your own text, without the
signature. Ask *"did I answer everything?"* or *"make it shorter"* and chat answers from the
draft; an improved version comes back as text in the answer, for you to copy into the draft.
Chat never changes the draft, and while it is open it does not write another one. Switch the
chip off to ask about the thread alone. A draft too long for the model's context window gets
a note saying so, not a review of its start.

<!-- claim:ai-chat-mailbox-17 -->
An empty conversation lists **Suggested requests** drawn from your mailbox, such as today's
summary or a thread still waiting on your reply, plus **Something else…** to type your own.

<!-- claim:ai-chat-mailbox-3 -->
Chat searches one account at a time, and a picker names which one — so an answer is never
silently drawn from the wrong mailbox. Each account keeps its own conversation for as long
as the app is open, so switching accounts returns you to where you left off rather than to
a blank chat.

<!-- claim:ai-chat-mailbox-15 -->
Type **/clear** and press Enter to start a new conversation. It is handled in the app
itself — nothing is sent to the model, so it costs no time and no tokens.

<!-- claim:ai-chat-mailbox-10 -->
Chat also answers questions about EmailOps itself — *"how do I connect Ollama?"*, *"where is
my data stored?"*, *"what does the Tag Board show?"* — from these guides, in your language,
without searching your mailbox. The answer links the guide section it used, and following
the link opens the matching setting or view. With an email open as context, chat answers
from that thread only, so remove the chip to ask about the app. Turn this off with
**Answer questions about EmailOps** in **Settings → AI Backend & Models**; chat then only
knows your mailbox.

<!-- claim:ai-chat-mailbox-11 -->
Every answer has a **Show reasoning** panel that lists what happened, in order: which route
the question took and what decided it, the query planner, the mailbox search, the guide
sections used, each model call with its timing, and each tool call with its arguments and
result.

<!-- claim:ai-chat-mailbox-12 -->
**Research** mode is for questions that need every matching email rather than the few a
normal answer reads — *"list every invoice from this year"*, *"how many clients asked for a
quote?"*. It first estimates how many emails it would read and how long that takes, and asks
before a large run. The estimate also shows the search it ran — sender, dates, words — so
you can tell whether it makes sense, even when it found nothing. It then reads them in batches, and lists and counts come out exact, with
a link to each matching conversation. **Cancel research** stops a run.

<!-- claim:ai-chat-mailbox-13 -->
Ask for something the app has a form for — *"create a Lens that tracks supplier invoices with
amount and date"* — and the real form opens with the fields filled in, for you to review and
save. Chat never creates anything by itself.

<!-- claim:ai-chat-mailbox-14 -->
**Stop generating** ends an answer while it is being written; what was already shown is kept.

<!-- claim:ai-chat-mailbox-4 -->
Under the hood, chat combines retrieval (semantic search over your embedded mail) with
tool calls (direct lookups against the database). The routing mode is configurable:

- **Always RAG first** — the default; retrieve context, then answer. <!-- claim:ai-chat-mailbox-5 -->
- **Auto** — a heuristic decides per question whether to retrieve first. <!-- claim:ai-chat-mailbox-6 -->
- **Always tools first** — skip retrieval and start from structured lookups. <!-- claim:ai-chat-mailbox-7 -->

<!-- claim:ai-chat-mailbox-8 -->
In every mode the tools stay available; the mode only decides whether retrieval runs before
the answer.

<!-- claim:ai-chat-mailbox-9 -->
Advanced users can edit the system prompt and the retrieval prompts (query rewriting,
reranking) in **Settings → AI Backend & Models → Chat prompts**.

## AI drafts {#ai-drafts}

<!-- claim:ai-ai-drafts-1 -->
An **AI Draft** button next to Reply All writes a reply grounded in the thread you are
looking at. Configure a **persona** (one sentence on who the AI writes as) and a **writing
style** — or replace the whole prompt template. Drafts land in
the composer for you to review before anything is sent.

<!-- claim:ai-ai-drafts-2 -->
A draft reads the thread up to the message you are answering, never the replies that came
after it. You can tell the AI what to say before it writes, and **Regenerate** writes it again.

<!-- claim:ai-ai-drafts-3 -->
Above the text of a new email, a reply or a reply-all, the **Instructions for AI** box tells
the AI what you want: what you type there is never sent and never saved with the draft.
**Generate with AI** writes the email from them; in a new email, the text you already wrote is
background for it. **Polish** edits the text you wrote as the instructions say and keeps its
facts and meaning. It works on plain text, so it is not offered while the text holds a link
or an image. While the AI works, the text and **Send** are locked; if it fails or takes
longer than two minutes, your text stays as it was. Instructions or text too long for the AI
are refused with how much to shorten them, never cut.

## Classification {#classification}

<!-- claim:ai-classification-1 -->
Every incoming email is tagged along three axes — **priority**, **intent** and **topic** —
so the inbox effectively sorts itself and smart filters have something to filter on. The chat
reads them too: asking for urgent mail lists only mail tagged urgent, and says so when there is none.

<!-- claim:ai-classification-2 -->
Classification works in two layers:

1. **Rules** match on sender or subject patterns (`*@*.beehiiv.com`, `*invoice*`) and assign
   tags instantly, with no model call. <!-- claim:ai-classification-3 -->
2. **The model** handles everything the rules do not, using an instruction prompt you can
   edit. <!-- claim:ai-classification-4 -->

<!-- claim:ai-classification-5 -->
You control which Gmail categories are classified, can reclassify everything after changing
the prompt, and can catch up on unclassified mail on demand. Mail in **Spam** and **Trash** is
not classified. If the model answers with a tag outside your own list, the message gets
`notification` or `operations` instead, and Logs shows a warning.

## Tag Board {#tag-board}

<!-- claim:tag-board-dimensions -->
The **Tag Board** (under **Views** in the sidebar, next to the inbox) turns those tags into a
board. Pick one dimension — **Company**, **Priority**, **Intent** or **Topic** — and every
tag value becomes a block listing its threads; in **All accounts** you get one block per
account and tag. A thread sits in exactly one block, under the tag of its most recent
classified message.

<!-- claim:ai-tag-board-2 -->
Blocks are ordered by how much attention a tag actually gets — how often you reply to and
read its threads, weighted towards recent activity — with promotions and notifications
ranked last. The smart filters in the sidebar follow the same order. Drag blocks to reorder
them (the order is remembered per dimension), hide a tag from its ⋮ menu — the next tag moves
up to take its place, and the filter leaves the sidebar too — and bring hidden tags back with
the **Show hidden tags** link.

<!-- claim:tag-board-toolbar -->
The toolbar narrows the board by time (**Today**, **Yesterday**, **Last 7 days**, or a custom
date range), by Gmail category, by tag name, and with the same **Hide junk messages** switch
as the inbox; two icons set the block width. Clicking a card opens the thread in the reading
pane, its ⋮ menu offers the same actions as an inbox row, and the chat icon in the reading
pane starts a conversation with that thread as context.

<!-- claim:ai-tag-board-4 -->
The board needs classification: it is empty until mail has been tagged, and it is not shown
while AI features are off.

## Semantic search {#semantic-search}

<!-- claim:ai-semantic-search-1 -->
Emails are embedded so search can match meaning, not just keywords — describe what
you remember and EmailOps finds it. This also powers the retrieval step in chat. Pick which categories get embedded, and rebuild the index from scratch after
changing the embedding model, in **Settings → AI Search**.

<!-- claim:ai-semantic-search-2 -->
With the two local backends, embedding happens on your machine. With an OpenAI-compatible
server it happens where its **Email index (Embeddings)** setting says. With OpenRouter it happens
only if you pick an **Embedding Model** in its panel: the text of every email that gets
indexed, and of every search and chat question, is then sent to OpenRouter and counts against
the monthly budget. With none picked, semantic search is off and search is keyword-only. The
model is checked when you save, and one that does not produce the 768-dimension vectors the
index needs is refused.

<!-- claim:ai-semantic-search-progress -->
**Settings → AI Backend & Models** shows the **Email index**: how many emails are still waiting to
be indexed, counted with the categories and the age limit indexing uses, and, while indexing runs,
about how many it gets through per minute, measured over the last two minutes. The pace appears
once indexing has run for ten seconds, and falls while nothing is being indexed.

## Translation {#translation}

<!-- claim:ai-translation-1 -->
Translate buttons appear on emails written in another language and in the compose window.
The translation prompt is editable like the others.

## Tasks {#tasks}

<!-- claim:ai-tasks-1 -->
*Experimental.* EmailOps scans mail for action items, commitments and deadlines and collects
them in a Tasks panel. Because real commitments usually live in what **you** wrote, there is
a "learn only from emails I wrote" mode. You can exclude senders and tags (newsletters are
excluded by default), cap tasks per email, limit how far back extraction goes, and backfill
older mail on demand. Mail in **Spam** and **Trash** is left out.

<!-- claim:ai-tasks-2 -->
Turn it on in **Settings → AI Tasks** with **Extract tasks from emails**; the tasks it finds
then appear under **Tasks** in the sidebar.

## Memory {#memory}

<!-- claim:ai-memory-1 -->
*Experimental.* Facts the assistant learns about your contacts, domains and projects are
stored as long-term context so chat does not start from zero every time. Candidate facts are
scored and promoted past a threshold; low-scoring ones expire. Everything it has learned is
inspectable, and the whole subsystem has a master off switch.

<!-- claim:ai-memory-2 -->
Turn it on in **Settings → AI Memory** with **Let the assistant remember facts**; what it has
learned is listed under **Memory** in the sidebar.

## Lenses {#lenses}

<!-- claim:ai-lenses-1 -->
Schema-typed views over your mailbox — saved, AI-extracted structured
projections (think "all invoices with amount and due date") that you create and run from the
sidebar. A row you exclude stays out of the view; **Show excluded rows** brings them back into
sight so you can include one again.

<!-- claim:ai-lenses-2 -->
Lenses are on by default: create and run individual lenses from the **Lenses** entry in the
sidebar. Turn them off in **Settings → AI Lenses**.

<!-- claim:ai-lenses-3 -->
A Lens can be limited to chosen **Folders** of an account, custom IMAP folders included.

<!-- claim:ai-lenses-4 -->
In a Lens's settings, **Test** shows how many emails the filters you are editing match and the
three most recent ones, before you save. Changing the columns or the prompt marks the extracted
rows as out of date, and the next **Run backfill** extracts them again, keeping the values you
edited by hand. Long values are cut to three lines in the table; **more** shows the rest.
Clicking the subject of a row opens its email beside the table, in the same reading pane as the inbox, attachments included;
**Open in the inbox** at the top of the pane shows it in the inbox instead.

<!-- claim:ai-lenses-5 -->
**Chart** draws a bar chart above the table: one bar per week, month or year (month by default, in
your local time), counting the rows or adding up a number or currency column, optionally only the
rows where a text or choice column has one of the values you tick. It covers every row of the Lens that the table's column filters keep, not only the rows loaded in
the table, and is saved with the Lens. Amounts in different currencies are never added up: each currency gets its own bars, side by
side in its own colour, up to three; amounts in further currencies are left out and named below
the chart, and so are amounts without a currency.
**Remove chart** takes it away.

<!-- claim:ai-lenses-6 -->
A Lens reads the email and the text of the PDFs attached to it that are already on this computer
(downloaded, stored with the email, or saved by an attachment rule), so an invoice whose amount is only in the attached PDF still
fills its columns. To read a row extracted earlier again, use **↻** at the end of the row.

## Skills {#skills}

<!-- claim:ai-skills-1 -->
A skill is a saved procedure the chat follows for one kind of request — how
you want a weekly summary laid out, how to answer a supplier. Each skill is a folder in the app's
data folder, `skills/<name>/SKILL.md`: a short header with a `name` (the folder's name) and a
`description` of what it does and when to use it, then the instructions in Markdown. Nothing about a
skill reaches the chat's prompt until you invoke it. Nothing in a skill folder is ever run.

<!-- claim:ai-skills-2 -->
Skills are on by default. Turn them off in **Settings → AI Skills** with **Enable skills**; the
**Skills** entry then leaves the sidebar.

<!-- claim:ai-skills-3 -->
The **Skills** view lists every skill with its own switch and opens the selected one's
`SKILL.md` in an editor. **New** creates a skill from a template. **Save** writes it back, and
refuses text the chat could not load or a file another editor changed since you opened it;
changing the `name` in the file renames the skill. **Delete** moves it to `skills/.deleted`,
where it can be restored by hand.

<!-- claim:ai-skills-4 -->
A skill runs only when you ask for it: start the message with `/` and the skill's name
(`/weekly-report last week`; `/a /b` applies both). The chat never picks one on its own. Typing
`/` lists your enabled skills. The reasoning trace names the skill a turn followed.

<!-- claim:ai-skills-5 -->
EmailOps also includes a few reviewed skills. **Settings → AI Skills** lists them with a name, a
description and a switch, even while skills are off; switching one on then offers to turn skills
on. In the **Skills** view, selecting one shows its full text, read-only, so you can read it before
you use it. They are off until you switch them on, and one that is on works like any other skill.
They are part of the app: nothing is downloaded or added to the `skills` folder, and their text can
change with an app update. The **Skills** view also links to the guide for contributing a skill to
the public repository.

<!-- claim:ai-skills-6 -->
**Edit a copy** turns an included skill into one of your own under `skills/<name>/`, keeping its
switch as it was, and is refused if a skill with that name already exists. When one of your skills
has the same name as an included one, the chat uses yours and the included one stays inactive. App
updates never change your skills, and they move with the data folder. Deleting the data folder
deletes them.

<!-- claim:ai-skills-7 -->
More skills, and the way to share your own, are in the
[EmailOps skills repository](https://github.com/emailops/emailops-skills). It also has skills for
Hermes, Claude Code and other agents that reach your mail through `emailops-cli`.

## External tools (MCP) {#external-tools}

<!-- claim:ai-external-tools-1 -->
The chat can call tools that other apps publish through an MCP (Model Context Protocol) server — a
notes app, a ticket tracker, a CRM. In **Settings → External tools**, add a server with a name, its
URL and, if it asks for one, an access token. Only servers reached over HTTP are supported:
`https://`, or plain `http://` for a server on this computer. The URL and the token are kept in the
system keychain and are never shown again. **Edit** changes a server's name, address or token; a
field left blank keeps what is stored. A new address removes the tools stored for that server, so
refresh them and choose again.

<!-- claim:ai-external-tools-2 -->
**Refresh tools** fetches what the server offers and stores it. Every tool starts switched off: read
its description and the arguments it accepts, then switch on the ones the assistant may use. The
chat reads the stored copy, not the server: when a later refresh finds that a tool you switched on
has a new description or new arguments, the tool is switched off and marked **changed** until you
switch it on again. The descriptions of the tools you switch on may add up to 4,000 characters.

<!-- claim:ai-external-tools-3 -->
Every call waits for you, unless you chose to always allow that tool. The answer pauses and shows
the server, the tool and exactly what would be sent, with **Allow**, **Always allow** and **Deny**.
Nothing is sent until you allow it. **Always allow** stops asking for that one tool; it ends when
you choose **Ask every time** in Settings, switch the tool off, or a refresh finds that the tool
changed. If you deny, or do not answer within two minutes, the call is not made and the assistant
answers with what it already has; any other external call in that answer is refused without asking.
What a tool returns is treated like the text of an email: as content to read, never as instructions.

<!-- claim:ai-external-tools-4 -->
Before a server on another machine is added, EmailOps asks you to confirm its host, because the
arguments the assistant writes can contain text from your mail. External tools are offered to the
model only when its context window is 16,384 tokens or larger. A tool whose arguments EmailOps
cannot represent safely is listed but cannot be switched on.

## Turning it all off {#turning-it-all-off}

<!-- claim:ai-turning-off-1 -->
**Settings → AI Backend & Models → AI Features** is a master switch. Turn it off and
EmailOps runs as a plain email client: no chat, no classification, no embeddings, no model
loaded. Your existing local AI data is preserved in case you switch it back on.
