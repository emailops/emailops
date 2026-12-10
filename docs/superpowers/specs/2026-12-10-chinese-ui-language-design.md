# Simplified Chinese as a Fifth Language

*   **Status:** Approved for implementation (review resolved 2026-12-10)
*   **Date:** 2026-12-10
*   **Source:** community PR #241 (`feat(i18n): add Chinese (zh) UI translation`, head
    `feat/i18n-zh`, 2 commits, opened 2026-11-02, last updated 2026-11-04)
*   **Base:** `origin/main` at `9d48212f`
*   **Implementation note (Phase 1, 2026-12-10):** the branch was cut from `origin/main` at
    `db9764fe`, which had moved on: against it the PR missed 350 keys, carried 19 obsolete
    ones (the onboarding was reworked), and 13 kept keys had a changed English source. All
    were translated, removed or retranslated in Phase 1. `0.7.0` was already released, so
    the Chinese announcement (Decision 3) goes in the next version's notes at release time.
*   **Review:** [`2026-12-10-chinese-ui-language-review/`](2026-12-10-chinese-ui-language-review/consolidated_review_report.md)

--------------------------------------------------------------------------------

## Overview

EmailOps ships its interface and its AI output in four languages: English (`en`), Spanish
(`es`), French (`fr`) and German (`de`). PR #241 adds Simplified Chinese (`zh`) to the
React interface only: 20 translation files (2,766 strings), its registration in the i18n
layer, a privacy-policy URL and release notes for 0.6.17 and 0.6.18. It changes no Rust
code.

This document specifies what has to happen, on top of that PR, for Chinese to work as a
supported language: the user can pick it, the choice persists across restarts, the AI
writes in it, the messages the backend writes (notifications, chat fallbacks, calendar
replies, the outgoing footer) appear in it, and the project keeps it in step with the other
four languages from then on. It also records what stays out of scope (Chinese help docs,
Chinese search quality) and says so in the release note.

Commands, skills and subagents named below (`make gates`, `make cli-*`, `privacy-reviewer`,
`maintain-docs`, `verify-emailops`, the lefthook guards) are described in the root
`CLAUDE.md` and `src-tauri/CLAUDE.md`.

### Terms used in this document

*   **UI language**: the `ui_language` preference stored in SQLite. It selects the
    i18next resource bundle in the frontend and, through `resolve_ui_language`
    (`src-tauri/src/services/i18n.rs`), the language of backend-written text such as
    notifications and the outgoing-mail footer.
*   **AI output language**: what the AI writes in. `resolve_ai_language` walks
    `ai_output_language_v2` → legacy `ai_output_language` → `ui_language` → English, and
    takes the first value that `Language::from_pref` can parse.
*   **`Language` enum**: the Rust type in `src-tauri/src/services/i18n.rs` with variants
    `En, Es, Fr, De`. It is the backend's list of languages. Rust `match` statements that
    name every variant fail to compile when a variant is added; functions that match on a
    language *code* (`&str`) with an `_ =>` arm, or on `(kind, Language)` with `_ =>`, do
    not.
*   **Parity test**: `src/i18n/i18n.parity.test.ts`. It fails the build if any language
    in `SUPPORTED_LANGUAGES` lacks a key that English has, has an extra key, or changes a
    `{{placeholder}}`.
*   **Help docs**: the user guides in `docs/site/<lang>/*.md`. The app indexes them for the
    in-chat help lookup (`src-tauri/src/services/help_docs/`) and the website publishes
    them. They exist in the four current languages only.
*   **Han ratio**: the share of a text's letters (`\p{L}`) that are Han characters
    (`\p{Han}`). Used by the evals to tell Chinese text from other text (Eval coverage).

## The Problem

PR #241 cannot be merged as it stands, for four reasons found while reviewing it against
`origin/main` at `9d48212f`:

1.  **Chinese cannot be selected.** `validate_pref` in
    `src-tauri/src/commands/preferences.rs` rejects any `ui_language` that
    `Language::from_pref` does not parse, with the error
    `unsupported ui_language value: zh (expected en/es/fr/de)`. The language hook
    `useUiLanguage.setLanguage` (`src/i18n/useUiLanguage.ts`) writes the preference before
    it calls `i18n.changeLanguage`, so the write throws and the interface never switches.
    The PR changes no Rust file, so nothing in it can make `validate_pref` accept `zh`.
2.  **The branch is out of date.** It is 458 commits behind `origin/main`. Against today's
    English catalogs (3,070 keys), the Chinese files miss 307 keys and carry 3 keys English
    no longer has; the parity test fails as soon as the branch is rebased. The current
    version (`package.json` 0.7.0) has no Chinese release note, which
    `releaseNotes.test.ts` requires for every supported language.
3.  **Even once selectable, the AI and the backend would answer in English.** The AI
    output language cannot be Chinese (the backend enum has no variant for it, and the AI
    language selector in `src/components/Settings/AiSettings.tsx` accepts only
    `^(en|es|fr|de)$`), so summaries, new drafts and chat answers default to English.
    Backend-written text (notifications, chat fallback replies, research-mode summaries,
    calendar reply subjects, the outgoing-mail footer, attachment-rule tags) falls back to
    English, is empty, or does not compile. A Chinese system locale maps to English at first
    launch (`get_system_locale`), so a Chinese user has to find the language selector in
    English.
4.  **The translation breaks project terminology rules.** `src/CLAUDE.md` (the i18n rule
    under "UI strings live in …") keeps "Embeddings"/"Embedding" and "Logs" in English in
    every locale. The PR translates "Embedding(s)" in 35 values (as 嵌入模型, 向量 or
    向量化). The reasoning-trace labels `chat:reasoning.trace.tool` and
    `chat:reasoning.flow.kind.tool` are translated to `工具：` and `工具调用：`; this spec
    decides they stay `tool:` and `tool_call:` (Technical Plan, section 5).

A 30-string sample of the translation found no mistranslation; no placeholder differs from
English, and the 29 strings left identical to English are product names and examples
(`Gmail`, `OpenRouter`, `YYYY-MM-DD`).

**Proposed solution:** keep the PR author's translation commits, rebase them onto
`origin/main` on a branch in this repository, and add the backend, settings, eval and
process changes below so that `zh` is a full fifth member of the `Language` set for the
interface and AI output. Help docs, the website and Chinese-aware search are left for
later, and the release note says so.

## Goals

1.  A user can choose 中文 in Settings → Appearance → Display language and in onboarding;
    the interface switches at once and stays Chinese after a restart.
2.  On a machine whose system locale is `zh`, `zh-CN`, `zh-SG` or `zh-Hans-*`, a fresh
    install starts in Chinese without the user touching a setting. A Traditional Chinese
    locale (`zh-TW`, `zh-HK`, `zh-MO`, `zh-Hant-*`) starts in English, as today.
3.  With the UI language set to Chinese and the AI output language left on "Same as UI",
    chat answers, summaries and new drafts are written in Simplified Chinese. Reply drafts
    keep following the language of the message they answer, as they do for every language
    today. The AI output language selector offers Chinese as an explicit choice too.
4.  Every backend string that today has a per-language variant has a Chinese one:
    desktop notifications, the outgoing-mail footer, chat fallback replies, research-mode
    summaries, calendar reply subjects, the lens-form confirmation, shared-document mail
    text and attachment-rule tags.
5.  The branch passes `make gates SET=commit` (clippy with and without
    `--features desktop`, rustfmt, biome, tsc) and `make gates SET=push` (`cargo test`,
    both clippy variants, `cargo-outdated`, `vitest`), with the parity test at zero missing
    keys for `zh`.
6.  Draft, translation and chat-shortcut evals can tell Chinese output from other output,
    and at least one Chinese case of each passes, so a later prompt change that breaks
    Chinese output is caught.
