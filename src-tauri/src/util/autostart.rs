//! "Open EmailOps when I sign in": one entry in the place each system reads at
//! login. The entry itself is the state, so the switch in Settings always shows
//! what the system will really do.
//!
//! - macOS: a LaunchAgent in `~/Library/LaunchAgents`
//! - Linux: a desktop entry in `~/.config/autostart`
//! - Windows: a value under the user's `Run` registry key

use std::path::{Path, PathBuf};

use crate::models::error::{AppError, Result};
use crate::services::background_mode::HIDDEN_ARG;

#[cfg(any(not(windows), test))]
const LAUNCH_AGENT_LABEL: &str = "com.emailops.app.autostart";
#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// The app as it should be started again: the AppImage file itself, not the
/// program inside its temporary mount.
pub fn app_path() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        return Ok(PathBuf::from(appimage));
    }
    std::env::current_exe().map_err(|e| AppError::IoError(format!("cannot locate EmailOps: {e}")))
}

/// Refuse to register an app that is about to go away.
pub fn ensure_permanent(app: &Path) -> Result<()> {
    if cfg!(debug_assertions) && !cfg!(test) {
        // A debug build registered here would open the real mailbox at login.
        return Err(AppError::InvalidInput(
            "not available in a development build of EmailOps".into(),
        ));
    }
    let path = app.to_string_lossy();
    if path.starts_with("/Volumes/") || path.contains("/AppTranslocation/") {
        return Err(AppError::InvalidInput(
            "move EmailOps to the Applications folder first".into(),
        ));
    }
    Ok(())
}

/// `config_home`: `~/.config` on Linux; `home` is used on macOS.
pub fn is_enabled(home: &Path, config_home: &Path) -> Result<bool> {
    let app = app_path()?;
    #[cfg(windows)]
    {
        let _ = (home, config_home);
        Ok(crate::util::registry::get(RUN_KEY, "EmailOps")?.is_some_and(|v| v == run_value(&app)))
    }
    #[cfg(not(windows))]
    {
        let (file, contents) = entry(home, config_home, &app);
        file_is_current(&file, &contents)
    }
}

pub fn set_enabled(home: &Path, config_home: &Path, enabled: bool) -> Result<()> {
    let app = app_path()?;
    if enabled {
        ensure_permanent(&app)?;
    }
    #[cfg(windows)]
    {
        let _ = (home, config_home);
        if enabled {
            crate::util::registry::set(RUN_KEY, Some("EmailOps"), &run_value(&app))
        } else {
            crate::util::registry::delete_value(RUN_KEY, "EmailOps")
        }
    }
    #[cfg(not(windows))]
    {
        let (file, contents) = entry(home, config_home, &app);
        if enabled {
            write_file(&file, &contents)
        } else {
            remove_file(&file)
        }
    }
}

#[cfg(not(windows))]
fn entry(home: &Path, config_home: &Path, app: &Path) -> (PathBuf, String) {
    if cfg!(target_os = "macos") {
        let file = home
            .join("Library/LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist"));
        (file, launch_agent(app))
    } else {
        (config_home.join("autostart/EmailOps.desktop"), desktop_entry(app))
    }
}

#[cfg(any(not(windows), test))]
fn launch_agent(app: &Path) -> String {
    let path = app
        .to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LAUNCH_AGENT_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{path}</string>
    <string>{HIDDEN_ARG}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#
    )
}

#[cfg(any(not(windows), test))]
/// The Desktop Entry spec escapes twice: the quoted `Exec` argument first, then
/// every backslash of the string value. `%` starts a field code.
fn desktop_entry(app: &Path) -> String {
    let mut quoted = String::new();
    for c in app.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    let exec = quoted.replace('\\', "\\\\");
    format!("[Desktop Entry]\nType=Application\nName=EmailOps\nExec=\"{exec}\" {HIDDEN_ARG}\nTerminal=false\n")
}

