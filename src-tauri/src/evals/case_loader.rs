// YAML case loader.
//
// Parses `*.yaml` files under `src-tauri/evals/chat/cases/` into typed
// `EvalCase` structs. The YAML format is documented inline in
// `user_queries.yaml`.

use std::path::Path;

use chrono::NaiveDate;
use serde::Deserialize;

use crate::evals::{EvalError, EvalResult};
use crate::models::RouteMode;

/// What "today" means for a case at run time. The chat path reads
/// `services::clock::current()` to format date strings into the system prompt
/// and to compute the search window for the today/this-week shortcuts; the
/// harness installs a `FixedClock` derived from this value so cases that
/// depend on "today" can run deterministically against a static fixture (the
/// demo DB) without drifting as wall-clock advances.
///
/// YAML shapes:
/// ```yaml
/// as_of: "2024-01-15"   # pin to a literal UTC date
/// as_of: latest         # resolve to MAX(received_at) in the case's account inbox
/// ```
/// `as_of` is optional — absent means "use the system clock", preserving the
/// pre-existing behaviour for every case that didn't opt in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsOf {
    /// Pin to an explicit UTC date.
    Date(NaiveDate),
    /// Resolve to the newest email's date in the case's account inbox at run
    /// start. Keeps cases robust against demo-DB regeneration where the
    /// dataset's "today" floats with wall-clock at generation time.
    Latest,
}

impl<'de> serde::Deserialize<'de> for AsOf {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("latest") {
            Ok(AsOf::Latest)
        } else {
            NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
                .map(AsOf::Date)
                .map_err(|e| serde::de::Error::custom(format!("invalid as_of {trimmed:?}: {e}")))
        }
    }
}

/// Metrics the judge can run for a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricKind {
    AnswerRelevancy,
    Faithfulness,
    ContextualRelevancy,
    ContextualRecall,
}

impl MetricKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MetricKind::AnswerRelevancy => "answer_relevancy",
            MetricKind::Faithfulness => "faithfulness",
            MetricKind::ContextualRelevancy => "contextual_relevancy",
            MetricKind::ContextualRecall => "contextual_recall",
        }
    }
}