7.  The release and documentation process names five interface languages, so the next
    release ships a Chinese release note (enforced by `releaseNotes.test.ts`) and the next
    string change ships a Chinese string (enforced by the parity test).

## Non-Goals

*   **Chinese help docs and website.** `docs/site/zh/` is not created. The in-chat help
    lookup keeps serving the section it finds in its own language (Technical Plan,
    section 7). The website, its privacy page and its docs are a separate repository.
*   **Traditional Chinese.** No Traditional Chinese translation is made, and a Traditional
    system locale does not select Simplified Chinese (Goal 2).
*   **Chinese-aware search.** This spec does not change indexing, tokenization or the
    embedding model; that is a separate design (Future Improvements). The SQLite FTS5
    tables use the `porter unicode61` tokenizer, which treats a run of Chinese characters
    without spaces as one token, so a keyword search for 发票 does not match 请查收发票附件.
    The bundled embedding model (`nomic-embed-text-v1.5`) is trained mostly on English. The
    gap is measured (Verification Plan) and stated in the release note.
*   **Chinese keyword cues in heuristics.** These per-language lists are not extended:
    *   the phrase lists in `services/chat/turn.rs` (`answer_claims_no_tools`,
        `answer_claims_no_results`). The three side-effect gates (`DRAFT_INTENT_STEMS`,
        `REMEMBER_INTENT_STEMS`, `TASK_INTENT_STEMS`) are the exception, see section 3;
    *   the routing keyword list in `services/chat/routing.rs`;
    *   the stop-word lists in `services/chat/mod.rs` and `services/chat/retrieval.rs`
        (`is_anchor_stopword`);
    *   `thread_clean::is_mobile_stub` (a Chinese "发自我的 iPhone" stays in the cleaned
        text) and the quoted-reply header patterns;
    *   the junk-detection lexicons;
    *   `KIND_KEYWORDS` in `services/attachment_suggestions.rs`.

    `docs/DECISIONS.md`, "2026-09-18 — The routing keyword list accelerates, the query
    planner decides", moves routing to the language-agnostic planner rather than to
    longer keyword lists. The effect (these nets do not fire on Chinese text) is a known
    gap (Risks).
*   **The Memory-settings language bug.** Saving the Memory settings writes the legacy
    `ai_output_language = "English"` and overrides "Same as UI" for every language (Risks).
    It is fixed in a separate `fix/` PR, not here.
*   **Changing how other languages work.** No existing string, key or behavior for
    `en/es/fr/de` changes, with three exceptions, each needed by a change here:
    *   the footer function returns the whole label line instead of a prefix (section 4);
    *   the eval language checks start failing Han-heavy answers for non-Chinese cases
        (Eval coverage);
    *   one German value, `settings:aiSearch.regenerateConfirm`, gains "Embeddings",
        because the new terminology test (section 6) finds it breaks the existing rule.

## Decisions (formerly Open Questions)

Resolved with the developer on 2026-12-10.

1.  **Traditional Chinese system locales start in English.** `zh-TW`, `zh-HK`, `zh-MO`,
    `zh-Hant-*` and their `_`/`.UTF-8` forms map to `en` at first launch. Showing a
    Simplified interface to a Traditional reader is a choice the user should make, not the
    app; English is today's behavior, so nothing regresses. Detection runs at first launch
    only; any user can still pick 中文 in Settings, and a stored `zh` is always honored.
2.  **The work lands on `feature/i18n-zh` in this repository.** The PR author's two commits
    are rebased onto it with their authorship; a new PR credits and links #241, which is
    closed with thanks. Most of the work is backend, catalog fill-in and evals; pushing
    that to a contributor's fork, 458 commits behind, would mean force-pushing over their
    branch.
3.  **The release announces Chinese with its limits.** The 0.7.x release note says the
    interface and AI replies are available in Simplified Chinese, and states that search
    works best with English and other space-separated languages, and that the help guides
    are in English, Spanish, French and German. The wording uses the gap measured in the
    Verification Plan.
4.  **The trace labels stay in English in Chinese.** `chat:reasoning.trace.tool` stays
    `tool:` and `chat:reasoning.flow.kind.tool` stays `tool_call:` in `zh`, as
    `chat:reasoning.trace.tool` already does in Spanish. The trace is a technical view:
    `ReasoningTrace.tsx` keeps its phase tags untranslated "like the `tool:` label", and
    what follows the label is an English tool identifier (`search_emails`). French and
    German keep their current values; whether the rule becomes universal is a separate
    decision.

## Critical User Journeys (CUJs)

| CUJ | Goals |
| :--- | :--- |
| 1 | 1 |
| 2 | 2 |
| 3 | 3, 6 |
| 4 | 4 (notifications, footer, calendar, cancel; the other four families are unit-tested) |
| 5 | 5, 7 |

### CUJ 1: Switch an existing install to Chinese

*   **Given**: An installed build with this change, UI language English, AI output
    language "Same as UI".
*   **When**: The user opens Settings → Appearance → Display language and picks 中文.
*   **Then**: The interface redraws in Chinese without a restart; no error toast or log
    entry at level `error` appears; `ui_language` is `zh` in `user_preferences`; after
    quitting and relaunching, the interface is still Chinese; the `<html>` element carries
    `lang="zh-Hans"`.

### CUJ 2: First launch on a Chinese system

*   **Given**: A fresh data directory on a machine whose system locale is `zh-CN` (or
    `zh-Hans-CN`).
*   **When**: The app starts.
*   **Then**: Onboarding appears in Chinese, because `get_system_locale` returned `zh`.
    With `zh-TW`, onboarding appears in English.

This journey is verified by unit tests of the locale mapping: on macOS, `sys_locale` reads
the system preference, not `LANG`, so a manual run needs the OS language changed.

### CUJ 3: AI answers in Chinese

*   **Given**: UI language Chinese, AI output language "Same as UI" with no legacy
    `ai_output_language` stored, the demo mailbox.
*   **When**: The user asks the chat to summarize today's email; separately, asks for a new
    draft to a contact; separately, asks for a reply draft to a Chinese-language thread.
*   **Then**: All three are in Simplified Chinese, apart from quoted names, subjects and
    product names. A reply draft to an English thread stays in English (the rule for
    every language).

### CUJ 4: Backend-written text in Chinese

*   **Given**: UI language Chinese.
*   **When**: A new message arrives (desktop notification); the user sends an email with
    the footer enabled; the user accepts a calendar invitation; the user cancels a running
    chat turn.
*   **Then**: The notification reads "{account} 有新邮件" (or "{account} 有 {n} 封新邮件");
    the footer line reads "通过 EmailOps 发送" with "EmailOps" linked; the reply subject
    starts with "已接受："; the cancelled answer ends with "_已被用户取消。_".

### CUJ 5: A contributor adds a new UI string

*   **Given**: `main` with Chinese merged.
*   **When**: A developer or agent adds a key to `src/locales/en/settings.json` and runs
    `make gates SET=push`.
*   **Then**: The parity test fails until `src/locales/zh/settings.json` has the key, and
    the failure names `zh` and the missing key.

## Technical Plan (Architecture)

The frontend already derives the list of languages from one array
(`SUPPORTED_LANGUAGES` in `src/i18n/resources.ts`); the PR extends it. The backend derives
it from the `Language` enum. The plan adds `Zh` to the enum, then fills every place that
names a language, including those the compiler does not flag.