#[cfg(any(windows, test))]
fn run_value(app: &Path) -> String {
    format!("\"{}\" {HIDDEN_ARG}", app.display())
}

#[cfg(any(not(windows), test))]
fn file_is_current(file: &Path, contents: &str) -> Result<bool> {
    match std::fs::read_to_string(file) {
        Ok(found) => Ok(found == contents),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(AppError::IoError(format!("{}: {e}", file.display()))),
    }
}

#[cfg(any(not(windows), test))]
fn write_file(file: &Path, contents: &str) -> Result<()> {
    let io = |e: std::io::Error| AppError::IoError(format!("{}: {e}", file.display()));
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    std::fs::write(file, contents).map_err(io)
}

#[cfg(any(not(windows), test))]
fn remove_file(file: &Path) -> Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(AppError::IoError(format!("{}: {e}", file.display())))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_agent_runs_the_app_hidden_at_login() {
        let plist = launch_agent(Path::new("/Applications/EmailOps.app/Contents/MacOS/emailops"));
        assert!(plist.contains("<string>/Applications/EmailOps.app/Contents/MacOS/emailops</string>"));
        assert!(plist.contains("<string>--hidden</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(!plist.contains("KeepAlive"), "quitting must not restart the app");
    }

    #[test]
    fn launch_agent_escapes_the_path() {
        let plist = launch_agent(Path::new("/Apps/A&B <x>/emailops"));
        assert!(
            plist.contains("<string>/Apps/A&amp;B &lt;x&gt;/emailops</string>"),
            "{plist}"
        );
    }

    #[test]
    fn desktop_entry_quotes_and_escapes_the_path() {
        let entry = desktop_entry(Path::new("/opt/My $Apps/100%/EmailOps.AppImage"));
        assert!(
            entry.contains("Exec=\"/opt/My \\\\$Apps/100%%/EmailOps.AppImage\" --hidden\n"),
            "{entry}"
        );
    }

    #[test]
    fn run_value_quotes_the_path() {
        assert_eq!(
            run_value(Path::new(r"C:\Users\a b\EmailOps\emailops.exe")),
            r#""C:\Users\a b\EmailOps\emailops.exe" --hidden"#
        );
    }

    #[test]
    fn turning_the_entry_file_on_and_off_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("not-there-yet").join("entry");
        assert!(!file_is_current(&file, "a").unwrap());
        write_file(&file, "a").unwrap();
        assert!(file_is_current(&file, "a").unwrap());
        remove_file(&file).unwrap();
        remove_file(&file).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn an_entry_for_another_copy_of_the_app_reads_as_off() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("entry");
        write_file(&file, "old path").unwrap();
        assert!(!file_is_current(&file, "new path").unwrap());
    }

    #[test]
    fn a_copy_on_a_disk_image_cannot_be_registered() {
        for path in [
            "/Volumes/EmailOps/EmailOps.app/Contents/MacOS/emailops",
            "/private/var/folders/x/AppTranslocation/1/d/EmailOps.app/Contents/MacOS/emailops",
        ] {
            assert!(ensure_permanent(Path::new(path)).is_err(), "{path}");
        }
        assert!(ensure_permanent(Path::new("/Applications/EmailOps.app/Contents/MacOS/emailops")).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn the_registry_round_trips_a_quoted_value() {
        let key = r"HKCU\Software\EmailOpsTests\Autostart";
        let value = run_value(Path::new(r"C:\Users\Zoë Ñu\emailops.exe"));
        crate::util::registry::set(key, Some("EmailOps"), &value).unwrap();
        assert_eq!(
            crate::util::registry::get(key, "EmailOps").unwrap().as_deref(),
            Some(value.as_str())
        );
        crate::util::registry::delete_value(key, "EmailOps").unwrap();
        crate::util::registry::delete_value(key, "EmailOps").unwrap();
        assert_eq!(crate::util::registry::get(key, "EmailOps").unwrap(), None);
    }
}
