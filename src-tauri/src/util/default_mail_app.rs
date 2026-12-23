//! Whether `mailto:` links open EmailOps, and asking the system to make it so.
//!
//! macOS and Linux let an app ask for it. Windows keeps the choice to the user:
//! EmailOps registers itself as a mail app and opens the page of Windows
//! Settings where it can be picked.

use crate::models::error::{AppError, Result};

/// `None`: this copy of EmailOps cannot be the default (an AppImage has no
/// installed desktop entry).
pub fn is_default() -> Result<Option<bool>> {
    system::is_default()
}

pub fn request() -> Result<()> {
    super::autostart::ensure_permanent(&super::autostart::app_path()?)?;
    system::request()
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::{c_char, CStr};

    use objc2::msg_send;
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyClass, AnyObject};

    use super::{AppError, Result};

    fn class(name: &CStr) -> Result<&'static AnyClass> {
        AnyClass::get(name).ok_or_else(|| AppError::IoError(format!("{} is not available", name.to_string_lossy())))
    }

    fn string(text: &CStr) -> Result<Retained<AnyObject>> {
        let ptr: *const c_char = text.as_ptr();
        // SAFETY: `stringWithUTF8String:` copies the NUL-terminated bytes and
        // returns an autoreleased NSString, or nil for invalid UTF-8.
        let string: Option<Retained<AnyObject>> = unsafe { msg_send![class(c"NSString")?, stringWithUTF8String: ptr] };
        string.ok_or_else(|| AppError::IoError("could not create a string".into()))
    }

    fn workspace_and_bundle() -> Result<(Retained<AnyObject>, Retained<AnyObject>)> {
        // SAFETY: argument-less class and property getters that return
        // autoreleased objects; both singletons exist in any process.
        let (workspace, bundle): (Option<Retained<AnyObject>>, Option<Retained<AnyObject>>) = unsafe {
            let bundle: Option<Retained<AnyObject>> = msg_send![class(c"NSBundle")?, mainBundle];
            let url = bundle.and_then(|b| msg_send![&*b, bundleURL]);
            (msg_send![class(c"NSWorkspace")?, sharedWorkspace], url)
        };
        workspace
            .zip(bundle)
            .ok_or_else(|| AppError::IoError("could not locate the EmailOps app".into()))
    }

    pub fn is_default() -> Result<Option<bool>> {
        autoreleasepool(|_| {
            let (workspace, bundle) = workspace_and_bundle()?;
            // SAFETY: documented selectors, called with the object types they
            // declare (NSString, NSURL); nil results are handled.
            unsafe {
                let link: Option<Retained<AnyObject>> =
                    msg_send![class(c"NSURL")?, URLWithString: &*string(c"mailto:someone@example.com")?];
                let link = link.ok_or_else(|| AppError::IoError("could not create a link".into()))?;
                let handler: Option<Retained<AnyObject>> = msg_send![&*workspace, URLForApplicationToOpenURL: &*link];
                let Some(handler) = handler else {
                    return Ok(Some(false));
                };
                let ours: Option<Retained<AnyObject>> = msg_send![&*bundle, path];
                let theirs: Option<Retained<AnyObject>> = msg_send![&*handler, path];
                Ok(Some(match (ours, theirs) {
                    (Some(ours), Some(theirs)) => msg_send![&*ours, isEqualToString: &*theirs],
                    _ => false,
                }))
            }
        })
    }

    pub fn request() -> Result<()> {
        autoreleasepool(|_| {
            let (workspace, bundle) = workspace_and_bundle()?;
            let scheme = string(c"mailto")?;
            let done: *mut AnyObject = std::ptr::null_mut();
            // SAFETY: macOS 12+ selector (this app's floor) taking an NSURL, an
            // NSString and a nullable completion block.
            unsafe {
                let _: () = msg_send![
                    &*workspace,
                    setDefaultApplicationAtURL: &*bundle,
                    toOpenURLsWithScheme: &*scheme,
                    completionHandler: done.cast::<block::Block>()
                ];
            }
            Ok::<_, AppError>(())
        })?;
        // macOS applies it in the background, often without asking the user.
        // Wait for that, so the caller can show the result; if it does ask,
        // the answer is read when the window gets the focus back.
        for _ in 0..20 {
            if is_default()? == Some(true) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(())
    }

    /// The type of the nullable completion block, never created here.
    mod block {
        use objc2::encode::{Encoding, RefEncode};

        #[repr(C)]
        pub struct Block {
            _private: [u8; 0],
        }

        // SAFETY: a pointer to a block is encoded as `@?`.
        unsafe impl RefEncode for Block {
            const ENCODING_REF: Encoding = Encoding::Block;
        }
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::process::Command;

    use super::{AppError, Result};

    const DESKTOP_ENTRY: &str = "EmailOps.desktop";

    fn xdg_settings(args: &[&str]) -> Result<String> {
        let out = Command::new("xdg-settings")
            .args(args)
            .output()
            .map_err(|e| AppError::IoError(format!("xdg-settings: {e}")))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
        }
        Err(AppError::IoError(format!(
            "xdg-settings: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }

    fn installed() -> bool {
        std::env::var_os("APPIMAGE").is_none()
            && std::path::Path::new("/usr/share/applications")
                .join(DESKTOP_ENTRY)
                .exists()
    }

    pub fn is_default() -> Result<Option<bool>> {
        if !installed() {
            return Ok(None);
        }
        let answer = xdg_settings(&["check", "default-url-scheme-handler", "mailto", DESKTOP_ENTRY])?;
        Ok(Some(answer == "yes"))
    }

    pub fn request() -> Result<()> {
        if !installed() {
            return Err(AppError::InvalidInput(
                "only the installed package can open email links".into(),
            ));
        }
        xdg_settings(&["set", "default-url-scheme-handler", "mailto", DESKTOP_ENTRY]).map(|_| ())
    }
}

#[cfg(windows)]
mod system {
    use super::{AppError, Result};
    use crate::util::registry;

    const USER_CHOICE: &str = r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\mailto\UserChoice";

    pub fn is_default() -> Result<Option<bool>> {
        let choice = registry::get(USER_CHOICE, "ProgId")?;
        Ok(Some(choice.as_deref() == Some(super::WINDOWS_PROG_ID)))
    }

    pub fn request() -> Result<()> {
        for (key, name, value) in super::windows_registration(&crate::util::autostart::app_path()?) {
            registry::set(&key, name, &value)?;
        }
        std::process::Command::new("explorer.exe")
            .arg("ms-settings:defaultapps?registeredAppUser=EmailOps")
            .spawn()
            .map(|_| ())
            .map_err(|e| AppError::IoError(format!("could not open Windows Settings: {e}")))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod system {
    use super::Result;

    pub fn is_default() -> Result<Option<bool>> {
        Ok(None)
    }

    pub fn request() -> Result<()> {
        Err(super::AppError::InvalidInput("not available on this system".into()))
    }
}

#[cfg(any(windows, test))]
const WINDOWS_PROG_ID: &str = "EmailOps.mailto";

/// What makes Windows list EmailOps as a mail app: a class of its own that runs
/// it, and a capabilities entry naming that class. `Classes\mailto` itself, the
/// handler every other mail app shares, is left alone.
#[cfg(any(windows, test))]
fn windows_registration(app: &std::path::Path) -> Vec<(String, Option<&'static str>, String)> {
    let class = format!(r"HKCU\Software\Classes\{WINDOWS_PROG_ID}");
    let capabilities = r"Software\EmailOps\Capabilities";
    let app = app.display();
    vec![
        (class.clone(), None, "EmailOps email link".into()),
        (class.clone(), Some("URL Protocol"), String::new()),
        (format!(r"{class}\DefaultIcon"), None, format!("\"{app}\",0")),
        (
            format!(r"{class}\shell\open\command"),
            None,
            format!("\"{app}\" \"%1\""),
        ),
        (
            format!(r"HKCU\{capabilities}"),
            Some("ApplicationName"),
            "EmailOps".into(),
        ),
        (
            format!(r"HKCU\{capabilities}"),
            Some("ApplicationDescription"),
            "Desktop email client".into(),
        ),
        (
            format!(r"HKCU\{capabilities}\URLAssociations"),
            Some("mailto"),
            WINDOWS_PROG_ID.into(),
        ),
        (
            r"HKCU\Software\RegisteredApplications".into(),
            Some("EmailOps"),
            capabilities.into(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_registration_never_touches_the_shared_mailto_class() {
        let entries = windows_registration(std::path::Path::new(r"C:\a b\emailops.exe"));
        assert!(entries.iter().all(|(key, _, _)| !key.ends_with(r"\Classes\mailto")));
        assert!(entries
            .iter()
            .any(|(key, _, value)| key.ends_with(r"\shell\open\command") && value == r#""C:\a b\emailops.exe" "%1""#));
    }

    #[test]
    fn asking_which_app_opens_links_answers_without_changing_anything() {
        // The real system call: `cargo test` is never the default mail app.
        let answer = is_default();
        assert!(!matches!(answer, Ok(Some(true))), "{answer:?}");
        #[cfg(target_os = "macos")]
        assert!(matches!(answer, Ok(Some(false))), "{answer:?}");
    }
}