```text
            Frontend                                   Backend (Rust)
  ┌──────────────────────────────┐         ┌──────────────────────────────────────┐
  │ SUPPORTED_LANGUAGES += 'zh'  │         │ enum Language { En, Es, Fr, De, Zh } │
  │ locales/zh/*.json (20 files) │ setPref │ from_pref("zh"|"zh-*"|"zh_*"|        │
  │ LanguageSelect / Onboarding  ├────────►│           "chinese")                 │
  │ AiSettings: isSupported…     │         │ validate_pref accepts zh             │
  │ <html lang> listener         │         │ ui_language_for_os_locale:           │
  │ formattingLocale zh-Hans-RR  │         │   zh-CN → zh, zh-TW → en             │
  └──────────────────────────────┘         │ resolve_ai_language → Zh             │
                                           │   └► "Simplified Chinese" in prompts │
                                           │ exhaustive matches (+Zh arm):        │
                                           │   notifications, footer label,       │
                                           │   itip, form_turn, open_draft,       │
                                           │   empty-answer hint, lens form,      │
                                           │   shared-doc mail                    │
                                           │ fallback matches (+"zh"/Zh arm):     │
                                           │   cancel, research ×3, kind_label,   │
                                           │   missing_fact_example               │
                                           └──────────────────────────────────────┘
```

### 1. Language identity

*   Code `zh`. It matches the PR, i18next's resolution of `zh-CN` → `zh`, and the
    two-letter scheme of the other four. `as_code()` returns `"zh"`; serde serializes the
    variant as `"zh"`.
*   `english_name()` returns `"Simplified Chinese"`. This string goes into chat and
    new-draft prompts ("Reply in Simplified Chinese."); naming the script is intended to
    steer models away from Traditional characters.
*   `native_name()` returns `"中文"`, matching the PR's `NATIVE_NAMES.zh`.
*   `from_pref` accepts `zh` and `chinese`; the existing primary-subtag split already
    reduces `zh-CN`, `zh_TW` and `zh-Hans-CN` to `zh`. No CJK names are added: names exist
    for legacy stored values, and the startup migration of the legacy key has never seen a
    Chinese value.
*   `Language::ALL` becomes `[En, Es, Fr, De, Zh]` (`[Language; 5]`), in the same order as
    `SUPPORTED_LANGUAGES`. The module doc, the enum doc and the `PREF_*` doc comments that
    say "four languages" or list four codes are updated.

### 2. Persisting and detecting the choice

*   `validate_pref` needs no logic change: it already accepts whatever `from_pref` parses.
    Its two error strings (`ui_language` and `ai_output_language_v2`) list
    `en/es/fr/de/zh`.
*   `get_system_locale` calls a new pure helper `ui_language_for_os_locale(raw: &str) ->
    Language` in `services/i18n.rs` (business logic stays out of the command). The helper normalizes `_` to `-` and drops a `.charset` suffix, then returns
    `En` for a `zh` tag whose script is `Hant` or whose region is `TW`, `HK` or `MO`, and
    `from_pref(tag).unwrap_or_default()` otherwise. (`region_subtag` splits on `-` only,
    which is why the helper normalizes first.)
*   `useUiLanguage` and `main.tsx` need no change to accept `zh`: both call
    `isSupportedLanguage`, which reads `SUPPORTED_LANGUAGES`.
*   **`<html lang>`.** Today nothing sets `document.documentElement.lang`. Without it, the
    WebView can render shared Han characters with Japanese glyph forms when the system's
    preferred CJK font is Japanese. `initI18n` (`src/i18n/index.ts`) registers one
    `i18n.on('languageChanged', …)` listener before the first `init` and sets the
    attribute once after it, using an exported `htmlLangFor(language)` (`zh` → `zh-Hans`,
    otherwise the code). Every later change (`setLanguage`, the mount reconcile in
    `useUiLanguage.ts`, the `initI18n` re-entry) goes through `changeLanguage` and so
    through the listener.
*   **Dates.** `formattingLocale(language, region)` in `src/lib/intl.ts` builds
    `${language}-${region}`. For a Chinese UI on a Taiwan or Hong Kong system that is
    `zh-TW`/`zh-HK`, which `Intl` formats with Traditional characters (星期一 vs 週一,
    上午/下午 forms). For `zh` it returns `zh-Hans-${region}` (and `zh-Hans` without a
    region).

### 3. AI output language

*   `resolve_ai_language` needs no change; it returns `Zh` when the first parseable link in
    its chain is `zh`.
*   `AiSettings.tsx` reads `ai_output_language_v2` with the regex `^(en|es|fr|de)$`; a
    stored `zh` would display as "Same as UI". The regex is replaced with
    `isSupportedLanguage`. The options list in `AiSharedPreferences.tsx` already maps
    `SUPPORTED_LANGUAGES`, so `zh` appears there automatically.
*   **Which name reaches the prompt.** Chat and new drafts (`build_new_draft_prompt`) name
    the language through `english_name()`: "Simplified Chinese". Reply drafts follow the
    message they answer: `services/emails/drafts.rs` `reply_language()` detects its
    language and `language_rule()` names it through
    `translation::language_name_for_prompt`, whose table maps `zh` to "Chinese". That
    entry stays "Chinese": detection returns `zh` for Simplified and Traditional text
    alike, and a reply to a Traditional thread should keep its script.
*   `missing_fact_example` in `drafts.rs` matches on the language *name* and falls back to
    `[date]`. It gains `Some("Chinese") | Some("Simplified Chinese") => "[日期]"`.
*   No prompt template changes. Two per-turn additions instead, found by the CUJ 3 CLI
    check (a Chinese question over English mail came back in Spanish on the bundled
    4B model):
    *   `build_prompt_fitted` writes `(Reply in <language>.)` on the line before the
        question. The system prompt names the language tens of thousands of characters
        earlier, and the model followed the question's language instead. The tail is per
        turn, so the KV prefix is unchanged; the question stays last.
    *   The bilingual (Spanish + English) closing and corrective instructions of the
        synthesis pass end with `Reply in <language>.` (`reply_language_reminder`). Read
        last, their Spanish half had pulled the answer into Spanish.
*   **Side-effect gates.** `generate_email_draft`, `remember` and `create_task` run only
    when the user asked (`draft_call_allowed` and its siblings), detected by word stems
    matched at the start of a space-separated word. Chinese has no spaces, so a Chinese
    request was refused. Each gate gains a short list of Chinese phrases matched as
    substrings (草稿, 起草, 写一封, 回复 …; 记住, 记下; 任务, 待办, 提醒我), the short
    confirmations gain 好, 好的, 可以, 是的, 行, 请, and an offer is recognised by `？`
    too. These open a feature; they are not a routing net.

### 4. Backend-written strings

#### Exhaustive matches (the compiler flags them)

Adding `Language::Zh` breaks these `match` statements, all in `src-tauri/src`:

| File | Function | Chinese text |
| :--- | :--- | :--- |
| `services/mail_notifications.rs` | `Texts::for_language` | `no_subject`: `（无主题）`; `snoozed_back`: `一个稍后提醒的会话已回来`; `new_message_in`: `{account} 有新邮件`; `new_messages_in`: `{account} 有 {n} 封新邮件`; `snoozed_back_many`: `{n} 个稍后提醒的会话已回来`; `app_name` stays `EmailOps` |
| `sync/provider.rs` | `footer_label` (replaces `footer_prefix`) | `通过 EmailOps 发送` |
| `services/calendar/itip.rs` | `itip_reply_subject` | `已接受：`, `已拒绝：`, `暂定：` (full-width colon, no trailing space) |
| `services/chat/form_turn.rs` | still-needed tail | `仍需填写：{missing}。` |
| `services/chat/form_turn.rs` | could-not-fill reply | `我已打开表单，但未能填写，请你自行完成。` |
| `services/chat/open_draft.rs` | `draft_too_long_reply` | `你的草稿超出了当前模型能处理的长度。请换用上下文更长的模型。` |
| `services/chat/turn.rs` | `empty_answer_hint` | `我没能为这个请求生成回答（模型两次返回了空回复）。请换个说法，把问题问得更简单，或缩小范围，例如指明发件人或日期范围。` |
| `services/forms/registry.rs` | `lens_fill_reply` | `我已填写表单来配置视图。其中可能有错误或未完成的部分：请检查后保存，视图才会创建。` |
| `services/shared_docs/mail_text.rs` | `invitation` | `{sharer} 在 EmailOps 的 EO Docs 中与你共享了「{title}」。\n\n在 EmailOps 中打开即可共同编辑：修改会以邮件形式在共享者之间传递，中间没有任何服务器。没有 EmailOps 时，你可以阅读下面的副本，但无法编辑。` |
| `services/shared_docs/mail_text.rs` | `update` | `共享文档「{title}」的修改，由 EmailOps 发送给正在编辑它的人。EmailOps 会自动应用这些修改，你可以忽略这封邮件。` |

