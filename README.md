# EmailOps

**A desktop email client with AI that runs on your own computer.** Chat with your inbox, draft replies and pull data out of your mail in Gmail, Outlook and any IMAP account. No EmailOps server, no account to create, no telemetry.

[![Latest release](https://img.shields.io/github/v/release/emailops/emailops)](https://github.com/emailops/emailops/releases/latest)
[![CI](https://github.com/emailops/emailops/actions/workflows/ci.yml/badge.svg)](https://github.com/emailops/emailops/actions/workflows/ci.yml)
[![License: Apache 2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)

[Website](https://getemailops.com) · [Download](#download) · [Documentation](https://getemailops.com/en/docs/) · [Roadmap](ROADMAP.md) · [Discussions](https://github.com/emailops/emailops/discussions) · [Newsletter](https://getemailops.com/en/#updates)

![Asking a question about the inbox and getting an answer that cites the emails it used](.github/assets/chat_demo.gif)

## Why EmailOps

- **Sign in with Google, verified.** EmailOps passed Google's OAuth verification, including the independent security assessment (CASA) Google requires from apps that read mail. No "Google hasn't verified this app" screen, no app password and no Google Cloud project of your own.
- **The AI runs inside the app.** An embedded llama.cpp runtime answers, drafts and classifies on your hardware: Metal on Apple Silicon, Vulkan or CUDA on Windows, Vulkan on Linux. Ollama, any OpenAI-compatible server and OpenRouter are there if you prefer them.
- **AI is optional.** Turn it off and EmailOps is a plain, fast-to-triage mail client for all your accounts.
- **Scriptable.** [`emailops-cli`](#command-line-interface-emailops-cli) exposes search, chat and sync with stable `--json` output, for scripts and coding agents.

| | EmailOps | AI assistants in webmail | Classic desktop clients |
|---|---|---|---|
| Where the AI reads your mail | On your computer by default | On the provider's servers | Usually no built-in AI |
| Gmail, Outlook and IMAP in one inbox | Yes | Usually one provider | Yes |
| Works with the AI switched off | Yes | Varies | Yes |
| Source code | Open, Apache 2.0 | Closed | Varies |
| Hardware the AI needs | An Apple Silicon Mac or about 8 GB of GPU memory | None, it runs on their servers | No AI to run |
| Phone app | No | Usually | Varies |

## Screenshots

**Inbox**: conversations tagged by a model running on your computer.

![The inbox with AI tags on each conversation, and the chat panel answering a question with links to the emails it used](.github/assets/inbox.webp)

**Lenses**: a table and a chart built from the invoices in the mailbox. The amounts are demo data.

![A Lens of invoices: a chart of the amount per month in EUR and USD, above a table with vendor, period and amount](.github/assets/lenses.webp)

**Tag Board**: the same mail grouped by company.

![The Tag Board with one block of conversations per company](.github/assets/tag-board.webp)

*All screenshots show a synthetic demo mailbox. Build it yourself with `make demo`. They come from the current source: Lens charts, Lenses that read attached PDFs and custom inbox tabs arrive in the release after v0.7.1.*

## Download

| | |
|---|---|
| **macOS** 12+ | `brew install --cask emailops/tap/emailops` or [EmailOps-macos.dmg](https://github.com/emailops/emailops/releases/latest/download/EmailOps-macos.dmg) |
| **Windows** 10/11 | [EmailOps-windows-setup.exe](https://github.com/emailops/emailops/releases/latest/download/EmailOps-windows-setup.exe) (recommended) or the [CUDA build](https://github.com/emailops/emailops/releases/latest/download/EmailOps-windows-cuda-setup.exe) for NVIDIA GPUs |
| **Linux** 64-bit | [EmailOps-linux.AppImage](https://github.com/emailops/emailops/releases/latest/download/EmailOps-linux.AppImage) or [EmailOps-linux.deb](https://github.com/emailops/emailops/releases/latest/download/EmailOps-linux.deb) |

The in-app AI needs an Apple Silicon Mac, or Windows or Linux with 8 GB of GPU memory for a comfortable speed; without a GPU it runs on the CPU, slower. With the AI off, any supported computer works. See the [system requirements](https://getemailops.com/en/docs/installation/#system-requirements).

On Windows the installer is code-signed, but SmartScreen may still say *"Windows protected your PC"* while the certificate is new: click **More info**, check the publisher, then **Run anyway** ([details](https://getemailops.com/en/docs/installation/#smartscreen)).

Checksums and older versions are on the [Releases page](https://github.com/emailops/emailops/releases/latest). If EmailOps is useful to you, a ⭐ helps other people find it.

## Features

**Everyday mail**

- **Every account in one inbox**: Gmail, Outlook / Microsoft 365, and IMAP/SMTP (iCloud, Yahoo, Fastmail, Proton Mail Bridge, your own server)
- **Fast triage**: archive, star, snooze, bulk actions, undo, block and one-click unsubscribe, all from the keyboard (`?` lists the shortcuts)
- **Undo send and scheduled send** (EmailOps must be open when a scheduled message goes out)
- **Calendar**: Google Calendar and Outlook, with meeting reminders and a one-click Join button
- **Attachments view**: every file from every account in one place
- **Signatures** per account, **light and dark themes**, and an interface in English, Spanish, French, German and Simplified Chinese

**With AI, on your computer**

- **Chat with your mailbox**: ask a question and get an answer that cites the emails it used
- **Reply drafts** that follow the thread, your instructions and your writing style. You always review and send
- **Lenses**: describe the data you want, such as invoice number, amount and due date, and get a table filled in from your mail and its PDFs (PDFs in the release after v0.7.1)
- **Tag Board**: mail grouped by company, priority, intent and topic, tagged by your rules and a local model
- **Semantic search**: find a message by what it was about
- **External tools (MCP)**: let the chat call tools from servers you add. Nothing is on by default, and each call asks first unless you choose **Always allow** for that tool

The [documentation](https://getemailops.com/en/docs/) covers each one.

## Data + privacy model

- **Email content** is stored in SQLite in your OS app data directory. EmailOps does not encrypt it, so keep it on an encrypted disk.
- **OAuth tokens and IMAP passwords** go to the OS credential store, never to a config file.
- **AI** runs in-process by default. Your mail reaches another machine only if you choose OpenRouter or a server elsewhere, or approve an external tool call that contains it.
- **Network**: EmailOps talks to your mail and calendar providers, and to Hugging Face when you download a model. It also sends an empty request to Cloudflare's 1.1.1.1 every 15 seconds to see whether you are online, and reads the latest version number from getemailops.com once a day (you can turn that off). That daily request carries no identifier, but the web host logs its IP address, and we count the requests to estimate how many copies are in use.
- **Footer**: messages you send end with a "Sent with EmailOps" link. Turn it off in **Settings → Signatures**.

The [privacy page](https://getemailops.com/en/docs/privacy-security/) has the full list of connections, and [SECURITY.md](SECURITY.md) explains how to report a vulnerability.

## Troubleshooting

- **AI not available**: by default models run via embedded llama.cpp; make sure the recommended model has finished downloading from the in-app model manager. If you've switched the provider to Ollama, ensure the daemon is running and reachable at `http://localhost:11434`. The in-app AI does not run on Intel Macs.
- **Semantic search returns keyword results**: generate Embeddings from the in-app settings.
- **Chat is slow:** depending on your machine and the model used an answer can take dozens of seconds. Try a smaller model.

---

**The sections below are for developers building EmailOps from source.**

## Tech stack

- **Desktop**: Tauri 2.x
- **Backend**: Rust (Tokio, rusqlite, reqwest, oauth2, keyring)
- **Frontend**: React + TypeScript (Vite)
- **State**: Zustand
- **Styling**: Tailwind CSS
- **AI**: embedded **llama.cpp** runtime (default); optional Ollama (`http://localhost:11434`), OpenAI-compatible or OpenRouter backends

## Prerequisites

- **Node.js** (recommended: latest LTS) + **npm**
- **Rust toolchain** (stable) + **Cargo**
- **Tauri system dependencies**
  - Follow the official Tauri prerequisites for your OS: `https://tauri.app/start/prerequisites/`
- **CMake** + a working C++ toolchain — required to build the embedded `llama-cpp-2` crate. On macOS, Xcode Command Line Tools cover this.
- **Ollama** is **optional**. Only install it if you want to route AI through Ollama instead of the embedded llama.cpp runtime:
  - Install Ollama: `https://ollama.com/`
  - Start the daemon and pull whichever models you plan to use, e.g.:

```bash
ollama pull llama3.2
ollama pull nomic-embed-text
```

## OAuth setup (required for Gmail / Outlook accounts)

1. **Gmail**: create OAuth credentials in [Google Cloud Console](https://console.cloud.google.com/apis/credentials) (type: **Desktop app**, enable the **Gmail API** and — for the calendar view — the **Google Calendar API**)
2. **Outlook / Microsoft 365**: register an application in the [Microsoft Entra admin center](https://entra.microsoft.com/) with the Graph API mail scopes (a public-client / desktop redirect); calendar access uses the dynamically-consented `Calendars.ReadWrite` scope
3. **IMAP / SMTP** accounts don't need OAuth — add them directly from the in-app onboarding wizard.
4. Copy `.env.example` to `.env.local` in both the project root and `src-tauri/`:

    ```bash
    cp .env.example .env.local
    cp src-tauri/.env.example src-tauri/.env.local
    ```

5. Fill in your Gmail and/or Outlook credentials in both `.env.local` files.

## Running the app (dev)

Common workflows are wrapped in the top-level [`Makefile`](Makefile). The most useful targets:

```bash
make install     # npm install + lefthook install
make dev         # run Tauri against the repo-local dev data directory
make dev-fresh   # run against a throwaway data dir (safe for experiments)
make check       # lint + typecheck + clippy + Rust + frontend tests
make test        # cargo tests
make test-fast   # cargo tests with the embedded llama.cpp feature disabled (faster iteration)
make build       # production frontend build
make demo        # launch against a synthetic demo DB (auto-generated on first run)
```

`make dev` stores app data under an ignored repo-local directory by default.
Set `EMAILOPS_DATA_DIR=...` in `.env.local` when you need to point local
workflows at a different app data directory.

If you'd rather not use `make`:

```bash
npm install
npm run tauri dev        # full desktop app
npm run dev              # frontend-only in a browser
```

See the `Makefile` for the full list (release/notarization targets, evaluation manifests, etc.).

## Command-line interface (`emailops-cli`)

`emailops-cli` is a power-user / agent-driven CLI over the same service layer the
desktop app uses (no `AppHandle`, no webview). It operates on the **real** data
dir, so read commands are always safe to run while the app is open (SQLite WAL);
heavy write commands (`sync`, `classify`, `embed`) are best run with the app
closed. It is gated behind the `cli` cargo feature, so it never compiles into
default/release desktop builds.

> **Power users:** see [`docs/cli-user-guide.md`](docs/cli-user-guide.md) for
> installing the standalone `emailops-cli` binary and scripting your inbox with
> `--json` / `jq`. The notes below are the contributor (build-from-source) view.

```bash
make cli                                    # build the bin (with embedded llama.cpp)
make cli-run ARGS="accounts --json"         # build + run (with llama.cpp)
make cli-fast ARGS="search invoice --json"  # build + run, llama.cpp disabled (faster)
make cli-fast                               # no subcommand → interactive REPL
make cli-eval ARGS="--tier smoke --json"    # run chat eval cases (needs cli,eval)
```

**Subcommands** (each accepts the global flags `--json`, `--quiet`,
`--data-dir <DIR>`, `--account <id|email>`, `--model <model>`):

| Command | Purpose |
|---|---|
| `accounts` | List configured accounts |
| `emails [--limit N] [--mailbox inbox\|sent\|spam\|trash]` | List recent emails |
| `show <id>` | Show one email (headers + body) |
| `search <query> [--limit N]` | Full-text search an account's mail |
| `chat <question> [--trace]` | Ask one question; streams the answer (`--trace` adds route/retrieval/tool timings) |
| `sync [account]` | Download new mail |
| `calendar [--days N] [--next] [--sync]` | Upcoming calendar events for one account (`--next` = next meeting only) |
| `classify [--all]` | Classify new (or all) emails |
| `embed [--batch N]` | Generate search embeddings |
| `doctor` | Read-only environment readiness report (DB, accounts, AI config) — loads no model |
| `eval [--case ID] [--tier T]` | Run chat eval cases through the shared harness (requires the `eval` feature) |

Running with **no subcommand** drops into an interactive REPL: bare text is a
chat turn (tokens stream live), and `/`-prefixed lines map onto the same
subcommands (`/search`, `/account`, `/sync`, `/help`, `/quit`, …).

**Machine-readable output.** With `--json`, every command prints one stable
envelope to stdout so agents and scripts can parse a single shape on success or
failure:

```jsonc
// success
{ "ok": true,  "data": { /* command result */ }, "error": null }
// failure (same error shape as the Tauri boundary)
{ "ok": false, "data": null, "error": { "code": "not_found", "params": { … }, "message": "…" } }
```

Logs go to **stderr** (so stdout stays a clean data channel); `--quiet` keeps
only errors. The process exit code is grouped by remediation: `0` success,
`2` invalid input, `3` not found, `4` auth, `5` network/sync, `6` AI,
`130` cancelled, `1` otherwise.

## Bundled Model License + Attribution

EmailOps bundles one embedding model in macOS releases:

- `nomic-embed-text-v1.5-q4_k_m.gguf` from Nomic AI (GGUF conversion)

Attribution and license terms for bundled/discoverable models are tracked in [`MODEL_LICENSES.md`](MODEL_LICENSES.md). Please review those terms before redistributing binaries.

## Git hooks

The repo uses [lefthook](https://github.com/evilmartians/lefthook) to run lint, typecheck, clippy, fmt, and tests on `pre-commit` / `pre-push`. `make install` wires them up automatically; if you ran `npm install` directly, install them with:

```bash
npx lefthook install
# or:
make hooks
```

## Contributing

Bug reports, translations and code are welcome. Pick something from the [open issues](https://github.com/emailops/emailops/issues), and open one before a larger change so we can agree on the approach. [CONTRIBUTING.md](CONTRIBUTING.md) has the setup, coding standards and PR guidelines.

EmailOps is developed with [bahia](https://github.com/gerodp/bahia).

## Security

See [SECURITY.md](SECURITY.md) for the privacy/security model and how to report vulnerabilities.

## License

[Apache 2.0](LICENSE)
