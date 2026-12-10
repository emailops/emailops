# AI providers and models

Where AI requests go and with which models: the in-app llama.cpp runtime (default), a local
Ollama server, or OpenRouter (remote, paid). The backend is chosen in Settings → **AI Backend &
Models** only; the Logs status bar shows it as text and offers the chat-model selector. Each
provider remembers its own chat and embedding model. A change that would interrupt AI work in
progress asks first; a change of embedding model asks before re-indexing.

## Sub-features

- `ai.backendTabs` **In-app / Ollama / OpenRouter** tabs switch the form; nothing is stored until **Save**.
- `ai.openrouter` OpenRouter tab: API key, chat model prefilled with the default, **Embedding Model** selector (`None — keyword search only`, then the recommended models, then the provider's list when a key is saved), **Context budget (tokens)**, zero-data-retention toggle. No **Keep model loaded** there.
- `ai.embeddingProbe` an OpenRouter embedding model must pass a 768-dimension probe before it is used (paid call).
- `ai.modelMemory` switching provider restores the models that provider last used.
- `ai.statusBar` Logs bar: backend label (`data-testid="ai-backend"`) + `AI Model` selector (hidden for OpenRouter).
- `ai.workInProgress` changing provider or model while Embeddings/classification/extraction work is queued opens the stop-or-wait dialog; stopping is cooperative (each task ends at its next email).
- `ai.reindexConfirm` saving another embedding model asks before the index is rebuilt.
- `ai.onboarding` the wizard's engine step, last after account, layout and AI choice. **In-app**: the catalog plus one primary button (`data-testid="ai-backend-primary"`), `Download {size} and start` when the marked chat model is not on disk, `Start` when it is; pressing it starts the download, saves the config, turns AI on and ends the wizard, and the model downloads in the background. **My own server** (`OwnServerForm`): address with Ollama / LM Studio presets (`own-server-url`), optional key, **Connect** lists the server's models (`own-server-model`), saves an `openai_compatible` config through the Settings path, asks before mail goes to another host, and keeps the index in the app when the embedded runtime is available; when the server does not answer it offers retry, the app's AI, or continuing without AI. **OpenRouter**: the same fields, probe and recommended models as Settings.
- `ai.modelStatus` `get_chat_model_status` reports the configured chat model as `notApplicable` / `ready` / `downloading` / `notDownloaded` (with the `.partial` bytes and whether the catalog can download it); `get_chat_model` fails with the typed `ai_model_not_ready` while it is missing. The Logs bar shows the download (`verifying` while the checksum runs) and, once it stops, `data-testid="model-download-status"` with **Retry** after an error or **Resume** for an interrupted download; both carry on from the `.partial` file. The chat side is `chat.modelNotReady`.
- `ai.embeddingBatch` OpenAI-compatible tab with **Email index (Embeddings)** on **This server**: **Chunks per Embeddings request** (1 to 64, default 1; other values are refused on Save). A request with several chunks that the server refuses (error status, unreadable answer, vectors not matching by `index`) is resent one chunk at a time, with a `warn` line from `embeddings` in Logs. Hidden for the in-app and OpenRouter index sources.
- `ai.indexingStatus` **Email index** section, every backend: emails still waiting (counted with each account's categories and age limit), and emails per minute while indexing runs (the emails stored after the first sample of the last two minutes, over the time from that sample to now; shown once that covers 10 s, so the backlog line stands alone in a run's first seconds and after a stall). At zero it reads `Every email that semantic search covers is indexed.` Refreshed every 5 s while the tab is open (`get_indexing_status`).

## How to get to it (user POV)

- Gear (`aria/Application settings`) → **AI Backend & Models**.
- Bottom **Logs** bar, right side: backend label and model selector.
- First run: account (or **Skip for now**) → inbox layout → **Use AI** → engine step.

## Driving it with verify.sh

Preconditions: baseline. `verify.sh launch` starts the instance with `OPENROUTER_API_KEY` set and empty, so it holds **no** remote key (a debug build would otherwise load the developer's from `.env.local`); confirm with `$V wd js '(async()=>(await window.__TAURI_INTERNALS__.invoke("get_ai_config")).hasApiKey)()'` → `false` before touching the OpenRouter tab. Handles confirmed live on 30/09/2026.

- OpenRouter tab → `$V wd click 'aria/Application settings'`, click the last button containing `AI Backend`, then the button whose text starts with `OpenRouter` → the dialog (`button[title="Close settings"]` → `.closest('.fixed')`) holds a text input with placeholder `e.g. …` and a `vendor/model` value, `select[aria-label="Embedding Model"]` whose first option is `None — keyword search only` followed by the `— recommended` ones, `input[aria-label="Context budget (tokens)"]`, and no `Keep model loaded`.
- In-app tab → click the button starting with `In-app` → `Keep model loaded (minutes)` is back, `Context budget` gone; `select value from user_preferences where key='ai_provider'` still prints `llamacpp` (nothing was saved).
- Status bar → `$V wd text '[data-testid="ai-backend"]'` prints `Embedded`; its parent holds one `select` (`aria-label="AI Model"`) and no provider options.
- Never click **Save** with OpenRouter selected, **Test**, or pick an embedding model there: those reach the remote provider.
- Email index → in the same dialog, the `h3` with text `Email index` is followed by the backlog line; on the demo DB with its index built it reads `Every email that semantic search covers is indexed.` Cross-check the number with `$V wd js '(async()=>(await window.__TAURI_INTERNALS__.invoke("get_indexing_status")))()'` (`backlog`, `messagesPerMinute`). Not driven live yet (added 18/11/2026 without a launch).
- First-run engine step → not in the sweep: the demo DB has onboarding completed. `make docs-check ARGS="--with-app"` drives it on a fresh data dir (`doc_claims.mjs`, phase `fresh`): it reads the primary button's size against the recommended row and fills the address from the Ollama and LM Studio presets, then goes **Back** and finishes on the plain path. Never press the primary button there: it starts a multi-GB download.
- Chunks per request → the OpenAI-compatible tab needs a server; the demo has none, so the field is covered by vitest only. Do not point the instance at a real server from the sweep.

## Gotchas

- With a key present, opening the OpenRouter tab itself calls OpenRouter (`/embeddings/models`). The sweep step refuses to open the tab when `hasApiKey` is true.
- The Settings dialog has no `role="dialog"`; scope queries through the `Close settings` button's `.fixed` ancestor.
- The work-in-progress dialog needs AI work on the queue at the moment of the change. The only way to queue some from the UI is a rebuild of the Embeddings index, which deletes the demo index every other layer reads: not driven. The re-index confirmation needs a second installed embedding model (the demo has one): not driven.

| Case | Test kind |
|---|---|
| provider clients: streaming, tool calls, cost, context window, data policy, timeouts | unit (`ai::openrouter*`, `ai::ollama`, `ai::llama_cpp::*`, `ai::utf8_stream`, `ai::prompt_guard`) |
| config, per-provider model memory, embedding probe, budget | unit on an in-memory DB (`services::ai::*`) |
| chunks per embeddings request: bounds, storage, array `input`, mapping by `index`, fallback to one chunk per request | unit (`services::ai_server::plan_tests`, `services::ai::server_provider_tests`, `ai::openrouter::embedding_tests` on wiremock) |
| grouping chunks across emails, backlog count, emails-per-minute rate | unit (`services::embeddings::tests`) |
| work list and cooperative stop | unit on a real queue (`services::ai_activity`, `services::task_queue`) |
| settings panels, selector options, dialogs, status bar, onboarding step, Email index section | vitest (`AiSettings*`, `OpenRouterPanel`, `IndexingStatus`, `AiWorkInProgressDialog`, `aiProviderWork`, `backgroundActivity`, `LogPanel/*`, `StepAiBackend.*`) |
| chat model status, download resume from `.partial`, idempotent download start | unit (`services::ai_model_status::tests`, `ai::model_manager::tests`, `commands::ai_models`) |
| engine step: primary button, background download start, My own server form, status-bar retry/resume | vitest (`StepAiBackend.primary`, `OwnServerForm`, `ModelDownloadStatus`, `chatModelStatusStore`, `onboarding.test.ts` `primaryAction`) |
| first-run engine step in the app | e2e n/a in the sweep (the demo has onboarding done); driven by the docs check's fresh phase (`doc_claims.mjs`) |
| command arguments and response shapes (`get_chat_model_status`, `get_ai_config`, `get_ai_provider_activity`, `cancel_ai_provider_work`, `validate_openrouter_embedding_model`, `list_ai_embedding_models`) | contract (`src/lib/apiContract/ia.api.test.ts`, `ai::json_shape`) |
| OpenRouter tab, In-app tab, Logs bar | e2e (`IA/*` in `sweep.mjs`) |
| integration (`tests/integration.rs`) | n/a: the cross-module behaviour (config ↔ preferences ↔ queue ↔ Embeddings run) is tested inside the crate on a real in-memory DB and queue, because its seams (`generate_with_service`, the probe preferences, the fake provider's hooks) are crate-private; from outside only `AiService::new` is reachable and it builds a real provider |
| work-in-progress and re-index dialogs in the app | n/a in e2e (see Gotchas); covered by vitest |
| eval | n/a: the provider layer runs under every chat eval; OpenRouter itself needs a key, network and money, so it is probed by hand with `scripts/probe_openrouter_embeddings.sh` |
