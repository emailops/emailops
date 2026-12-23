---
title: 'Getting started'
description: 'The first-run wizard: connect your first mailbox, choose the layout, then turn on AI — its model downloads while you read your mail.'
weight: 20
nav:
  ai-on-or-off: settings/ai
  ai-backend-and-model: settings/ai
  inbox-layout: settings/appearance
---

<!-- claim:start-intro-1 -->
The first time you open EmailOps a wizard of four steps runs: your mailbox first, then the
inbox layout, then AI. Choosing a plain email client ends it at the third step. A local AI
model downloads in the background after the wizard, while you read your mail.

<!-- claim:start-intro-2 -->
AI stays off until you turn it on in the wizard. If you close the app before finishing, the
wizard opens again on the next launch — at the inbox layout step once an account is connected.

## Connect an account {#connect-an-account}

<!-- claim:start-connect-1 -->
The first step adds your first mailbox; **Skip for now** moves on without one. EmailOps
supports:

- **Gmail** — sign in through your browser and grant access. Tokens go straight into your
  OS keychain. <!-- claim:start-connect-2 -->
- **Outlook / Microsoft 365** — same browser flow, via the Microsoft Graph API. <!-- claim:start-connect-3 -->
- **IMAP / SMTP** — iCloud, Yahoo, Fastmail, ProtonMail Bridge or any custom server. Enter
  the server details and credentials directly. <!-- claim:start-connect-4 -->

<!-- claim:start-connect-5 -->
Add more accounts any time with the **+** button next to **Accounts** in the sidebar. With several
connected you get a unified "All accounts" inbox on top of the per-account views. The app opens
on it.

## Inbox layout {#inbox-layout}

<!-- claim:start-inbox-layout-1 -->
Choose how the mailbox is laid out — **split** (list on the left, message on the right) or
**full width** (one pane at a time). The same step offers the theme: light, dark, or whatever
the system uses. Change both whenever you like in **Settings → Appearance**, along with the
interface language (English, Spanish, French, German, Simplified Chinese).

## AI on or off {#ai-on-or-off}

<!-- claim:start-ai-choice-1 -->
EmailOps inspects your hardware and recommends whether to enable local AI. Pick:

- **Use AI** — chat, drafts, classification and semantic search all run on this machine. <!-- claim:start-ai-choice-2 -->
- **Plain email client** — no model is downloaded and no AI call is ever made. You can turn
  AI on later in **Settings → AI Backend & Models**, and turn it off again just as easily. <!-- claim:start-ai-choice-3 -->

## AI engine and model {#ai-backend-and-model}

<!-- claim:start-ai-engine-1 -->
If you enabled AI, choose where inference happens:

| Backend | What it means |
|---|---|
| **In-app** | The default. A llama.cpp runtime embedded in EmailOps. No daemon, no setup, no network. |
| **My own server** | An OpenAI-compatible server you already run, such as Ollama or LM Studio. |
| **OpenRouter** | Sends prompts to a paid cloud API. Opt-in, per feature, and off by default. |

<!-- claim:start-ai-engine-2 -->
With the in-app backend, pick a chat model from the built-in catalog. EmailOps preselects the
largest model your machine can comfortably run, so the recommendation depends on the memory
it finds — on a 16 GB machine that is **Qwen 3.5 4B**, about 3 GB to download and under
4 GB of memory while it answers; a roomier machine is offered a larger model from the same catalog.
Every recommended model supports the tool-calling that chat relies on.

<!-- claim:start-ai-engine-3 -->
The memory that counts depends on the machine: **unified memory** on an Apple Silicon Mac,
your **GPU's VRAM** on a Windows or Linux box with a discrete card, and system RAM if there
is no GPU. The [model catalog](../ai-features/#the-model-catalog) lists the figure for each
model.

<!-- claim:start-ai-engine-4 -->
The embedding model that powers semantic search (**Nomic Embed Text v1.5**, ~80 MB) ships
inside the app on macOS, so there is nothing to download for search.

<!-- claim:start-model-download-1 -->
The button at the bottom of the step says how much it downloads. Pressing it ends the
wizard, and the model downloads in the background while your inbox fills. With the model
already on disk the button reads **Start**; **Use existing file…** uses a model file you
already have instead.

<!-- claim:start-ai-engine-5 -->
**My own server** asks for the server's address — Ollama and LM Studio are one click away —
and an optional key, then lists the models the server offers. It is saved as the
OpenAI-compatible server in **Settings → AI Backend & Models**, and a server on another
machine asks you to confirm before any mail is sent to it. When this computer can run the
in-app engine, search embeddings are still computed in the app; your server answers chat,
drafts and classification.

### While the model downloads {#while-the-model-downloads}

<!-- claim:start-model-download-2 -->
Until the chat model is on disk, the chat says why it cannot answer yet and keeps its input
disabled, and the bar at the bottom of the window shows the download's progress. If the
download stops — the app was closed, or the connection dropped — that bar offers **Resume**,
or **Retry** after an error, and the download picks up where it stopped.

<!-- claim:start-model-download-3 -->
Classification applies your rules in the meantime. The rest of your mail waits, without
errors, and is classified as soon as the download finishes.

## After the wizard

### The first sync takes a while

<!-- claim:start-after-wizard-first-sync-1 -->
EmailOps downloads your mail into a local database, and the first pass has to fetch
everything from scratch. How long that takes depends on the size of the mailbox — a few
minutes for a small account, considerably longer for one with years of history and heavy
attachments. It runs in the background, and the first messages appear within seconds — mail is
downloaded in slices as the mailbox is listed, rather than after the whole history has been
scanned — so you can read and search what has already arrived while the rest catches up.

<!-- claim:start-after-wizard-first-sync-2 -->
This is a one-time cost. Every later sync is **incremental**: it asks your provider only for
what changed since last time, so it finishes in seconds and runs quietly on a schedule. If
AI is enabled, classification and embedding also work through the backlog on first run and
then only touch new mail. Embeddings start with the newest mail across all your accounts, so
recent mail is ready for AI Search before older mail.

<!-- claim:start-after-wizard-first-sync-3 -->
Once the first sync finishes:

1. **Classification** starts tagging new mail by priority, intent and topic — see
   [AI features](../ai-features/#classification). <!-- claim:start-after-wizard-first-sync-4 -->
2. **Embeddings** are generated in the background so semantic search has something to search.
   You can watch progress and rebuild the index in **Settings → AI Search**. <!-- claim:start-after-wizard-first-sync-5 -->
3. Consider setting a **main password** in **Settings → Privacy & Security** if you want the
   app locked on startup — see [Privacy & security](../privacy-security/). <!-- claim:start-after-wizard-first-sync-6 -->

<!-- claim:start-after-wizard-first-sync-7 -->
Both classification and embedding respect **Limit AI processing**
(**Settings → AI Backend & Models**),
so a decade-old archive does not get processed unless you ask for it.
