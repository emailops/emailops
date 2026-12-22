//! Keeping EmailOps running after its window is closed, so sync,
//! notifications and scheduled messages go on.
//!
//! Pure decisions only; `lib.rs` owns the window and the tray icon.

use crate::db::Database;
use crate::models::error::Result;
use crate::services::chat::research::ExitDecision;
use crate::services::i18n::Language;

/// Off only when "false". The Settings switch writes it.
pub const KEEP_RUNNING_PREF: &str = "keep_running_in_background";
/// Set once the first-close notice was shown.
pub const NOTICE_SHOWN_PREF: &str = "background_notice_shown";
/// Passed by the login entry (`util::autostart`): open without a window.
pub const HIDDEN_ARG: &str = "--hidden";

/// Linux is left out: many desktops have no tray, so a hidden EmailOps would
/// have no visible way to quit.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// What closing the window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    Hide,
    /// Closing would end a research run: hold it and ask.
    AskAboutResearch,
    Quit,
}

/// The strings shown outside the window.
pub struct Texts {
    pub title: &'static str,
    pub body: &'static str,
    /// The tray menu.
    pub open: &'static str,
    pub quit: &'static str,
}

/// Whether closing the window leaves EmailOps running. Never before the first
/// setup is finished: there is no mail to keep watching yet.
pub fn keep_running(pref: Option<&str>, onboarded: bool, supported: bool) -> bool {
    supported && onboarded && pref != Some("false")
}

pub fn plan_close(keep_running: bool, exit: ExitDecision) -> CloseAction {
    match (keep_running, exit) {
        (true, _) => CloseAction::Hide,
        (false, ExitDecision::Ask) => CloseAction::AskAboutResearch,
        (false, ExitDecision::Allow) => CloseAction::Quit,
    }
}

/// Whether quitting must first ask about running research. A locked app cannot
/// ask: the question lives behind the lock screen, and Quit must always work.
pub fn exit_decision(research: ExitDecision, locked: bool) -> ExitDecision {
    if locked {
        ExitDecision::Allow
    } else {
        research
    }
}

pub fn starts_hidden(args: &[String], keep_running: bool) -> bool {
    keep_running && args.iter().skip(1).any(|arg| arg == HIDDEN_ARG)
}

/// [`keep_running`] on the stored preferences.
pub fn is_enabled(db: &Database) -> Result<bool> {
    let onboarded = db.get_preference("onboarding_completed")?.as_deref() == Some("true");
    Ok(keep_running(
        db.get_preference(KEEP_RUNNING_PREF)?.as_deref(),
        onboarded,
        SUPPORTED,
    ))
}

/// True the first time only: closing the window used to quit, so say once that
/// it no longer does.
pub fn take_notice(db: &Database) -> Result<bool> {
    if db.get_preference(NOTICE_SHOWN_PREF)?.is_some() {
        return Ok(false);
    }
    db.set_preference(NOTICE_SHOWN_PREF, "true")?;
    Ok(true)
}

pub fn texts(language: Language) -> Texts {
    match language {
        Language::En => Texts {
            title: "EmailOps is still running",
            body: "Mail and scheduled messages keep working. Change this in Settings → System.",
            open: "Open EmailOps",
            quit: "Quit EmailOps",
        },
        Language::Es => Texts {
            title: "EmailOps sigue abierto",
            body: "El correo y los envíos programados siguen funcionando. Cámbialo en Ajustes → Sistema.",
            open: "Abrir EmailOps",
            quit: "Salir de EmailOps",
        },
        Language::Fr => Texts {
            title: "EmailOps est toujours ouvert",
            body: "Le courrier et les envois programmés continuent. Modifiez-le dans Paramètres → Système.",
            open: "Ouvrir EmailOps",
            quit: "Quitter EmailOps",
        },
        Language::De => Texts {
            title: "EmailOps läuft weiter",
            body: "E-Mails und geplante Nachrichten funktionieren weiter. Ändern unter Einstellungen → System.",
            open: "EmailOps öffnen",
            quit: "EmailOps beenden",
        },
        Language::Zh => Texts {
            title: "EmailOps 仍在运行",
            body: "邮件和定时发送会继续工作。可在 设置 → 系统 中更改。",
            open: "打开 EmailOps",
            quit: "退出 EmailOps",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_running_unless_turned_off_unsupported_or_not_set_up() {
        for (pref, onboarded, supported, expected) in [
            (None, true, true, true),
            (Some("true"), true, true, true),
            (Some("false"), true, true, false),
            (None, false, true, false),
            (Some("true"), true, false, false),
        ] {
            assert_eq!(
                keep_running(pref, onboarded, supported),
                expected,
                "pref={pref:?} onboarded={onboarded} supported={supported}"
            );
        }
    }

    #[test]
    fn a_hidden_window_never_interrupts_research_but_quitting_asks() {
        assert_eq!(plan_close(true, ExitDecision::Allow), CloseAction::Hide);
        assert_eq!(plan_close(true, ExitDecision::Ask), CloseAction::Hide);
        assert_eq!(plan_close(false, ExitDecision::Ask), CloseAction::AskAboutResearch);
        assert_eq!(plan_close(false, ExitDecision::Allow), CloseAction::Quit);
    }

    #[test]
    fn quit_asks_about_research_unless_the_app_is_locked() {
        assert_eq!(exit_decision(ExitDecision::Ask, false), ExitDecision::Ask);
        assert_eq!(exit_decision(ExitDecision::Ask, true), ExitDecision::Allow);
        assert_eq!(exit_decision(ExitDecision::Allow, false), ExitDecision::Allow);
    }

    #[test]
    fn starts_hidden_only_when_asked_and_able_to_stay_in_the_background() {
        let hidden = ["emailops".to_string(), HIDDEN_ARG.to_string()];
        assert!(starts_hidden(&hidden, true));
        assert!(!starts_hidden(&hidden, false), "a window nobody can reopen");
        assert!(!starts_hidden(&hidden[..1], true));
    }

    #[test]
    fn the_notice_is_due_once() {
        let db = Database::new_for_testing().unwrap();
        assert!(take_notice(&db).unwrap());
        assert!(!take_notice(&db).unwrap());
    }

    #[test]
    fn the_preference_is_read_from_the_database() {
        let db = Database::new_for_testing().unwrap();
        assert!(!is_enabled(&db).unwrap(), "not set up yet");
        db.set_preference("onboarding_completed", "true").unwrap();
        assert_eq!(is_enabled(&db).unwrap(), SUPPORTED);
        db.set_preference(KEEP_RUNNING_PREF, "false").unwrap();
        assert!(!is_enabled(&db).unwrap());
    }

    #[test]
    fn the_notice_names_the_settings_tab_in_every_language() {
        for (language, tab) in [
            (Language::En, "System"),
            (Language::Es, "Sistema"),
            (Language::Fr, "Système"),
            (Language::De, "System"),
            (Language::Zh, "系统"),
        ] {
            assert!(texts(language).body.contains(tab), "{tab}");
        }
    }
}
