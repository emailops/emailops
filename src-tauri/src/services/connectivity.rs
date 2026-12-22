//! Connectivity probe.
//!
//! Periodically checks whether this machine can reach the user's own mail
//! servers, and nothing else: no third party is contacted to find out whether
//! there is a connection. The result is published two ways:
//!   * cached in an atomic flag readable via the `is_online` command (used by
//!     the frontend on startup and as a defensive fallback if it misses an
//!     event), and
//!   * emitted as an `app-connectivity-changed` Tauri event after every check
//!     that settles the question. Every one, not just the transitions: the
//!     front-end store has no other way back from a spurious browser `offline`
//!     event (see `publish`).
//!
//! Why a probe instead of relying on `navigator.onLine`: the browser flag only
//! reflects "the OS thinks we have a link layer", which is wrong on captive
//! portals, VPN drops, and Wi-Fi with no internet upstream. Its events still
//! help: the front end asks for a check when they fire
//! (`recheck_connectivity`), so a dropped link does not wait for the timer.
//!
//! Gmail and Outlook accounts are checked with an empty HTTPS request to the
//! API their sync uses. IMAP hosts get a TCP connection that is closed without
//! a byte, and only when no API answered: a server may treat repeated
//! connections that never log in as a scan. The decision lives in the pure
//! [`ProbeState`] / [`probe_targets`] planners; [`any_reachable`] is the thin
//! executor.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use tokio::sync::Notify;

use crate::db::Database;
use crate::models::Account;
use crate::services::app_handle::AppHandle;
use serde::Serialize;
#[cfg(feature = "desktop")]
use tauri::Emitter;

/// Wait after a check that reached a server. Few enough connections that an
/// IMAP server which bans clients for connecting without logging in
/// (fail2ban's usual limit is 5 in 10 minutes) leaves the user alone.
const ONLINE_INTERVAL: Duration = Duration::from_secs(180);
/// Wait after a check that reached none, so the app notices a recovery fast.
/// Also the shortest gap between two checks: a link that flaps asks for several
/// at once, and they must not count as separate failures.
const RETRY_INTERVAL: Duration = Duration::from_secs(15);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Consecutive failed checks before the app reports offline: one failure is a
/// blip, and a false offline leaves the user with no mail.
const OFFLINE_AFTER_FAILURES: u32 = 2;

/// Origins of `sync::gmail::GMAIL_API_BASE` and `sync::outlook::GRAPH_API_BASE`.
const GMAIL_PROBE_URL: &str = "https://gmail.googleapis.com/";
const GRAPH_PROBE_URL: &str = "https://graph.microsoft.com/";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectivityEvent {
    pub online: bool,
}

#[derive(Clone)]
pub struct ConnectivityMonitor {
    /// Latest probe result. Optimistic default (true) so the UI doesn't show
    /// an offline banner before the first probe completes.
    online: Arc<AtomicBool>,
    /// Wakes the probe loop before its timer.
    recheck: Arc<Notify>,
}

impl ConnectivityMonitor {
    /// No-op instance for tests: always reports online, no probe loop.
    pub fn stub() -> Self {
        Self {
            online: Arc::new(AtomicBool::new(true)),
            recheck: Arc::new(Notify::new()),
        }
    }

    /// `db` supplies the accounts whose servers are checked.
    pub fn start(app: AppHandle, db: Arc<Database>) -> Self {
        let monitor = Self::stub();

        // No redirects: any answer proves the route, and following one could
        // lead to a host that is not the user's provider.
        let client = match reqwest::Client::builder()
            .timeout(PROBE_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                crate::services::logger::log(
                    "error",
                    "system",
                    format!("connectivity: failed to build HTTP client (probe disabled): {e}"),
                );
                return monitor;
            }
        };

        let online = monitor.online.clone();
        let recheck = monitor.recheck.clone();
        crate::runtime::spawn::spawn(async move {
            let check = || async {
                let targets = load_probe_targets(&db)?;
                Some(any_reachable(&client, &targets).await)
            };
            probe_loop(&recheck, check, |now_online| publish(&online, now_online, &app)).await;
        });