/// A case's `ambient_draft`: `ChatDraftContext` with the email a reply
/// answers named by its thread's subject, since the demo generator redraws ids.
#[derive(Debug, Clone, Deserialize)]
pub struct DraftCase {
    pub kind: crate::models::DraftKind,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    pub body: String,
    /// The subject of the thread a reply answers; the draft answers its newest
    /// email.
    #[serde(default)]
    pub reply_to_subject: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EvalCase {
    pub id: String,
    pub question: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default = "default_tier")]
    pub tier: String,
    #[serde(default)]
    pub model: Option<String>,

    /// Context window, in tokens, the embedded model runs this case with —
    /// over the stored `chat.n_ctx` preference, which is left untouched. Use
    /// it to pin a case to the 8k tier a machine under 16 GB gets. Ignored by
    /// the HTTP providers, which have their own window.
    #[serde(default)]
    pub n_ctx: Option<u32>,

    /// Questions asked, in order, in the same conversation before `question`.
    /// Each runs as a real turn, so the evaluated turn replays them the way
    /// the app would — emails they retrieved included. Every check applies to
    /// the final turn only.
    #[serde(default)]
    pub previous_questions: Vec<String>,

    /// Account override for this case — either the account id or the account's
    /// email address. When set, overrides the CLI --account flag and the
    /// auto-resolved default. Used so cases can target the mailbox where the
    /// test data actually lives.
    #[serde(default)]
    pub account: Option<String>,

    /// Thread id to seed the conversation with. When set, the harness creates
    /// the conversation via `create_conversation_with_thread` (instead of an
    /// empty chat), so `run_chat_turn` takes the thread-bound short-circuit —
    /// the path that grounds the answer in this single thread and exposes only
    /// the `generate_email_draft` tool. Use this to eval thread-bound chat
    /// (e.g. "draft a reply") rather than the RAG/tools pipeline.
    #[serde(default)]
    pub thread_id: Option<String>,

    /// The thread's *subject*, resolved to an id against the DB at run time.
    ///
    /// Prefer this over `thread_id` for demo-DB fixtures: the generator draws
    /// thread ids at random, so a literal id silently stops matching on the
    /// next `make demo-db` and every case bound to it dies. Subjects are
    /// authored content and survive regeneration. Setting both is rejected.
    #[serde(default)]
    pub thread_subject: Option<String>,

    /// Thread the "main view" has open, passed as *ambient* context for this
    /// turn — the chat panel's removable context chip, not a seeded
    /// conversation. Distinct from `thread_id`: that one binds the whole
    /// conversation up front (`ChatTurnMode::ConversationThread`), while this
    /// exercises `ChatTurnMode::AmbientThread`, which resolves per turn and is
    /// never persisted.
    #[serde(default)]
    pub ambient_thread_id: Option<String>,

    /// `ambient_thread_id` by subject — same rationale as `thread_subject`,
    /// resolved against `ambient_account` when set, else the case's account.
    #[serde(default)]
    pub ambient_thread_subject: Option<String>,

    /// Account owning `ambient_thread_id`. Set it when the thread belongs to a
    /// *different* account than `account` — that is the interesting case, since
    /// the panel runs on the first enabled account in unified ("All accounts")
    /// mode while the user can be reading any account's thread. Leaving this
    /// unset makes the turn fall back to its own account.
    #[serde(default)]
    pub ambient_account: Option<String>,

    /// PDF attachment the viewer has open, by file name, passed as ambient
    /// context (`ChatTurnMode::AmbientDocument`). Resolved under
    /// `ambient_account` when set, else the case's account. By name because
    /// the demo generator redraws ids.
    #[serde(default)]
    pub ambient_attachment_filename: Option<String>,

    /// The draft the user is writing, sent as `TurnContext.draft` the way the
    /// chat panel's draft chip sends it (with a composer open, so
    /// `generate_email_draft` is refused).
    #[serde(default)]
    pub ambient_draft: Option<DraftCase>,

    /// Expected router mode. Absence skips the route check.
    #[serde(default)]
    pub expected_route: Option<RouteMode>,

    /// Tool names that must appear in `trace.tool_calls` (in any order).
    #[serde(default)]
    pub expected_tools_called: Vec<String>,

    /// Tool names that must NOT appear in `trace.tool_calls`. For turns whose
    /// correct behaviour is a plain text answer — e.g. thread-bound
    /// translate/summarise requests, which must not reach for
    /// `generate_email_draft` and save a draft instead of answering.
    #[serde(default)]
    pub expected_tools_not_called: Vec<String>,

    /// Case-insensitive substrings that must appear in the final assistant content.
    #[serde(default)]
    pub expected_answer_contains: Vec<String>,

    /// Case-insensitive substrings of which AT LEAST ONE must appear in the
    /// final assistant content. Use when a single fact has several equally
    /// correct phrasings — a retrieval answer that names the right email by
    /// subject on one run and by date on the next. `expected_answer_contains`
    /// is an AND and would flake on that; listing both here does not.
    #[serde(default)]
    pub expected_answer_contains_any: Vec<String>,

    /// The UI language the case runs in (`"zh"`): `ui_language` is set and the
    /// AI output language overrides are cleared, so the reply follows the UI,
    /// then all three are put back. Absent: the demo DB's own preferences.
    #[serde(default)]
    pub ui_language: Option<String>,

    /// The language the final answer must be written in. Only `"zh"` is
    /// checked, by script (`lang_script`); the stop-word languages have their
    /// own rubric in the shortcut eval.
    #[serde(default)]
    pub expected_answer_language: Option<String>,

    /// Case-insensitive substrings that must NOT appear in the final assistant
    /// content. Guards against failure-mode phrasings ("I couldn't access…")
    /// that a positive anchor cannot distinguish from a real answer.
    #[serde(default)]
    pub expected_answer_not_contains: Vec<String>,

    /// Case-insensitive substrings that must appear in the serialized JSON
    /// arguments of at least one traced tool call — pins what a tool was asked
    /// (e.g. the exact sender address), not just that it ran.
    #[serde(default)]
    pub expected_tool_args_contains: Vec<String>,

    /// Case-insensitive substrings that must appear in NO traced tool call's
    /// arguments. The positive form above passes as soon as ONE call matches,
    /// so it cannot pin a wrong FIRST call (a planner that asked for 5 rows
    /// and a later call that asked for 25); this one can.
    #[serde(default)]
    pub expected_tool_args_not_contains: Vec<String>,

    /// Guide pages (file stems under `docs/site/<lang>/`, e.g. `ai-features`)
    /// of which the help lookup must serve at least one section. Asserts the
    /// answer was grounded in the right guide: the `help://` link in the
    /// answer cannot, since the turn appends one whenever ANY section rode in
    /// the prompt.
    #[serde(default)]
    pub expected_help_pages_any: Vec<String>,

    /// When true, mailbox RAG must feed no email to the model. For questions
    /// about the app, which the guides answer.
    #[serde(default)]
    pub expected_no_email_sources: bool,

    /// Run the turn in research mode (the chat's per-message "Research"
    /// toggle): paged search + wide retrieval, read in batches, one report.
    #[serde(default)]
    pub research: bool,

    /// Research-mode coverage floor: the turn must have read at least this
    /// many emails. Absence skips the check.
    #[serde(default)]
    pub expected_min_research_emails: Option<u32>,

    /// Research precision, as case-insensitive subject substrings of the
    /// conversations the run matched (its sources): each `expected` one must
    /// be among them, no `forbidden` one may be. Pins a run that reads the
    /// right mail but counts the wrong conversations — a quote the user
    /// received counted as one the user sent.
    #[serde(default)]
    pub expected_research_matches: Vec<String>,
    #[serde(default)]
    pub forbidden_research_matches: Vec<String>,

    /// Research recall: the run must match at least this many conversations.
    /// Precision checks alone reward a run that drops real answers — a match
    /// wrongly read as background disappears from the list without a trace.
    #[serde(default)]
    pub expected_min_research_matches: Option<u32>,

    /// The answer form research must pick: `list` / `count` (written in code,
    /// no report call) or `analysis` (a report).
    #[serde(default)]
    pub expected_research_mode: Option<crate::models::ReportMode>,

    /// Case-insensitive subject substrings: every bare `[n]` citation in the
    /// answer must resolve to a numbered source whose subject contains one of
    /// them — the way the UI resolves it. Catches right facts pinned to the
    /// wrong email (a tool-found email cited by a number that belongs to an
    /// unrelated pre-retrieved source).
    #[serde(default)]
    pub expected_cited_subjects: Vec<String>,

    /// Regex pattern the auto-derived conversation title must match.
    #[serde(default)]
    pub expected_title_pattern: Option<String>,

    /// Golden reference answer used by the LLM judge (optional).
    #[serde(default)]
    pub expected_output: Option<String>,

    /// Metrics the judge should run for this case.
    #[serde(default)]
    pub metrics: Vec<MetricKind>,

    /// Pin "today" for this case so time-dependent prompts (e.g. "summarize
    /// today's emails") resolve deterministically against a static fixture.
    /// See [`AsOf`] for the YAML shapes.
    #[serde(default)]
    pub as_of: Option<AsOf>,

    /// Skills installed in the data dir for this case only (see
    /// `evals::skill_fixtures`), so a case can exercise `/name`.
    #[serde(default)]
    pub skills: Vec<crate::evals::skill_fixtures::SkillFixture>,

    /// External tools registered and switched on for this case only (see
    /// `evals::external_tool_fixtures`). Offered to the model only when the
    /// run's context window takes the full prompt (`n_ctx: 16384` or larger).
    #[serde(default)]
    pub external_tools: Vec<crate::evals::external_tool_fixtures::ExternalServerFixture>,

    /// Bundled skills switched on for this case only.
    #[serde(default)]
    pub bundled_skills: Vec<String>,

    /// The skill this turn must follow, invoked with `/name`.
    #[serde(default)]
    pub expected_skill: Option<String>,

    /// No skill may reach this turn by any path.
    #[serde(default)]
    pub expected_no_skill: bool,
}

