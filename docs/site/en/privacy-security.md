---
title: 'Privacy & security'
description: 'Where your mail is stored, what leaves your machine, and the controls that protect you from the mail itself.'
weight: 45
nav:
  where-your-data-is-stored: settings/data
  protection-from-the-mail-itself: settings/privacy
  locking-the-app: settings/privacy
---

<!-- claim:priv-intro-1 -->
EmailOps is built around one rule: your mail stays on your machine. This page describes what
that means concretely — where data is written, what network calls exist, and which safety
features you can turn on.

## Where your data is stored {#where-your-data-is-stored}

<!-- claim:priv-where-data-1 -->
Everything resides in your OS application data directory:

| Platform | Location |
|---|---|
| macOS | `~/Library/Application Support/com.emailops.app` |
| Windows | `%APPDATA%\com.emailops.app` |
| Linux | `~/.local/share/com.emailops.app` |

<!-- claim:priv-where-data-2 -->
Inside it:

- **A SQLite database** — messages, threads, contacts, calendar events, classification tags,
  search embeddings and AI memory. <!-- claim:priv-where-data-3 -->
- **A `models/` folder** — the AI models you downloaded. <!-- claim:priv-where-data-4 -->
- **A `backups/` folder** — full copies of the database that EmailOps makes while it is open: by
  default one a day at 03:00, keeping only the newest one. Time Machine skips this folder. Turn
  them off, make them weekly, keep up to three or delete them in
  **Settings → Data & Backups → Backups**. <!-- claim:priv-where-data-8 -->
- **A `local-backups/` folder** — small copies of what exists only on this computer: settings,
  accounts without their passwords, rules, memory, tasks, lenses and chats. Mail is not in them.
  By default one a day, keeping the newest seven; restore one from the same section. <!-- claim:priv-where-data-9 -->

<!-- claim:priv-where-data-5 -->
To keep it somewhere else — an external disk, or an encrypted volume — use **Settings →
Data & Backups → Data location**, or the link at the foot of the first onboarding step. EmailOps
copies everything there, restarts, and leaves the old folder for you to delete. If that disk is
not connected when EmailOps starts, it says so and quits rather than opening an empty mailbox.
A model you added with **Use existing file…** is not copied: the new folder points to the same file.
EmailOps does not encrypt the data, so pick an encrypted disk; the folder it creates there is
readable only by your user.
Setting `EMAILOPS_DATA_DIR` before launching (for a second profile) overrides that choice.

<!-- claim:priv-where-data-6 -->
**Credentials are not in there.** OAuth tokens and IMAP passwords go to the system credential
store: macOS Keychain, Windows Credential Manager, or a Secret Service keyring on Linux. They
are never written to a config file, and they survive uninstalling the app.

<!-- claim:priv-where-data-7 -->
Removing a Gmail account also revokes EmailOps' access at Google; if that fails, the log
says where to remove it by hand. Microsoft does not let an app revoke its own access, so
removing an Outlook account points you to the Microsoft pages where you remove EmailOps
yourself.

## There is no EmailOps server

<!-- claim:priv-there-no-1 -->
There is no account to create, no sign-up, and no backend operated by us — so there is
nowhere for your mail to be uploaded to, and nothing to breach. The app talks only to
these destinations, all of which you can name:

| Destination | When | Contains your mail? |
|---|---|---|
| Your mail provider (Gmail, Microsoft Graph, your IMAP/SMTP server) | Every sync and send | Yes — it is your mailbox |
| Your calendar provider (Google, Outlook) | Calendar sync, if enabled | Calendar data only |
| The host of a calendar link you subscribed to | Every few minutes, while the feed is there | No |
| 1.1.1.1 (Cloudflare) | Every 15 seconds while the app is open, an empty request to see whether there is an internet connection | No |
| The sender's servers | Only when you load a message's remote images or confirm **Unsubscribe** | No, but the sender may be able to tell it was you |
| Hugging Face | Only while downloading an AI model you picked | No |
| getemailops.com | Once a day, to read which version is the latest | No |
| Your OpenAI-compatible server | Only if you switch the AI provider to it | **Yes — prompts include email content** |
| OpenRouter | Only if you switch the AI provider to it | **Yes — prompts include email content** |
| An external tools (MCP) server you added | Only when you refresh its tools, or for a call you allowed | **It can — the arguments of a call may include text from your mail** |