        monitor
    }

    pub fn is_online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }

    /// Check without waiting for the timer. Requests made less than
    /// `RETRY_INTERVAL` after a check wait for that gap and collapse into one.
    pub fn recheck(&self) {
        self.recheck.notify_one();
    }

    /// Shared handle to the cached online flag, for components that need to
    /// poll it from inside a hot loop without going through the monitor's
    /// `is_online()` method (e.g. the sync scheduler's poll loops, which want
    /// to skip a tick atomically without holding an Arc<ConnectivityMonitor>).
    pub fn online_flag(&self) -> Arc<AtomicBool> {
        self.online.clone()
    }
}

/// Runs `check` forever: on the timer, and early when `recheck` asks for it.
/// `check` returns `None` when it could not tell (the accounts could not be
/// read); that changes nothing and is retried soon.
async fn probe_loop<C, Fut>(recheck: &Notify, check: C, mut on_verdict: impl FnMut(bool))
where
    C: Fn() -> Fut,
    Fut: std::future::Future<Output = Option<bool>>,
{
    let mut state = ProbeState::default();
    loop {
        // This check answers any request already waiting.
        let _ = recheck.notified().now_or_never();
        let mut next_check_in = RETRY_INTERVAL;
        if let Some(reachable) = check().await {
            state = state.after_check(reachable);
            next_check_in = state.next_check_in();
            if let Some(online) = state.verdict() {
                on_verdict(online);
            }
        }
        tokio::time::sleep(RETRY_INTERVAL).await;
        tokio::select! {
            _ = tokio::time::sleep(next_check_in.saturating_sub(RETRY_INTERVAL)) => {}
            _ = recheck.notified() => {}
        }
    }
}

/// Cache the probe result and publish it to the front end.
///
/// Publishes on **every** settled check, not only on transitions. The front-end
/// connectivity store treats this event as the authoritative signal, so it
/// needs a heartbeat it can re-converge on: a browser `offline` event that
/// never gets a matching `online` would otherwise pin the offline banner
/// forever while this side stayed happily online and never emitted again.
fn publish(online: &AtomicBool, now_online: bool, app: &AppHandle) {
    online.store(now_online, Ordering::Relaxed);
    if let Err(e) = app.emit("app-connectivity-changed", ConnectivityEvent { online: now_online }) {
        crate::services::logger::log("error", "system", format!("connectivity: failed to emit event: {e}"));
    }
}

/// One of the user's own servers, and how to check it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProbeTarget {
    /// An empty HTTPS request; any HTTP answer counts. The TLS handshake rules
    /// out a captive portal answering in the server's place.
    Api(String),
    /// A TCP connection to `(host, port)`, closed without sending a byte.
    Imap(String, u16),
}

/// Pure planner: what a check result means and when to check again.
/// Default = before the first check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ProbeState {
    /// Consecutive checks that reached no server.
    failures: u32,
}

impl ProbeState {
    pub(crate) fn after_check(self, reachable: bool) -> Self {
        Self {
            failures: if reachable { 0 } else { self.failures.saturating_add(1) },
        }
    }

    /// What to publish, or `None` while a first failure waits for its retry:
    /// publishing "online" then would hide the banner a real drop just raised.
    pub(crate) fn verdict(&self) -> Option<bool> {
        match self.failures {
            0 => Some(true),
            n if n < OFFLINE_AFTER_FAILURES => None,
            _ => Some(false),
        }
    }

    pub(crate) fn next_check_in(&self) -> Duration {
        if self.failures == 0 {
            ONLINE_INTERVAL
        } else {
            RETRY_INTERVAL
        }
    }
}