fn default_category() -> String {
    "general".into()
}

fn default_tier() -> String {
    "smoke".into()
}

/// Load every `*.yaml` file in `dir` into a flat `Vec<EvalCase>`.
pub fn load_cases(dir: &Path) -> EvalResult<Vec<EvalCase>> {
    if !dir.exists() {
        return Err(EvalError::Config(format!(
            "cases directory does not exist: {}",
            dir.display()
        )));
    }

    let mut out: Vec<EvalCase> = Vec::new();
    let mut yaml_paths: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("yaml"))
        .collect();
    yaml_paths.sort();

    for path in yaml_paths {
        let text = std::fs::read_to_string(&path)?;
        let cases: Vec<EvalCase> =
            serde_yaml::from_str(&text).map_err(|e| EvalError::Config(format!("{}: {}", path.display(), e)))?;
        out.extend(cases);
    }

    // Sanity: unique ids.
    let mut seen = std::collections::HashSet::new();
    for c in &out {
        if !seen.insert(c.id.clone()) {
            return Err(EvalError::Config(format!("duplicate case id: {}", c.id)));
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_case(yaml: &str) -> EvalCase {
        let cases: Vec<EvalCase> = serde_yaml::from_str(yaml).expect("parse yaml");
        cases.into_iter().next().expect("at least one case")
    }

    #[test]
    fn a_case_carries_no_draft_unless_it_names_one() {
        assert!(parse_case("- id: t\n  question: q\n").ambient_draft.is_none());
        let c = parse_case(
            r#"
- id: t
  question: "is it complete?"
  ambient_draft:
    kind: reply
    subject: "Re: Q3 report"
    to: ["ana@example.com"]
    body: "The report is attached."
    reply_to_subject: "Q3 report"
"#,
        );
        let draft = c.ambient_draft.expect("draft");
        assert_eq!(draft.kind, crate::models::DraftKind::Reply);
        assert_eq!(draft.reply_to_subject.as_deref(), Some("Q3 report"));
        assert!(draft.cc.is_empty());
    }

    #[test]
    fn a_draft_without_a_kind_or_a_body_does_not_load() {
        for yaml in [
            "- id: t\n  question: q\n  ambient_draft:\n    body: x\n",
            "- id: t\n  question: q\n  ambient_draft:\n    kind: new\n",
        ] {
            assert!(serde_yaml::from_str::<Vec<EvalCase>>(yaml).is_err(), "{yaml}");
        }
    }

    #[test]
    fn skills_default_to_none_and_parse_when_given() {
        assert!(parse_case("- id: t\n  question: q\n").skills.is_empty());
        let c = parse_case(
            r#"
- id: t
  question: "q"
  skills:
    - name: vendor-support
      description: "Find support contacts."
      body: "Step one."
"#,
        );
        assert_eq!(c.skills.len(), 1);
        assert_eq!(c.skills[0].name, "vendor-support");
        assert_eq!(c.skills[0].body, "Step one.");
    }

    #[test]
    fn external_tools_default_to_none_and_parse_when_given() {
        assert!(parse_case("- id: t\n  question: q\n").external_tools.is_empty());
        let c = parse_case(
            "- id: t\n  question: q\n  external_tools:\n    - server: tracker\n      tools:\n        - name: lookup_ticket\n          description: Looks up a ticket.\n          result: T-1 is open.\n",
        );
        assert_eq!(c.external_tools[0].server, "tracker");
        assert_eq!(c.external_tools[0].tools[0].result, "T-1 is open.");
    }

    #[test]
    fn bundled_skills_default_to_none_and_parse_when_given() {
        assert!(parse_case("- id: t\n  question: q\n").bundled_skills.is_empty());
        let c = parse_case("- id: t\n  question: q\n  bundled_skills: [inbox-triage]\n");
        assert_eq!(c.bundled_skills, vec!["inbox-triage"]);
    }

    #[test]
    fn a_case_runs_single_turn_at_the_configured_window_unless_it_says_otherwise() {
        let c = parse_case("- id: t\n  question: q\n");
        assert_eq!(c.n_ctx, None);
        assert!(c.previous_questions.is_empty());

        let c = parse_case(
            r#"
- id: t
  question: "and the third one?"
  n_ctx: 8192
  previous_questions:
    - "what arrived today?"
    - "and yesterday?"
"#,
        );
        assert_eq!(c.n_ctx, Some(8192));
        assert_eq!(c.previous_questions, vec!["what arrived today?", "and yesterday?"]);
    }

    #[test]
    fn as_of_defaults_to_none() {
        let c = parse_case(
            r#"
- id: t
  question: "q"
"#,
        );
        assert_eq!(c.as_of, None);
    }

    #[test]
    fn as_of_accepts_iso_date() {
        let c = parse_case(
            r#"
- id: t
  question: "q"
  as_of: "2024-01-15"
"#,
        );
        assert_eq!(c.as_of, Some(AsOf::Date(NaiveDate::from_ymd_opt(2024, 1, 15).unwrap())));
    }

    #[test]
    fn as_of_accepts_latest_sentinel() {
        let c = parse_case(
            r#"
- id: t
  question: "q"
  as_of: latest
"#,
        );
        assert_eq!(c.as_of, Some(AsOf::Latest));
    }

    /// Regression guard: the public `user_queries.yaml` must parse with the
    /// AsOf-extended schema. If someone reformats the YAML in a way that
    /// breaks deserialisation (e.g. mistyping `as_of: latest` as `as_of:
    /// :latest`), this fires at build time instead of at `make cli-eval` time.
    #[test]
    fn public_user_queries_yaml_parses_with_as_of_field() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("evals/chat/cases");
        let cases = load_cases(&dir).expect("public user_queries.yaml must parse");
        let demo_daily = cases
            .iter()
            .find(|c| c.id == "demo_daily_summary")
            .expect("demo_daily_summary case must be present in the public YAML");
        assert_eq!(
            demo_daily.as_of,
            Some(AsOf::Latest),
            "demo_daily_summary must pin as_of: latest so today resolves against the demo fixture"
        );
    }

    #[test]
    fn as_of_rejects_garbage() {
        let result: std::result::Result<Vec<EvalCase>, _> = serde_yaml::from_str(
            r#"
- id: t
  question: "q"
  as_of: "not-a-date"
"#,
        );
        assert!(result.is_err(), "expected parse failure for garbage as_of value");
    }
}
