//! `mailto:` links the system hands to EmailOps, and second launches.
//!
//! macOS delivers both to the running app as events. Windows and Linux start a
//! second copy instead, which finds the instance lock taken, leaves a request
//! file for the first copy and exits. The first copy picks the file up, shows
//! its window and queues the link until the UI asks for it: at a cold start,
//! or behind the lock screen, the UI is not there yet.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// Far above any real link, and what one Windows command line can carry.
const MAX_LINK_BYTES: usize = 32 * 1024;
/// A page that fires links in a loop must not open hundreds of drafts.
const MAX_QUEUED: usize = 10;

static QUEUE: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn is_mailto(url: &str) -> bool {
    url.len() <= MAX_LINK_BYTES
        && url
            .get(..7)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("mailto:"))
}

/// The `mailto:` link this copy was started with, if any.
pub fn link_from_args(args: &[String]) -> Option<String> {
    args.iter().skip(1).find(|arg| is_mailto(arg)).cloned()
}

fn enqueue(queue: &mut Vec<String>, url: String) {
    if queue.len() < MAX_QUEUED {
        queue.push(url);
    }
}

/// Keep a link until the UI takes it. Anything but a `mailto:` link is ignored.
pub fn push(url: String) {
    if is_mailto(&url) {
        enqueue(&mut QUEUE.lock().unwrap_or_else(PoisonError::into_inner), url);
    }
}

/// Every link waiting, oldest first.
pub fn take() -> Vec<String> {
    std::mem::take(&mut QUEUE.lock().unwrap_or_else(PoisonError::into_inner))
}

fn request_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("open-requests")
}

/// Second copy: ask the first one to show itself, and to open `link`.
pub fn leave_request(data_dir: &Path, link: Option<&str>) -> std::io::Result<()> {
    let dir = request_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    // Written aside and renamed, so the first copy never reads half a link.
    let pid = std::process::id();
    let partial = dir.join(format!("{pid}.tmp"));
    crate::util::owner_only::write_owner_only(&partial, link.unwrap_or_default())?;
    std::fs::rename(&partial, dir.join(format!("{pid}.request")))
}

/// First copy: collect and delete the requests left since the last call.
/// `None` asks only for the window. A file that cannot be deleted now is left
/// for the next call, or it would open twice; it never holds up the others.
pub fn take_requests(data_dir: &Path) -> std::io::Result<Vec<Option<String>>> {
    let entries = match std::fs::read_dir(request_dir(data_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut requests = Vec::new();
    let mut failure = None;
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "request") {
            let text = std::fs::read_to_string(&path);
            match std::fs::remove_file(&path) {
                Ok(()) => requests.push(text.ok().filter(|t| is_mailto(t))),
                Err(e) => failure = Some(e),
            }
        }
    }
    match failure {
        Some(e) if requests.is_empty() => Err(e),
        _ => Ok(requests),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_link_among_the_launch_arguments() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            link_from_args(&args(&["emailops", "MAILTO:ana@example.com"])).as_deref(),
            Some("MAILTO:ana@example.com")
        );
        assert_eq!(link_from_args(&args(&["emailops", "--hidden"])), None);
        assert_eq!(link_from_args(&args(&["emailops", "https://example.com"])), None);
        assert_eq!(link_from_args(&args(&["emailops", "file:///etc/passwd"])), None);
    }

    #[test]
    fn refuses_oversized_links_and_multibyte_lookalikes() {
        assert!(!is_mailto(&format!("mailto:{}", "a".repeat(MAX_LINK_BYTES))));
        assert!(!is_mailto("mailtó:x"));
        assert!(!is_mailto(""));
    }

    #[test]
    fn the_queue_is_bounded_and_emptied_by_taking() {
        let mut queue = Vec::new();
        for i in 0..MAX_QUEUED + 3 {
            enqueue(&mut queue, format!("mailto:{i}@example.com"));
        }
        assert_eq!(queue.len(), MAX_QUEUED);
        assert_eq!(queue[0], "mailto:0@example.com");
    }

    #[test]
    fn a_second_launch_reaches_the_first_once() {
        let tmp = tempfile::tempdir().unwrap();
        leave_request(tmp.path(), Some("mailto:ana@example.com")).unwrap();
        assert_eq!(
            take_requests(tmp.path()).unwrap(),
            vec![Some("mailto:ana@example.com".to_string())]
        );
        assert!(take_requests(tmp.path()).unwrap().is_empty());
    }

    #[test]
    fn a_request_that_cannot_be_deleted_does_not_hold_up_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        leave_request(tmp.path(), Some("mailto:ana@example.com")).unwrap();
        // A folder: `remove_file` refuses it on every system.
        std::fs::create_dir(request_dir(tmp.path()).join("0.request")).unwrap();
        assert_eq!(
            take_requests(tmp.path()).unwrap(),
            vec![Some("mailto:ana@example.com".to_string())]
        );
        assert!(take_requests(tmp.path()).is_err());
    }

    #[test]
    fn a_plain_second_launch_only_asks_for_the_window() {
        let tmp = tempfile::tempdir().unwrap();
        leave_request(tmp.path(), None).unwrap();
        assert_eq!(take_requests(tmp.path()).unwrap(), vec![None]);
    }

    #[test]
    fn a_request_that_is_not_a_mailto_link_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        leave_request(tmp.path(), Some("javascript:alert(1)")).unwrap();
        assert_eq!(take_requests(tmp.path()).unwrap(), vec![None]);
    }

    #[test]
    fn no_request_folder_means_no_requests() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(take_requests(tmp.path()).unwrap().is_empty());
    }
}