/// Pure planner: the servers of the enabled accounts, each once, in account
/// order. `imap_host` returns the stored IMAP `(host, port)` of an account,
/// `None` when it has none. An IMAP server on this computer (a mail bridge) is
/// left out: it answers without a network and can be stopped with one.
pub(crate) fn probe_targets(
    accounts: &[Account],
    imap_host: &dyn Fn(&str) -> Option<(String, u16)>,
) -> Vec<ProbeTarget> {
    let mut targets: Vec<ProbeTarget> = Vec::new();
    for account in accounts.iter().filter(|a| a.enabled) {
        let target = match account.provider.as_str() {
            "imap" => imap_host(&account.id)
                .filter(|(host, _)| !crate::services::accounts::is_loopback_host(host))
                .map(|(host, port)| ProbeTarget::Imap(host, port)),
            "gmail" => Some(ProbeTarget::Api(GMAIL_PROBE_URL.to_string())),
            "outlook" => Some(ProbeTarget::Api(GRAPH_PROBE_URL.to_string())),
            _ => None,
        };
        if let Some(target) = target {
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
    }
    targets
}

/// The servers of the stored accounts, or `None` (logged) when the database
/// cannot be read.
fn load_probe_targets(db: &Database) -> Option<Vec<ProbeTarget>> {
    let load = || -> crate::models::error::Result<Vec<ProbeTarget>> {
        let accounts = db.list_accounts()?;
        let mut imap_hosts = std::collections::HashMap::new();
        for account in accounts.iter().filter(|a| a.enabled && a.provider == "imap") {
            if let Some(s) = db.get_imap_settings(&account.id)? {
                imap_hosts.insert(account.id.clone(), (s.imap_host, s.imap_port));
            }
        }
        Ok(probe_targets(&accounts, &|id| imap_hosts.get(id).cloned()))
    };
    load()
        .inspect_err(|e| {
            crate::services::logger::log(
                "error",
                "system",
                format!("connectivity: cannot read the accounts for the probe: {e}"),
            );
        })
        .ok()
}

/// Whether any of `targets` answers. The APIs are tried first, and the IMAP
/// hosts only if none answered.
///
/// With no targets there is nothing to ask, so the answer is yes: a false
/// offline would block adding the first account and the sync of a local bridge.
async fn any_reachable(client: &reqwest::Client, targets: &[ProbeTarget]) -> bool {
    if targets.is_empty() {
        return true;
    }
    let (apis, imap): (Vec<_>, Vec<_>) = targets.iter().partition(|t| matches!(t, ProbeTarget::Api(_)));
    any_answers(client, &apis).await || any_answers(client, &imap).await
}

/// Checks all of `targets` at once and stops at the first answer.
async fn any_answers(client: &reqwest::Client, targets: &[&ProbeTarget]) -> bool {
    // `select_ok` panics on an empty iterator.
    if targets.is_empty() {
        return false;
    }
    let attempts = targets.iter().map(|target| {
        Box::pin(async move {
            let answered = match target {
                ProbeTarget::Api(url) => client.head(url).send().await.is_ok(),
                ProbeTarget::Imap(host, port) => {
                    let connect = tokio::net::TcpStream::connect((host.as_str(), *port));
                    match tokio::time::timeout(PROBE_TIMEOUT, connect).await {
                        Ok(Ok(_)) => true,
                        // Something answered, almost always the server's own
                        // machine: its sync shows the real error. A firewall
                        // can refuse too; a false online costs a failed sync.
                        Ok(Err(e)) => e.kind() == std::io::ErrorKind::ConnectionRefused,
                        Err(_) => false,
                    }
                }
            };
            answered.then_some(()).ok_or(())
        })
    });
    futures::future::select_ok(attempts).await.is_ok()
}

#[cfg(test)]
mod planner_tests {
    use super::*;

    fn after(checks: &[bool]) -> ProbeState {
        checks
            .iter()
            .fold(ProbeState::default(), |state, ok| state.after_check(*ok))
    }

    #[test]
    fn a_reachable_server_means_online() {
        assert_eq!(after(&[true]).verdict(), Some(true));
    }

    #[test]
    fn one_failure_is_not_published_either_way() {
        assert_eq!(after(&[true, false]).verdict(), None);
    }

    #[test]
    fn two_consecutive_failures_report_offline() {
        assert_eq!(after(&[true, false, false]).verdict(), Some(false));
        assert_eq!(after(&[false, false, false]).verdict(), Some(false));
    }

    #[test]
    fn a_success_breaks_the_failure_streak() {
        assert_eq!(after(&[false, true, false]).verdict(), None);
    }

    #[test]
    fn one_success_ends_an_outage() {
        assert_eq!(after(&[false, false, false, true]).verdict(), Some(true));
    }

    #[test]
    fn checks_are_rare_while_online_and_frequent_after_a_failure() {
        assert_eq!(after(&[true]).next_check_in(), Duration::from_secs(180));
        assert_eq!(after(&[true, false]).next_check_in(), Duration::from_secs(15));
        assert_eq!(after(&[false, false, false]).next_check_in(), Duration::from_secs(15));
    }

    fn account(id: &str, provider: &str, enabled: bool) -> Account {
        Account {
            id: id.to_string(),
            provider: provider.to_string(),
            email: format!("{id}@example.com"),
            name: id.to_string(),
            created_at: 0,
            sort_order: 0,
            enabled,
            sync_from_timestamp: None,
            color: crate::models::AccountColor::Blue,
        }
    }

    fn api(url: &str) -> ProbeTarget {
        ProbeTarget::Api(url.to_string())
    }

    fn imap(host: &str) -> ProbeTarget {
        ProbeTarget::Imap(host.to_string(), 993)
    }

    fn stored(_: &str) -> Option<(String, u16)> {
        Some(("imap.example.com".to_string(), 993))
    }

    #[test]
    fn each_provider_maps_to_the_server_its_sync_talks_to() {
        let accounts = [
            account("a1", "imap", true),
            account("a2", "gmail", true),
            account("a3", "outlook", true),
        ];

        assert_eq!(
            probe_targets(&accounts, &stored),
            vec![
                imap("imap.example.com"),
                api("https://gmail.googleapis.com/"),
                api("https://graph.microsoft.com/"),
            ]
        );
    }

    #[test]
    fn disabled_accounts_are_not_probed() {
        let accounts = [account("a1", "gmail", false), account("a2", "imap", false)];

        assert!(probe_targets(&accounts, &stored).is_empty());
    }

    #[test]
    fn a_server_shared_by_several_accounts_is_probed_once() {
        let accounts = [
            account("a1", "gmail", true),
            account("a2", "gmail", true),
            account("a3", "imap", true),
            account("a4", "imap", true),
        ];

        assert_eq!(
            probe_targets(&accounts, &stored),
            vec![api("https://gmail.googleapis.com/"), imap("imap.example.com")]
        );
    }

    #[test]
    fn an_imap_account_without_stored_settings_is_skipped() {
        assert!(probe_targets(&[account("a1", "imap", true)], &|_: &str| None).is_empty());
    }

    #[test]
    fn a_mail_bridge_on_this_computer_says_nothing_about_the_network() {
        let accounts = [account("a1", "imap", true), account("a2", "gmail", true)];

        for host in ["127.0.0.1", "localhost", "::1"] {
            assert_eq!(
                probe_targets(&accounts, &|_: &str| Some((host.to_string(), 1143))),
                vec![api("https://gmail.googleapis.com/")],
                "{host}"
            );
        }
    }

    #[test]
    fn the_api_urls_match_the_base_urls_sync_uses() {
        assert!(crate::sync::gmail::GMAIL_API_BASE.starts_with(GMAIL_PROBE_URL));
        assert!(crate::sync::outlook::GRAPH_API_BASE.starts_with(GRAPH_PROBE_URL));
    }

    #[test]
    fn api_checks_go_over_tls() {
        // CASA/DASA 1.1.1: no application traffic may use a plaintext protocol,
        // even a payload-free reachability check.
        assert!(GMAIL_PROBE_URL.starts_with("https://"));
        assert!(GRAPH_PROBE_URL.starts_with("https://"));
    }
}

#[cfg(test)]
mod executor_tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn listener() -> (TcpListener, ProbeTarget) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        (listener, ProbeTarget::Imap("127.0.0.1".to_string(), port))
    }

    /// An API that cannot be reached: nothing listens on its port.
    async fn dead_api() -> ProbeTarget {
        let (listener, _) = listener().await;
        let port = listener.local_addr().expect("addr").port();
        ProbeTarget::Api(format!("http://127.0.0.1:{port}/"))
    }

    /// A host no resolver knows (RFC 2606), as every host is without a network.
    fn unresolvable() -> ProbeTarget {
        ProbeTarget::Imap("imap.invalid".to_string(), 993)
    }

    async fn reachable(targets: &[ProbeTarget]) -> bool {
        any_reachable(&reqwest::Client::new(), targets).await
    }

    #[tokio::test]
    async fn one_accepting_host_is_enough() {
        let (_listener, open) = listener().await;

        assert!(reachable(&[unresolvable(), open]).await);
    }

    #[tokio::test]
    async fn no_server_answering_means_no_route() {
        assert!(!reachable(&[dead_api().await, unresolvable()]).await);
    }

    #[tokio::test]
    async fn a_server_that_refuses_the_connection_is_down_but_the_network_is_not() {
        let (listener, refusing) = listener().await;
        drop(listener);

        assert!(reachable(&[refusing]).await);
    }

    #[tokio::test]
    async fn with_no_accounts_the_app_is_not_reported_offline() {
        assert!(reachable(&[]).await);
    }

    #[tokio::test]
    async fn any_http_answer_proves_the_route_and_leaves_the_imap_host_alone() {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let (listener, imap) = listener().await;

        assert!(reachable(&[imap, ProbeTarget::Api(server.uri())]).await);

        let contacted = tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
        assert!(contacted.is_err(), "the IMAP host must not be contacted");
    }

    #[tokio::test]
    async fn an_imap_host_is_tried_when_the_api_does_not_answer() {
        let (_listener, imap) = listener().await;

        assert!(reachable(&[dead_api().await, imap]).await);
    }

    #[tokio::test]
    async fn the_imap_host_receives_no_payload() {
        let (listener, open) = listener().await;

        assert!(reachable(&[open]).await);

        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut received = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut received))
            .await
            .expect("the probe closes the connection")
            .expect("read");
        assert!(
            received.is_empty(),
            "the probe must send nothing, got {} bytes",
            received.len()
        );
    }

    /// Runs the loop on a paused clock for `run_for`, requesting a recheck at
    /// each second in `rechecks`. Check `n` returns `results[n]`, or the last
    /// one. Returns the second of every check and the published verdicts.
    async fn run_loop(results: &[Option<bool>], rechecks: &[u64], run_for: u64) -> (Vec<u64>, Vec<bool>) {
        let start = tokio::time::Instant::now();
        let checks = std::cell::RefCell::new(Vec::new());
        let verdicts = std::cell::RefCell::new(Vec::new());
        let recheck = Notify::new();
        let check = || {
            let mut checks = checks.borrow_mut();
            let result = results[checks.len().min(results.len() - 1)];
            checks.push(start.elapsed().as_secs());
            async move { result }
        };
        let requests = async {
            for second in rechecks {
                tokio::time::sleep_until(start + Duration::from_secs(*second)).await;
                recheck.notify_one();
            }
            std::future::pending::<()>().await
        };
        tokio::select! {
            _ = probe_loop(&recheck, check, |v| verdicts.borrow_mut().push(v)) => {}
            _ = requests => {}
            _ = tokio::time::sleep(Duration::from_secs(run_for)) => {}
        }
        (checks.into_inner(), verdicts.into_inner())
    }

    #[tokio::test(start_paused = true)]
    async fn the_loop_checks_every_three_minutes_while_online() {
        let (checks, verdicts) = run_loop(&[Some(true)], &[], 400).await;

        assert_eq!(checks, vec![0, 180, 360]);
        assert_eq!(verdicts, vec![true, true, true]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_recheck_does_not_wait_for_the_timer() {
        let (checks, _) = run_loop(&[Some(true)], &[60], 100).await;

        assert_eq!(checks, vec![0, 60]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_flapping_link_is_one_failure_not_several() {
        // The link drops and returns within a second; both events ask.
        let (checks, verdicts) = run_loop(&[Some(true), Some(false), Some(true)], &[60, 61], 100).await;

        assert_eq!(checks, vec![0, 60, 75]);
        assert_eq!(verdicts, vec![true, true], "the single failure is never published");
    }

    #[tokio::test(start_paused = true)]
    async fn an_outage_is_published_on_the_second_failure_and_retried_every_15_seconds() {
        let (checks, verdicts) = run_loop(&[Some(false), Some(false), Some(false), Some(true)], &[], 100).await;

        assert_eq!(checks, vec![0, 15, 30, 45]);
        assert_eq!(verdicts, vec![false, false, true]);
    }

    #[tokio::test(start_paused = true)]
    async fn an_unreadable_database_does_not_end_an_outage() {
        let (checks, verdicts) = run_loop(&[Some(false), Some(false), None, Some(false)], &[], 50).await;

        assert_eq!(checks, vec![0, 15, 30, 45], "still retried every 15 s");
        assert_eq!(verdicts, vec![false, false]);
    }

    #[test]
    fn an_unreadable_database_is_not_taken_for_having_no_accounts() {
        let db = Database::new_for_testing().expect("db");
        assert_eq!(load_probe_targets(&db), Some(vec![]));

        db.connection()
            .execute_batch("PRAGMA foreign_keys = OFF; DROP TABLE accounts;")
            .expect("drop");

        assert_eq!(load_probe_targets(&db), None);
    }

    #[test]
    fn the_targets_come_from_the_stored_accounts() {
        let db = Database::new_for_testing().expect("db");
        let mut imap = crate::models::Account {
            id: "a1".to_string(),
            provider: "imap".to_string(),
            email: "a1@example.com".to_string(),
            name: "a1".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: None,
            color: crate::models::AccountColor::Blue,
        };
        db.insert_account(&imap).expect("insert imap");
        db.upsert_imap_settings(
            "a1",
            &crate::db::accounts::ImapSettingsRow {
                imap_host: "imap.example.com".to_string(),
                imap_port: 993,
                imap_username: "a1".to_string(),
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 465,
                smtp_security: crate::sync::imap::SmtpSecurity::Auto,
                smtp_auth: true,
            },
        )
        .expect("imap settings");
        imap.id = "a2".to_string();
        imap.provider = "gmail".to_string();
        imap.email = "a2@example.com".to_string();
        imap.sort_order = 1;
        db.insert_account(&imap).expect("insert gmail");

        assert_eq!(
            load_probe_targets(&db),
            Some(vec![
                ProbeTarget::Imap("imap.example.com".to_string(), 993),
                ProbeTarget::Api("https://gmail.googleapis.com/".to_string()),
            ])
        );
    }
}

// The stub `AppHandle` (which routes `emit` through the testable event sink)
// only exists without the `desktop` feature — same gate as `app_handle.rs`.
#[cfg(all(test, not(feature = "desktop")))]
mod tests {
    use super::*;
    use crate::services::events::{install_for_testing, seam_test_lock};

    #[test]
    fn publishes_every_probe_so_the_frontend_can_re_converge() {
        let _guard = seam_test_lock();
        let sink = install_for_testing();
        let online = AtomicBool::new(true);

        publish(&online, true, &AppHandle);
        publish(&online, true, &AppHandle);

        assert_eq!(
            sink.count("app-connectivity-changed"),
            2,
            "an unchanged result must still be published: it is the frontend's only heartbeat"
        );
    }

    #[test]
    fn publishes_the_probe_result_and_caches_it() {
        let _guard = seam_test_lock();
        let sink = install_for_testing();
        let online = AtomicBool::new(true);

        publish(&online, false, &AppHandle);

        assert!(
            !online.load(Ordering::Relaxed),
            "is_online must read back the latest probe"
        );
        let payloads = sink.payloads_for("app-connectivity-changed");
        assert_eq!(payloads.len(), 1);
        assert_eq!(payloads[0]["online"], serde_json::json!(false));
    }
}