"视图" is the PR's translation of "Lens" (`lenses:title`); "稍后提醒" is its translation of
"Snooze" (`inbox:snooze.button`). "EO Docs" and "EmailOps" stay as they are.

**The footer.** Today `footer_prefix(language)` returns "Sent with" and three callers
append ` EmailOps`: `email_footer_plain`, `email_footer_html` and
`thread_clean::is_app_footer` (`services/thread_clean.rs`, imported at the top of the file),
which recognizes the footer's label line by comparing the whole line with
`"{prefix} EmailOps"` for every language, and its URL line by `FOOTER_URL`. Chinese puts
the verb after the brand. `footer_prefix` is replaced by
`footer_label(language) -> &'static str` returning the whole line with the brand in it
(`"Sent with EmailOps"`, `"Enviado con EmailOps"`, `"Envoyé avec EmailOps"`,
`"Gesendet mit EmailOps"`, `"通过 EmailOps 发送"`):

*   `email_footer_plain` writes the label line as is.
*   `email_footer_html` splits the label at `"EmailOps"` and wraps the brand in the link.
*   `is_app_footer` compares the trimmed line with `footer_label(language)` for every
    language in `Language::ALL`.

The four existing labels produce byte-identical footers, so footers already in sent mail
are still stripped.

#### Fallback matches (the compiler does not flag them)

These match a language code or a `(kind, Language)` pair and end in `_ =>`; with `Zh` they
compile and answer in English or with an empty string:

| File | Function | Chinese text |
| :--- | :--- | :--- |
| `services/chat/cancel.rs` | `cancelled_answer` | `_已被用户取消。_` |
| `services/chat/research/mode.rs` | `list_answer` nouns | conversation `个会话` (both forms), email `封邮件` (both forms) |
| `services/chat/research/mode.rs` | `list_answer` lead, no match | `在已读的 {read}中，没有会话能回答你的问题。` |
| `services/chat/research/mode.rs` | `list_answer` lead, matches | `有 {conversations}（{email_count}）回答了你的问题。` |
| `services/chat/research/mode.rs` | read line | `已分 {batches} 批读取 {read}。` |
| `services/chat/research/mode.rs` | failed-batches suffix | `{failed_batches} 批未能读取。` (no leading space) |
| `services/chat/research/notes.rs` | `render_match_list` | heading `完整列表`, emails word `封邮件` |
| `services/chat/research/prompts.rs` | `cancelled_note` | `研究已被用户取消，已读 {read} / {planned} 封邮件。` |
| `services/attachment_suggestions.rs` | `kind_label` | invoice `发票`, receipt `收据`, payroll `工资单`, statement `对账单`, contract `合同` |
| `services/emails/drafts.rs` | `missing_fact_example` | `[日期]` (section 3) |

In `list_answer`, `{read}`, `{conversations}` and `{email_count}` are already counted
phrases built by `counted(n, one, many)` as `"{n} {word}"`, so the Chinese templates do
not repeat the noun. Examples: `在已读的 12 封邮件中，没有会话能回答你的问题。`,
`有 3 个会话（5 封邮件）回答了你的问题。` (`有 **3 个会话**（5 封邮件）…` in count mode),
`已分 2 批读取 12 封邮件。1 批未能读取。`

Each function in both tables gets a test that iterates `Language::ALL` (or its codes),
asserts the output is non-empty and differs from the English output, and, where a test
already lists the four languages by hand (`attachment_suggestions.rs`
`every_kind_has_a_tag_in_every_language`, `open_draft.rs`
`the_too_long_reply_exists_in_every_app_language`), switches it to `Language::ALL`. This
table test is what catches a missing arm in the fallback functions.

### 5. Translation catalogs

*   Keep the PR's 20 files and rebase them. Translate the 307 keys `origin/main` added since
    the PR's base and delete the 3 keys it removed. Per file, missing / extra:
    `attachments` 25 / 2, `calendar` 50, `chat` 14, `common` 3, `compose` 23 / 1,
    `dashboard` 2, `errors` 14, `inbox` 62, `modal` 7, `settings` 100, `sidebar` 7.
*   **Method.** An agent translates the new keys from English, reusing the PR's existing
    terms (the glossary is the PR's own catalog: 视图 for Lens, 稍后提醒 for Snooze, 对话
    for Chat). Nobody on the project reads Chinese; the quality model is "agent-translated,
    community corrections welcome", stated in the decision entry and the PR body. Plural
    keys (`*_one`, `*_other`, …) keep identical text: Chinese has one plural form, and the
    parity test needs the keys.
*   **Embedding.** Every key whose English value contains "embedding" (any case) must
    contain "Embedding" in Chinese. These are the 36 keys (35 in the PR, 1 new):
    *   `auth`: `onboarding.aiBackend.embeddingModel`
    *   `chat`: `reasoning.trace.step.embedding`
    *   `dashboard`: `accounts.embeddings`, `activity.embeddings`
    *   `notifications`: `embeddings.starting`, `embeddings.clearing`,
        `embeddings.generating`, `embeddings.complete`, `embeddings.failed`
    *   `settings`: `tabs.aiDesc`, `tabs.aisearchDesc`, `ai.embeddingModel`,
        `ai.featuresHelp`, `ai.ageCutoffHelp`, `ai.reindexStarting`,
        `confirmDisable.preservedDetail`, `openRouter.embeddingNotice`,
        `openRouter.embeddingNeedsKey`, `openRouter.embeddingCheckFailed`,
        `openRouter.embeddingZdrBlocked`, `openRouter.embeddingListFailed`,
        `server.embeddingSource`, `server.embeddingSourceHelp`,
        `server.embeddingModelPlaceholder`, `server.embeddingBatchSize` (new),
        `server.openRouterNeedsKey`, `confirmReindex.title`, `confirmReindex.body`,
        `confirmReindex.bodyNone`, `aiWork.kinds.embeddingsRebuild`,
        `aiWork.kinds.embeddingsGeneration`, `aiSearch.description`,
        `aiSearch.regenerate`, `aiSearch.regenerateConfirm`, `aiSearch.categoriesTitle`,
        `aiSearch.categoriesHelp`, `aiSearch.rebuildHelp`

    The rewrite uses `Embedding` for the noun (`嵌入模型` → `Embedding 模型`,
    `正在生成向量` → `正在生成 Embedding`, `向量化分类` → `Embedding 分类`). 向量 stays where
    English says "vector": `chat:reasoning.trace.vectorFallback`,
    `chat:reasoning.trace.step.vectorSearch`, the "768-dimension vectors" in
    `auth:onboarding.aiBackend.embeddingNeedsCheck` and
    `settings:openRouter.embeddingNeedsCheck`, `settings:server.embeddingModelHelp`, and the
    "clears existing vectors" half of `settings:aiSearch.regenerateConfirm`.