<!-- claim:priv-there-no-2 -->
Apart from your own providers, your mail can reach a third party only through the last three
rows, and none of them is set up when you install EmailOps. OpenRouter is off by default, and it takes a deliberate change in
**Settings → AI Backend & Models** plus your own API key to enable. An external tool runs only
after you add its server, switch the tool on and allow the call; see
[External tools](../ai-features/#external-tools).

<!-- claim:priv-there-no-5 -->
An OpenAI-compatible server on this computer keeps your mail on it. One on another machine must
use https, and saving it asks you to confirm, for its host, that your mail will be sent there and
that EmailOps cannot control what it keeps; see
[an OpenAI-compatible server](../ai-features/#openai-compatible-server).

<!-- claim:priv-there-no-3 -->
When you do enable OpenRouter, every request tells it to use only providers that neither store
nor train on what they receive; a model that no such provider serves is refused with an
error, never sent anyway. **Zero data retention only**, in the same panel, narrows that to
providers that keep nothing at all after answering.

<!-- claim:priv-there-no-4 -->
The same goes for search. OpenRouter embeds your mail only if you have picked an embedding
model in that panel: the text of every indexed email, and of every search and chat question,
then goes out under the same provider rules. With none picked, nothing is sent for indexing and
search is keyword-only.

## What EmailOps changes in your mailbox

<!-- claim:priv-what-emailops-1 -->
Most of what EmailOps does is read-only: it downloads your mail and keeps a local copy. A
few actions deliberately reach back to the account, so that what you do here is what you see
everywhere else:

| Action | Effect on the account |
|---|---|
| Marking a message read or unread | The same message is marked read on the account |
| Deleting a message | The message is moved to the account's **Trash** (Deleted Items on Outlook), where it stays recoverable until the provider empties it — 30 days on Gmail |
| **Delete forever**, **Empty Trash** or **Empty Spam**, on an IMAP or Outlook account | The messages are erased for good from the account's Trash or Spam; no other folder is touched |
| Moving a message to another folder, or **Confirm junk** | The message moves on the account too — Confirm junk files it in the provider's junk folder |
| **Not spam — move to Inbox**, or **Not junk** on a message in **Spam** | The message moves back to the account's inbox |
| Creating, renaming or deleting a folder | The folder changes on the account too |
| Saving a draft | The draft is saved to the account's Drafts on Gmail and Outlook; on an IMAP account it stays on this computer |

<!-- claim:priv-what-emailops-2 -->
Deleting a message sends it to Trash, where it can still be recovered; **Delete forever** and
**Empty Trash** / **Empty Spam** erase messages for good, and only after you confirm. Reading is applied locally first so the app works offline, and the account catches up
in the background. Everything else — labels, filters, folders you have not touched — is left
exactly as it is.

<!-- claim:priv-what-emailops-3 -->
Unless you turn it off, every message you send from EmailOps ends with a short "Sent with
EmailOps" line that links to getemailops.com; clear **Add "Sent with EmailOps" at the end of the
messages I send** in **Settings → Signatures** to send without it. The link carries
`utm_source=email_footer`, which only tells the website's analytics that a visit came from an
email footer; nothing in it identifies you or the recipient.

## No telemetry

<!-- claim:priv-no-telemetry-1 -->
The app collects no usage analytics and sends no crash reports. The one request it makes to
the project is the daily update check: it downloads a small file from getemailops.com that
names the latest version. The file and its address are the same for everyone, and the request
carries nothing about your mail or your copy of the app: no identifier, no app version, no
operating system. The site is hosted on AWS Amplify, which records every request, with the IP
address it came from, in access logs it keeps for as long as the site is hosted there; Amplify
offers no way to turn them off or shorten that period. The project reads only the number of
requests per day, the one figure it has on how many copies are in use.
**Check for new versions** in **Settings → Privacy & Security** turns the check off: the app
then never contacts getemailops.com and no longer tells you about new versions.
(The source tree contains an optional OpenTelemetry tracing feature for local development; it is
compiled out of every release build.)

## Local AI by default

<!-- claim:priv-local-ai-1 -->
The default backend runs models in-process via an embedded llama.cpp runtime. No daemon, no
localhost server, no network socket — the model reads your email from the same process that
already has it. Classification, drafts, embeddings, chat, task and memory extraction all run
there.

<!-- claim:priv-local-ai-2 -->
Switching to Ollama keeps inference local too, just in a separate process on your machine.
Only OpenRouter, and an OpenAI-compatible server on another machine, send content off the
device. See
[choosing a backend](../ai-features/#choosing-a-backend).

## Protection from the mail itself {#protection-from-the-mail-itself}

<!-- claim:priv-protection-from-1 -->
Email is an attack surface. The client-side defences:

- **Remote content blocking** — external images, tracking pixels and other remote resources
  are blocked until you allow them. A per-email banner lets you load them once, or you can
  trust a specific sender permanently. This is what stops senders learning when and how often
  you opened a message. **Settings → Privacy & Security** lists the senders you trusted,
  per account, with a **Revoke** control that blocks their images again. <!-- claim:priv-protection-from-2 -->
- **Junk and bulk scoring** — every message is scored locally for spam and unwanted bulk
  mail. Your "junk" / "not junk" corrections train it. Flagged mail is faded or hidden, never
  deleted or moved on the server unless you explicitly confirm. <!-- claim:priv-protection-from-3 -->
- **Impersonation warnings** — an optional check that flags messages appearing to come from
  someone they do not. Off by default, because it is the one check that accuses a sender of
  fraud and it has the least evidence to go on. <!-- claim:priv-protection-from-4 -->
- **Sanitised rendering** — message HTML is stripped of scripts, event handlers and embedded
  objects before it is displayed, on both sides of the app. Attachments are never opened on
  your behalf. <!-- claim:priv-protection-from-5 -->
- **Attachment safeguards** — every attachment EmailOps saves to disk is marked as received
  from outside (the quarantine flag on macOS, the Mark-of-the-Web on Windows), so the system's
  own checks apply the first time it is opened. Opening an attachment that can run code — a
  program, a script, an installer, a shortcut or a local web page — asks for your confirmation
  first, naming the file. <!-- claim:priv-protection-from-6 -->

## Locking the app {#locking-the-app}

<!-- claim:priv-locking-app-1 -->
Set a **main password** in **Settings → Privacy & Security** and EmailOps stays locked on
startup until you enter it. There is no recovery path — if you forget it, you reinstall
against a fresh data directory and re-sync from your provider.

<!-- claim:priv-locking-app-2 -->
Be clear about what this does: it locks the application, it does **not** encrypt the
database. Anyone with access to your unlocked user account and the data directory can read
the SQLite file directly. If that is part of your threat model, use full-disk encryption —
FileVault on macOS, BitLocker on Windows, LUKS on Linux — which is the right tool for it.

<!-- claim:priv-locking-app-3 -->
Wrong guesses are throttled: after five wrong attempts the lock screen waits 30 seconds
before accepting another, doubling each time up to 15 minutes, and restarting the app does
not reset the count.

## Auditing any of this

<!-- claim:priv-auditing-any-1 -->
EmailOps is Apache-2.0 and developed in the open. The claims on this page are checkable
against the source at
[github.com/emailops/emailops](https://github.com/emailops/emailops), and so is the network
behaviour — run it behind a proxy or `tcpdump` and compare against the table above. If
something does not match, please [open an issue](https://github.com/emailops/emailops/issues).