*   **Logs.** The one value with "Logs" (`settings:server.embeddingBatchSizeHelp`, new)
    keeps "Logs".
*   **Trace labels.** `chat:reasoning.trace.tool` = `tool:` and
    `chat:reasoning.flow.kind.tool` = `tool_call:` (Decision 4).
*   **Release notes.** The PR's 0.6.17 and 0.6.18 notes are dropped: `releaseNotes.ts`
    shows only versions between the last one seen and the current one, and no user ran an
    earlier build in Chinese. The branch ships `src/releaseNotes/0.7.0/zh.md`, translated
    from `en.md` with the Chinese UI labels; if `package.json` is bumped before the merge,
    it ships that version's note instead.

### 6. Terminology test and rules

*   `src/i18n/terminology.test.ts` (new, next to the parity test), for every language in
    `SUPPORTED_LANGUAGES` except `en`: a value whose English counterpart contains
    "embedding" (any case) contains it too, in any case (Spanish and French write
    "embeddings"); a value whose English counterpart
    contains the word "Logs" contains "Logs". It covers only the two rules that apply to
    every locale; the trace labels are checked by a single assertion each for `es` and
    `zh`.
*   On `origin/main` the test finds one existing violation: German
    `settings:aiSearch.regenerateConfirm` ("Beim Neu-Erzeugen werden bestehende Vektoren
    gelöscht. Fortfahren?"). It is fixed to "Beim Neu-Erzeugen der Embeddings werden
    bestehende Vektoren gelöscht. Fortfahren?".
*   The rule text lives in tracked files: `src/CLAUDE.md` (the bullet "UI strings live in
    `src/locales/{en,es,fr,de}/*.json`…") and `.claude/skills/build-ai-feature/SKILL.md`
    (the **i18n** bullet listing `en`, `es`, `fr`, `de`). Both gain `zh` in their locale
    list, and both say the trace labels `tool:` / `tool_call:` stay English in Spanish and
    Chinese.

### 7. Help docs and links

The help lookup asks for sections in the UI language and, when none exists, serves the
best hit in its own language (`plan_help_sources` in `services/help_docs/retrieval.rs`: "a
candidate already in it wins, then the stored sibling, then the hit itself"). With UI
language `zh`, no `zh` chunk exists, so the hit is served as found. Its
`help://<lang>/...` link carries that language, so links never point to a missing Chinese
page. A Chinese question can also find nothing, because neither the FTS index nor the
embedding model matches Chinese queries well (Risks). `help_docs::corpus::LANGS`,
`docs_sourcegen::LANGS` and `scripts/check-docs-*.sh` stay at four languages, because they
describe the docs, not the interface.

The privacy-policy link keeps the PR's choice: `zh` points to the English page.

### 8. Eval coverage

One pure helper, `han_ratio(text: &str) -> f32` in a shared eval module
(`src-tauri/src/evals/lang_script.rs`), returns the share of `\p{L}` characters that are
`\p{Han}`; text with no letters returns 0. A text is Chinese when its ratio is ≥ 0.2. The
threshold is a named constant there.

*   **Drafts** (`src-tauri/src/evals/draft_cases.rs`). `is_foreign_line(line, expected)`
    gains a script rule, OR-ed with the existing set-phrase and stop-word rules: for
    `expected == "zh"`, a line with ≥ 10 letters and a ratio < 0.2 is foreign; for any
    other `expected`, a line with a ratio ≥ 0.2 is foreign. English set phrases ("Best
    regards") still flag a line in a `zh` draft through the existing set-phrase rule, and
    the stop-word rule stays: `STOP_WORDS` has no `zh` entry, so it only flags a line with
    two or more stop words of another language.
*   **Chat shortcuts** (`src-tauri/src/evals/shortcuts/metrics.rs`). `language_heuristic`
    returns early for `expected == "zh"`: pass when the whole answer's ratio is ≥ 0.2. For
    the other four, an answer with a ratio ≥ 0.2 fails before the stop-word count. Today a
    Chinese answer to an `es` case tokenizes to one or two long tokens, gets fewer than 3
    stop-word hits, and passes as "too short to judge".
*   **Chat** (`src-tauri/evals/chat/cases/chinese_ui.yaml`, smoke tier). A case can set
    `ui_language` (the harness sets it, clears the AI output overrides and restores all
    three afterwards) and `expected_answer_language: zh` (script check). Two cases: a
    single fact asked in Chinese over English mail, and a new-draft request that must call
    `generate_email_draft`.
*   **Translation** (`src-tauri/evals/translation/cases.yaml`). `normalize_detected_code`
    already knows `zh`; the cases below exercise it.

New cases (all synthetic; names and domains are the demo persona's style):

```yaml
# src-tauri/evals/drafts/cases.yaml
- id: reply_no_signature_zh
  expect_language: zh
  kind: reply
  account: { email: ulises@example.com, name: Ulises Ortega }
  thread:
    - from_name: Lin Wei
      from_email: lin.wei@example.net
      subject: 下周会议时间调整
      body: |
        Ulises 你好，

        原定周二上午十点的项目会议需要改到周四下午三点。
        请确认你是否方便参加。

        谢谢，
        Lin Wei
```

```yaml
# src-tauri/evals/translation/cases.yaml
- id: detect_zh_invoice
  kind: detect
  text: "您好，附件是上个月的发票，请查收。如有任何问题，请随时与我们联系。谢谢！"
  expected_language: zh

- id: translate_es_to_chinese
  kind: translate
  text: "Hola Lin, la reunión del proyecto 4821 se mueve al jueves a las 15:00. El orden del día está en https://example.com/agenda-4821."
  target: zh
  expect_contains:
    - "4821"
    - "15:00"
    - "https://example.com/agenda-4821"
  expect_not_contains:
    - "reunión del proyecto"
```

`han_ratio` and the two rules get unit tests: a Chinese sentence with an English product
name passes as Chinese; an English closing line in a `zh` draft is foreign; a Chinese line
in an `es` draft is foreign; an empty line is never foreign.

## Alternatives Considered

### Alternative A: Merge the PR as an interface-only translation

*   **Pros**: Smallest change; the contributor's PR lands as written after a rebase.
*   **Cons**: Does not work: the backend rejects `zh`, so the language cannot be selected
    (Problem 1). Fixing only that leaves AI output, notifications and the footer in
    English.
*   **Reason for Rejection**: the minimum that works already needs the `Language` enum
    change, and once the enum has `Zh` the compiler forces most backend strings anyway.

### Alternative B: Treat `zh` as "interface only" in the backend, without a `Language` variant

*   **Pros**: No matches to extend. `validate_pref` would accept a separate list of
    interface-only codes, and every backend consumer would see English.
*   **Cons**: Two lists of languages that disagree, a special case in `validate_pref` and
    `resolve_ai_language`, and AI output that cannot be Chinese.
*   **Reason for Rejection**: it adds a concept ("interface-only language") to save a few
    dozen strings, and cannot meet Goal 3.

### Alternative C: Decline the PR

*   **Pros**: No fifth language to maintain on every string change and release.
*   **Cons**: Drops a finished translation. Most of the upkeep is translating each new
    string and release note, which agents already do for Spanish, French and German.
*   **Reason for Rejection**: the upkeep is small next to a finished translation of the
    whole interface for a large user base.

### Alternative D: Use `zh-Hans` as the code

*   **Pros**: Leaves room for `zh-Hant` later without renaming.
*   **Cons**: i18next, `Intl` and the existing `from_pref` all reduce tags to the primary
    subtag; a `zh-Hans` code needs a special case in each. The PR's files are named `zh`.
*   **Reason for Rejection**: a future Traditional Chinese can be added as `zh-Hant`
    alongside `zh` with fallback `zh-Hant` → `zh`, so `zh` does not block it.

## Risks & Mitigations

| Risk | Mitigation |
| :--- | :--- |
| **Translation quality and drift.** Nobody on the project reads Chinese; the parity test checks keys, not meaning. | State the quality model in the decision entry and the PR body ("agent-translated, community corrections welcome"); reuse the PR's terms for new keys; the terminology test guards the locked terms. |
| **Small models ignore the language instruction** or answer in Traditional characters. | The eval language checks (section 8) fail non-Chinese answers; the eval runs at least on the bundled model. Script choice is not checked by an eval. |
| **Search and help lookup work poorly for Chinese queries.** FTS5 `unicode61` does not segment Chinese; the embedding model is English-centric; the help lookup can return nothing for a Chinese question. | Measured before release (Verification Plan); stated in the release note (Decision 3); the fix is its own design (Future Improvements). |
| **Missing CJK font on Linux** shows empty boxes. | The 0.7.x Chinese release note and the Linux section of `docs/RELEASE.md` say a CJK font (Noto Sans CJK) is needed; no package dependency is added. |
| **Japanese glyph forms** for shared Han characters. | `<html lang="zh-Hans">` (section 2). |
| **Memory settings override "Same as UI".** `services/memory/config.rs` defaults `ai_output_language` to `"English"` and writes it on every save; `resolve_ai_language` reads it before `ui_language`. A Chinese user who saves Memory settings gets English AI output. Pre-existing, affects every language. | Separate `fix/` PR, ideally merged before this one. CUJ 3 is checked on a DB without the key. |
| **Heuristic nets do not fire on Chinese** (Non-Goals keyword list). | Known gap; the planner handles routing for every language. |
| **Security.** | No new input surface: `validate_pref` already validates the value. |

## Non-Functional Requirements

*   **Privacy**: No new network call, provider, or stored data. The translation files are
    UI strings only; eval cases under `src-tauri/evals/` are synthetic.
*   **Performance**: The Chinese bundle adds about 100 KB of JSON to the frontend build,
    in line with each other language. Negligible effect on the AI path: the language name
    is a few tokens in the existing instruction. The system prompt's language line is part
    of the KV-prefix cache key; it only changes when the user changes language, as today.
*   **Rollback**: Reverting the merge removes `zh`. A user who chose Chinese then has
    `ui_language = zh` stored; the older backend's `from_pref` returns `None`, the
    frontend's `isSupportedLanguage` rejects it, and the app falls back to the OS locale or
    English. Attachment-rule tags and names created in Chinese stay as user data. No
    migration is needed.
*   **Fonts**: The UI font stack is `Inter, system-ui, …`. Inter has no CJK glyphs, so
    Chinese text uses the system fallback (PingFang SC on macOS, Microsoft YaHei on
    Windows, Noto Sans CJK on Linux when installed). See Risks for Linux.

## Additional Resources

*   PR #241 description and diff (`gh pr view 241`).
*   `src-tauri/src/services/i18n.rs` — language resolution chain.
*   `docs/DECISIONS.md` entries:
    *   "2026-09-29 — Suggested attachment rules tag the document kind in the UI language"
    *   "2026-10-05 — Bundled, translated release notes after an update; update toast
        returns every 24h"
    *   "2026-09-17 — The chat answers questions about EmailOps itself from the bundled
        guides, via RAG"
    *   "2026-09-18 — The routing keyword list accelerates, the query planner decides"
*   Review reports: `2026-12-10-chinese-ui-language-review/`.

## Future Improvements

*   **Chinese search**: a `trigram` FTS5 side table that indexes only rows containing Han
    text, used when the query contains Han characters; other users' indexes are untouched.
    Costs: a second index to keep in sync, a backfill migration, a larger index, merged
    ranking. Plus a multilingual embedding model in the catalog.
*   **Exhaustive matches for the fallback functions**: parse the code into `Language` at
    the caller so `cancel.rs` and `research/*` match without `_ =>` and the compiler
    flags a new language. Changes signatures for all languages.
*   **Chinese attachment-kind keywords** (发票, 收据, 合同) in `KIND_KEYWORDS`.
*   **Traditional Chinese** as `zh-Hant`, with i18next fallback to `zh`.
*   **Chinese help docs** in `docs/site/zh/`, once the docs pipeline can carry a fifth
    language.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

Branch `feature/i18n-zh` from `origin/main`, then rebase the PR author's two commits onto
it with their authorship (`git rebase --onto`; resolve conflicts in `resources.ts`,
`i18next.config.js` and `privacyPolicy.ts` by keeping `main`'s code plus the `zh` lines).
Work in four phases; commit at the end of each.

| Phase | Items | Gates at the end |
| :--- | :--- | :--- |
| 1. Catalogs | 1–3 | `make gates SET=commit` green; vitest red only on `zh` parity and `releaseNotes.test.ts` until item 3 lands in the same phase, then green |
| 2. Backend (one atomic commit) | 4–13 | `make gates SET=commit` and `SET=push` green |
| 3. Frontend | 14–17 | `make gates SET=commit` and `SET=push` green |
| 4. Evals and process | 18–24 | all gates green; evals per the Verification Plan |

Phase 2 is one commit because adding `Language::Zh` breaks every exhaustive match at once.
Inside it, TDD still applies: first write the failing tests of items 4–13 against the new
variant (they fail to compile, which is the red), then add the variant and every arm.

### Target Files to Create/Modify

#### 1. `src/locales/zh/*.json` (Modify — 20 files from the PR)

*   **Type / Scope**: Translation catalogs.
*   **Proposed Changes**: Add the 307 missing keys and remove the 3 obsolete ones
    (section 5). Rewrite the 36 Embedding keys (section 5 list). Set
    `chat:reasoning.trace.tool` to `tool:` and `chat:reasoning.flow.kind.tool` to
    `tool_call:`.

#### 2. `src/i18n/resources.ts`, `i18next.config.js`, `src/lib/privacyPolicy.ts` (Modify — from the PR)

*   **Type / Scope**: Frontend i18n registration.
*   **Proposed Changes**: As in the PR, rebased: `SUPPORTED_LANGUAGES` gains `'zh'`, the
    20 imports and the `resources.zh` block, `NATIVE_NAMES.zh = '中文'`; `locales` in the
    i18next CLI config gains `'zh'`; `zh` maps to the English privacy page with the PR's
    comment. Add a `zh` row to `src/lib/privacyPolicy.test.ts`.

#### 3. `src/releaseNotes/0.7.0/zh.md` (Create); the PR's `src/releaseNotes/{0.6.17,0.6.18}/zh.md` (Delete)

*   **Type / Scope**: In-app release note.
*   **Proposed Changes**: Translated from `0.7.0/en.md`, using the Chinese UI labels.

#### 4. `src-tauri/src/services/i18n.rs` (Modify)

*   **Type / Scope**: Rust language model.
*   **Proposed Changes**: Add `Language::Zh`; extend `ALL` (`[Language; 5]`), `as_code`,
    `english_name` (`"Simplified Chinese"`), `native_name` (`"中文"`) and `from_pref`
    (`"zh" | "chinese"`). Update the module, enum and `PREF_*` doc comments. Tests:
    `from_pref` parses `zh`, `ZH`, `zh-CN`, `zh_CN`, `zh-Hans-CN`, `zh-TW`, `chinese`;
    rejects `ja`, `ko`; `resolve_ai_language` returns `Zh` when only `ui_language = zh` is
    set; `ALL` is `[En, Es, Fr, De, Zh]`.

#### 5. `src-tauri/src/commands/preferences.rs` (Modify)

*   **Type / Scope**: Tauri command validation and locale detection.
*   **Proposed Changes**: Both error strings list `en/es/fr/de/zh`. Add
    `ui_language_for_os_locale` (section 2) and call it from `get_system_locale`. Tests:
    `validate_pref("ui_language", "zh")` and `"zh-CN"` are accepted, `"pt"` is rejected;
    `validate_pref("ai_output_language_v2", "zh")` is accepted. Table test of
    `ui_language_for_os_locale`:

    | Input | Result |
    | :--- | :--- |
    | `zh`, `zh-CN`, `zh-SG`, `zh-Hans`, `zh-Hans-CN`, `zh_CN.UTF-8` | `Zh` |
    | `zh-TW`, `zh-HK`, `zh-MO`, `zh-Hant`, `zh-Hant-TW`, `zh_TW.UTF-8`, `zh_HK` | `En` |
    | `es-ES`, `de_DE.UTF-8` | `Es`, `De` |
    | `ja-JP`, `` (empty) | `En` |

#### 6. `src-tauri/src/sync/provider.rs`, `src-tauri/src/services/thread_clean.rs` (Modify)

*   **Type / Scope**: Outgoing-mail footer and its recognition.
*   **Proposed Changes**: Replace `footer_prefix` with `footer_label` (section 4); update
    both builders and `is_app_footer`, and the import in `thread_clean.rs`. Tests: the
    plain footer for `Zh` contains the line `通过 EmailOps 发送`; the HTML footer contains
    `通过 <a href="…" style="color:#888">EmailOps</a> 发送`; the footers for the four
    existing languages are byte-identical to today's (snapshot the strings first);
    `thread_clean`'s footer tests `the_app_footer_is_not_what_the_sender_wrote` and
    `a_model_never_reads_the_app_footer` loop over `Language::ALL`, so they cover the
    Chinese plain and HTML footers with no change.

#### 7. `src-tauri/src/services/mail_notifications.rs` (Modify)

*   **Type / Scope**: Desktop notification text.
*   **Proposed Changes**: Add the `Language::Zh` `Texts` arm (section 4). Extend
    `texts_follow_the_ui_language` with a `zh` case.

#### 8. `src-tauri/src/services/calendar/itip.rs` (Modify)

*   **Type / Scope**: RSVP reply subject.
*   **Proposed Changes**: Add the three `Zh` arms and three test rows
    (`itip_reply_subject(Accepted, "项目评审", Zh) == "已接受：项目评审"`, likewise for
    declined and tentative).

#### 9. `src-tauri/src/services/chat/{form_turn.rs, open_draft.rs, turn.rs, cancel.rs}` (Modify)

*   **Type / Scope**: Chat fallback replies.
*   **Proposed Changes**: Add the `Zh` arms of section 4 to `form_turn` (two functions),
    `open_draft::draft_too_long_reply` and `empty_answer_hint`, and a `"zh"` arm to
    `cancelled_answer`. Switch `the_too_long_reply_exists_in_every_app_language` to
    `Language::ALL`. Add the section 4 table test for `cancelled_answer` and
    `empty_answer_hint`; `empty_answer_hint(Zh)` contains `换个说法`.

#### 10. `src-tauri/src/services/chat/research/{mode.rs, notes.rs, prompts.rs}` (Modify)

*   **Type / Scope**: Research-mode answer text.
*   **Proposed Changes**: Add the `"zh"` arms (section 4). Tests:
    `list_answer` for 3 matches, 5 emails, 12 read, 2 batches, 1 failed, in `zh`, equals
    `有 3 个会话（5 封邮件）回答了你的问题。\n\n### 完整列表 (3)\n\n…\n已分 2 批读取 12 封邮件。1 批未能读取。`
    (list lines as rendered); with no matches it starts with
    `在已读的 12 封邮件中，没有会话能回答你的问题。`; `cancelled_note("zh", 12, 40)` equals
    `研究已被用户取消，已读 12 / 40 封邮件。`; the section 4 table test over the four
    functions.

#### 11. `src-tauri/src/services/forms/registry.rs`, `src-tauri/src/services/shared_docs/mail_text.rs` (Modify)

*   **Type / Scope**: Lens-form confirmation; shared-document mail.
*   **Proposed Changes**: Add the `Zh` arms (section 4). The existing test
    `every_language_names_the_document_and_the_sharer` covers the placeholders for `Zh`
    through `Language::ALL`; no new placeholder test.

#### 12. `src-tauri/src/services/attachment_suggestions.rs` (Modify)

*   **Type / Scope**: Suggested attachment-rule tag labels.
*   **Proposed Changes**: Add the five `Zh` arms of `kind_label`. Switch
    `every_kind_has_a_tag_in_every_language` from the hand-written four-language array to
    `Language::ALL`; this is the test that fails today when `Zh` is added, because the
    `_ => ""` arm compiles. Add `(Zh, "发票")` to the invoice-label table test.

#### 13b. `src-tauri/src/services/chat/turn.rs` (Modify — found in verification)

*   **Type / Scope**: Reply-language reminder and Chinese side-effect gates (section 3).
*   **Proposed Changes**: Tests: the final user message has `(Reply in Simplified
    Chinese.)` right before the question; the closing instruction ends with `Reply in
    Simplified Chinese.`; a Chinese draft, memory and task request opens its tool, a
    Chinese summary request does not; `好的` after `需要我帮你起草回复吗？` confirms.

#### 13. `src-tauri/src/services/emails/drafts.rs` (Modify)

*   **Type / Scope**: Draft prompt helper.
*   **Proposed Changes**: `missing_fact_example` gains the `[日期]` arm for "Chinese" and
    "Simplified Chinese". Test: both names return `[日期]`; `None` still returns `[date]`.

#### 14. `src/components/Settings/AiSettings.tsx` (Modify)

*   **Type / Scope**: AI settings loader.
*   **Proposed Changes**: Replace `/^(en|es|fr|de)$/i.test(...)` with
    `isSupportedLanguage(v2.trim().toLowerCase())`. Test in
    `AiSettings.server.test.tsx`, which already mocks `api.getPref`: with
    `ai_output_language_v2` = `zh`, the selector shows `zh`, not "Same as UI".

#### 15. `src/i18n/index.ts` (Modify), `src/i18n/htmlLang.test.ts` (Create)

*   **Type / Scope**: Document language attribute.
*   **Proposed Changes**: Export `htmlLangFor`; in `initI18n`, register the
    `languageChanged` listener before the first `init` and set the attribute after it
    (section 2). Tests: `htmlLangFor('zh') === 'zh-Hans'`, `htmlLangFor('es') === 'es'`;
    after `initI18n('zh')`, `document.documentElement.lang === 'zh-Hans'`; after
    `i18n.changeLanguage('fr')`, it is `fr`.

#### 16. `src/lib/intl.ts` (Modify)

*   **Type / Scope**: Date formatting locale.
*   **Proposed Changes**: `formattingLocale('zh', 'TW') === 'zh-Hans-TW'`,
    `formattingLocale('zh', null) === 'zh-Hans'`; other languages unchanged. Unit tests
    for those cases plus `formattingLocale('en', 'GB') === 'en-GB'`.

#### 17. `src/lib/errors.test.ts`, `src/i18n/terminology.test.ts` (Modify, Create); `src/locales/de/settings.json` (Modify)

*   **Type / Scope**: Unit tests; one German string.
*   **Proposed Changes**: `errors.test.ts`: import `SUPPORTED_LANGUAGES` and replace
    `it.each(['en','es','fr','de'])` with `it.each(SUPPORTED_LANGUAGES)`. Create the
    terminology test (section 6); fix the German value it reports.

#### 18. `src-tauri/src/evals/lang_script.rs` (Create), `src-tauri/src/evals/mod.rs` (Modify)

*   **Type / Scope**: Shared eval helper.
*   **Proposed Changes**: `han_ratio` and the `CHINESE_MIN_HAN_RATIO = 0.2` constant
    (section 8), with unit tests.

#### 19. `src-tauri/src/evals/draft_cases.rs`, `src-tauri/evals/drafts/cases.yaml` (Modify)

*   **Type / Scope**: Draft eval.
*   **Proposed Changes**: The script rule in `is_foreign_line` (section 8) with unit tests;
    the `reply_no_signature_zh` case.

#### 20. `src-tauri/src/evals/shortcuts/metrics.rs` (Modify)

*   **Type / Scope**: Chat-shortcut eval language rubric.
*   **Proposed Changes**: The `zh` branch and the Han-heavy failure for other languages
    (section 8). Doc comment lists five languages. Unit tests: a Chinese answer passes
    `zh` and fails `es`; an English answer fails `zh`.

#### 21. `src-tauri/evals/translation/cases.yaml` (Modify)

*   **Type / Scope**: Translation eval.
*   **Proposed Changes**: Add `detect_zh_invoice` and `translate_es_to_chinese`
    (section 8).

#### 22. Docs: `docs/site/{en,es,fr,de}/getting-started.md`, `docs/site/{en,es,fr,de}/features.md` (Modify)

*   **Type / Scope**: Published docs claims.
*   **Proposed Changes**: Add Chinese to these sentences, and after the `features.md` one
    add "The help guides are in English, Spanish, French and German." (translated in each
    sibling):
    *   `getting-started.md`: en "interface language (English, Spanish, French, German)."
        and its siblings, es "idioma de la interfaz (español, inglés, francés, alemán).",
        fr "langue de l'interface (français, anglais, espagnol, allemand).", de "Sprache
        der Oberfläche (Deutsch, Englisch, Spanisch, Französisch).".
    *   `features.md`, under `<!-- claim:feat-interface-1 -->`: en "a UI available in
        English, Spanish, French and German.", es "una interfaz disponible en español,
        inglés, francés y alemán.", fr "une interface disponible en français, anglais,
        espagnol et allemand.", de "eine Oberfläche auf Deutsch, Englisch, Spanisch und
        Französisch.".

    `feat-interface-1` in `docs/site/claims.toml` is checked as `{ app = true }`; no test
    is bound to it. Run the `maintain-docs` skill (`make docs-check`).

#### 23. `src/CLAUDE.md`, `.claude/skills/build-ai-feature/SKILL.md`, `.claude/skills/release/SKILL.md`, `docs/RELEASE.md` (Modify)

*   **Type / Scope**: Agent and release process.
*   **Proposed Changes**:
    *   `src/CLAUDE.md` and `build-ai-feature/SKILL.md`: locale lists gain `zh`; the
        trace-label rule names Spanish and Chinese (section 6).
    *   `release/SKILL.md` Phase 3b writes `src/releaseNotes/X.Y.Z/{en,es,fr,de,zh}.md` and
        its translation step names Chinese; the docs phase still says four languages.
    *   `docs/RELEASE.md`: the Linux packaging notes say Chinese needs a CJK font.

#### 24. `docs/DECISIONS.md` (Modify)

*   **Type / Scope**: Decision log.
*   **Proposed Changes**: Append, in the file's format:

    ```markdown
    ## 2026-12-10 — Simplified Chinese is a fifth interface and AI language; docs and search stay as they are

    **Decision:** `zh` joins `Language` and `SUPPORTED_LANGUAGES` as Simplified Chinese for
    the interface, AI output and backend-written text. Traditional system locales
    (`zh-TW/HK/MO`, `zh-Hant`) start in English; a user can still pick 中文. "Embedding(s)"
    and "Logs" stay English in Chinese, and the trace labels `tool:` / `tool_call:` stay
    English in Spanish and Chinese. The release announces Chinese and states that search
    and help guides work best in the four other languages. Help docs, the website and
    CJK-aware search are out of scope.
    **Context:** Community PR #241 translated the React interface only; the backend
    rejected `zh`. The work landed on `feature/i18n-zh` with the contributor's commits
    rebased under their authorship, and #241 was closed with credit. The catalog is
    agent-translated from English and nobody on the project reads Chinese: community
    corrections are welcome. Measured retrieval gap: <fill from the Verification Plan>.
    **Rejected:** Interface-only merge (language not selectable; AI and backend stay
    English). An interface-only language without a `Language` variant (two disagreeing
    lists; AI cannot answer in Chinese). Declining the PR (drops a finished translation for
    small upkeep). `zh-Hans` as the code (special case in i18next, `Intl` and `from_pref`;
    `zh-Hant` can be added beside `zh` later). Mapping Traditional locales to Simplified
    (imposes a script the user did not choose). Pushing to the contributor's fork (force-push
    over a branch 458 commits behind).
    ```

### Verification Plan

*   **Compilation/Build**: `make check` (`npm run check`: lint, typecheck, all tests,
    clippy).
*   **Gates**: `make gates SET=commit` and `make gates SET=push` through the `gate-runner`
    subagent; the parity test reports 0 missing keys for `zh`; `npm run i18n:check` with
    `zh` in the config; lefthook's JSX-literal and `no-invoke-outside-api` guards on commit.
*   **Evals**:
    *   `make eval-draft-cases ARGS="--case _zh --repeat 3"` passes 3/3 (`--case` is a
        substring filter).
    *   `cd src-tauri && cargo run --features eval --example translation_eval -- --case detect_zh_invoice`
        and `-- --case translate_es_to_chinese` pass (`--case` is an exact id).
    *   No regression: run `make cli-eval ARGS="--tier smoke --json"` on `origin/main`
        first and save the result under `src-tauri/reports/`; on the branch, no case goes
        from pass to fail.
    *   `make eval-draft-cases ARGS="--repeat 3"` for the existing `en/es/fr/de` cases: no
        case goes from pass to fail because of the new script rule.
*   **CLI check of CUJ 3** (no CLI command sets `ui_language`, and `ChatTrace` carries no
    system prompt, so the check sets the preference in a scratch copy of the demo DB and
    asserts on the answer):
    1.  Copy `.emailops-demo-data/` to a scratch directory (the demo DB is shared across
        worktrees; never edit it in place).
    2.  In the copy: `INSERT OR REPLACE INTO user_preferences(key, value) VALUES
        ('ui_language','zh');` and `DELETE FROM user_preferences WHERE key IN
        ('ai_output_language','ai_output_language_v2');`.
    3.  `make cli-run EMAILOPS_DATA_DIR=<copy> ARGS="chat '总结一下今天的邮件' --json"`, and
        likewise a new-draft request (`帮我给 Ana 写一封邮件，确认周四的会议`). Pass when
        `han_ratio(answer) ≥ 0.2` for both.
*   **Retrieval gap (feeds Decision 3)**: on the same scratch copy, with `--trace`, ask a
    retrieval-dependent question in Chinese and the same question in English (one of the
    demo persona's canonical queries). Record sources found and whether the answer is
    right for each, and copy the result into the decision entry.
*   **E2E/Integration**: the `verify-emailops` skill on the demo instance: switch to 中文
    (CUJ 1), relaunch, check the interface stays Chinese and `<html lang>` is `zh-Hans`.
    Screenshots of Settings, Inbox, Chat and Compose: check that full-width glyphs do not
    overflow fixed-width controls and that line height does not clip Chinese text.
*   **CUJ 2**: verified by the `ui_language_for_os_locale` table test (item 5).
*   **Privacy**: `privacy-reviewer` subagent on the branch diff and the PR body.

--------------------------------------------------------------------------------

<!-- Provenance: Indicates initial structural drafting via EGM. -->

*Drafted with EGM*
