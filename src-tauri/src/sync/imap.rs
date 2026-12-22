use std::sync::Arc;

use async_trait::async_trait;
use mailparse::{parse_mail, MailHeaderMap};
use sha2::{Digest, Sha256};

use crate::models::error::{AppError, Result};
use crate::models::{Email, ProviderDraft, ProviderDraftAttachment};
use crate::sync::draft_plan::{plan_draft_fetches, plan_imap_draft_listing, ImapDraftEntry, ProviderDraftPull};
use crate::sync::folder_plan::{self, resolve_role_folder, ListedFolder, WellKnownFolder};
use crate::sync::imap_search;
use crate::sync::imap_session::{self, ConnectStage, SessionSlot};
use crate::sync::provider::{
    self, AttachmentInfo, EmailAttachment, EmailBody, EmailCategory, EmailProvider, MessageRef,
};

/// Prefix embedded in message IDs for emails fetched from the Sent folder.
/// INBOX emails keep the plain `{account_id}::{uid}` format for backward compat.
const SENT_ID_PREFIX: &str = "SENT::";
/// Prefix for emails fetched from the Spam / Junk folder.
const SPAM_ID_PREFIX: &str = "SPAM::";

/// Custom folders searched when locating a message that left Spam. A mailbox
/// can have dozens; each one costs a SELECT + SEARCH on the open session.
const MAX_LOCATE_FOLDERS: usize = 25;
/// Prefix for emails fetched from the Trash / Deleted Items folder.
const TRASH_ID_PREFIX: &str = "TRASH::";
/// Prefix for emails fetched from a custom (user-created) folder. The full id
/// shape is `{account_id}::FOLDER::{b64url(server_path)}::{uid}` — the
/// base64url segment shields folder paths that contain the `::` separator.
const FOLDER_ID_PREFIX: &str = "FOLDER::";

/// Pick the mailbox to APPEND a sent copy into, given the server's `LIST`
/// response. Delegates to the shared detection ladder (SPECIAL-USE attribute
/// first, then localized name candidates — the same logic the sync passes
/// use), preserving the server's exact casing since IMAP mailbox names are
/// case-sensitive on the wire. Falls back to `"Sent"` when the server reports
/// no recognizable Sent folder.
fn select_sent_folder(entries: &[ListedFolder]) -> String {
    resolve_role_folder(WellKnownFolder::Sent, entries).unwrap_or_else(|| "Sent".to_string())
}

/// Encode a folder server path for embedding in a message id (base64url, no
/// padding — the alphabet contains neither `:` nor path-hostile characters).
fn encode_folder_path(server_path: &str) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    URL_SAFE_NO_PAD.encode(server_path.as_bytes())
}

/// Reverse of [`encode_folder_path`]. `None` for malformed segments so id
/// parsing can fall back to Inbox instead of panicking.
fn decode_folder_path(segment: &str) -> Option<String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    let bytes = URL_SAFE_NO_PAD.decode(segment).ok()?;
    String::from_utf8(bytes).ok()
}

/// Message-id prefix shared by every email of one custom folder:
/// `{account_id}::FOLDER::{b64url(server_path)}::`. The folder-management
/// service re-prefixes stored ids with this on folder rename, so it must stay
/// in lockstep with [`ImapClient::make_folder_email_id`].
pub(crate) fn folder_email_id_prefix(account_id: &str, server_path: &str) -> String {
    let encoded = encode_folder_path(server_path);
    if account_id.is_empty() {
        format!("{FOLDER_ID_PREFIX}{encoded}::")
    } else {
        format!("{account_id}::{FOLDER_ID_PREFIX}{encoded}::")
    }
}

/// Most mailboxes whose UIDVALIDITY one sync checks: the inbox, the three role
/// folders and the custom folders the sync walks
/// (`MAX_CUSTOM_FOLDERS_PER_ACCOUNT` in `services/emails/sync.rs`). Each costs
/// one `EXAMINE` round trip on the shared connection.
const MAX_VALIDITY_FOLDERS: usize = 54;

/// Most drafts downloaded by one `UID FETCH`: a Drafts folder read for the
/// first time can hold hundreds, each with its attachments.
const DRAFT_FETCH_CHUNK: usize = 20;

/// IMAP has no "has attachment" search key. A message carrying attachments is
/// `multipart/mixed` at the top level in practice, and a message that *is*
/// one document (a scanner mail) is `application/*`.
const ATTACHMENT_SEARCH_QUERY: &str = r#"OR HEADER Content-Type "multipart/mixed" HEADER Content-Type "application/""#;

/// Consecutive rejections of [`ATTACHMENT_SEARCH_QUERY`] per
/// `(host, username)` this session. Only once an account's server rejects the
/// query [`ATTACHMENT_SEARCH_SKIP_THRESHOLD`] times in a row (e.g. iCloud's
/// `NO [UNAVAILABLE] Unexpected exception` on `HEADER Content-Type`) do we
/// stop retrying for the rest of the session — a single transient `[UNAVAILABLE]`
/// throttle still retries on the next sync.
const ATTACHMENT_SEARCH_SKIP_THRESHOLD: u32 = 2;

fn attachment_search_rejections() -> &'static std::sync::Mutex<std::collections::HashMap<(String, String), u32>> {
    static REJECTIONS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(String, String), u32>>> =
        std::sync::OnceLock::new();
    REJECTIONS.get_or_init(Default::default)
}

/// Record one attachment-search rejection for `key`; returns `true` once the
/// account hits [`ATTACHMENT_SEARCH_SKIP_THRESHOLD`] consecutive rejections. Pure.
fn record_attachment_search_rejection(
    map: &mut std::collections::HashMap<(String, String), u32>,
    key: (String, String),
) -> (u32, bool) {
    let entry = map.entry(key).or_insert(0);
    *entry += 1;
    let count = *entry;
    (count, count >= ATTACHMENT_SEARCH_SKIP_THRESHOLD)
}

/// True when an IMAP `UID SEARCH` failure looks like a server-side rejection
/// of `OR HEADER Content-Type` (e.g. iCloud's `"Unexpected exception"` or a
/// `BAD` syntax rejection), as opposed to a generic transient `[UNAVAILABLE]`
/// throttle or network timeout. Pure.
fn is_attachment_search_rejected(err: &AppError) -> bool {
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("unexpected exception") || (msg.contains("imap search failed") && msg.contains("bad"))
}

/// The folders to search for messages with attachments, with the server path
/// to `SELECT` for each: the inbox, the role folders and every filed folder —
/// the same set the sync stores, so the ids found match stored rows.
fn attachment_search_folders(plan: &folder_plan::FolderPlan) -> Vec<(ImapFolder, String)> {
    let mut folders = vec![(ImapFolder::Inbox, "INBOX".to_string())];
    for (role, folder) in [
        (WellKnownFolder::Sent, ImapFolder::Sent),
        (WellKnownFolder::Spam, ImapFolder::Spam),
        (WellKnownFolder::Trash, ImapFolder::Trash),
    ] {
        if let Some(raw) = plan.roles.get(&role) {
            folders.push((folder, raw.clone()));
        }
    }
    folders.extend(
        plan.custom
            .iter()
            .map(|c| (ImapFolder::Custom(c.raw_name.clone()), c.raw_name.clone())),
    );
    folders
}

/// Build the IMAP `SEARCH` query for a `[after, before]` window.
///
/// `SINCE` / `BEFORE` are day-granular and compare the server's `INTERNALDATE`
/// in *its* timezone, so both bounds are padded by a day: `SINCE` outward so a
/// message landing on the watermark day is not missed, `BEFORE` outward so the
/// boundary day is not excluded. Already-stored messages that the padding pulls
/// back in are dropped by `emails_exist_batch` on the caller's side.
///
/// Messages flagged `\Deleted` are left out: a move that could not expunge
/// leaves its original flagged in the source folder, and listing it again
/// would bring it back as a new message once its row is re-keyed.
fn build_search_query(after_timestamp: Option<i64>, before_timestamp: Option<i64>) -> String {
    fn day(ts: i64) -> String {
        chrono::DateTime::from_timestamp(ts, 0)
            .unwrap_or_else(chrono::Utc::now)
            .format("%d-%b-%Y")
            .to_string()
    }

    let mut clauses: Vec<String> = Vec::new();
    if let Some(after) = after_timestamp {
        clauses.push(format!("SINCE {}", day((after - 86_400).max(0))));
    }
    if let Some(before) = before_timestamp {
        clauses.push(format!("BEFORE {}", day(before.saturating_add(86_400))));
    }
    clauses.push("UNDELETED".to_string());
    clauses.join(" ")
}

/// Cut one page out of an INBOX `SEARCH` result, newest UID first.
///
/// IMAP has no server-side cursor, so the page token carries our own: the last
/// UID returned. The next page resumes strictly below it, which is what lets the
/// backfill pass walk *older* mail instead of re-listing the newest window
/// forever. Returns `None` for the token only once the result set is exhausted,
/// because the sync takes that as having listed everything.
fn select_inbox_page(uids: Vec<u32>, page_token: Option<&str>, max_results: u32) -> (Vec<u32>, Option<String>) {
    if max_results == 0 {
        return (Vec::new(), None);
    }

    // Tokens are only ever minted here, so parse leniently: a malformed one
    // degrades to "first page" rather than aborting the sync.
    let cursor = page_token.and_then(|token| token.parse::<u32>().ok());

    // UIDs are monotonically increasing per mailbox, so descending UID order is
    // newest-first.
    let mut sorted = uids;
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    if let Some(cursor) = cursor {
        sorted.retain(|uid| *uid < cursor);
    }

    let more_remain = sorted.len() > max_results as usize;
    sorted.truncate(max_results as usize);

    let next_token = match sorted.last() {
        Some(last) if more_remain => Some(last.to_string()),
        _ => None,
    };

    (sorted, next_token)
}

/// One page of an inbox listing, and whether the Sent folder goes with it.
#[derive(Debug, PartialEq)]
struct InboxPage {
    uids: Vec<u32>,
    next_token: Option<String>,
    with_sent: bool,
}

/// [`select_inbox_page`], plus where the Sent folder is listed: with the last
/// page of the pass. Sent spans the account's whole range and has no cursor of
/// its own, so it is listed once per pass — and listed last, a large Sent
/// folder downloads after the inbox instead of between its newest page and
/// the rest.
fn plan_inbox_page(uids: Vec<u32>, page_token: Option<&str>, max_results: u32) -> InboxPage {
    let (uids, next_token) = select_inbox_page(uids, page_token, max_results);
    let with_sent = next_token.is_none();
    InboxPage {
        uids,
        next_token,
        with_sent,
    }
}

/// The inbox `UID SEARCH` answer of a listing, kept for its later pages.
#[derive(Debug, Clone, PartialEq)]
struct InboxSearch {
    query: String,
    uids: Vec<u32>,
}

/// The UIDs a page can take from its listing's earlier search instead of
/// asking the server again — every page of a pass searches the same window,
/// and only the cursor in the page token moves. The first page always
/// searches, so each pass sees the mail that arrived since the last one.
fn reusable_inbox_uids(cached: Option<&InboxSearch>, query: &str, page_token: Option<&str>) -> Option<Vec<u32>> {
    match (cached, page_token) {
        (Some(search), Some(_)) if search.query == query => Some(search.uids.clone()),
        _ => None,
    }
}

/// Read/write timeout on every IMAP socket, so an unresponsive server cannot
/// hang a blocking task forever.
const IO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Read timeout for the reply to a `SEARCH` on message content (`HEADER`,
/// `BODY`, `TEXT`…): the server sends nothing until it has read every message
/// the search covers, which on a large folder takes longer than [`IO_TIMEOUT`]
/// (issue #352). Still a bound, so a dead connection cannot hang it forever.
const CONTENT_SEARCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// A blocking IMAP task that did not finish: a panic there is an ordinary error
/// of that operation, without the panic's text (see `util::panic_guard`).
fn task_failed(error: tokio::task::JoinError) -> AppError {
    crate::util::panic_guard::join_failed("IMAP operation", &error)
}

/// How an IMAP connection reaches TLS. 993 is IMAPS (TLS on connect); any
/// other port (143, Proton Mail Bridge's 1143) greets in clear text and is
/// upgraded with STARTTLS — the same port rule `test_smtp` applies to 465.
/// A TLS handshake sent to a clear-text greeting fails with "record overflow".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImapTlsMode {
    Implicit,
    StartTls,
}

impl ImapTlsMode {
    fn for_port(port: u16) -> Self {
        if port == 993 {
            Self::Implicit
        } else {
            Self::StartTls
        }
    }
}

/// The lettre TLS mode for an account's SMTP connection. Every TLS mode is
/// built with `TlsParameters::new(host)`, which verifies the certificate and
/// that it was issued for `host`; there is no mode that skips either check.
fn smtp_tls(security: SmtpSecurity, host: &str, port: u16) -> Result<lettre::transport::smtp::client::Tls> {
    use lettre::transport::smtp::client::{Tls, TlsParameters};

    let verified = || {
        TlsParameters::new(host.to_string()).map_err(|e| AppError::SyncError(format!("SMTP relay init failed: {e}")))
    };
    Ok(match security {
        // Before the choice existed: 465 is SMTPS, anything else (587, 25)
        // greets in clear text and must upgrade.
        SmtpSecurity::Auto if port == 465 => Tls::Wrapper(verified()?),
        SmtpSecurity::Auto => Tls::Required(verified()?),
        SmtpSecurity::Tls => Tls::Wrapper(verified()?),
        // Required, never opportunistic: a server that does not offer STARTTLS
        // is an error, so a stripped STARTTLS cannot downgrade the session.
        SmtpSecurity::StartTls => Tls::Required(verified()?),
        SmtpSecurity::Unencrypted => Tls::None,
    })
}

/// Refuse SMTP options that would send the password in clear: logging in over
/// a connection without TLS. lettre would run AUTH PLAIN/LOGIN on it as is.
pub fn check_smtp_options(creds: &ImapCredentials) -> Result<()> {
    if creds.smtp_security == SmtpSecurity::Unencrypted && creds.smtp_auth {
        return Err(AppError::InvalidInput(
            "SMTP without encryption cannot log in, the password would be sent in clear. Choose SSL/TLS or STARTTLS, or turn off SMTP authentication.".to_string(),
        ));
    }
    Ok(())
}

/// The one SMTP transport both the connection test and sending use.
fn smtp_transport(creds: &ImapCredentials) -> Result<lettre::AsyncSmtpTransport<lettre::Tokio1Executor>> {
    use lettre::transport::smtp::authentication::Credentials;
    use lettre::{AsyncSmtpTransport, Tokio1Executor};

    check_smtp_options(creds)?;
    let tls = smtp_tls(creds.smtp_security, &creds.smtp_host, creds.smtp_port)?;
    // `builder_dangerous` is lettre's plain builder: it is only "dangerous"
    // until `.tls(...)` sets the mode chosen above.
    let builder = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&creds.smtp_host)
        .port(creds.smtp_port)
        .tls(tls);
    // With credentials set lettre always runs AUTH, and fails on a relay that
    // offers none ("No compatible authentication mechanism was found").
    let builder = if creds.smtp_auth {
        builder.credentials(Credentials::new(creds.username.clone(), creds.password.clone()))
    } else {
        builder
    };
    Ok(builder.build())
}

/// Read the clear-text greeting and issue `STARTTLS`, leaving `stream` at the
/// point where the TLS handshake starts. Never falls back to clear text: a
/// server that refuses STARTTLS is an error, so the password is not sent
/// unencrypted.
fn negotiate_starttls<S: std::io::Read + std::io::Write>(stream: &mut S) -> std::io::Result<()> {
    use std::io;
    use std::time::{Duration, Instant};

    const MAX_STARTTLS_LINES: usize = 64;
    const STARTTLS_DEADLINE: Duration = Duration::from_secs(15);

    let deadline = Instant::now() + STARTTLS_DEADLINE;
    let greeting = read_imap_line(stream)?;
    if !greeting.to_ascii_uppercase().starts_with("* OK") {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("unexpected IMAP greeting: {greeting}"),
        ));
    }
    stream.write_all(b"a0 STARTTLS\r\n")?;
    stream.flush()?;
    for _ in 0..MAX_STARTTLS_LINES {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "IMAP STARTTLS negotiation timed out",
            ));
        }
        let line = read_imap_line(stream)?;
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("A0 OK") {
            return Ok(());
        }
        if upper.starts_with("A0 ") {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("server refused STARTTLS: {line}"),
            ));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "IMAP STARTTLS exceeded maximum untagged response lines",
    ))
}

/// One CRLF-terminated response line, read a byte at a time so nothing past
/// it is buffered away from the TLS layer that takes over the socket next.
fn read_imap_line<S: std::io::Read>(stream: &mut S) -> std::io::Result<String> {
    use std::io;

    const MAX_LINE: usize = 8 * 1024;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while !line.ends_with(b"\r\n") {
        if line.len() >= MAX_LINE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IMAP response line too long",
            ));
        }
        if stream.read(&mut byte)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "IMAP server closed the connection before STARTTLS",
            ));
        }
        line.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&line).trim_end().to_string())
}

/// Why one address did not connect, and whether the next one is worth trying.
#[derive(Debug)]
struct AddressFailure {
    message: String,
    try_next: bool,
}

impl AddressFailure {
    /// A failure that may be particular to this address: a TCP connect
    /// error, a timeout.
    fn next(message: String) -> Self {
        Self {
            message,
            try_next: true,
        }
    }

    /// A failure every address would repeat: a certificate, a refused STARTTLS.
    fn stop(message: String) -> Self {
        Self {
            message,
            try_next: false,
        }
    }
}

/// The first stream `attempt` opens on `addrs`, tried in order until
/// `deadline`. An unreachable first address (IPv6 or IPv4) no longer fails
/// the whole connect. The error names every address tried and what happened
/// on it, which is what a failed sync needs to be diagnosed.
fn connect_any_address<S>(
    addrs: &[std::net::SocketAddr],
    deadline: std::time::Instant,
    now: impl Fn() -> std::time::Instant,
    mut attempt: impl FnMut(std::net::SocketAddr, std::time::Instant) -> std::result::Result<S, AddressFailure>,
) -> std::result::Result<S, String> {
    let mut failures = Vec::new();
    let mut tried = 0;
    for &addr in addrs {
        if now() >= deadline {
            failures.push(format!("{} more not tried before the deadline", addrs.len() - tried));
            break;
        }
        tried += 1;
        match attempt(addr, deadline) {
            Ok(stream) => return Ok(stream),
            Err(failure) => {
                failures.push(format!("{addr}: {}", failure.message));
                if !failure.try_next {
                    break;
                }
            }
        }
    }
    Err(format!(
        "IMAP connection failed on {tried} address(es): {}",
        failures.join("; ")
    ))
}

/// Stream wrapper for the IDLE session. imap 2.4.1's `Handle::wait_with_timeout`
/// sets the read timeout for the wait and then resets it to `None`, after
/// which the `DONE` reply and every later command read with no timeout — a
/// half-dead socket then blocks the IDLE thread forever. This wrapper maps
/// that `None` back to [`IO_TIMEOUT`], so the socket always keeps a floor.
struct IdleStream<S> {
    inner: S,
}

impl<S> IdleStream<S> {
    fn new(inner: S) -> Self {
        Self { inner }
    }
}

impl<S: std::io::Read> std::io::Read for IdleStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<S: std::io::Write> std::io::Write for IdleStream<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<S: imap::extensions::idle::SetReadTimeout> imap::extensions::idle::SetReadTimeout for IdleStream<S> {
    fn set_read_timeout(&mut self, timeout: Option<std::time::Duration>) -> imap::error::Result<()> {
        self.inner.set_read_timeout(Some(timeout.unwrap_or(IO_TIMEOUT)))
    }
}

/// How an account's SMTP connection is secured (issue #351). `Auto` is the
/// rule every account followed before the choice existed: 465 is SMTPS (TLS on
/// connect), any other port must upgrade with STARTTLS. Every TLS mode checks
/// the certificate against `smtp_host`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
    #[default]
    Auto,
    Tls,
    StartTls,
    Unencrypted,
}

impl SmtpSecurity {
    pub const ALL: [SmtpSecurity; 4] = [Self::Auto, Self::Tls, Self::StartTls, Self::Unencrypted];

    /// The value stored in `imap_account_settings.smtp_security`, the same
    /// one serde writes to the keychain and sends to the frontend.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Tls => "tls",
            Self::StartTls => "starttls",
            Self::Unencrypted => "unencrypted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// The stream under every IMAP session but IDLE's ([`IdleStream`]). It sets
/// the socket read timeout for each command's reply as the command goes out:
/// [`CONTENT_SEARCH_TIMEOUT`] for a content search
/// ([`imap_search::is_content_search`]), [`IO_TIMEOUT`] for the rest. The
/// `imap` crate has no way to change it for one command.
struct ImapStream<S> {
    inner: S,
    read_timeout: std::time::Duration,
    /// A command starts a line; a literal or the rest of a line split across
    /// writes keeps the timeout its command set.
    at_line_start: bool,
}

impl<S> ImapStream<S> {
    /// `inner` already reads with [`IO_TIMEOUT`] ([`ImapClient::open_tls_stream`]).
    fn new(inner: S) -> Self {
        Self {
            inner,
            read_timeout: IO_TIMEOUT,
            at_line_start: true,
        }
    }
}

impl<S: std::io::Read> std::io::Read for ImapStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<S: std::io::Write + imap::extensions::idle::SetReadTimeout> std::io::Write for ImapStream<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.at_line_start {
            let wanted = if imap_search::is_content_search(buf) {
                CONTENT_SEARCH_TIMEOUT
            } else {
                IO_TIMEOUT
            };
            if wanted != self.read_timeout {
                self.inner.set_read_timeout(Some(wanted)).map_err(|e| match e {
                    imap::Error::Io(e) => e,
                    other => std::io::Error::other(other.to_string()),
                })?;
                self.read_timeout = wanted;
            }
        }
        let written = self.inner.write(buf)?;
        self.at_line_start = buf[..written].ends_with(b"\n");
        Ok(written)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Credentials for an IMAP account (stored in keychain as JSON). Wiped from
/// memory on drop, so the password does not linger in freed heap.
#[derive(Clone, serde::Serialize, serde::Deserialize, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
pub struct ImapCredentials {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    /// Absent from credentials saved before issue #351: they keep `Auto`.
    #[serde(default)]
    #[zeroize(skip)]
    pub smtp_security: SmtpSecurity,
    /// Whether SMTP logs in with `username`/`password`. A relay that accepts
    /// mail from its own network offers no AUTH at all. Absent from older
    /// credentials, which always logged in.
    #[serde(default = "smtp_auth_default")]
    pub smtp_auth: bool,
}

fn smtp_auth_default() -> bool {
    true
}

/// Hand-written so a stray `{:?}` cannot print the account password. Host, port
/// and username are not secret and are the fields worth seeing in a log.
/// `Serialize` still emits the password — that is how it reaches the keychain.
impl std::fmt::Debug for ImapCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImapCredentials")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &crate::models::Redacted(!self.password.is_empty()))
            .field("smtp_host", &self.smtp_host)
            .field("smtp_port", &self.smtp_port)
            .field("smtp_security", &self.smtp_security)
            .field("smtp_auth", &self.smtp_auth)
            .finish()
    }
}

pub struct ImapClient {
    pub credentials: ImapCredentials,
    pub account_id: String,
    pub email: String,
    pub display_name: String,
    /// The account's chosen history floor (`Account::sync_from_timestamp`).
    /// Only the Sent listing needs it — every other pass is handed an explicit
    /// window by the caller. `None` means "All mail".
    sync_from_timestamp: Option<i64>,
    /// The sessions this client's operations share. A sync pass builds one
    /// client and walks every folder and fetch chunk with it, so this turns a
    /// TCP + TLS + LOGIN per operation into one per pass (issue #181:
    /// handshakes timing out mid-sync on an account with many folders) — two
    /// when a chunk downloads while the previous one is processed. Closed
    /// when the client is dropped.
    session: Arc<SessionSlot<ImapSession>>,
    /// The inbox search of the listing in progress (see [`reusable_inbox_uids`]).
    inbox_search: std::sync::Mutex<Option<InboxSearch>>,
}

type ImapSession = imap::Session<ImapStream<native_tls::TlsStream<std::net::TcpStream>>>;

/// One chunk of message IDs, resolved into per-folder UID batches.
/// See [`ImapClient::plan_batch_fetch`].
#[derive(Debug, Default, PartialEq)]
struct ImapBatchPlan {
    /// UIDs to fetch per folder, each paired with its slot in the request.
    groups: Vec<(ImapFolder, Vec<(usize, u32)>)>,
    /// Slots whose message ID carried no usable UID.
    invalid: Vec<usize>,
}

/// Which IMAP mailbox a given message UID belongs to. Inbox is the default for
/// historic IDs that predate multi-mailbox support, so the parser falls back to
/// Inbox whenever no `*::` sub-prefix is present. `Custom` carries the exact
/// server path (wire format) of a user-created folder.
#[derive(Debug, Clone, PartialEq)]
enum ImapFolder {
    Inbox,
    Sent,
    Spam,
    Trash,
    Custom(String),
}

impl ImapFolder {
    /// The well-known role backing this folder, when it has one.
    fn well_known(&self) -> Option<WellKnownFolder> {
        match self {
            Self::Sent => Some(WellKnownFolder::Sent),
            Self::Spam => Some(WellKnownFolder::Spam),
            Self::Trash => Some(WellKnownFolder::Trash),
            Self::Inbox | Self::Custom(_) => None,
        }
    }

    /// Legacy SELECT-candidate names, used only as fallback when `LIST` fails.
    /// Non-ASCII localized candidates are excluded by construction here — they
    /// only ever match via the LIST + decode path.
    fn legacy_candidates(&self) -> &'static [&'static str] {
        match self {
            Self::Inbox => &["INBOX"],
            Self::Sent => folder_plan::SENT_FOLDER_CANDIDATES,
            Self::Spam => folder_plan::SPAM_FOLDER_CANDIDATES,
            Self::Trash => folder_plan::TRASH_FOLDER_CANDIDATES,
            Self::Custom(_) => &[],
        }
    }

    /// The inverse of [`Self::mailbox_value`].
    fn from_mailbox_value(mailbox: &str) -> Self {
        match mailbox {
            "sent" => Self::Sent,
            "spam" => Self::Spam,
            "trash" => Self::Trash,
            other => match other.strip_prefix("folder:") {
                Some(path) if !path.is_empty() => Self::Custom(path.to_string()),
                _ => Self::Inbox,
            },
        }
    }

    /// The `mailbox` column value for a message fetched from this folder.
    /// `parse_message` defaults every message to `"inbox"`, so `get_message`
    /// must apply this so Sent/Spam/Trash/custom-folder messages are not
    /// mis-filed as inbox.
    fn mailbox_value(&self) -> String {
        match self {
            Self::Inbox => "inbox".to_string(),
            Self::Sent => "sent".to_string(),
            Self::Spam => "spam".to_string(),
            Self::Trash => "trash".to_string(),
            Self::Custom(path) => format!("folder:{path}"),
        }
    }
}

impl ImapClient {
    pub fn new(credentials: ImapCredentials, email: String, display_name: String, account_id: String) -> Self {
        Self {
            credentials,
            account_id,
            email,
            display_name,
            sync_from_timestamp: None,
            session: Arc::new(SessionSlot::new()),
            inbox_search: std::sync::Mutex::new(None),
        }
    }

    /// How one chunk of message IDs maps onto IMAP work: the UIDs to fetch,
    /// grouped by the folder they live in, plus the slots whose ID could not be
    /// parsed. Each UID carries its index in the caller's slice because results
    /// are returned positionally.
    ///
    /// Pure, so the grouping is unit-testable without a server; the executor in
    /// `batch_get_messages` just walks the plan.
    fn plan_batch_fetch(&self, message_ids: &[&str]) -> ImapBatchPlan {
        let mut plan = ImapBatchPlan::default();
        for (index, message_id) in message_ids.iter().enumerate() {
            let (folder, uid_str) = self.parse_message_ref(message_id);
            let Ok(uid) = uid_str.parse::<u32>() else {
                plan.invalid.push(index);
                continue;
            };
            match plan.groups.iter_mut().find(|(f, _)| *f == folder) {
                Some((_, uids)) => uids.push((index, uid)),
                None => plan.groups.push((folder, vec![(index, uid)])),
            }
        }
        plan
    }

    /// Bind the account's sync range to this client. Separate from [`new`] so
    /// the credential-probing call sites (which have no account row yet) stay
    /// unchanged.
    pub fn with_sync_from(mut self, sync_from_timestamp: Option<i64>) -> Self {
        self.sync_from_timestamp = sync_from_timestamp;
        self
    }

    /// The `SEARCH` query for the Sent pass: bounded below by the account's own
    /// floor and unbounded above, since a thread's opening message is often one
    /// the user sent, older than anything in INBOX. An unbounded `ALL` here (as
    /// this used to be) downloaded every sent message ever, so an account set to
    /// "last 7 days" kept pulling years of mail (issue #50).
    fn sent_search_query(&self) -> String {
        build_search_query(self.sync_from_timestamp, None)
    }

    /// Build the stable email ID for an IMAP INBOX message.
    /// When account_id is set, IDs are prefixed to prevent collisions across accounts.
    fn make_email_id(&self, uid: u32) -> String {
        if self.account_id.is_empty() {
            uid.to_string()
        } else {
            format!("{}::{}", self.account_id, uid)
        }
    }

    /// Build the stable email ID for an email fetched from the Sent folder.
    /// Uses a `SENT::` sub-prefix so `get_message` can tell which mailbox to SELECT.
    fn make_sent_email_id(&self, uid: u32) -> String {
        self.make_prefixed_email_id(SENT_ID_PREFIX, uid)
    }

    /// Build the stable email ID for an email fetched from a secondary mailbox.
    /// `sub_prefix` must be one of the `*_ID_PREFIX` constants so the lookup
    /// path can tell which folder to SELECT later.
    fn make_prefixed_email_id(&self, sub_prefix: &str, uid: u32) -> String {
        if self.account_id.is_empty() {
            format!("{}{}", sub_prefix, uid)
        } else {
            format!("{}::{}{}", self.account_id, sub_prefix, uid)
        }
    }

    /// Build the stable email ID for an email fetched from a custom folder:
    /// `{account_id}::FOLDER::{b64url(server_path)}::{uid}`.
    fn make_folder_email_id(&self, server_path: &str, uid: u32) -> String {
        let encoded = encode_folder_path(server_path);
        if self.account_id.is_empty() {
            format!("{FOLDER_ID_PREFIX}{encoded}::{uid}")
        } else {
            format!("{}::{FOLDER_ID_PREFIX}{encoded}::{uid}", self.account_id)
        }
    }

    /// The stable email id for a message found at `uid` in `folder` — the
    /// inverse of [`ImapClient::parse_message_ref`]. A move gives the message a
    /// new UID, so the row has to be re-keyed to the id this builds.
    fn located_id(&self, folder: &ImapFolder, uid: u32) -> String {
        match folder {
            ImapFolder::Inbox => self.make_email_id(uid),
            ImapFolder::Sent => self.make_prefixed_email_id(SENT_ID_PREFIX, uid),
            ImapFolder::Spam => self.make_prefixed_email_id(SPAM_ID_PREFIX, uid),
            ImapFolder::Trash => self.make_prefixed_email_id(TRASH_ID_PREFIX, uid),
            ImapFolder::Custom(path) => self.make_folder_email_id(path, uid),
        }
    }

    /// What every stored id of `folder` starts with; the UID follows.
    fn id_prefix(&self, folder: &ImapFolder) -> String {
        let id = self.located_id(folder, 0);
        id.strip_suffix('0').unwrap_or(&id).to_string()
    }

    /// The stored-row ids of the messages an attachment search found.
    fn attachment_hit_ids(&self, hits: Vec<(ImapFolder, Vec<u32>)>) -> Vec<String> {
        hits.into_iter()
            .flat_map(|(folder, uids)| uids.into_iter().map(move |uid| (folder.clone(), uid)))
            .map(|(folder, uid)| self.located_id(&folder, uid))
            .collect()
    }

    /// Parse a message_id and return `(folder, uid_str)` where folder is the
    /// mailbox the UID lives in. Strips the account prefix, then checks for
    /// any of the `*::` sub-prefixes. Malformed `FOLDER::` segments fall back
    /// to Inbox (same policy as unknown prefixes) rather than erroring.
    fn parse_message_ref<'a>(&self, message_id: &'a str) -> (ImapFolder, &'a str) {
        let after_account = if self.account_id.is_empty() {
            message_id
        } else {
            let prefix = format!("{}::", self.account_id);
            message_id.strip_prefix(&prefix).unwrap_or(message_id)
        };
        if let Some(uid_str) = after_account.strip_prefix(SENT_ID_PREFIX) {
            (ImapFolder::Sent, uid_str)
        } else if let Some(uid_str) = after_account.strip_prefix(SPAM_ID_PREFIX) {
            (ImapFolder::Spam, uid_str)
        } else if let Some(uid_str) = after_account.strip_prefix(TRASH_ID_PREFIX) {
            (ImapFolder::Trash, uid_str)
        } else if let Some(rest) = after_account.strip_prefix(FOLDER_ID_PREFIX) {
            match rest
                .split_once("::")
                .and_then(|(encoded, uid_str)| Some((decode_folder_path(encoded)?, uid_str)))
            {
                Some((path, uid_str)) => (ImapFolder::Custom(path), uid_str),
                None => (ImapFolder::Inbox, after_account),
            }
        } else {
            (ImapFolder::Inbox, after_account)
        }
    }

    /// Run `LIST "" "*"` on an open session and adapt the typed response into
    /// the pure planner's [`ListedFolder`] shape (attributes rendered back to
    /// their wire spelling, SPECIAL-USE attrs arrive via
    /// `NameAttribute::Custom`).
    fn list_entries_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
    ) -> std::result::Result<Vec<ListedFolder>, imap::Error> {
        let names = session.list(None, Some("*"))?;
        Ok(names
            .iter()
            .map(|name| ListedFolder {
                raw_name: name.name().to_string(),
                delimiter: name.delimiter().map(str::to_string),
                attributes: name
                    .attributes()
                    .iter()
                    .map(|attr| match attr {
                        imap::types::NameAttribute::NoInferiors => "\\Noinferiors".to_string(),
                        imap::types::NameAttribute::NoSelect => "\\Noselect".to_string(),
                        imap::types::NameAttribute::Marked => "\\Marked".to_string(),
                        imap::types::NameAttribute::Unmarked => "\\Unmarked".to_string(),
                        imap::types::NameAttribute::Custom(s) => s.to_string(),
                    })
                    .collect(),
            })
            .collect())
    }

    /// Full folder discovery on an open session: plain `LIST` first; when the
    /// server advertises SPECIAL-USE but volunteered no role attributes, retry
    /// with an explicit `RETURN (SPECIAL-USE)` and parse the raw response.
    fn list_folders_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
    ) -> std::result::Result<Vec<ListedFolder>, imap::Error> {
        let entries = Self::list_entries_blocking(session)?;
        let has_role_attr = entries.iter().any(|e| {
            e.attributes.iter().any(|a| {
                a.eq_ignore_ascii_case("\\Sent")
                    || a.eq_ignore_ascii_case("\\Junk")
                    || a.eq_ignore_ascii_case("\\Trash")
            })
        });
        if has_role_attr {
            return Ok(entries);
        }
        if !imap_search::advertises(session, "SPECIAL-USE") {
            return Ok(entries);
        }
        match session.run_command_and_read_response("LIST \"\" \"*\" RETURN (SPECIAL-USE)") {
            Ok(bytes) => {
                let parsed = folder_plan::parse_list_response(&String::from_utf8_lossy(&bytes));
                if parsed.is_empty() {
                    Ok(entries)
                } else {
                    Ok(parsed)
                }
            }
            // The extended LIST is best-effort; the localized-name ladder
            // still covers detection when it fails.
            Err(_) => Ok(entries),
        }
    }

    /// SELECT the server folder backing `folder`. Well-known roles resolve via
    /// the shared LIST + detection ladder, with the legacy hardcoded candidate
    /// loop as fallback when LIST itself fails. Returns `false` when no
    /// matching folder exists on the server.
    fn select_folder_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        folder: &ImapFolder,
    ) -> bool {
        match folder {
            ImapFolder::Inbox => imap_search::select(session, "INBOX").is_ok(),
            ImapFolder::Custom(path) => imap_search::select(session, path).is_ok(),
            role_folder => {
                if let Ok(entries) = Self::list_entries_blocking(session) {
                    // `well_known()` is Some for Sent/Spam/Trash — the only
                    // variants that can reach this arm.
                    if let Some(role) = role_folder.well_known() {
                        if let Some(resolved) = resolve_role_folder(role, &entries) {
                            if imap_search::select(session, &resolved).is_ok() {
                                return true;
                            }
                        }
                    }
                }
                for &candidate in role_folder.legacy_candidates() {
                    if imap_search::select(session, candidate).is_ok() {
                        return true;
                    }
                }
                false
            }
        }
    }

    /// [`Self::select_folder_blocking`] for listings: `Ok(false)` only when the
    /// folder is not there. Anything else is an error, because the backfill
    /// reads an empty listing as having reached the start of the folder.
    fn select_folder_checked<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        folder: &ImapFolder,
    ) -> Result<bool> {
        match folder {
            ImapFolder::Inbox => imap_search::select_if_exists(session, "INBOX"),
            ImapFolder::Custom(path) => imap_search::select_if_exists(session, path),
            role_folder => {
                let entries = Self::list_entries_blocking(session).map_err(|e| {
                    AppError::SyncError(format!("IMAP LIST failed: {}", imap_search::describe_error(&e)))
                })?;
                let resolved = role_folder
                    .well_known()
                    .and_then(|role| resolve_role_folder(role, &entries));
                if let Some(resolved) = resolved {
                    if imap_search::select_if_exists(session, &resolved)? {
                        return Ok(true);
                    }
                }
                for &candidate in role_folder.legacy_candidates() {
                    if imap_search::select_if_exists(session, candidate)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }

    /// The blocking half of [`EmailProvider::locate_message`]. `Ok(None)` only
    /// once every place was searched: the sync reads that as the message being
    /// gone, so a step that could not be answered is an error, never a miss.
    fn locate_on_session<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        source: &ImapFolder,
        uid: u32,
        header: Option<&str>,
    ) -> Result<Option<(ImapFolder, u32)>> {
        if Self::select_folder_checked(session, source)?
            && imap_search::uid_search(session, &format!("UID {uid}"))?.contains(&uid)
        {
            return Ok(Some((source.clone(), uid)));
        }

        let Some(header) = header.map(str::trim).filter(|h| !h.is_empty()) else {
            return Ok(None);
        };
        let Some(key) = imap_search::message_id_search_key(header) else {
            return Err(AppError::SyncError(
                "This Message-ID cannot be searched for on an IMAP server".to_string(),
            ));
        };
        // Custom folders count too: "not spam any more" often means "filed
        // somewhere". Bounded so a mailbox with many folders cannot turn one
        // lookup into a hundred SELECTs.
        let entries = Self::list_entries_blocking(session)
            .map_err(|e| AppError::SyncError(format!("IMAP LIST failed: {}", imap_search::describe_error(&e))))?;
        let custom = folder_plan::plan_folders(&entries)
            .custom
            .into_iter()
            .take(MAX_LOCATE_FOLDERS)
            .map(|f| ImapFolder::Custom(f.raw_name));
        for folder in [ImapFolder::Inbox, ImapFolder::Trash, ImapFolder::Spam]
            .into_iter()
            .chain(custom)
        {
            if !Self::select_folder_checked(session, &folder)? {
                continue;
            }
            let hits = imap_search::uid_search(session, &key)?;
            if let Some(new_uid) = hits.into_iter().max() {
                return Ok(Some((folder, new_uid)));
            }
        }
        Ok(None)
    }

    /// Refuse to move `uid` unless the selected folder still holds the message
    /// with `message_id` under it: once a server rebuilds a folder, a stored UID
    /// can name another message.
    ///
    /// Fetches that one message's `Message-ID` header instead of searching for
    /// it. A `HEADER` search is a content search, which some servers answer by
    /// reading every message of the folder; on a large one that outlasted the
    /// read timeout and failed the move (issue #352).
    fn check_uid_holds<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        uid: u32,
        message_id: &str,
    ) -> Result<()> {
        let held = imap_search::uid_fetch_identities_in(session, &uid.to_string())?;
        if held
            .iter()
            .any(|h| h.uid == uid && h.message_id.as_deref() == Some(message_id))
        {
            Ok(())
        } else {
            Err(AppError::SyncError(
                "The message changed on the server since the last sync; sync the account and try again".to_string(),
            ))
        }
    }

    /// Move `uid` out of the selected folder into `target`: `UID MOVE` when the
    /// server advertises it, else the RFC 3501 fallback (`COPY`, flag the
    /// original `\Deleted`, expunge it). Either way the message ends up in
    /// `target` — this never destroys mail. A UID the folder no longer holds
    /// is not an error in IMAP: the command succeeds and moves nothing.
    fn move_uid_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        uid: u32,
        target: &str,
    ) -> Result<()> {
        let uid_set = uid.to_string();
        if imap_search::advertises(session, "MOVE") {
            session.uid_mv(&uid_set, target).map_err(|e| {
                AppError::SyncError(format!(
                    "IMAP MOVE to '{target}' failed: {}",
                    imap_search::describe_error(&e)
                ))
            })?;
        } else {
            // RFC 3501 fallback: COPY + \Deleted + expunge. Prefer UID
            // EXPUNGE (UIDPLUS) so other \Deleted messages in the source
            // folder are left alone. Without it a plain EXPUNGE would remove
            // them too, so it runs only when no other message is flagged.
            imap_search::uid_copy(session, &uid_set, target)?;
            session.uid_store(&uid_set, "+FLAGS (\\Deleted)").map_err(|e| {
                AppError::SyncError(format!(
                    "IMAP STORE \\Deleted failed: {}",
                    imap_search::describe_error(&e)
                ))
            })?;
            let expunged = if imap_search::advertises(session, "UIDPLUS") {
                session
                    .run_command_and_read_response(format!("UID EXPUNGE {uid}"))
                    .map(|_| ())
                    .map_err(|e| imap_search::describe_error(&e))
            } else {
                match imap_search::uid_search(session, "DELETED") {
                    Ok(flagged) if plain_expunge_is_safe(&[uid], &flagged) => session
                        .expunge()
                        .map(|_| ())
                        .map_err(|e| imap_search::describe_error(&e)),
                    Ok(_) => Err("other messages in the folder are flagged \\Deleted too".to_string()),
                    Err(e) => Err(e.to_string()),
                }
            };
            if let Err(e) = expunged {
                // The copy landed and the original is flagged \Deleted —
                // functionally moved. Log rather than fail the operation.
                crate::services::logger::log(
                    "warn",
                    "sync",
                    format!("IMAP EXPUNGE after move skipped or failed (message copied + flagged): {e}"),
                );
            }
        }
        Ok(())
    }

    /// [`Self::move_uid_blocking`], then the UID the message got in `target`:
    /// `None` without a Message-ID to recognise it by, or when it could not be
    /// found. Once the move is done its result is the move's: a failed lookup
    /// is logged, not returned.
    ///
    /// No search: every UID `target` hands out after its `UIDNEXT` was read is
    /// at least that value (RFC 3501 §2.3.1.1), so only the messages from that
    /// UID up are fetched — their `Message-ID` header, matched here. A `HEADER`
    /// search would read the whole folder, which some servers answer slower
    /// than the read timeout (issue #352).
    fn move_and_find_uid<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        uid: u32,
        target: &str,
        message_id: Option<&str>,
    ) -> Result<Option<u32>> {
        let uid_next = match message_id {
            Some(_) => imap_search::status_uid_next(session, target).unwrap_or_else(|e| {
                crate::services::logger::log(
                    "warn",
                    "sync",
                    format!("The moved message will not be found in its new folder: {e}"),
                );
                None
            }),
            None => None,
        };
        Self::move_uid_blocking(session, uid, target)?;
        let (Some(message_id), Some(uid_next)) = (message_id, uid_next) else {
            return Ok(None);
        };
        let arrived = imap_search::select(session, target)
            .and_then(|()| imap_search::uid_fetch_identities_in(session, &format!("{uid_next}:*")));
        match arrived {
            Ok(arrived) => Ok(arrived
                .into_iter()
                .filter(|m| m.uid >= uid_next && m.message_id.as_deref() == Some(message_id))
                .map(|m| m.uid)
                .max()),
            Err(e) => {
                crate::services::logger::log(
                    "warn",
                    "sync",
                    format!("The moved message could not be found in its new folder: {e}"),
                );
                Ok(None)
            }
        }
    }

    /// The server path of the account's Trash folder: SPECIAL-USE / localized
    /// detection over `LIST`, then the legacy candidate names. `None` when the
    /// server has no folder that looks like a Trash.
    fn resolve_trash_path_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
    ) -> Option<String> {
        if let Ok(entries) = Self::list_entries_blocking(session) {
            if let Some(resolved) = resolve_role_folder(WellKnownFolder::Trash, &entries) {
                return Some(resolved);
            }
        }
        ImapFolder::Trash
            .legacy_candidates()
            .iter()
            .find(|candidate| imap_search::select(session, candidate).is_ok())
            .map(|candidate| (*candidate).to_string())
    }

    /// The blocking half of [`EmailProvider::trash_message`]: the message's
    /// UID in Trash, when it could be found.
    fn trash_uid_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        source: &ImapFolder,
        uid: u32,
        message_id: Option<&str>,
    ) -> Result<Option<u32>> {
        // Resolved before the source is selected: the legacy fallback probes
        // candidate names with SELECT.
        let trash_path = Self::resolve_trash_path_blocking(session)
            .ok_or_else(|| AppError::SyncError("No Trash folder found on the IMAP server".to_string()))?;
        if !Self::select_folder_blocking(session, source) {
            return Err(AppError::SyncError(format!(
                "IMAP source folder {source:?} not found on server"
            )));
        }
        if let Some(message_id) = message_id {
            Self::check_uid_holds(session, uid, message_id)?;
        }
        let new_uid = Self::move_and_find_uid(session, uid, &trash_path, message_id)?;
        Ok(new_uid)
    }

    /// The blocking half of [`EmailProvider::delete_forever`] on an open
    /// session: `targets` are `(UID, stored Message-ID)` in `folder`, and the
    /// answer has one result per target, in order.
    ///
    /// Each UID is checked against its Message-ID first, then the ones that
    /// match are flagged `\Deleted` and expunged with `UID EXPUNGE`
    /// (UIDPLUS), which removes those UIDs and nothing else. A plain
    /// `EXPUNGE` removes every `\Deleted` message of the folder, so without
    /// UIDPLUS it runs only when no other message is flagged — before and
    /// after flagging ours; otherwise nothing is deleted
    /// ([`AppError::ExpungeNotSafe`]). What is still there afterwards is
    /// unflagged and reported.
    fn delete_forever_on_session<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        folder: &ImapFolder,
        targets: &[(u32, Option<String>)],
    ) -> Result<Vec<Result<()>>> {
        if !Self::select_folder_checked(session, folder)? {
            return Err(AppError::SyncError(format!(
                "IMAP {folder:?} folder not found on server"
            )));
        }
        let all: Vec<u32> = targets.iter().map(|(uid, _)| *uid).collect();
        let found = imap_search::uid_fetch_identities_in(session, &uid_set(&all))?;
        let verdicts = forever_verdicts(targets, &found);
        let mut results: Vec<Result<()>> = verdicts
            .iter()
            .map(|verdict| match verdict {
                ForeverVerdict::Delete(_) => Ok(()),
                ForeverVerdict::Missing => Err(AppError::NotFound(
                    "The message is no longer in this folder".to_string(),
                )),
                ForeverVerdict::Changed => Err(AppError::SyncError(
                    "The message changed on the server since the last sync; sync the account and try again".to_string(),
                )),
            })
            .collect();
        let doomed: Vec<u32> = verdicts
            .iter()
            .filter_map(|verdict| match verdict {
                ForeverVerdict::Delete(uid) => Some(*uid),
                _ => None,
            })
            .collect();
        if doomed.is_empty() {
            return Ok(results);
        }
        let doomed_set = uid_set(&doomed);
        let refuse = |results: &mut Vec<Result<()>>, uids: &[u32], error: &dyn Fn() -> AppError| {
            for (verdict, result) in verdicts.iter().zip(results.iter_mut()) {
                if matches!(verdict, ForeverVerdict::Delete(uid) if uids.contains(uid)) {
                    *result = Err(error());
                }
            }
        };

        let uidplus = imap_search::advertises(session, "UIDPLUS");
        if !uidplus && !plain_expunge_is_safe(&doomed, &imap_search::uid_search(session, "DELETED")?) {
            refuse(&mut results, &doomed, &|| AppError::ExpungeNotSafe);
            return Ok(results);
        }
        imap_search::uid_store_deleted(session, &doomed_set, true)?;
        let expunged = if uidplus {
            session
                .run_command_and_read_response(format!("UID EXPUNGE {doomed_set}"))
                .map(|_| ())
                .map_err(|e| imap_search::describe_error(&e))
        } else if plain_expunge_is_safe(&doomed, &imap_search::uid_search(session, "DELETED")?) {
            session
                .run_command_and_read_response("EXPUNGE")
                .map(|_| ())
                .map_err(|e| imap_search::describe_error(&e))
        } else {
            // Another client flagged a message meanwhile.
            imap_search::uid_store_deleted(session, &doomed_set, false)?;
            refuse(&mut results, &doomed, &|| AppError::ExpungeNotSafe);
            return Ok(results);
        };
        if let Err(e) = expunged {
            crate::services::logger::log("warn", "sync", format!("IMAP EXPUNGE failed: {e}"));
        }

        let left = imap_search::uid_search(session, &format!("UID {doomed_set}"))?;
        let left: Vec<u32> = left.into_iter().filter(|uid| doomed.contains(uid)).collect();
        if !left.is_empty() {
            if let Err(e) = imap_search::uid_store_deleted(session, &uid_set(&left), false) {
                crate::services::logger::log(
                    "warn",
                    "sync",
                    format!("Could not clear the deletion mark on messages the server kept: {e}"),
                );
            }
            refuse(&mut results, &left, &|| {
                AppError::SyncError("The server kept the message after deleting it".to_string())
            });
        }
        Ok(results)
    }

    /// The blocking half of [`EmailProvider::archive_message`]: the archive
    /// folder's path and the message's UID there, when it could be found.
    fn archive_uid_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        source: &ImapFolder,
        uid: u32,
        message_id: Option<&str>,
    ) -> Result<(String, Option<u32>)> {
        let entries = Self::list_entries_blocking(session)
            .map_err(|e| AppError::SyncError(format!("IMAP LIST failed: {}", imap_search::describe_error(&e))))?;
        let archive_path = folder_plan::resolve_archive_folder(&entries).ok_or(AppError::NoArchiveFolder)?;
        if *source == ImapFolder::Custom(archive_path.clone()) {
            return Ok((archive_path, Some(uid)));
        }
        if !Self::select_folder_blocking(session, source) {
            return Err(AppError::SyncError(format!(
                "IMAP source folder {source:?} not found on server"
            )));
        }
        if let Some(message_id) = message_id {
            Self::check_uid_holds(session, uid, message_id)?;
        }
        let new_uid = Self::move_and_find_uid(session, uid, &archive_path, message_id)?;
        Ok((archive_path, new_uid))
    }

    /// The blocking half of [`EmailProvider::move_to_spam`]: the message's
    /// UID in the Junk folder, when it could be found. Like archive, the UID
    /// is checked against the Message-ID before anything moves.
    fn spam_uid_blocking<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        source: &ImapFolder,
        uid: u32,
        message_id: Option<&str>,
    ) -> Result<Option<u32>> {
        if *source == ImapFolder::Spam {
            return Ok(Some(uid));
        }
        let entries = Self::list_entries_blocking(session)
            .map_err(|e| AppError::SyncError(format!("IMAP LIST failed: {}", imap_search::describe_error(&e))))?;
        let spam_path = resolve_role_folder(WellKnownFolder::Spam, &entries).ok_or(AppError::NoSpamFolder)?;
        if !Self::select_folder_blocking(session, source) {
            return Err(AppError::SyncError(format!(
                "IMAP source folder {source:?} not found on server"
            )));
        }
        if let Some(message_id) = message_id {
            Self::check_uid_holds(session, uid, message_id)?;
        }
        let new_uid = Self::move_and_find_uid(session, uid, &spam_path, message_id)?;
        Ok(new_uid)
    }

    /// The blocking half of [`EmailProvider::list_drafts`] on an open session.
    ///
    /// Read-only towards the server: the Drafts folder is opened with `EXAMINE`
    /// and every fetch is `.PEEK`, so no flag changes and nothing is written.
    /// The listing (one `UID SEARCH UNDELETED` and one `Message-ID` header
    /// fetch) is planned by [`plan_imap_draft_listing`]; only drafts whose
    /// token moved are downloaded, [`DRAFT_FETCH_CHUNK`] per command. Any step
    /// that cannot be answered is an error: an empty listing would prune every
    /// pulled draft.
    fn list_drafts_on_session<T: std::io::Read + std::io::Write>(
        session: &mut imap::Session<T>,
        known_change_tokens: &std::collections::HashMap<String, String>,
    ) -> Result<ProviderDraftPull> {
        let entries = Self::list_folders_blocking(session)
            .map_err(|e| AppError::SyncError(format!("IMAP LIST failed: {}", imap_search::describe_error(&e))))?;
        let Some(path) = folder_plan::resolve_drafts_folder(&entries) else {
            return Ok(ProviderDraftPull::default());
        };
        // RFC 3501 requires the value; a server that omits it has no
        // persistent UIDs, and 0 stands for that.
        let uid_validity = imap_search::examine_uid_validity(session, &path)?.unwrap_or(0);
        // A message flagged \Deleted is one a client is replacing or removing.
        let undeleted: std::collections::HashSet<u32> =
            imap_search::uid_search(session, "UNDELETED")?.into_iter().collect();
        let listing: Vec<ImapDraftEntry> = if undeleted.is_empty() {
            Vec::new()
        } else {
            imap_search::uid_fetch_identities(session)?
                .into_iter()
                .filter(|identity| undeleted.contains(&identity.uid))
                .map(|identity| ImapDraftEntry {
                    uid: identity.uid,
                    message_id: identity.message_id,
                })
                .collect()
        };
        let listed = plan_imap_draft_listing(uid_validity, &listing);
        let drafts: Vec<_> = listed.iter().map(|(_, draft)| draft.clone()).collect();
        let plan = plan_draft_fetches(&drafts, known_change_tokens);
        let to_fetch: std::collections::HashSet<&str> = plan.to_fetch.iter().map(String::as_str).collect();
        let fetch: Vec<_> = listed
            .iter()
            .filter(|(_, draft)| to_fetch.contains(draft.provider_draft_id.as_str()))
            .collect();

        let mut changed = Vec::with_capacity(fetch.len());
        for chunk in fetch.chunks(DRAFT_FETCH_CHUNK) {
            let uids: Vec<u32> = chunk.iter().map(|(uid, _)| *uid).collect();
            let bodies = imap_search::uid_fetch_body_batch(session, &uids)?;
            for (uid, draft) in chunk {
                // Gone between the listing and the fetch: the next pass lists
                // it as gone.
                let Some(fetched) = bodies.get(uid) else { continue };
                let token = draft.change_token.as_deref().unwrap_or_default();
                match parse_draft(&draft.provider_draft_id, token, fetched) {
                    Ok(parsed) => changed.push(parsed),
                    // Left as it is here; its token stays unrecorded, so the
                    // next pass reads it again.
                    Err(e) => crate::services::logger::log(
                        "warn",
                        "drafts",
                        format!("An IMAP draft could not be read and was skipped: {e}"),
                    ),
                }
            }
        }
        Ok(ProviderDraftPull {
            changed,
            present_ids: plan.present_ids,
        })
    }

    /// Connect and login synchronously — intended for use inside `spawn_blocking`.
    ///
    /// Enforces TCP connect / read / write timeouts so a wrong host or an
    /// unresponsive server can't hang the blocking task forever. Without these,
    /// `imap::connect` will block until the OS socket eventually times out
    /// (often several minutes) which makes the "Test Connection" UI appear
    /// stuck.
    fn connect_sync(creds: &ImapCredentials) -> std::result::Result<ImapSession, imap::Error> {
        let client = imap::Client::new(ImapStream::new(Self::open_tls_stream(creds)?));
        let session = client.login(&creds.username, &creds.password).map_err(|(e, _)| e)?;
        Ok(session)
    }

    /// A timed-out blocking TLS handshake is reported as WouldBlock by
    /// native-tls, not as an io::Error in its source chain. For Failure,
    /// elapsed time distinguishes a socket timeout from fast TLS failures.
    fn is_retryable_tls_timeout(
        error: &native_tls::HandshakeError<std::net::TcpStream>,
        elapsed: std::time::Duration,
        timeout: std::time::Duration,
    ) -> bool {
        match error {
            native_tls::HandshakeError::WouldBlock(_) => true,
            native_tls::HandshakeError::Failure(_) => elapsed >= timeout,
        }
    }

    /// The shared session for one operation: the kept one if it still answers
    /// `NOOP`, otherwise a new connection, retried while the failure is
    /// transient. Hand it back with `slot.checkin` when the operation succeeds.
    fn checkout_session(
        slot: &SessionSlot<ImapSession>,
        creds: &ImapCredentials,
    ) -> std::result::Result<ImapSession, imap::Error> {
        slot.checkout(
            |session| session.noop().is_ok(),
            || {
                imap_session::connect_with_retry(
                    || {
                        let stream = Self::open_tls_stream(creds).map_err(|e| (ConnectStage::Stream, e))?;
                        imap::Client::new(ImapStream::new(stream))
                            .login(&creds.username, &creds.password)
                            .map_err(|(e, _)| (ConnectStage::Login, e))
                    },
                    std::thread::sleep,
                )
            },
        )
    }

    /// TCP connect (with timeout) + STARTTLS when the port needs it + TLS
    /// handshake, with [`IO_TIMEOUT`] set on the socket. Tries each address
    /// the host resolves to in turn (see [`connect_any_address`]). Shared by
    /// [`Self::connect_sync`] and the IDLE session.
    fn open_tls_stream(
        creds: &ImapCredentials,
    ) -> std::result::Result<native_tls::TlsStream<std::net::TcpStream>, imap::Error> {
        use std::io;
        use std::net::ToSocketAddrs;
        use std::time::{Duration, Instant};

        // Below `test_connection`'s 25 s, so "Test connection" shows what
        // happened on each address rather than its own timeout.
        const OVERALL_TIMEOUT: Duration = Duration::from_secs(20);

        let tls = native_tls::TlsConnector::new().map_err(|e| imap::Error::Bad(format!("TLS init failed: {e}")))?;

        let addrs: Vec<_> = (creds.host.as_str(), creds.port)
            .to_socket_addrs()
            .map_err(imap::Error::Io)?
            .collect();
        if addrs.is_empty() {
            return Err(imap::Error::Io(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                format!("No addresses resolved for {}:{}", creds.host, creds.port),
            )));
        }

        let deadline = Instant::now() + OVERALL_TIMEOUT;
        connect_any_address(&addrs, deadline, Instant::now, |addr, deadline| {
            Self::open_on_address(&tls, creds, addr, deadline)
        })
        .map_err(imap::Error::Bad)
    }

    /// One address of [`Self::open_tls_stream`]. A TCP connect that fails or
    /// a timeout lets the next address be tried; a refused STARTTLS or a TLS
    /// error (a certificate, a protocol) would fail on every address.
    fn open_on_address(
        tls: &native_tls::TlsConnector,
        creds: &ImapCredentials,
        addr: std::net::SocketAddr,
        deadline: std::time::Instant,
    ) -> std::result::Result<native_tls::TlsStream<std::net::TcpStream>, AddressFailure> {
        use std::io;
        use std::net::TcpStream;
        use std::time::{Duration, Instant};

        const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

        // `cap`, or what is left before the deadline when that is shorter.
        let within_deadline = |cap: Duration| {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                Err(AddressFailure::next("connection deadline reached".to_string()))
            } else {
                Ok(cap.min(left))
            }
        };

        let mut tcp = TcpStream::connect_timeout(&addr, within_deadline(CONNECT_TIMEOUT)?)
            .map_err(|e| AddressFailure::next(format!("TCP connect failed: {e}")))?;
        let timeout = within_deadline(IO_TIMEOUT)?;
        tcp.set_read_timeout(Some(timeout))
            .and_then(|()| tcp.set_write_timeout(Some(timeout)))
            .map_err(|e| AddressFailure::stop(format!("socket timeout not set: {e}")))?;

        if ImapTlsMode::for_port(creds.port) == ImapTlsMode::StartTls {
            negotiate_starttls(&mut tcp).map_err(|e| match e.kind() {
                // How a socket read or write timeout surfaces: WouldBlock on
                // Unix, TimedOut on Windows.
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                    AddressFailure::next("STARTTLS timed out".to_string())
                }
                _ => AddressFailure::stop(format!("STARTTLS failed: {e}")),
            })?;
        }

        let started = Instant::now();
        let stream = tls.connect(creds.host.as_str(), tcp).map_err(|e| {
            let message = format!("TLS handshake failed: {e}");
            if Self::is_retryable_tls_timeout(&e, started.elapsed(), timeout) {
                AddressFailure::next(message)
            } else {
                AddressFailure::stop(message)
            }
        })?;
        // The handshake may have run on what was left of the deadline; the
        // session gets the full timeout, or a long FETCH would time out.
        stream
            .get_ref()
            .set_read_timeout(Some(IO_TIMEOUT))
            .and_then(|()| stream.get_ref().set_write_timeout(Some(IO_TIMEOUT)))
            .map_err(|e| AddressFailure::stop(format!("socket timeout not set: {e}")))?;
        Ok(stream)
    }

    /// Test IMAP + SMTP connectivity. Returns separate error messages for each protocol.
    /// `Ok(())` means both succeeded.
    ///
    /// Wrapped in a hard timeout so that the frontend never sees a permanently
    /// stuck "Testing…" button even if the network layer hangs unexpectedly.
    pub async fn test_connection(&self) -> Result<()> {
        use std::time::Duration;
        const OVERALL_TIMEOUT: Duration = Duration::from_secs(25);

        tokio::time::timeout(OVERALL_TIMEOUT, async {
            // Test IMAP
            self.login_raw().await?;
            // Test SMTP
            self.test_smtp().await?;
            Ok::<(), AppError>(())
        })
        .await
        .map_err(|_| {
            AppError::SyncError(format!(
                "Connection test timed out after {}s",
                OVERALL_TIMEOUT.as_secs()
            ))
        })??;
        Ok(())
    }

    /// Test SMTP connectivity by connecting and issuing EHLO.
    pub async fn test_smtp(&self) -> Result<()> {
        let mailer = smtp_transport(&self.credentials)?;
        mailer
            .test_connection()
            .await
            .map_err(|e| AppError::SyncError(format!("SMTP connection test failed: {e}")))?;
        Ok(())
    }

    /// Verify credentials by opening a session and immediately logging out.
    pub async fn login_raw(&self) -> Result<()> {
        let creds = self.credentials.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut s = Self::connect_sync(&creds)
                .map_err(|e| AppError::AuthError(format!("IMAP login failed: {}", imap_search::describe_error(&e))))?;
            let _ = s.logout();
            Ok(())
        })
        .await
        .map_err(task_failed)??;
        Ok(())
    }

    // ── Parse raw RFC 5322 bytes ──────────────────────────────────────────────

    /// One message that panics on parse is an error for that message only; the
    /// sync skips it and carries on (see `util::panic_guard`).
    fn parse_message(uid: u32, fetched: &imap_search::FetchedMessage) -> Result<(Email, Vec<AttachmentInfo>)> {
        crate::util::panic_guard::call_isolated(&format!("Reading IMAP message UID {uid}"), || {
            Self::parse_message_unguarded(uid, fetched)
        })
    }

    fn parse_message_unguarded(
        uid: u32,
        fetched: &imap_search::FetchedMessage,
    ) -> Result<(Email, Vec<AttachmentInfo>)> {
        let parsed =
            parse_mail(&fetched.raw).map_err(|e| AppError::SyncError(format!("Failed to parse IMAP message: {e}")))?;

        let hdrs = &parsed.headers;

        let subject = hdrs
            .get_first_value("Subject")
            .unwrap_or_else(|| "(no subject)".to_string());

        let (sender_name, sender_email_addr) = parse_from_header(&hdrs.get_first_value("From").unwrap_or_default());

        let recipients = parse_address_list(&hdrs.get_first_value("To").unwrap_or_default());

        let cc = parse_address_list(&hdrs.get_first_value("Cc").unwrap_or_default());

        let timestamp = message_timestamp(
            fetched.internal_date,
            hdrs.get_first_value("Date").and_then(|d| mailparse::dateparse(&d).ok()),
            chrono::Utc::now().timestamp(),
        );

        let message_id = hdrs.get_first_value("Message-ID").map(|s| s.trim().to_string());

        let references = hdrs.get_first_value("References");
        let in_reply_to = hdrs.get_first_value("In-Reply-To");
        let thread_id = derive_thread_id(
            message_id.as_deref(),
            references.as_deref(),
            in_reply_to.as_deref(),
            timestamp,
            &subject,
        );

        let (mut body, snippet) = extract_body(&parsed);
        if crate::util::html::has_cid_url(&body) {
            body = inline_cid_images(&parsed, body);
        }
        let attachments = extract_attachments(&parsed);

        // Preserve message order: `capture` depends on it for both the topmost
        // Authentication-Results and the bottom-most Received.
        let header_pairs: Vec<(String, String)> = hdrs.iter().map(|h| (h.get_key(), h.get_value())).collect();

        let email = Email {
            id: uid.to_string(),
            account_id: String::new(),
            thread_id,
            message_id,
            references,
            subject,
            sender: sender_name,
            sender_email: sender_email_addr,
            recipients,
            cc,
            body,
            snippet,
            timestamp,
            is_read: fetched.seen,
            triage_status: None,
            category: "primary".to_string(),
            // Overridden by the caller per-mailbox (INBOX/Sent/Trash/Junk).
            mailbox: "inbox".to_string(),
            // IMAP has no per-message sent label — a message is sent iff it
            // came from the Sent mailbox, which the insert derives from the
            // caller's `mailbox` value.
            is_sent: false,
            is_starred: fetched.flagged,
            // `BODY.PEEK[]` is the whole message: its length is RFC822.SIZE.
            size_bytes: i64::try_from(fetched.raw.len()).ok(),
            has_attachments: None,
            // The RFC822 fetch already carried every header; before this we
            // read five and dropped the rest. This is also where a server-side
            // SpamAssassin / rspamd verdict lives, which matters most on IMAP
            // precisely because IMAP hosts filter least.
            headers: Some(crate::sync::header_capture::capture(&header_pairs)),
        };

        Ok((email, attachments))
    }
}

/// The timestamp stored for a message. The server's INTERNALDATE (arrival
/// time) wins: the `Date:` header is whatever the sender's clock said, and the
/// inbox cursor is MAX(timestamp), so one message dated in the future would
/// stop every later incremental sync from finding new mail. Without an
/// INTERNALDATE the header is used, clamped to `now`.
fn message_timestamp(internal_date: Option<i64>, date_header: Option<i64>, now: i64) -> i64 {
    internal_date.unwrap_or_else(|| date_header.map_or(now, |d| d.min(now)))
}

// ── Thread ID derivation ──────────────────────────────────────────────────────

fn derive_thread_id(
    message_id: Option<&str>,
    references: Option<&str>,
    in_reply_to: Option<&str>,
    timestamp: i64,
    subject: &str,
) -> String {
    // Root is the first entry in References, falling back to In-Reply-To, then Message-ID
    let root = references
        .and_then(|r| r.split_whitespace().next())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            in_reply_to
                .and_then(|s| s.split_whitespace().next())
                .filter(|s| !s.is_empty())
        })
        .or(message_id)
        .unwrap_or("");

    let input = if root.is_empty() {
        format!("{timestamp}{subject}")
    } else {
        root.to_string()
    };

    let hash = Sha256::digest(input.as_bytes());
    hex::encode(hash)[..16].to_string()
}

// ── Address parsing ───────────────────────────────────────────────────────────

/// Parse "Display Name <email@host>" or "email@host" → (name, email).
fn parse_from_header(raw: &str) -> (String, String) {
    crate::sync::header_capture::split_from_header(raw)
}

/// Parse an address-list header → the bare addresses (groups flattened).
/// `mailparse::addrparse` respects quoted display names such as
/// `"Doe, Jane" <jane@…>`; the plain comma split below is only the fallback
/// for headers it rejects.
fn parse_address_list(raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    if let Ok(list) = mailparse::addrparse(raw) {
        return list
            .iter()
            .flat_map(|addr| match addr {
                mailparse::MailAddr::Single(info) => vec![info.addr.clone()],
                mailparse::MailAddr::Group(group) => group.addrs.iter().map(|info| info.addr.clone()).collect(),
            })
            .filter(|addr| !addr.is_empty())
            .collect();
    }
    raw.split(',')
        .map(|s| {
            let s = s.trim();
            if let Some(lt) = s.rfind('<') {
                s[lt + 1..].trim_end_matches('>').trim().to_string()
            } else {
                s.to_string()
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

// ── Body extraction ───────────────────────────────────────────────────────────

fn extract_body(msg: &mailparse::ParsedMail) -> (String, String) {
    // A proper (unnamed, inline) body part always wins; only when none exists
    // does a named text part count, since some mailers put a filename on the
    // only body they send.
    let (html, plain) = match collect_body_parts(msg, false) {
        (None, None) => collect_body_parts(msg, true),
        found => found,
    };

    let body = if let Some(h) = html {
        h
    } else if let Some(t) = plain.as_ref() {
        let escaped = t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        format!("<pre style=\"white-space:pre-wrap\">{}</pre>", escaped)
    } else {
        String::new()
    };

    let stripped;
    let snippet_src: &str = if let Some(ref p) = plain {
        p.as_str()
    } else {
        // Text only: no style sheet, entities decoded.
        stripped = crate::util::html::strip_html_for_fts(&body);
        &stripped
    };
    let snippet: String = snippet_src.chars().take(200).collect();
    (body, snippet)
}

fn collect_body_parts(msg: &mailparse::ParsedMail, allow_named: bool) -> (Option<String>, Option<String>) {
    let ct = &msg.ctype;
    let mime = ct.mimetype.as_str();

    // An attached file (`.html`, `.txt`) is not the body even when it is the
    // first text part; neither is a forwarded `message/rfc822`.
    if mime == "message/rfc822" || is_attached_file(msg, allow_named) {
        return (None, None);
    }

    if mime == "text/html" {
        let body = msg.get_body().unwrap_or_default();
        return (Some(body), None);
    }
    if mime == "text/plain" {
        let body = msg.get_body().unwrap_or_default();
        return (None, Some(body));
    }

    let mut html: Option<String> = None;
    let mut plain: Option<String> = None;

    for sub in &msg.subparts {
        let (sh, sp) = collect_body_parts(sub, allow_named);
        if html.is_none() {
            html = sh;
        }
        if plain.is_none() {
            plain = sp;
        }
    }

    (html, plain)
}

/// Rewrite `cid:` references in `html` to data URIs built from the parts
/// carrying the matching `Content-ID`, so inline images render (the same
/// approach as the Gmail and Outlook adapters).
fn inline_cid_images(msg: &mailparse::ParsedMail, mut html: String) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};

    let content_id = msg
        .headers
        .get_first_value("Content-ID")
        .map(|v| crate::util::html::trim_content_id(&v).to_string())
        .filter(|v| !v.is_empty());
    if let Some(cid) = content_id {
        match msg.get_body_raw() {
            Ok(bytes) => {
                let data_uri = crate::util::html::image_data_uri(&msg.ctype.mimetype, &STANDARD.encode(bytes));
                html = crate::util::html::replace_cid_reference(&html, &cid, &data_uri);
            }
            Err(e) => crate::services::logger::log("debug", "sync", format!("IMAP inline image {cid} unreadable: {e}")),
        }
    }
    for sub in &msg.subparts {
        html = inline_cid_images(sub, html);
    }
    html
}

/// A part the sender attached as a file: disposed as `attachment`, or named.
/// `allow_named` (the fallback pass) only excludes explicit attachments.
fn is_attached_file(part: &mailparse::ParsedMail, allow_named: bool) -> bool {
    let disposition = part.get_content_disposition();
    let named = disposition.params.contains_key("filename") || part.ctype.params.contains_key("name");
    disposition.disposition == mailparse::DispositionType::Attachment || (named && !allow_named)
}

// ── Attachment extraction ─────────────────────────────────────────────────────

fn extract_attachments(msg: &mailparse::ParsedMail) -> Vec<AttachmentInfo> {
    let mut out = Vec::new();
    collect_attachments(msg, &mut out);
    out
}

fn collect_attachments(part: &mailparse::ParsedMail, out: &mut Vec<AttachmentInfo>) {
    use base64::{engine::general_purpose::STANDARD, Engine};

    let ct = &part.ctype;
    let mime = ct.mimetype.as_str();
    // mailparse's parser keeps the filename's case, honours quoted `;` and
    // decodes RFC 2231 (`filename*=UTF-8''…`) — a hand-rolled split on a
    // lowercased header did none of that.
    let disposition = part.get_content_disposition();

    // Extract filename: Content-Disposition filename= takes precedence, then Content-Type name=.
    let filename = disposition
        .params
        .get("filename")
        .or_else(|| ct.params.get("name"))
        .filter(|name| !name.trim().is_empty())
        .cloned();

    // A MIME part counts as an attachment when:
    // 1. Content-Disposition explicitly says "attachment" (RFC 2183).
    // 2. Content-Disposition says "inline" but with a filename — inline named
    //    parts (e.g. embedded images from Apple Mail / Outlook Sent copies).
    // 3. No Content-Disposition at all but the Content-Type carries a "name"
    //    parameter and the type is not text/plain, text/html, or multipart/*
    //    (common in older mail clients and IMAP Sent-folder copies).
    let is_attachment = disposition.disposition == mailparse::DispositionType::Attachment
        || (filename.is_some()
            && !mime.starts_with("text/plain")
            && !mime.starts_with("text/html")
            && !mime.starts_with("multipart/"));

    if is_attachment {
        // `(email_id, filename)` is unique, so unnamed parts are numbered by
        // their position among this message's attachments instead of all
        // collapsing onto one "attachment" row.
        let filename = filename.unwrap_or_else(|| {
            format!(
                "attachment-{}.{}",
                out.len() + 1,
                crate::sync::gmail::mime_to_extension(mime)
            )
        });
        if let Ok(data) = part.get_body_raw() {
            out.push(AttachmentInfo {
                // Use "INLINE::<filename>" so fetch_email_attachment_bytes can look up
                // the stored inline_data without a round-trip to the IMAP server.
                attachment_id: format!("INLINE::{filename}"),
                filename,
                mime_type: ct.mimetype.clone(),
                size: data.len() as i64,
                inline_data: Some(STANDARD.encode(&data)),
            });
        }
    }

    for sub in &part.subparts {
        collect_attachments(sub, out);
    }
}

// ── Drafts ────────────────────────────────────────────────────────────────────

/// A draft read from the Drafts folder, as the pull pass stores it. One that
/// panics on parse is an error for that draft only.
fn parse_draft(
    provider_draft_id: &str,
    change_token: &str,
    fetched: &imap_search::FetchedMessage,
) -> Result<ProviderDraft> {
    crate::util::panic_guard::call_isolated(&format!("Reading IMAP draft {change_token}"), || {
        parse_draft_unguarded(provider_draft_id, change_token, fetched)
    })
}

/// Unlike a received message, a draft keeps its own parts: the plain text as
/// written and, when it has one, the HTML (inline images resolved the same
/// way). `Bcc` is read, a missing subject stays empty, and the attachments
/// carry their bytes, since IMAP has no separate attachment download.
fn parse_draft_unguarded(
    provider_draft_id: &str,
    change_token: &str,
    fetched: &imap_search::FetchedMessage,
) -> Result<ProviderDraft> {
    let parsed =
        parse_mail(&fetched.raw).map_err(|e| AppError::SyncError(format!("Failed to parse IMAP draft: {e}")))?;
    let hdrs = &parsed.headers;
    let addresses = |name: &str| parse_address_list(&hdrs.get_first_value(name).unwrap_or_default());

    let (html, plain) = match collect_body_parts(&parsed, false) {
        (None, None) => collect_body_parts(&parsed, true),
        found => found,
    };
    let body_html = html.map(|h| {
        if crate::util::html::has_cid_url(&h) {
            inline_cid_images(&parsed, h)
        } else {
            h
        }
    });
    let body = match (plain, body_html.as_deref()) {
        (Some(text), _) => text.replace("\r\n", "\n"),
        (None, Some(h)) => crate::util::html::strip_html_for_fts(h),
        (None, None) => String::new(),
    };

    let in_reply_to = hdrs
        .get_first_value("In-Reply-To")
        .and_then(|value| value.split_whitespace().next().map(str::to_string))
        .or_else(|| crate::sync::mime_builder::answered_message_id(hdrs.get_first_value("References").as_deref()));

    let attachments = extract_attachments(&parsed)
        .into_iter()
        .map(|att| ProviderDraftAttachment {
            message_id: provider_draft_id.to_string(),
            attachment_id: String::new(),
            filename: att.filename,
            mime_type: att.mime_type,
            inline_data: att.inline_data,
        })
        .collect();

    Ok(ProviderDraft {
        provider_draft_id: provider_draft_id.to_string(),
        to_addresses: addresses("To"),
        cc_addresses: addresses("Cc"),
        bcc_addresses: addresses("Bcc"),
        subject: hdrs.get_first_value("Subject").unwrap_or_default(),
        body,
        body_html,
        // When the server took this version in: the last save.
        updated_at: fetched
            .internal_date
            .or_else(|| hdrs.get_first_value("Date").and_then(|d| mailparse::dateparse(&d).ok())),
        provider_message_id: Some(change_token.to_string()),
        in_reply_to,
        attachments,
    })
}

// ── EmailProvider implementation ──────────────────────────────────────────────

#[async_trait]
impl EmailProvider for ImapClient {
    async fn get_profile(&self) -> Result<(String, String)> {
        Ok((self.email.clone(), self.display_name.clone()))
    }

    async fn list_messages(
        &self,
        max_results: u32,
        page_token: Option<&str>,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
        _label_filter: Option<&str>,
    ) -> Result<(Vec<MessageRef>, Option<String>)> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        // Both bounds matter: the backfill pass asks for the window *older*
        // than everything stored, and dropping `before` there made the server
        // return the whole mailbox — whose newest-first cap then discarded
        // exactly the old mail we were after.
        let query = build_search_query(after_timestamp, before_timestamp);
        let cached = reusable_inbox_uids(
            self.inbox_search
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_ref(),
            &query,
            page_token,
        );
        // The Sent listing is bounded by the *account's* floor rather than by
        // this pass's window (see below). Resolved out here so the blocking
        // closure captures a plain query string.
        let sent_query = self.sent_search_query();
        let page_token_owned = page_token.map(str::to_string);
        let inbox_query = query.clone();
        let (inbox_uids, page, sent_uids): (Vec<u32>, InboxPage, Vec<u32>) =
            tokio::task::spawn_blocking(move || -> Result<(Vec<u32>, InboxPage, Vec<u32>)> {
                // A later page of a listing whose search is cached and that
                // does not carry Sent needs no round trip at all.
                if let Some(uids) = cached.clone() {
                    let page = plan_inbox_page(uids.clone(), page_token_owned.as_deref(), max_results);
                    if !page.with_sent {
                        return Ok((uids, page, Vec::new()));
                    }
                }

                let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                    AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
                })?;

                let inbox_uids: Vec<u32> = match cached {
                    Some(uids) => uids,
                    None => {
                        imap_search::select(&mut session, "INBOX")?;
                        imap_search::uid_search(&mut session, &inbox_query)?
                            .into_iter()
                            .collect()
                    }
                };
                let page = plan_inbox_page(inbox_uids.clone(), page_token_owned.as_deref(), max_results);

                // Fetch Sent folder UIDs bounded only by the account's sync range.
                //
                // Sent emails can predate every email in INBOX (e.g. the first message in a
                // thread was sent by the user). Using the same incremental/backfill timestamp
                // would miss those older emails, so this pass deliberately ignores the
                // caller's window and lets `emails_exist_batch` deduplicate — UID scanning is
                // a pure-index operation on the server and never re-downloads already-synced
                // messages. It does NOT ignore the account's own floor: an unbounded "ALL"
                // here downloaded every sent message ever, so an IMAP account set to
                // "last 7 days" kept pulling years of mail and the range looked ignored
                // (issue #50).
                let mut sent_uids: Vec<u32> = Vec::new();
                if page.with_sent && Self::select_folder_blocking(&mut session, &ImapFolder::Sent) {
                    match imap_search::uid_search(&mut session, &sent_query) {
                        Ok(uids) => sent_uids = uids,
                        // The Sent pass is best-effort — INBOX results still stand.
                        Err(e) => {
                            crate::services::logger::log("debug", "sync", format!("IMAP Sent SEARCH failed: {e}"))
                        }
                    }
                }

                slot.checkin(session);
                Ok((inbox_uids, page, sent_uids))
            })
            .await
            .map_err(task_failed)??;

        *self
            .inbox_search
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(InboxSearch {
            query,
            uids: inbox_uids,
        });

        // INBOX and Sent UIDs live in separate UID namespaces so sorting them together
        // is meaningless. Page through INBOX independently (newest first, resuming
        // below the cursor); the last page appends all Sent (no cap — already-synced
        // ones are dropped by emails_exist_batch).
        let InboxPage {
            uids: inbox_page,
            next_token,
            ..
        } = page;

        let refs = inbox_page
            .into_iter()
            .map(|uid| self.make_email_id(uid))
            .chain(sent_uids.into_iter().map(|uid| self.make_sent_email_id(uid)))
            .map(|id| MessageRef {
                id,
                thread_id: String::new(),
            })
            .collect();

        Ok((refs, next_token))
    }

    /// Fetch a whole chunk over **one** connection.
    ///
    /// The trait's default implementation calls [`Self::get_message`] per ID,
    /// and this client's `get_message` opens a TCP + TLS connection and logs in
    /// for every single message — so a twenty-message chunk paid twenty
    /// handshakes, serially, before any mail moved. It also hammered servers
    /// that throttle logins, which is what an `[UNAVAILABLE]` mid-sync is.
    ///
    /// Here: one connection, one SELECT and one FETCH per folder in the chunk.
    /// Failures stay scoped — a folder that cannot be selected, a UID the
    /// server drops, or an unparseable ID fails only its own slots, exactly as
    /// the per-message path did.
    async fn batch_get_messages(
        &self,
        message_ids: &[&str],
    ) -> Result<Vec<Result<(Email, EmailCategory, Vec<AttachmentInfo>)>>> {
        type Parsed = Result<(Email, Vec<AttachmentInfo>)>;

        let plan = self.plan_batch_fetch(message_ids);
        let mut slots: Vec<Option<Parsed>> = (0..message_ids.len()).map(|_| None).collect();
        for index in &plan.invalid {
            slots[*index] = Some(Err(AppError::SyncError(format!(
                "Invalid IMAP UID in {}",
                message_ids[*index]
            ))));
        }

        if !plan.groups.is_empty() {
            let creds = self.credentials.clone();
            let slot = Arc::clone(&self.session);
            let groups = plan.groups.clone();
            let fetched: Vec<(usize, Parsed)> = tokio::task::spawn_blocking(move || -> Vec<(usize, Parsed)> {
                let mut out: Vec<(usize, Parsed)> = Vec::new();

                // A connect failure retires the chunk, not the sync: the caller
                // records these as failed emails and retries them, which is
                // what the per-message path did before this batched one.
                let mut session = match Self::checkout_session(&slot, &creds) {
                    Ok(session) => session,
                    Err(e) => {
                        let message = format!("IMAP connect failed: {}", imap_search::describe_error(&e));
                        for (_, items) in &groups {
                            for (index, _) in items {
                                out.push((*index, Err(AppError::SyncError(message.clone()))));
                            }
                        }
                        return out;
                    }
                };

                for (folder, items) in &groups {
                    if !Self::select_folder_blocking(&mut session, folder) {
                        for (index, _) in items {
                            out.push((
                                *index,
                                Err(AppError::SyncError(format!(
                                    "IMAP {folder:?} folder not found on server"
                                ))),
                            ));
                        }
                        continue;
                    }

                    let uids: Vec<u32> = items.iter().map(|(_, uid)| *uid).collect();
                    let mut session_healthy = true;
                    match imap_search::uid_fetch_body_batch(&mut session, &uids) {
                        Ok(bodies) => {
                            for (index, uid) in items {
                                let parsed = match bodies.get(uid) {
                                    Some(fetched) => Self::parse_message(*uid, fetched),
                                    None => Err(AppError::NotFound(format!("IMAP UID {uid}: body not found"))),
                                };
                                out.push((*index, parsed));
                            }
                        }
                        Err(e) => {
                            session_healthy = false;
                            let message = e.to_string();
                            for (index, _) in items {
                                out.push((*index, Err(AppError::SyncError(message.clone()))));
                            }
                        }
                    }
                    if !session_healthy {
                        return out;
                    }
                }

                slot.checkin(session);
                out
            })
            .await
            .map_err(task_failed)?;

            for (index, parsed) in fetched {
                slots[index] = Some(parsed);
            }
        }

        // Same post-processing the single-message path applies: globally unique
        // stored ID, the folder the UID actually came from, and sent mail is
        // read by definition.
        let folder_by_index: std::collections::HashMap<usize, ImapFolder> = plan
            .groups
            .iter()
            .flat_map(|(folder, items)| items.iter().map(move |(index, _)| (*index, folder.clone())))
            .collect();

        Ok(slots
            .into_iter()
            .enumerate()
            .map(|(index, slot)| match slot {
                Some(Ok((mut email, attachments))) => {
                    email.id = message_ids[index].to_string();
                    if let Some(folder) = folder_by_index.get(&index) {
                        email.mailbox = folder.mailbox_value();
                        if *folder == ImapFolder::Sent {
                            email.is_read = true;
                        }
                    }
                    Ok((email, EmailCategory::Primary, attachments))
                }
                Some(Err(e)) => Err(e),
                None => Err(AppError::SyncError(format!(
                    "IMAP batch returned no result for {}",
                    message_ids[index]
                ))),
            })
            .collect())
    }

    async fn get_message(&self, message_id: &str) -> Result<(Email, EmailCategory, Vec<AttachmentInfo>)> {
        let (folder, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;

        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let folder_for_select = folder.clone();
        let (mut email, attachments) = tokio::task::spawn_blocking(move || -> Result<(Email, Vec<AttachmentInfo>)> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;

            if !Self::select_folder_blocking(&mut session, &folder_for_select) {
                return Err(AppError::SyncError(format!(
                    "IMAP {:?} folder not found on server",
                    folder_for_select
                )));
            }

            let fetched = imap_search::uid_fetch_body(&mut session, uid)?;

            slot.checkin(session);
            Self::parse_message(uid, &fetched)
        })
        .await
        .map_err(task_failed)??;

        // Use the full (prefixed) message_id so the stored ID is globally unique
        email.id = message_id.to_string();
        // `parse_message` defaults every message to mailbox='inbox'. Override
        // with the folder this UID was actually fetched from, otherwise a Sent
        // (or Spam/Trash/custom-folder) message ingested by the primary merged
        // pass would be stored as 'inbox' and show up in the Inbox view too.
        email.mailbox = folder.mailbox_value();
        // Sent emails are always read.
        if folder == ImapFolder::Sent {
            email.is_read = true;
        }

        Ok((email, EmailCategory::Primary, attachments))
    }

    async fn list_mailbox_messages(
        &self,
        mailbox: provider::ExtraMailbox,
        max_results: u32,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
    ) -> Result<Vec<MessageRef>> {
        let (folder, id_prefix) = match mailbox {
            provider::ExtraMailbox::Sent => (ImapFolder::Sent, SENT_ID_PREFIX),
            provider::ExtraMailbox::Spam => (ImapFolder::Spam, SPAM_ID_PREFIX),
            provider::ExtraMailbox::Trash => (ImapFolder::Trash, TRASH_ID_PREFIX),
        };

        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let uids: Vec<u32> = tokio::task::spawn_blocking(move || -> Result<Vec<u32>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;

            // Resolve + SELECT the role folder. Folder absence is not an
            // error — some providers simply don't expose Spam or Trash; we
            // return an empty list so the caller logs and moves on.
            if !Self::select_folder_checked(&mut session, &folder)? {
                slot.checkin(session);
                return Ok(Vec::new());
            }

            let query = build_search_query(after_timestamp, before_timestamp);

            let uids = imap_search::uid_search(&mut session, &query)?;

            slot.checkin(session);
            Ok(uids)
        })
        .await
        .map_err(task_failed)??;

        // Newest UIDs first (IMAP UIDs are monotonically increasing per folder),
        // then cap at max_results so the initial sync pulls the most recent
        // window rather than the oldest.
        let mut sorted = uids;
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        sorted.truncate(max_results as usize);

        let refs = sorted
            .into_iter()
            .map(|uid| MessageRef {
                id: self.make_prefixed_email_id(id_prefix, uid),
                thread_id: String::new(),
            })
            .collect();

        Ok(refs)
    }

    /// Search every stored folder for messages carrying attachments (see
    /// [`ATTACHMENT_SEARCH_QUERY`]). A folder that cannot be selected is
    /// skipped; a transient search error fails the listing so the next sync
    /// retries instead of marking backfill done on a partial answer. Once the
    /// same account's server rejects the query [`ATTACHMENT_SEARCH_SKIP_THRESHOLD`]
    /// times in a row (e.g. iCloud's `Unexpected exception`), the listing
    /// degrades to `Ok(None)` (`Unsupported`) for the rest of the session so
    /// subsequent syncs do not log repeated warnings.
    async fn list_message_ids_with_attachments(&self) -> Result<Option<Vec<String>>> {
        let account_key = (
            self.credentials.host.to_ascii_lowercase(),
            self.credentials.username.to_ascii_lowercase(),
        );
        let already_skipped = attachment_search_rejections()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&account_key)
            .copied()
            .unwrap_or(0)
            >= ATTACHMENT_SEARCH_SKIP_THRESHOLD;
        if already_skipped {
            return Ok(None);
        }
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let key_for_worker = account_key.clone();
        let hits = tokio::task::spawn_blocking(move || -> Result<Option<Vec<(ImapFolder, Vec<u32>)>>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let entries = Self::list_folders_blocking(&mut session)
                .map_err(|e| AppError::SyncError(format!("IMAP LIST failed: {}", imap_search::describe_error(&e))))?;
            let mut hits = Vec::new();
            for (folder, path) in attachment_search_folders(&folder_plan::plan_folders(&entries)) {
                if let Err(e) = imap_search::select(&mut session, &path) {
                    eprintln!("[imap] attachment search skipped folder {path}: {e}");
                    continue;
                }
                match imap_search::uid_search(&mut session, ATTACHMENT_SEARCH_QUERY) {
                    Ok(uids) => hits.push((folder, uids)),
                    Err(e) if is_attachment_search_rejected(&e) => {
                        let (count, should_skip) = {
                            let mut map = attachment_search_rejections()
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            record_attachment_search_rejection(&mut map, key_for_worker.clone())
                        };
                        slot.checkin(session);
                        if should_skip {
                            crate::services::logger::log(
                                "debug",
                                "sync",
                                format!(
                                    "IMAP server {} rejected attachment header SEARCH {count} times ({e}); skipping for this session",
                                    creds.host
                                ),
                            );
                            return Ok(None);
                        }
                        return Err(e);
                    }
                    Err(e) => return Err(e),
                }
            }
            attachment_search_rejections()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&key_for_worker);
            slot.checkin(session);
            Ok(Some(hits))
        })
        .await
        .map_err(task_failed)??;
        Ok(hits.map(|h| self.attachment_hit_ids(h)))
    }

    async fn list_folders(&self) -> Result<Vec<ListedFolder>> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        tokio::task::spawn_blocking(move || -> Result<Vec<ListedFolder>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let entries = Self::list_folders_blocking(&mut session)
                .map_err(|e| AppError::SyncError(format!("IMAP LIST failed: {}", imap_search::describe_error(&e))))?;
            slot.checkin(session);
            Ok(entries)
        })
        .await
        .map_err(task_failed)?
    }

    async fn list_folder_messages(
        &self,
        server_path: &str,
        max_results: u32,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
    ) -> Result<Vec<MessageRef>> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let path = server_path.to_string();
        let uids: Vec<u32> = tokio::task::spawn_blocking(move || -> Result<Vec<u32>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;

            // A folder deleted server-side between LIST and this SELECT is not
            // an error — return empty so the caller logs and moves on.
            if !imap_search::select_if_exists(&mut session, &path)? {
                slot.checkin(session);
                return Ok(Vec::new());
            }

            let query = build_search_query(after_timestamp, before_timestamp);

            let uids = imap_search::uid_search(&mut session, &query)?;

            slot.checkin(session);
            Ok(uids)
        })
        .await
        .map_err(task_failed)??;

        let mut sorted = uids;
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        sorted.truncate(max_results as usize);

        Ok(sorted
            .into_iter()
            .map(|uid| MessageRef {
                id: self.make_folder_email_id(server_path, uid),
                thread_id: String::new(),
            })
            .collect())
    }

    async fn send_reply(
        &self,
        from_email: &str,
        from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        target: &crate::sync::provider::ReplyTarget<'_>,
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        let message = crate::sync::mime_builder::build_lettre_message(&crate::sync::mime_builder::SendMimeParams {
            from_email,
            from_name,
            to_emails,
            cc_emails,
            bcc_emails,
            keep_bcc: false,
            subject,
            in_reply_to: target.message_id.filter(|s| !s.trim().is_empty()),
            references: target.references.filter(|s| !s.trim().is_empty()),
            body,
            attachments,
        })?;
        // The appended Sent copy carries this same Message-ID, so the sync
        // reconciler can exact-match it against the optimistic local row.
        let message_id_header = crate::sync::mime_builder::extract_message_id(&message);
        let raw = message.formatted();
        self.smtp_send(message).await?;
        self.save_sent_copy(raw).await;
        Ok(crate::sync::provider::SentMessageMeta {
            message_id_header,
            ..Default::default()
        })
    }

    async fn send_new_email(
        &self,
        from_email: &str,
        from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        let message = crate::sync::mime_builder::build_lettre_message(&crate::sync::mime_builder::SendMimeParams {
            from_email,
            from_name,
            to_emails,
            cc_emails,
            bcc_emails,
            keep_bcc: false,
            subject,
            in_reply_to: None,
            references: None,
            body,
            attachments,
        })?;
        let message_id_header = crate::sync::mime_builder::extract_message_id(&message);
        let raw = message.formatted();
        self.smtp_send(message).await?;
        self.save_sent_copy(raw).await;
        Ok(crate::sync::provider::SentMessageMeta {
            message_id_header,
            ..Default::default()
        })
    }

    async fn fetch_attachment_bytes(&self, _message_id: &str, _attachment_id: &str) -> Result<Vec<u8>> {
        Err(AppError::SyncError(
            "IMAP attachment re-fetch not supported; data is inline in the message".to_string(),
        ))
    }

    /// Read the Drafts folder other mail clients save into, on the pass's
    /// shared session. Only the listing is overridden: this app never writes
    /// to an IMAP Drafts folder (`provider_supports_drafts` is false for IMAP).
    async fn list_drafts(
        &self,
        known_change_tokens: &std::collections::HashMap<String, String>,
    ) -> Result<ProviderDraftPull> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let known = known_change_tokens.clone();
        tokio::task::spawn_blocking(move || -> Result<ProviderDraftPull> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let pull = Self::list_drafts_on_session(&mut session, &known)?;
            slot.checkin(session);
            Ok(pull)
        })
        .await
        .map_err(task_failed)?
    }

    async fn create_folder(&self, server_path: &str) -> Result<()> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let path = server_path.to_string();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = session.create(&path).map_err(|e| {
                AppError::SyncError(format!(
                    "IMAP CREATE '{path}' failed: {}",
                    imap_search::describe_error(&e)
                ))
            });
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)?
    }

    async fn rename_folder(&self, old_server_path: &str, new_server_path: &str) -> Result<()> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let old_path = old_server_path.to_string();
        let new_path = new_server_path.to_string();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = session.rename(&old_path, &new_path).map_err(|e| {
                AppError::SyncError(format!(
                    "IMAP RENAME '{old_path}' -> '{new_path}' failed: {}",
                    imap_search::describe_error(&e)
                ))
            });
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)?
    }

    async fn delete_folder(&self, server_path: &str) -> Result<()> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let path = server_path.to_string();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = session.delete(&path).map_err(|e| {
                AppError::SyncError(format!(
                    "IMAP DELETE '{path}' failed: {}",
                    imap_search::describe_error(&e)
                ))
            });
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)?
    }

    /// `UID STORE ±FLAGS.SILENT (\Seen)` in the folder the message's id names.
    async fn set_read_state(&self, message_id: &str, read: bool) -> Result<()> {
        let (folder, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = if Self::select_folder_blocking(&mut session, &folder) {
                imap_search::uid_store_seen(&mut session, uid, read)
            } else {
                Err(AppError::SyncError(format!(
                    "IMAP {folder:?} folder not found on server"
                )))
            };
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)?
    }

    /// `UID STORE ±FLAGS.SILENT (\Flagged)` in the folder the message's id names.
    async fn set_starred(&self, message_id: &str, starred: bool) -> Result<()> {
        let (folder, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = if Self::select_folder_blocking(&mut session, &folder) {
                imap_search::uid_store_flagged(&mut session, uid, starred)
            } else {
                Err(AppError::SyncError(format!(
                    "IMAP {folder:?} folder not found on server"
                )))
            };
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)?
    }

    /// Move the message to the account's archive folder (`\Archive`, else
    /// one named like an archive — [`folder_plan::resolve_archive_folder`]).
    /// No such folder is [`AppError::NoArchiveFolder`]: archiving only
    /// locally would diverge from the server with nothing to retry it. Like
    /// Trash, the UID is checked against the Message-ID first.
    async fn archive_message(
        &self,
        message_id: &str,
        message_id_header: Option<&str>,
    ) -> Result<provider::MessageLocation> {
        let (source, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;
        let expected_id = expected_message_id(message_id_header);
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let (archive_path, new_uid) = tokio::task::spawn_blocking(move || -> Result<(String, Option<u32>)> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = Self::archive_uid_blocking(&mut session, &source, uid, expected_id.as_deref());
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)??;
        Ok(provider::MessageLocation {
            id: new_uid.map_or_else(
                || message_id.to_string(),
                |u| self.make_folder_email_id(&archive_path, u),
            ),
            mailbox: format!("folder:{archive_path}"),
        })
    }

    /// Move the message to the account's Junk folder
    /// ([`WellKnownFolder::Spam`]); none is [`AppError::NoSpamFolder`]. The
    /// row is re-keyed to the `SPAM::` id the Spam sync pass gives it, so the
    /// next pass recognises it instead of storing a second copy.
    async fn move_to_spam(
        &self,
        message_id: &str,
        message_id_header: Option<&str>,
    ) -> Result<provider::MessageLocation> {
        let (source, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;
        let expected_id = expected_message_id(message_id_header);
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let new_uid = tokio::task::spawn_blocking(move || -> Result<Option<u32>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = Self::spam_uid_blocking(&mut session, &source, uid, expected_id.as_deref());
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)??;
        Ok(provider::MessageLocation {
            id: new_uid.map_or_else(|| message_id.to_string(), |u| self.located_id(&ImapFolder::Spam, u)),
            mailbox: ImapFolder::Spam.mailbox_value(),
        })
    }

    /// Move the message to the account's Trash folder — never `\Deleted` +
    /// `EXPUNGE` in place, which would destroy it. A message already in Trash
    /// stays there.
    ///
    /// A UID is only meaningful until the server rebuilds the mailbox, after
    /// which it can name a different message. When the Message-ID is known the
    /// UID is checked against it first, so a stale id can never trash the
    /// wrong message.
    ///
    /// The moved message gets a new UID in Trash. It is found again by
    /// Message-ID and answered under the `TRASH::` id the Trash sync pass
    /// gives it, so that pass recognises it instead of storing a second copy.
    async fn trash_message(
        &self,
        message_id: &str,
        message_id_header: Option<&str>,
    ) -> Result<Option<provider::MessageLocation>> {
        let (source, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;
        if source == ImapFolder::Trash {
            return Ok(None);
        }
        let expected_id = expected_message_id(message_id_header);
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let new_uid = tokio::task::spawn_blocking(move || -> Result<Option<u32>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = Self::trash_uid_blocking(&mut session, &source, uid, expected_id.as_deref());
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)??;
        Ok(new_uid.map(|u| provider::MessageLocation {
            id: self.located_id(&ImapFolder::Trash, u),
            mailbox: ImapFolder::Trash.mailbox_value(),
        }))
    }

    /// `\Deleted` + `UID EXPUNGE` in the folder's own mailbox, on one
    /// connection (see [`Self::delete_forever_on_session`]). An id whose UID
    /// lives in another folder is refused without being sent.
    async fn delete_forever(
        &self,
        folder: provider::DeleteForeverFolder,
        messages: &[provider::DeleteForeverTarget],
    ) -> Result<Vec<Result<()>>> {
        let expected = match folder {
            provider::DeleteForeverFolder::Trash => ImapFolder::Trash,
            provider::DeleteForeverFolder::Spam => ImapFolder::Spam,
        };
        let mut results: Vec<Option<Result<()>>> = Vec::with_capacity(messages.len());
        let mut slots = Vec::new();
        let mut targets = Vec::new();
        for (index, message) in messages.iter().enumerate() {
            let (source, uid_str) = self.parse_message_ref(&message.id);
            match uid_str.parse::<u32>() {
                Ok(uid) if source == expected => {
                    slots.push(index);
                    targets.push((uid, message.message_id_header.clone()));
                    results.push(None);
                }
                _ => results.push(Some(Err(AppError::InvalidInput(format!(
                    "The message is not in {expected:?} on the server; sync the account and try again"
                ))))),
            }
        }
        if !targets.is_empty() {
            let creds = self.credentials.clone();
            let slot = Arc::clone(&self.session);
            let answers = tokio::task::spawn_blocking(move || -> Result<Vec<Result<()>>> {
                let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                    AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
                })?;
                let result = Self::delete_forever_on_session(&mut session, &expected, &targets);
                if result.is_ok() {
                    slot.checkin(session);
                }
                result
            })
            .await
            .map_err(task_failed)??;
            for (index, answer) in slots.into_iter().zip(answers) {
                results[index] = Some(answer);
            }
        }
        Ok(results
            .into_iter()
            .map(|r| r.unwrap_or_else(|| Err(AppError::SyncError("The mail server did not answer".to_string()))))
            .collect())
    }

    /// One connection: `LIST`, then an `EXAMINE` per stored mailbox. A failed
    /// `LIST` still checks the inbox; a mailbox that will not open is skipped.
    async fn folder_uid_validities(&self) -> Result<Vec<provider::FolderUidValidity>> {
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let found = tokio::task::spawn_blocking(move || -> Result<Vec<(ImapFolder, u32)>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let entries = Self::list_folders_blocking(&mut session).unwrap_or_else(|e| {
                crate::services::logger::log(
                    "debug",
                    "sync",
                    format!(
                        "IMAP LIST failed, checking UIDVALIDITY of the inbox only: {}",
                        imap_search::describe_error(&e)
                    ),
                );
                Vec::new()
            });
            let mut found = Vec::new();
            // The same set the sync stores mail from, so every stored id is covered.
            for (folder, path) in attachment_search_folders(&folder_plan::plan_folders(&entries))
                .into_iter()
                .take(MAX_VALIDITY_FOLDERS)
            {
                match imap_search::examine_uid_validity(&mut session, &path) {
                    Ok(Some(uid_validity)) => found.push((folder, uid_validity)),
                    Ok(None) => {}
                    Err(e) => crate::services::logger::log(
                        "debug",
                        "sync",
                        format!("IMAP UIDVALIDITY check skipped {folder:?}: {e}"),
                    ),
                }
            }
            slot.checkin(session);
            Ok(found)
        })
        .await
        .map_err(task_failed)??;

        Ok(found
            .into_iter()
            .map(|(folder, uid_validity)| provider::FolderUidValidity {
                mailbox: folder.mailbox_value(),
                id_prefix: self.id_prefix(&folder),
                uid_validity,
            })
            .collect())
    }

    async fn list_mailbox_identities(&self, mailbox: &str) -> Result<Vec<provider::MessageIdentity>> {
        let folder = ImapFolder::from_mailbox_value(mailbox);
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let folder_for_select = folder.clone();
        let fetched = tokio::task::spawn_blocking(move || -> Result<Vec<imap_search::FetchedIdentity>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;
            let result = if Self::select_folder_blocking(&mut session, &folder_for_select) {
                imap_search::uid_fetch_identities(&mut session)
            } else {
                Err(AppError::SyncError(format!(
                    "IMAP {folder_for_select:?} folder not found on server"
                )))
            };
            if result.is_ok() {
                slot.checkin(session);
            }
            result
        })
        .await
        .map_err(task_failed)??;

        Ok(fetched
            .into_iter()
            .map(|identity| provider::MessageIdentity {
                id: self.located_id(&folder, identity.uid),
                message_id: identity.message_id,
                timestamp: identity.internal_date,
            })
            .collect())
    }

    /// One connection; per folder, one `SELECT` and one `UID FETCH (UID FLAGS)`
    /// over the stored UIDs. A UID the folder no longer returns is `Missing`.
    /// A folder that cannot be selected, or whose fetch the server refuses,
    /// contributes nothing: its rows are not known to be gone.
    async fn fetch_message_states(
        &self,
        message_ids: &[String],
    ) -> Result<Option<std::collections::HashMap<String, provider::RemoteMessageState>>> {
        let ids: Vec<&str> = message_ids.iter().map(String::as_str).collect();
        let groups = self.plan_batch_fetch(&ids).groups;
        if groups.is_empty() {
            return Ok(Some(std::collections::HashMap::new()));
        }

        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let checked: Vec<(usize, Option<imap_search::MessageFlags>)> =
            tokio::task::spawn_blocking(move || -> Result<Vec<(usize, Option<imap_search::MessageFlags>)>> {
                let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                    AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
                })?;
                let mut checked = Vec::new();
                for (folder, items) in &groups {
                    if !Self::select_folder_blocking(&mut session, folder) {
                        continue;
                    }
                    let uids: Vec<u32> = items.iter().map(|(_, uid)| *uid).collect();
                    match imap_search::uid_fetch_flags(&mut session, &uids) {
                        Ok(seen_by_uid) => {
                            checked.extend(items.iter().map(|(index, uid)| (*index, seen_by_uid.get(uid).copied())));
                        }
                        Err(e) => crate::services::logger::log(
                            "debug",
                            "sync",
                            format!("IMAP flags refresh skipped {folder:?}: {e}"),
                        ),
                    }
                }
                slot.checkin(session);
                Ok(checked)
            })
            .await
            .map_err(task_failed)??;

        Ok(Some(
            checked
                .into_iter()
                .map(|(index, flags)| {
                    let state = match flags {
                        Some(flags) => provider::RemoteMessageState::Present {
                            is_read: flags.seen,
                            is_starred: Some(flags.flagged),
                        },
                        None => provider::RemoteMessageState::Missing,
                    };
                    (message_ids[index].clone(), state)
                })
                .collect(),
        ))
    }

    /// Find a message the app already stores: still at its own UID, or — after
    /// the user moved it in another client — under a new UID in INBOX or Trash,
    /// which only its Message-ID header can find. One connection either way.
    async fn locate_message(
        &self,
        message_id: &str,
        message_id_header: Option<&str>,
    ) -> Result<Option<provider::MessageLocation>> {
        let (source, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;
        let header = message_id_header.map(str::to_string);
        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let source = source.clone();

        let found: Option<(ImapFolder, u32)> =
            tokio::task::spawn_blocking(move || -> Result<Option<(ImapFolder, u32)>> {
                let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                    AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
                })?;
                let found = Self::locate_on_session(&mut session, &source, uid, header.as_deref())?;
                slot.checkin(session);
                Ok(found)
            })
            .await
            .map_err(task_failed)??;

        Ok(found.map(|(folder, uid)| provider::MessageLocation {
            id: self.located_id(&folder, uid),
            mailbox: folder.mailbox_value(),
        }))
    }

    async fn move_message(
        &self,
        message_id: &str,
        message_id_header: Option<&str>,
        target: &provider::MoveTarget,
    ) -> Result<Option<MessageRef>> {
        let (source, uid_str) = self.parse_message_ref(message_id);
        let uid: u32 = uid_str
            .parse()
            .map_err(|_| AppError::SyncError(format!("Invalid IMAP UID: {uid_str}")))?;
        let target_name = match target {
            provider::MoveTarget::Inbox => "INBOX".to_string(),
            provider::MoveTarget::Folder(path) => path.clone(),
        };

        let creds = self.credentials.clone();
        let slot = Arc::clone(&self.session);
        let expected_id = expected_message_id(message_id_header);
        let target_for_select = target_name.clone();
        let new_uid: Option<u32> = tokio::task::spawn_blocking(move || -> Result<Option<u32>> {
            let mut session = Self::checkout_session(&slot, &creds).map_err(|e| {
                AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e)))
            })?;

            if !Self::select_folder_blocking(&mut session, &source) {
                slot.checkin(session);
                return Err(AppError::SyncError(format!(
                    "IMAP source folder {source:?} not found on server"
                )));
            }

            // Verify the UID still belongs to the expected Message-ID before
            // moving it, matching `trash_uid_blocking` / `archive_uid_blocking`
            // so a stale UID after a UIDVALIDITY change can never move another
            // message.
            if let Some(message_id) = expected_id.as_deref() {
                Self::check_uid_holds(&mut session, uid, message_id)?;
            }

            // The message's UID in the target folder lets the caller re-ingest
            // it under its new id without a full folder resync.
            let new_uid = Self::move_and_find_uid(&mut session, uid, &target_for_select, expected_id.as_deref())?;
            slot.checkin(session);
            Ok(new_uid)
        })
        .await
        .map_err(task_failed)??;

        Ok(new_uid.map(|u| MessageRef {
            id: match target {
                provider::MoveTarget::Inbox => self.make_email_id(u),
                provider::MoveTarget::Folder(path) => self.make_folder_email_id(path, u),
            },
            thread_id: String::new(),
        }))
    }
}

impl ImapClient {
    /// Run an IMAP IDLE loop synchronously (call from `tokio::task::spawn_blocking`).
    ///
    /// Sends `true` on the channel when the server reports new mail, `false` on a
    /// keepalive timeout (the loop re-enters IDLE without disconnecting).
    /// Returns — closing the channel — when the connection fails or the receiver drops.
    /// Run an IMAP IDLE loop synchronously (call from `tokio::task::spawn_blocking`).
    ///
    /// Sends `true` on the channel when the server reports mailbox changes (new mail),
    /// `false` on a keepalive timeout (re-enters IDLE without syncing).
    /// Closes the channel when the connection fails or the receiver is dropped.
    pub fn run_imap_idle_blocking(
        creds: ImapCredentials,
        tx: tokio::sync::mpsc::Sender<bool>,
        stop_flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) {
        use imap::extensions::idle::WaitOutcome;
        use std::sync::atomic::Ordering;

        // Short timeout so the loop checks `stop_flag` frequently.
        // The IMAP spec allows up to 29 minutes; 30 s is well within that.
        const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

        // Wrapped so the read timeout imap clears after each wait is restored
        // (see [`IdleStream`]).
        let mut session = match Self::open_tls_stream(&creds).and_then(|stream| {
            imap::Client::new(IdleStream::new(stream))
                .login(&creds.username, &creds.password)
                .map_err(|(e, _)| e)
        }) {
            Ok(s) => s,
            Err(e) => return Self::log_idle_stop(&creds, "connect", &imap_search::describe_error(&e)),
        };

        if let Err(e) = imap_search::select(&mut session, "INBOX") {
            Self::log_idle_stop(&creds, "SELECT INBOX", &e);
            let _ = session.logout();
            return;
        }

        loop {
            if stop_flag.load(Ordering::Relaxed) {
                let _ = session.logout();
                return;
            }

            let handle = match session.idle() {
                Ok(h) => h,
                // Connection broken; the outer watcher reconnects.
                Err(e) => return Self::log_idle_stop(&creds, "IDLE", &imap_search::describe_error(&e)),
            };

            // wait_with_timeout sends IDLE, blocks until mailbox change or timeout.
            let new_mail = match handle.wait_with_timeout(IDLE_TIMEOUT) {
                Ok(WaitOutcome::MailboxChanged) => true,
                Ok(WaitOutcome::TimedOut) => false, // keepalive — re-enter IDLE
                Err(e) => return Self::log_idle_stop(&creds, "IDLE wait", &imap_search::describe_error(&e)),
            };

            if tx.blocking_send(new_mail).is_err() {
                return; // receiver dropped (scheduler stopped)
            }
        }
    }

    /// Record why the IDLE loop is giving up. The scheduler reconnects, but
    /// without this line a dead push channel left no trace. Names the account
    /// by login and host — never the password.
    fn log_idle_stop(creds: &ImapCredentials, stage: &str, error: &dyn std::fmt::Display) {
        crate::services::logger::log(
            "warn",
            "sync",
            format!(
                "IMAP IDLE for {} on {} stopped at {stage}: {error}",
                creds.username, creds.host
            ),
        );
    }

    async fn smtp_send(&self, email: lettre::Message) -> Result<()> {
        use lettre::AsyncTransport;

        let mailer = smtp_transport(&self.credentials)?;
        mailer
            .send(email)
            .await
            .map_err(|e| AppError::SyncError(format!("SMTP send failed: {e}")))?;
        Ok(())
    }

    /// Save a copy of a just-sent message into the account's Sent folder.
    ///
    /// SMTP submission only delivers to recipients — it does NOT file a copy in
    /// the sender's Sent folder. Provider HTTP APIs (Gmail, Graph) do this
    /// server-side, but a plain IMAP/SMTP account (Amazon WorkMail included)
    /// must IMAP `APPEND` the copy itself, otherwise the message never appears
    /// in the Sent view.
    ///
    /// Best-effort: the message has already been delivered by the time this
    /// runs, so an APPEND failure must not fail the send. It is logged to the
    /// output panel so the user knows the Sent copy is missing.
    async fn save_sent_copy(&self, raw: Vec<u8>) {
        let creds = self.credentials.clone();
        let outcome = tokio::task::spawn_blocking(move || Self::append_to_sent_blocking(&creds, &raw))
            .await
            .unwrap_or_else(|e| Err(task_failed(e)));

        if let Err(e) = outcome {
            crate::services::logger::log(
                "error",
                "sync",
                format!(
                    "[{}] Email was sent, but saving a copy to the Sent folder failed: {e}",
                    self.email
                ),
            );
        }
    }

    /// Synchronous IMAP `APPEND` of `raw` RFC 5322 bytes into the Sent folder.
    /// Intended to run inside `spawn_blocking`. Marks the appended message
    /// `\Seen` so the user's own outgoing mail does not show as unread.
    fn append_to_sent_blocking(creds: &ImapCredentials, raw: &[u8]) -> Result<()> {
        use imap::types::Flag;

        let mut session = Self::connect_sync(creds)
            .map_err(|e| AppError::SyncError(format!("IMAP connect failed: {}", imap_search::describe_error(&e))))?;

        let folder = match Self::list_entries_blocking(&mut session) {
            Ok(entries) => select_sent_folder(&entries),
            // If LIST fails, fall back to the conventional default rather than
            // giving up — many servers expose "Sent" even when LIST is flaky.
            Err(_) => "Sent".to_string(),
        };

        let append_result = session.append_with_flags(&folder, raw, &[Flag::Seen]);
        let _ = session.logout();
        append_result.map_err(|e| {
            AppError::SyncError(format!(
                "IMAP APPEND to '{folder}' failed: {}",
                imap_search::describe_error(&e)
            ))
        })
    }
}

/// Whether a plain `EXPUNGE` may remove the original of `uid` after a COPY.
/// Pure. It removes every message flagged `\Deleted` in the folder, flagged by
/// any client, so only when none but `uid` is.
fn plain_expunge_is_safe(ours: &[u32], flagged_deleted: &[u32]) -> bool {
    flagged_deleted.iter().all(|flagged| ours.contains(flagged))
}

/// What "Delete forever" may do with one UID of the selected folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForeverVerdict {
    Delete(u32),
    /// The folder no longer holds the UID.
    Missing,
    /// The UID now names another message (the server rebuilt the folder).
    Changed,
}

/// Pure: check each `(UID, stored Message-ID)` against what the folder holds.
/// Without a stored Message-ID the UID is all there is to go by, as for a
/// move to Trash.
fn forever_verdicts(targets: &[(u32, Option<String>)], found: &[imap_search::FetchedIdentity]) -> Vec<ForeverVerdict> {
    targets
        .iter()
        .map(|(uid, expected)| match found.iter().find(|f| f.uid == *uid) {
            None => ForeverVerdict::Missing,
            Some(held) => match expected {
                Some(expected) if held.message_id.as_deref() != Some(expected.as_str()) => ForeverVerdict::Changed,
                _ => ForeverVerdict::Delete(*uid),
            },
        })
        .collect()
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

/// The stored Message-ID a move checks its UID against, trimmed the way the
/// sync stores it, or `None` when there is none: the move then goes by UID
/// alone. Pure.
fn expected_message_id(message_id_header: Option<&str>) -> Option<String> {
    message_id_header
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_mode_is_implicit_only_on_imaps_port() {
        assert_eq!(ImapTlsMode::for_port(993), ImapTlsMode::Implicit);
        // Plain IMAP port and Proton Mail Bridge's default greet in clear text.
        assert_eq!(ImapTlsMode::for_port(143), ImapTlsMode::StartTls);
        assert_eq!(ImapTlsMode::for_port(1143), ImapTlsMode::StartTls);
    }

    // ── SMTP transport (issue #351) ─────────────────────────────────────────

    #[test]
    fn smtp_tls_follows_the_accounts_choice_and_auto_keeps_the_port_rule() {
        let cases = [
            (SmtpSecurity::Auto, 465, "Wrapper"),
            (SmtpSecurity::Auto, 587, "Required"),
            (SmtpSecurity::Auto, 25, "Required"),
            (SmtpSecurity::Tls, 2465, "Wrapper"),
            (SmtpSecurity::StartTls, 465, "Required"),
            (SmtpSecurity::Unencrypted, 25, "None"),
        ];
        for (security, port, expected) in cases {
            let tls = smtp_tls(security, "smtp.example.com", port).unwrap();
            assert_eq!(format!("{tls:?}"), expected, "{security:?} on port {port}");
        }
    }

    // The DB column and the keychain JSON must spell the modes the same way.
    #[test]
    fn smtp_security_db_value_matches_its_serde_value() {
        for security in SmtpSecurity::ALL {
            assert_eq!(
                serde_json::to_string(&security).unwrap(),
                format!("\"{}\"", security.as_str())
            );
            assert_eq!(SmtpSecurity::parse(security.as_str()), Some(security));
        }
    }

    #[test]
    fn credentials_saved_before_the_smtp_options_keep_auto_and_log_in() {
        let json = r#"{"host":"imap.example.com","port":993,"username":"u","password":"p",
                       "smtp_host":"smtp.example.com","smtp_port":587}"#;
        let creds: ImapCredentials = serde_json::from_str(json).unwrap();
        assert_eq!(creds.smtp_security, SmtpSecurity::Auto);
        assert!(creds.smtp_auth);
    }

    /// A scripted SMTP relay on loopback that offers neither STARTTLS nor AUTH,
    /// like an ISP's port-25 relay that takes mail from its own network.
    /// Returns its port and the command verbs it received.
    async fn plaintext_relay() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"220 relay.test ESMTP\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let verb = line.split(' ').next().unwrap_or_default().to_ascii_uppercase();
                log.lock().unwrap().push(verb.clone());
                let reply: &[u8] = match verb.as_str() {
                    "EHLO" => b"250-relay.test\r\n250 8BITMIME\r\n",
                    "DATA" => {
                        write.write_all(b"354 end with <CRLF>.<CRLF>\r\n").await.unwrap();
                        while let Ok(Some(body_line)) = lines.next_line().await {
                            if body_line == "." {
                                break;
                            }
                        }
                        b"250 queued\r\n"
                    }
                    "QUIT" => b"221 bye\r\n",
                    "STARTTLS" | "AUTH" => b"502 not offered\r\n",
                    _ => b"250 ok\r\n",
                };
                write.write_all(reply).await.unwrap();
            }
        });
        (port, seen)
    }

    fn smtp_relay_client(smtp_port: u16, smtp_security: SmtpSecurity, smtp_auth: bool) -> ImapClient {
        ImapClient::new(
            ImapCredentials {
                host: "127.0.0.1".to_string(),
                port: 993,
                username: "relay-user".to_string(),
                password: "not-a-real-secret".to_string(),
                smtp_host: "127.0.0.1".to_string(),
                smtp_port,
                smtp_security,
                smtp_auth,
            },
            "sender@example.com".to_string(),
            "Sender".to_string(),
            "acc-relay".to_string(),
        )
    }

    /// Logging in without encryption would send the password in clear, so
    /// the transport refuses it before connecting, for the test and for sending.
    // A tokio test only because lettre's connection pool needs a runtime to build.
    #[tokio::test]
    async fn smtp_transport_refuses_a_login_over_an_unencrypted_connection() {
        let client = smtp_relay_client(25, SmtpSecurity::Unencrypted, true);

        let result = smtp_transport(&client.credentials);

        assert!(matches!(result, Err(AppError::InvalidInput(_))), "{result:?}");
    }

    /// Issue #351: the connection test picked TLS from the port and always
    /// logged in, so a relay without TLS or AUTH could never pass it.
    #[tokio::test]
    async fn smtp_test_reaches_a_relay_without_tls_or_auth_when_the_account_says_so() {
        let (port, _seen) = plaintext_relay().await;
        let client = smtp_relay_client(port, SmtpSecurity::Unencrypted, false);

        client
            .test_smtp()
            .await
            .unwrap_or_else(|e| panic!("connection test failed: {e}"));
    }

    /// Sending goes through the same transport as the connection test.
    #[tokio::test]
    async fn smtp_send_delivers_through_a_relay_without_tls_or_auth() {
        let (port, seen) = plaintext_relay().await;
        let client = smtp_relay_client(port, SmtpSecurity::Unencrypted, false);
        let message = lettre::Message::builder()
            .from("sender@example.com".parse().unwrap())
            .to("rcpt@example.com".parse().unwrap())
            .subject("relay check")
            .body("hello".to_string())
            .unwrap();

        client
            .smtp_send(message)
            .await
            .unwrap_or_else(|e| panic!("send failed: {e}"));

        let seen = seen.lock().unwrap().clone();
        assert!(
            seen.iter().any(|v| v == "MAIL") && seen.iter().any(|v| v == "DATA"),
            "{seen:?}"
        );
    }

    /// In-memory stream: reads come from a scripted server, writes are captured.
    struct ScriptedServer {
        input: std::io::Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl ScriptedServer {
        fn new(server_says: &str) -> Self {
            Self {
                input: std::io::Cursor::new(server_says.as_bytes().to_vec()),
                written: Vec::new(),
            }
        }
    }

    impl std::io::Read for ScriptedServer {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl std::io::Write for ScriptedServer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    // ── move_uid_blocking ─────────────────────────────────────────────────

    /// A plain `EXPUNGE` removes every `\Deleted` message in the folder, not
    /// just the one moved: it may run only when no other one is flagged.
    #[test]
    fn a_plain_expunge_runs_only_when_no_other_message_is_flagged_deleted() {
        for (flagged, safe) in [(vec![7], true), (vec![], true), (vec![7, 9], false), (vec![9], false)] {
            assert_eq!(plain_expunge_is_safe(&[7], &flagged), safe, "flagged {flagged:?}");
        }
        assert!(plain_expunge_is_safe(&[7, 8], &[8, 7]), "every flagged one is ours");
    }

    // ── a server slow to answer some commands ─────────────────────────────

    /// A server that answers each command as `answer` says, once the command
    /// has been sent; `{tag}` stands for that command's tag. `None` is a
    /// command still running on the server when the client's read timeout
    /// expires: with nothing to read, a read fails the way an expired
    /// `SO_RCVTIMEO` does on Unix (`WouldBlock`, "os error 11" on Linux).
    struct SlowServer {
        answer: fn(&str) -> Option<String>,
        sent: Arc<std::sync::Mutex<Vec<String>>>,
        line: Vec<u8>,
        input: std::collections::VecDeque<u8>,
    }

    impl std::io::Read for SlowServer {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.input.is_empty() {
                return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
            }
            let n = buf.len().min(self.input.len());
            for (slot, byte) in buf.iter_mut().zip(self.input.drain(..n)) {
                *slot = byte;
            }
            Ok(n)
        }
    }

    impl std::io::Write for SlowServer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.line.extend_from_slice(buf);
            while let Some(end) = self.line.windows(2).position(|w| w == b"\r\n") {
                let raw: Vec<u8> = self.line.drain(..end + 2).collect();
                let line = String::from_utf8_lossy(&raw[..end]).into_owned();
                let (tag, command) = line.split_once(' ').unwrap_or((line.as_str(), ""));
                if let Some(reply) = (self.answer)(command) {
                    self.input.extend(reply.replace("{tag}", tag).into_bytes());
                }
                self.sent
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(command.to_string());
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A logged-in session on a [`SlowServer`], plus the commands it was sent
    /// (tags stripped).
    fn slow_session(
        answer: fn(&str) -> Option<String>,
    ) -> (imap::Session<SlowServer>, Arc<std::sync::Mutex<Vec<String>>>) {
        let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
        let server = SlowServer {
            answer,
            sent: Arc::clone(&sent),
            line: Vec::new(),
            input: std::collections::VecDeque::new(),
        };
        match imap::Client::new(server).login("u", "p") {
            Ok(session) => (session, sent),
            Err((e, _)) => panic!("scripted login failed: {e}"),
        }
    }

    /// What a quick server answers to the commands a move sends. UID 7 of the
    /// selected folder is the message with `<a@example.com>`; moved, it gets
    /// UID 42 in the target folder, whose next UID was 42, and another message
    /// arrives there right after it.
    fn move_reply(command: &str) -> String {
        if command.starts_with("LOGIN") {
            "{tag} OK Logged in.\r\n".to_string()
        } else if command.starts_with("LIST") {
            "* LIST () \"/\" \"INBOX\"\r\n\
             * LIST () \"/\" \"Trash\"\r\n\
             * LIST () \"/\" \"Junk\"\r\n\
             * LIST () \"/\" \"Archive\"\r\n\
             {tag} OK done\r\n"
                .to_string()
        } else if command.starts_with("SELECT") {
            SELECTED.to_string()
        } else if command.starts_with("CAPABILITY") {
            "* CAPABILITY IMAP4rev1 MOVE\r\n{tag} OK done\r\n".to_string()
        } else if command.starts_with("UID SEARCH") {
            NO_HITS.to_string()
        } else if command.starts_with("UID FETCH 7 ") {
            identities_reply(&[(7, "<a@example.com>")])
        } else if command.starts_with("STATUS") {
            "* STATUS \"Target\" (UIDNEXT 42)\r\n{tag} OK done\r\n".to_string()
        } else if command.starts_with("UID FETCH 42:* ") {
            identities_reply(&[(42, "<a@example.com>"), (43, "<later@example.com>")])
        } else if command.starts_with("UID MOVE") {
            DONE.to_string()
        } else {
            "{tag} BAD unexpected command\r\n".to_string()
        }
    }

    /// A server whose `HEADER` searches read every message of a large mailbox
    /// and outlast the read timeout. Every other command answers at once.
    fn slow_header_search(command: &str) -> Option<String> {
        let header_search = command.starts_with("UID SEARCH") && command.contains("HEADER");
        (!header_search).then(|| move_reply(command))
    }

    fn sent_commands(sent: &Arc<std::sync::Mutex<Vec<String>>>) -> Vec<String> {
        sent.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Issue #352: confirming a message as junk checked its UID with a `HEADER`
    /// search before moving it, and a server that took longer than the read
    /// timeout to answer failed the move with "IMAP SEARCH failed: Resource
    /// temporarily unavailable (os error 11)".
    #[test]
    fn confirming_junk_moves_the_message_on_a_server_slow_to_search_headers() {
        let (mut session, sent) = slow_session(slow_header_search);

        let result = ImapClient::spam_uid_blocking(&mut session, &ImapFolder::Inbox, 7, Some("<a@example.com>"));

        assert!(result.is_ok(), "got {result:?}");
        let sent = sent_commands(&sent);
        assert!(sent.contains(&"UID MOVE 7 \"Junk\"".to_string()), "sent: {sent:?}");
    }

    /// Archive and Trash check the UID the same way before moving.
    #[test]
    fn archiving_and_trashing_move_the_message_on_a_server_slow_to_search_headers() {
        let message_id = Some("<a@example.com>");

        let (mut session, sent) = slow_session(slow_header_search);
        let archived = ImapClient::archive_uid_blocking(&mut session, &ImapFolder::Inbox, 7, message_id);
        assert!(archived.is_ok(), "got {archived:?}");
        let sent = sent_commands(&sent);
        assert!(sent.contains(&"UID MOVE 7 \"Archive\"".to_string()), "sent: {sent:?}");

        let (mut session, sent) = slow_session(slow_header_search);
        let trashed = ImapClient::trash_uid_blocking(&mut session, &ImapFolder::Inbox, 7, message_id);
        assert!(trashed.is_ok(), "got {trashed:?}");
        let sent = sent_commands(&sent);
        assert!(sent.contains(&"UID MOVE 7 \"Trash\"".to_string()), "sent: {sent:?}");
    }

    /// A moved message is found in its new folder without a search: among the
    /// messages from the folder's `UIDNEXT` up, by Message-ID. A `HEADER`
    /// search there would read the whole folder.
    #[test]
    fn a_moved_message_is_found_in_its_new_folder_on_a_server_slow_to_search_headers() {
        let message_id = Some("<a@example.com>");

        let (mut session, _) = slow_session(slow_header_search);
        let junk = ImapClient::spam_uid_blocking(&mut session, &ImapFolder::Inbox, 7, message_id);
        assert!(matches!(junk, Ok(Some(42))), "got {junk:?}");

        let (mut session, _) = slow_session(slow_header_search);
        let archive = ImapClient::archive_uid_blocking(&mut session, &ImapFolder::Inbox, 7, message_id);
        assert!(
            matches!(&archive, Ok((path, Some(42))) if path == "Archive"),
            "got {archive:?}"
        );

        let (mut session, _) = slow_session(slow_header_search);
        let trash = ImapClient::trash_uid_blocking(&mut session, &ImapFolder::Inbox, 7, message_id);
        assert!(matches!(trash, Ok(Some(42))), "got {trash:?}");
    }

    /// The `STATUS` that prepares the lookup is not what the user asked for:
    /// when it fails, the message still moves.
    #[test]
    fn a_failed_status_does_not_stop_the_move() {
        let (mut session, sent) = slow_session(|command| {
            if command.starts_with("STATUS") {
                Some("{tag} NO [UNAVAILABLE] try later\r\n".to_string())
            } else {
                Some(move_reply(command))
            }
        });

        let result = ImapClient::spam_uid_blocking(&mut session, &ImapFolder::Inbox, 7, Some("<a@example.com>"));

        assert!(matches!(result, Ok(None)), "got {result:?}");
        let sent = sent_commands(&sent);
        assert!(sent.contains(&"UID MOVE 7 \"Junk\"".to_string()), "sent: {sent:?}");
    }

    /// The UID is checked before anything moves: one that now holds another
    /// message, or none, is refused and nothing else is sent.
    #[test]
    fn a_move_is_refused_when_the_uid_now_holds_another_message_or_none() {
        for held in [identities_reply(&[(7, "<other@example.com>")]), identities_reply(&[])] {
            let (mut session, written) = recorded_session_answering(&[LISTED.to_string(), SELECTED.to_string(), held]);

            let result = ImapClient::spam_uid_blocking(&mut session, &ImapFolder::Inbox, 7, Some("<a@example.com>"));

            assert!(
                matches!(&result, Err(AppError::SyncError(m)) if m.contains("changed on the server")),
                "got {result:?}"
            );
            let sent = commands(&written);
            assert!(
                sent.last().is_some_and(|c| c.starts_with("UID FETCH 7 ")),
                "sent: {sent:?}"
            );
        }
    }

    /// A move the server does not answer in time fails with a timeout, not
    /// with the OS error behind it.
    #[test]
    fn a_move_the_server_does_not_answer_in_time_fails_with_a_timeout() {
        let (mut session, _) = slow_session(|command| (!command.starts_with("UID MOVE")).then(|| move_reply(command)));

        let result = ImapClient::spam_uid_blocking(&mut session, &ImapFolder::Inbox, 7, Some("<a@example.com>"));

        match result {
            Err(AppError::SyncError(message)) => {
                assert_eq!(message, "IMAP MOVE to 'Junk' failed: timed out waiting for the server")
            }
            other => panic!("got {other:?}"),
        }
    }

    // ── delete_forever_on_session ─────────────────────────────────────────

    const CAPABILITY_UIDPLUS: &str = "* CAPABILITY IMAP4rev1 UIDPLUS\r\n{tag} OK done\r\n";
    const CAPABILITY_PLAIN: &str = "* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n";
    const DONE: &str = "{tag} OK done\r\n";

    fn targets(list: &[(u32, &str)]) -> Vec<(u32, Option<String>)> {
        list.iter().map(|(uid, mid)| (*uid, Some((*mid).to_string()))).collect()
    }

    /// The commands the client sent, tags stripped.
    fn commands(written: &Arc<std::sync::Mutex<Vec<u8>>>) -> Vec<String> {
        sent_text(written)
            .split("\r\n")
            .filter_map(|line| line.split_once(' ').map(|(_, rest)| rest.to_string()))
            .collect()
    }

    #[test]
    fn delete_forever_flags_and_uid_expunges_only_the_given_messages() {
        let replies: Vec<String> = [
            LISTED,
            SELECTED,
            &identities_reply(&[(7, "<a@example.com>"), (8, "<b@example.com>")]),
            CAPABILITY_UIDPLUS,
            DONE,
            "* 1 EXPUNGE\r\n* 1 EXPUNGE\r\n{tag} OK done\r\n",
            NO_HITS,
        ]
        .iter()
        .map(|r| (*r).to_string())
        .collect();
        let (mut session, written) = recorded_session_answering(&replies);

        let results = ImapClient::delete_forever_on_session(
            &mut session,
            &ImapFolder::Trash,
            &targets(&[(7, "<a@example.com>"), (8, "<b@example.com>")]),
        )
        .expect("batch");

        assert!(results.iter().all(Result::is_ok), "got {results:?}");
        let sent = commands(&written);
        assert!(sent.contains(&"SELECT \"Trash\"".to_string()), "sent: {sent:?}");
        assert!(
            sent.contains(&"UID STORE 7,8 +FLAGS.SILENT (\\Deleted)".to_string()),
            "sent: {sent:?}"
        );
        assert!(sent.contains(&"UID EXPUNGE 7,8".to_string()), "sent: {sent:?}");
        assert!(
            !sent.contains(&"EXPUNGE".to_string()),
            "never a plain EXPUNGE: {sent:?}"
        );
    }

    // Without UIDPLUS the only expunge is the plain one, which removes every
    // \Deleted message of the folder: with another one flagged, nothing goes.
    #[test]
    fn delete_forever_without_uidplus_refuses_when_other_messages_are_flagged() {
        let replies: Vec<String> = [
            LISTED,
            SELECTED,
            &identities_reply(&[(7, "<a@example.com>")]),
            CAPABILITY_PLAIN,
            "* SEARCH 9\r\n{tag} OK done\r\n",
        ]
        .iter()
        .map(|r| (*r).to_string())
        .collect();
        let (mut session, written) = recorded_session_answering(&replies);

        let results = ImapClient::delete_forever_on_session(
            &mut session,
            &ImapFolder::Trash,
            &targets(&[(7, "<a@example.com>")]),
        )
        .expect("batch");

        assert!(
            matches!(results[..], [Err(AppError::ExpungeNotSafe)]),
            "got {results:?}"
        );
        let sent = commands(&written);
        assert!(
            !sent.iter().any(|c| c.starts_with("UID STORE") || c.contains("EXPUNGE")),
            "sent: {sent:?}"
        );
    }

    #[test]
    fn delete_forever_without_uidplus_expunges_when_only_its_messages_are_flagged() {
        let replies: Vec<String> = [
            LISTED,
            SELECTED,
            &identities_reply(&[(7, "<a@example.com>")]),
            CAPABILITY_PLAIN,
            NO_HITS,
            DONE,
            "* SEARCH 7\r\n{tag} OK done\r\n",
            "* 1 EXPUNGE\r\n{tag} OK done\r\n",
            NO_HITS,
        ]
        .iter()
        .map(|r| (*r).to_string())
        .collect();
        let (mut session, written) = recorded_session_answering(&replies);

        let results = ImapClient::delete_forever_on_session(
            &mut session,
            &ImapFolder::Trash,
            &targets(&[(7, "<a@example.com>")]),
        )
        .expect("batch");

        assert!(matches!(results[..], [Ok(())]), "got {results:?}");
        assert!(commands(&written).contains(&"EXPUNGE".to_string()));
    }

    // A UID that now names another message (the server rebuilt the folder)
    // is left alone; one that is gone already counts as gone.
    #[test]
    fn delete_forever_skips_a_uid_whose_message_id_changed_and_reports_a_missing_one() {
        let replies: Vec<String> = [
            LISTED,
            SELECTED,
            &identities_reply(&[(7, "<a@example.com>"), (8, "<someone-else@example.com>")]),
            CAPABILITY_UIDPLUS,
            DONE,
            "* 1 EXPUNGE\r\n{tag} OK done\r\n",
            NO_HITS,
        ]
        .iter()
        .map(|r| (*r).to_string())
        .collect();
        let (mut session, written) = recorded_session_answering(&replies);

        let results = ImapClient::delete_forever_on_session(
            &mut session,
            &ImapFolder::Spam,
            &targets(&[(7, "<a@example.com>"), (8, "<b@example.com>"), (9, "<c@example.com>")]),
        )
        .expect("batch");

        assert!(matches!(results[0], Ok(())), "got {results:?}");
        assert!(matches!(results[1], Err(AppError::SyncError(_))), "got {results:?}");
        assert!(matches!(results[2], Err(AppError::NotFound(_))), "got {results:?}");
        let sent = commands(&written);
        assert!(sent.contains(&"SELECT \"Junk\"".to_string()), "sent: {sent:?}");
        assert!(
            sent.contains(&"UID STORE 7 +FLAGS.SILENT (\\Deleted)".to_string()),
            "sent: {sent:?}"
        );
        assert!(sent.contains(&"UID EXPUNGE 7".to_string()), "sent: {sent:?}");
    }

    #[test]
    fn a_message_still_there_after_the_expunge_is_reported_and_unflagged() {
        let replies: Vec<String> = [
            LISTED,
            SELECTED,
            &identities_reply(&[(7, "<a@example.com>")]),
            CAPABILITY_UIDPLUS,
            DONE,
            DONE,
            "* SEARCH 7\r\n{tag} OK done\r\n",
            DONE,
        ]
        .iter()
        .map(|r| (*r).to_string())
        .collect();
        let (mut session, written) = recorded_session_answering(&replies);

        let results = ImapClient::delete_forever_on_session(
            &mut session,
            &ImapFolder::Trash,
            &targets(&[(7, "<a@example.com>")]),
        )
        .expect("batch");

        assert!(matches!(results[..], [Err(AppError::SyncError(_))]), "got {results:?}");
        assert!(commands(&written).contains(&"UID STORE 7 -FLAGS.SILENT (\\Deleted)".to_string()));
    }

    // The id says which folder the UID lives in: one from another folder is
    // never sent, and no connection is opened for nothing.
    #[tokio::test]
    async fn delete_forever_refuses_ids_of_another_folder_without_connecting() {
        let client = imap_client_synced_from(None);
        let other = |id: &str| provider::DeleteForeverTarget {
            id: id.to_string(),
            message_id_header: None,
        };

        let results = EmailProvider::delete_forever(
            &client,
            provider::DeleteForeverFolder::Trash,
            &[other("acc-1::7"), other("acc-1::SPAM::8"), other("acc-1::TRASH::x")],
        )
        .await
        .expect("answered per message");

        assert_eq!(results.len(), 3);
        assert!(
            results.iter().all(|r| matches!(r, Err(AppError::InvalidInput(_)))),
            "got {results:?}"
        );
    }

    #[test]
    fn a_folder_the_server_does_not_have_fails_the_whole_batch() {
        let none = "* LIST () \"/\" \"INBOX\"\r\n{tag} OK done\r\n";
        let missing = "{tag} NO [NONEXISTENT] no such mailbox\r\n";
        let replies: Vec<String> = [none, missing, missing, missing, missing, missing, missing]
            .iter()
            .map(|r| (*r).to_string())
            .collect();
        let (mut session, written) = recorded_session_answering(&replies);

        let result = ImapClient::delete_forever_on_session(
            &mut session,
            &ImapFolder::Trash,
            &targets(&[(7, "<a@example.com>")]),
        );

        assert!(result.is_err());
        assert!(!commands(&written).iter().any(|c| c.starts_with("UID STORE")));
    }

    // ── locate_message ────────────────────────────────────────────────────

    const SELECTED: &str = "{tag} OK [READ-WRITE] done\r\n";
    const NO_HITS: &str = "* SEARCH\r\n{tag} OK done\r\n";
    const LISTED: &str = "* LIST () \"/\" \"INBOX\"\r\n\
                          * LIST () \"/\" \"Trash\"\r\n\
                          * LIST () \"/\" \"Junk\"\r\n\
                          * LIST () \"/\" \"Projects\"\r\n\
                          {tag} OK done\r\n";

    /// A session whose server answers each command with the next reply; `{tag}`
    /// stands for that command's tag. Past the last reply the connection is
    /// gone, as when a server drops it mid-operation.
    fn session_answering(replies: &[&str]) -> imap::Session<ScriptedServer> {
        let mut script = "a1 OK Logged in.\r\n".to_string();
        for (i, reply) in replies.iter().enumerate() {
            script.push_str(&reply.replace("{tag}", &format!("a{}", i + 2)));
        }
        match imap::Client::new(ScriptedServer::new(&script)).login("u", "p") {
            Ok(session) => session,
            Err((e, _)) => panic!("scripted login failed: {e}"),
        }
    }

    fn locate(replies: &[&str], header: Option<&str>) -> Result<Option<(ImapFolder, u32)>> {
        ImapClient::locate_on_session(&mut session_answering(replies), &ImapFolder::Inbox, 7, header)
    }

    /// Every step of a lookup that ends in "the provider does not have it".
    const NOT_FOUND_ANYWHERE: [&str; 13] = [
        SELECTED, NO_HITS, // INBOX, by UID
        LISTED,  //
        SELECTED, NO_HITS, // INBOX, by header
        LISTED, SELECTED, NO_HITS, // Trash
        LISTED, SELECTED, NO_HITS, // Junk
        SELECTED, NO_HITS, // Projects
    ];

    #[test]
    fn a_lookup_that_searched_everywhere_reports_the_message_gone() {
        assert!(matches!(locate(&NOT_FOUND_ANYWHERE, Some("<m@example.com>")), Ok(None)));
    }

    /// The caller soft-deletes on "not found", so a lookup cut short at any
    /// step has to say it could not finish.
    #[test]
    fn a_lookup_cut_short_at_any_step_is_not_a_not_found() {
        for answered in 0..NOT_FOUND_ANYWHERE.len() {
            let result = locate(&NOT_FOUND_ANYWHERE[..answered], Some("<m@example.com>"));
            assert!(
                result.is_err(),
                "connection lost after {answered} replies, got {result:?}"
            );
        }
    }

    #[test]
    fn a_search_the_server_refused_is_not_a_not_found() {
        let refused = "{tag} NO [SERVERBUG] Internal error\r\n";
        for step in (1..NOT_FOUND_ANYWHERE.len()).filter(|i| NOT_FOUND_ANYWHERE[*i] == NO_HITS) {
            let mut replies = NOT_FOUND_ANYWHERE;
            replies[step] = refused;
            let result = locate(&replies, Some("<m@example.com>"));
            assert!(result.is_err(), "search {step} refused, got {result:?}");
        }
    }

    #[test]
    fn a_folder_the_server_cannot_open_right_now_is_not_a_not_found() {
        let unavailable = "{tag} NO [UNAVAILABLE] Try again later\r\n";
        for step in (0..NOT_FOUND_ANYWHERE.len()).filter(|i| NOT_FOUND_ANYWHERE[*i] == SELECTED) {
            let mut replies = NOT_FOUND_ANYWHERE;
            replies[step] = unavailable;
            let result = locate(&replies, Some("<m@example.com>"));
            assert!(result.is_err(), "SELECT {step} unavailable, got {result:?}");
        }
    }

    #[test]
    fn a_folder_that_does_not_exist_is_skipped() {
        let missing = "{tag} NO Mailbox does not exist\r\n";
        let replies = [
            SELECTED, NO_HITS, LISTED, SELECTED, NO_HITS, LISTED, SELECTED, NO_HITS, LISTED, SELECTED, NO_HITS, missing,
        ];
        assert!(matches!(locate(&replies, Some("<m@example.com>")), Ok(None)));
    }

    #[test]
    fn a_message_still_at_its_uid_is_found_there() {
        let at_its_uid = "* SEARCH 7\r\n{tag} OK done\r\n";
        let found = locate(&[SELECTED, at_its_uid], Some("<m@example.com>")).expect("lookup");
        assert_eq!(found, Some((ImapFolder::Inbox, 7)));
    }

    #[test]
    fn a_message_moved_to_junk_is_found_there() {
        // Filing a message as spam in another client re-keys it like any move.
        let hit = "* SEARCH 40\r\n{tag} OK done\r\n";
        let replies = [
            SELECTED, NO_HITS, LISTED, SELECTED, NO_HITS, LISTED, SELECTED, NO_HITS, LISTED, SELECTED, hit,
        ];
        let found = locate(&replies, Some("<m@example.com>")).expect("lookup");
        assert_eq!(found, Some((ImapFolder::Spam, 40)));
    }

    /// A line break in the Message-ID would end the `UID SEARCH` line and run
    /// the rest as a second command, so the value never goes out — and the
    /// lookup says it could not finish rather than "not found".
    #[test]
    fn a_message_id_that_cannot_be_searched_is_not_a_not_found() {
        let replies: Vec<String> = NOT_FOUND_ANYWHERE.iter().map(|r| (*r).to_string()).collect();
        let (mut session, written) = recorded_session_answering(&replies);
        let header = Some("<m@example.com>\r\nz1 EXPUNGE");

        let result = ImapClient::locate_on_session(&mut session, &ImapFolder::Inbox, 7, header);

        assert!(result.is_err(), "got {result:?}");
        let written = String::from_utf8_lossy(&written.lock().unwrap()).into_owned();
        let foreign: Vec<&str> = written
            .split("\r\n")
            .filter(|line| !line.is_empty() && !line.starts_with('a'))
            .collect();
        assert!(foreign.is_empty(), "lines the client did not tag: {foreign:?}");
    }

    #[test]
    fn a_message_id_with_quotes_is_searched_escaped() {
        let replies: Vec<String> = NOT_FOUND_ANYWHERE.iter().map(|r| (*r).to_string()).collect();
        let (mut session, written) = recorded_session_answering(&replies);

        let result =
            ImapClient::locate_on_session(&mut session, &ImapFolder::Inbox, 7, Some(r#"<"quoted"@example.com>"#));

        assert!(matches!(result, Ok(None)), "got {result:?}");
        let written = String::from_utf8_lossy(&written.lock().unwrap()).into_owned();
        assert!(
            written.contains(r#"UID SEARCH HEADER Message-ID "<\"quoted\"@example.com>""#),
            "sent: {written}"
        );
    }

    /// A move checks its UID against the stored Message-ID as the sync stored
    /// it, trimmed. Without one, the UID is all there is to go by.
    #[test]
    fn a_move_expects_the_trimmed_stored_message_id() {
        for (header, expected) in [
            (None, None),
            (Some("  "), None),
            (Some(" <m@example.com> "), Some("<m@example.com>")),
            (
                Some("<m@example.com>\r\nz1 EXPUNGE"),
                Some("<m@example.com>\r\nz1 EXPUNGE"),
            ),
        ] {
            assert_eq!(expected_message_id(header).as_deref(), expected, "{header:?}");
        }
    }

    /// The open question behind the fix: an RFC 2047 encoded word in the
    /// sender-controlled header decodes to a real CR LF in the stored value.
    #[test]
    fn a_message_id_that_decodes_to_a_line_break_has_no_search_key() {
        let raw = "From: a@example.com\r\nMessage-ID: =?utf-8?q?<m@example.com>=0D=0Az1_EXPUNGE?=\r\n\r\nbody";
        let (email, _) = ImapClient::parse_message(1, &fetched(raw, Some(NOW))).unwrap();
        let stored = email.message_id.as_deref();

        assert!(stored.is_some_and(|id| id.contains("\r\n")), "stored {stored:?}");
        assert_eq!(stored.and_then(imap_search::message_id_search_key), None);
    }

    /// The UID check before a move compares the Message-ID and never sends it,
    /// so one that decodes to a line break neither blocks the move nor reaches
    /// the server.
    #[test]
    fn a_message_id_that_decodes_to_a_line_break_still_passes_the_uid_check() {
        let encoded = "=?utf-8?q?<m@example.com>=0D=0Az1_EXPUNGE?=";
        let raw = format!("From: a@example.com\r\nMessage-ID: {encoded}\r\n\r\nbody");
        let (email, _) = ImapClient::parse_message(1, &fetched(&raw, Some(NOW))).unwrap();
        let stored = expected_message_id(email.message_id.as_deref());
        let (mut session, written) = recorded_session_answering(&[
            LISTED.to_string(),
            SELECTED.to_string(),
            identities_reply(&[(7, encoded)]),
            "* STATUS \"Junk\" (UIDNEXT 42)\r\n{tag} OK done\r\n".to_string(),
            "* CAPABILITY IMAP4rev1 MOVE\r\n{tag} OK done\r\n".to_string(),
            DONE.to_string(),
            SELECTED.to_string(),
            identities_reply(&[(42, encoded)]),
        ]);

        let result = ImapClient::spam_uid_blocking(&mut session, &ImapFolder::Inbox, 7, stored.as_deref());

        assert!(matches!(result, Ok(Some(42))), "got {result:?}");
        let sent = commands(&written);
        assert!(sent.contains(&"UID MOVE 7 \"Junk\"".to_string()), "sent: {sent:?}");
        assert!(!sent.iter().any(|c| c.contains("EXPUNGE")), "sent: {sent:?}");
    }

    #[test]
    fn without_a_message_id_only_its_uid_can_be_checked() {
        assert!(matches!(locate(&[SELECTED, NO_HITS], None), Ok(None)));
    }

    #[test]
    fn starttls_sends_command_after_greeting_and_stops_at_tagged_ok() {
        let mut server = ScriptedServer::new(
            "* OK [CAPABILITY IMAP4rev1 STARTTLS] ready\r\na0 OK Begin TLS negotiation now\r\n\x16\x03\x01",
        );
        negotiate_starttls(&mut server).expect("starttls");
        assert_eq!(server.written, b"a0 STARTTLS\r\n");
        // Bytes after the tagged OK belong to the TLS layer and must stay unread.
        assert_eq!(server.input.position() as usize, server.input.get_ref().len() - 3);
    }

    #[test]
    fn starttls_skips_untagged_lines_before_the_tagged_reply() {
        let mut server = ScriptedServer::new("* OK hi\r\n* CAPABILITY IMAP4rev1\r\na0 OK go\r\n");
        negotiate_starttls(&mut server).expect("starttls");
    }

    #[test]
    fn starttls_fails_when_server_refuses() {
        // A server without STARTTLS must not fall back to a clear-text login.
        let mut server = ScriptedServer::new("* OK hi\r\na0 BAD unknown command\r\n");
        let err = negotiate_starttls(&mut server).expect_err("refused");
        assert!(err.to_string().contains("a0 BAD"), "{err}");
    }

    #[test]
    fn starttls_fails_on_bye_greeting() {
        let mut server = ScriptedServer::new("* BYE too many connections\r\n");
        assert!(negotiate_starttls(&mut server).is_err());
        assert!(server.written.is_empty());
    }

    #[test]
    fn starttls_fails_on_closed_connection() {
        let mut server = ScriptedServer::new("* OK hi\r\n");
        assert!(negotiate_starttls(&mut server).is_err());
    }

    fn entries(names: &[&str]) -> Vec<ListedFolder> {
        names
            .iter()
            .map(|n| ListedFolder {
                raw_name: n.to_string(),
                delimiter: Some(".".to_string()),
                attributes: Vec::new(),
            })
            .collect()
    }

    #[test]
    fn select_sent_folder_prefers_highest_priority_candidate() {
        // Server exposes several mailboxes; "Sent" outranks the others.
        let existing = entries(&["INBOX", "Sent Items", "Sent"]);
        assert_eq!(select_sent_folder(&existing), "Sent");
    }

    #[test]
    fn select_sent_folder_matches_provider_specific_name() {
        // Amazon WorkMail / Exchange use "Sent Items" and no plain "Sent".
        let existing = entries(&["INBOX", "Sent Items"]);
        assert_eq!(select_sent_folder(&existing), "Sent Items");
    }

    #[test]
    fn select_sent_folder_is_case_insensitive_and_preserves_server_casing() {
        // Match ignores case but the returned name keeps the server's exact casing,
        // since IMAP mailbox names are case-sensitive on the wire.
        let existing = entries(&["INBOX", "SENT"]);
        assert_eq!(select_sent_folder(&existing), "SENT");
    }

    #[test]
    fn select_sent_folder_matches_localized_german_name() {
        // IONOS/GMX-shaped German server: no English "Sent" at all. The sent
        // copy must APPEND into "Gesendete Objekte", not a phantom "Sent".
        let existing = entries(&["INBOX", "Gesendete Objekte", "Papierkorb"]);
        assert_eq!(select_sent_folder(&existing), "Gesendete Objekte");
    }

    #[test]
    fn select_sent_folder_prefers_special_use_attribute() {
        let existing = vec![
            ListedFolder {
                raw_name: "Postausgang".to_string(),
                delimiter: Some(".".to_string()),
                attributes: vec!["\\Sent".to_string()],
            },
            ListedFolder {
                raw_name: "Sent".to_string(),
                delimiter: Some(".".to_string()),
                attributes: Vec::new(),
            },
        ];
        assert_eq!(select_sent_folder(&existing), "Postausgang");
    }

    #[test]
    fn select_sent_folder_defaults_to_sent_when_none_match() {
        let existing = entries(&["INBOX", "Archive"]);
        assert_eq!(select_sent_folder(&existing), "Sent");
    }

    #[test]
    fn imap_folder_maps_to_mailbox_column() {
        // A message fetched from the Sent folder must be stored as mailbox='sent'
        // (not 'inbox'), otherwise it shows up in the Inbox view as well as Sent.
        assert_eq!(ImapFolder::Inbox.mailbox_value(), "inbox");
        assert_eq!(ImapFolder::Sent.mailbox_value(), "sent");
        assert_eq!(ImapFolder::Spam.mailbox_value(), "spam");
        assert_eq!(ImapFolder::Trash.mailbox_value(), "trash");
        // Custom folders carry their server path so the emails.mailbox column
        // can address each folder individually.
        assert_eq!(
            ImapFolder::Custom("INBOX.Patienten".to_string()).mailbox_value(),
            "folder:INBOX.Patienten"
        );
    }

    #[test]
    fn folder_message_id_roundtrips_through_parse() {
        let client = ImapClient::new(
            ImapCredentials {
                host: "imap.example.com".to_string(),
                port: 993,
                username: "u".to_string(),
                password: "p".to_string(),
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 587,
                smtp_security: SmtpSecurity::Auto,
                smtp_auth: true,
            },
            "u@example.com".to_string(),
            "U".to_string(),
            "acc-1".to_string(),
        );
        // Paths containing the "::" id separator and non-ASCII wire names must
        // survive the roundtrip — the base64url segment shields them.
        for path in ["INBOX.Patienten", "Weird::Name", "Entw&APw-rfe.Alt"] {
            let id = client.make_folder_email_id(path, 42);
            let (folder, uid) = client.parse_message_ref(&id);
            assert_eq!(folder, ImapFolder::Custom(path.to_string()), "path {path}");
            assert_eq!(uid, "42");
        }
    }

    #[test]
    fn folder_email_id_prefix_matches_generated_ids() {
        let client = ImapClient::new(
            ImapCredentials {
                host: "imap.example.com".to_string(),
                port: 993,
                username: "u".to_string(),
                password: "p".to_string(),
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 587,
                smtp_security: SmtpSecurity::Auto,
                smtp_auth: true,
            },
            "u@example.com".to_string(),
            "U".to_string(),
            "acc-1".to_string(),
        );
        let id = client.make_folder_email_id("INBOX.Kunden", 42);
        let prefix = folder_email_id_prefix("acc-1", "INBOX.Kunden");
        assert!(id.starts_with(&prefix), "{id} must start with {prefix}");
        assert_eq!(id.strip_prefix(&prefix), Some("42"));
    }

    #[test]
    fn canonical_prefixed_ids_still_parse_to_role_folders() {
        let client = ImapClient::new(
            ImapCredentials {
                host: "imap.example.com".to_string(),
                port: 993,
                username: "u".to_string(),
                password: "p".to_string(),
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 587,
                smtp_security: SmtpSecurity::Auto,
                smtp_auth: true,
            },
            "u@example.com".to_string(),
            "U".to_string(),
            "acc-1".to_string(),
        );
        assert_eq!(client.parse_message_ref("acc-1::SENT::7"), (ImapFolder::Sent, "7"));
        assert_eq!(client.parse_message_ref("acc-1::SPAM::8"), (ImapFolder::Spam, "8"));
        assert_eq!(client.parse_message_ref("acc-1::TRASH::9"), (ImapFolder::Trash, "9"));
        assert_eq!(client.parse_message_ref("acc-1::123"), (ImapFolder::Inbox, "123"));
    }

    // ── SEARCH window + INBOX pagination ─────────────────────────────────────
    //
    // Regression cover for the "IMAP inbox never backfills" bug: the INBOX
    // lister used to ignore `before_timestamp` and return no page token, so the
    // backfill pass re-listed the newest 100 UIDs (all already stored) forever,
    // concluded "nothing new", and latched `backfill_swept_from`.

    #[test]
    fn a_batch_from_one_folder_becomes_a_single_select_and_fetch() {
        // The whole point: twenty inbox messages cost one SELECT and one FETCH
        // on one connection, not twenty connect/login/fetch/logout cycles.
        let client = imap_client_synced_from(None);
        let plan = client.plan_batch_fetch(&["acc-1::1", "acc-1::2", "acc-1::3"]);

        assert_eq!(plan.groups.len(), 1, "one folder, one group");
        assert_eq!(plan.groups[0].0, ImapFolder::Inbox);
        assert_eq!(plan.groups[0].1, vec![(0, 1), (1, 2), (2, 3)]);
        assert!(plan.invalid.is_empty());
    }

    #[test]
    fn a_mixed_batch_is_grouped_per_folder_keeping_each_messages_slot() {
        // Results are returned positionally, so every UID has to carry the
        // index it came from or the caller would mis-attribute bodies.
        let client = imap_client_synced_from(None);
        let plan = client.plan_batch_fetch(&["acc-1::7", "acc-1::SENT::4", "acc-1::9", "acc-1::SENT::5"]);

        assert_eq!(plan.groups.len(), 2);
        let inbox = plan
            .groups
            .iter()
            .find(|(f, _)| *f == ImapFolder::Inbox)
            .expect("inbox group");
        let sent = plan
            .groups
            .iter()
            .find(|(f, _)| *f == ImapFolder::Sent)
            .expect("sent group");
        assert_eq!(inbox.1, vec![(0, 7), (2, 9)]);
        assert_eq!(sent.1, vec![(1, 4), (3, 5)]);
    }

    #[test]
    fn a_malformed_uid_fails_only_its_own_message() {
        // One bad ID must not cost the other nineteen messages in the chunk.
        let client = imap_client_synced_from(None);
        let plan = client.plan_batch_fetch(&["acc-1::1", "acc-1::not-a-uid", "acc-1::3"]);

        assert_eq!(plan.invalid, vec![1]);
        assert_eq!(plan.groups.len(), 1);
        assert_eq!(plan.groups[0].1, vec![(0, 1), (2, 3)]);
    }

    #[test]
    fn an_empty_batch_plans_no_work() {
        let client = imap_client_synced_from(None);
        let plan = client.plan_batch_fetch(&[]);
        assert!(plan.groups.is_empty() && plan.invalid.is_empty());
    }

    fn listed(name: &str, attrs: &[&str]) -> ListedFolder {
        ListedFolder {
            raw_name: name.to_string(),
            delimiter: Some(".".to_string()),
            attributes: attrs.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn attachment_search_covers_inbox_roles_and_filed_folders_like_the_sync() {
        let entries = vec![
            listed("INBOX", &[]),
            listed("Sent", &["\\Sent"]),
            listed("Junk", &["\\Junk"]),
            listed("Trash", &["\\Trash"]),
            listed("Drafts", &["\\Drafts"]),
            listed("Container", &["\\Noselect", "\\HasChildren"]),
            listed("INBOX.Facturas", &[]),
            listed("Archive", &["\\Archive"]),
        ];

        let folders = attachment_search_folders(&folder_plan::plan_folders(&entries));

        assert_eq!(
            folders,
            vec![
                (ImapFolder::Inbox, "INBOX".to_string()),
                (ImapFolder::Sent, "Sent".to_string()),
                (ImapFolder::Spam, "Junk".to_string()),
                (ImapFolder::Trash, "Trash".to_string()),
                (
                    ImapFolder::Custom("INBOX.Facturas".into()),
                    "INBOX.Facturas".to_string()
                ),
                (ImapFolder::Custom("Archive".into()), "Archive".to_string()),
            ]
        );
    }

    #[test]
    fn attachment_search_still_covers_the_inbox_when_list_returns_nothing() {
        let folders = attachment_search_folders(&folder_plan::plan_folders(&[]));

        assert_eq!(folders, vec![(ImapFolder::Inbox, "INBOX".to_string())]);
    }

    #[test]
    fn attachment_search_ids_match_the_ids_the_sync_stores() {
        let client = imap_client_synced_from(None);
        let hits = vec![
            (ImapFolder::Inbox, vec![7]),
            (ImapFolder::Custom("INBOX.Facturas".into()), vec![3]),
        ];

        let ids = client.attachment_hit_ids(hits);

        assert_eq!(
            ids,
            vec![
                client.make_email_id(7),
                client.make_folder_email_id("INBOX.Facturas", 3)
            ]
        );
    }

    #[test]
    fn attachment_search_asks_for_multipart_mixed_or_a_lone_document() {
        assert_eq!(
            ATTACHMENT_SEARCH_QUERY,
            r#"OR HEADER Content-Type "multipart/mixed" HEADER Content-Type "application/""#
        );
    }

    #[test]
    fn icloud_unexpected_exception_is_classified_as_rejected_but_generic_unavailable_is_not() {
        assert!(is_attachment_search_rejected(&AppError::SyncError(
            "IMAP SEARCH failed: No(\"[UNAVAILABLE] Unexpected exception\")".into()
        )));
        assert!(!is_attachment_search_rejected(&AppError::SyncError(
            "IMAP SEARCH failed: No(\"[UNAVAILABLE] temporary throttle\")".into()
        )));
        assert!(!is_attachment_search_rejected(&AppError::SyncError(
            "IMAP SEARCH timed out".into()
        )));
    }

    #[test]
    fn attachment_search_rejection_threshold_is_per_account_and_needs_two_consecutive_hits() {
        let mut counts = std::collections::HashMap::new();
        let a1 = ("imap.mail.me.com".to_string(), "alice@icloud.com".to_string());
        let a2 = ("imap.mail.me.com".to_string(), "bob@icloud.com".to_string());

        assert_eq!(record_attachment_search_rejection(&mut counts, a1.clone()), (1, false));
        assert_eq!(record_attachment_search_rejection(&mut counts, a2.clone()), (1, false));
        assert_eq!(record_attachment_search_rejection(&mut counts, a1.clone()), (2, true));
        // Second account on the same host is not skipped yet.
        assert_eq!(counts.get(&a2), Some(&1));
    }

    #[test]
    fn search_query_lists_every_message_not_flagged_deleted_when_unbounded() {
        assert_eq!(build_search_query(None, None), "UNDELETED");
    }

    #[test]
    fn the_listing_skips_a_message_whose_move_left_it_flagged_deleted() {
        // A move that could not expunge leaves the original flagged \Deleted
        // in the source folder. Once its row is re-keyed to the target folder,
        // listing it again would download it back as a new message.
        assert!(build_search_query(Some(1_770_940_800), Some(1_770_940_800)).ends_with(" UNDELETED"));
    }

    fn imap_client_synced_from(sync_from: Option<i64>) -> ImapClient {
        ImapClient::new(
            ImapCredentials {
                host: "imap.example.com".to_string(),
                port: 993,
                username: "user@example.com".to_string(),
                password: "pw".to_string(),
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 587,
                smtp_security: SmtpSecurity::Auto,
                smtp_auth: true,
            },
            "user@example.com".to_string(),
            "User".to_string(),
            "acc-1".to_string(),
        )
        .with_sync_from(sync_from)
    }

    #[test]
    fn the_sent_pass_is_bounded_by_the_accounts_sync_range() {
        // Regression for #50: "last 7 days" used to still pull every sent
        // message ever, because the Sent search was a flat `ALL`.
        assert_eq!(
            imap_client_synced_from(Some(1_770_940_800)).sent_search_query(),
            "SINCE 12-Feb-2026 UNDELETED"
        );
    }

    #[test]
    fn an_all_mail_account_keeps_an_unbounded_sent_pass() {
        // "All mail" must not regress into a bounded search.
        assert_eq!(imap_client_synced_from(None).sent_search_query(), "UNDELETED");
    }

    #[test]
    fn search_query_pads_since_by_one_day() {
        // IMAP SEARCH SINCE/BEFORE are day-granular and compare the server's
        // INTERNALDATE in its own timezone, so both bounds are padded by a day.
        // 2026-02-13T00:00:00Z -> SINCE 12-Feb-2026.
        assert_eq!(
            build_search_query(Some(1_770_940_800), None),
            "SINCE 12-Feb-2026 UNDELETED"
        );
    }

    #[test]
    fn search_query_bounds_the_backfill_window_at_both_ends() {
        // The backfill pass asks for [floor, oldest_stored]; without BEFORE the
        // server returns the whole mailbox and the newest-first cap throws the
        // older half away.
        let query = build_search_query(Some(1_684_333_491), Some(1_770_940_800));
        assert_eq!(query, "SINCE 16-May-2023 BEFORE 14-Feb-2026 UNDELETED");
    }

    #[test]
    fn search_query_clamps_padded_since_at_epoch() {
        assert_eq!(build_search_query(Some(0), None), "SINCE 01-Jan-1970 UNDELETED");
    }

    #[test]
    fn inbox_page_returns_newest_first_and_a_cursor_when_more_remain() {
        let (uids, token) = select_inbox_page(vec![1, 2, 3, 4, 5], None, 2);
        assert_eq!(uids, vec![5, 4]);
        assert_eq!(token.as_deref(), Some("4"));
    }

    #[test]
    fn inbox_page_resumes_strictly_below_the_cursor() {
        let (uids, token) = select_inbox_page(vec![1, 2, 3, 4, 5], Some("4"), 2);
        assert_eq!(uids, vec![3, 2]);
        assert_eq!(token.as_deref(), Some("2"));
    }

    #[test]
    fn inbox_page_has_no_token_once_the_window_is_exhausted() {
        let (uids, token) = select_inbox_page(vec![1, 2, 3, 4, 5], Some("2"), 2);
        assert_eq!(uids, vec![1]);
        assert_eq!(token, None);
    }

    #[test]
    fn inbox_pagination_walks_the_whole_window_across_pages() {
        // The property that was structurally impossible before: every UID in the
        // SEARCH result is eventually returned exactly once.
        let all: Vec<u32> = (1..=250).collect();
        let mut seen: Vec<u32> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let (page, next) = select_inbox_page(all.clone(), token.as_deref(), 100);
            seen.extend(page);
            match next {
                Some(t) => token = Some(t),
                None => break,
            }
        }
        seen.sort_unstable();
        assert_eq!(seen, all);
    }

    #[test]
    fn inbox_pagination_never_calls_a_longer_mailbox_finished() {
        // The token running out is what tells the sync it listed everything,
        // so a mailbox of any size has to reach its last UID.
        let all: Vec<u32> = (1..=1_200).collect();
        let mut seen = 0;
        let mut token: Option<String> = None;
        loop {
            let (page, next) = select_inbox_page(all.clone(), token.as_deref(), 100);
            seen += page.len();
            match next {
                Some(t) => token = Some(t),
                None => break,
            }
        }
        assert_eq!(seen, all.len());
    }

    #[test]
    fn a_listing_that_fits_one_page_carries_the_sent_folder() {
        let page = plan_inbox_page(vec![1, 2, 3], None, 100);
        assert_eq!(page.uids, vec![3, 2, 1]);
        assert!(page.with_sent);
    }

    #[test]
    fn the_sent_folder_waits_for_the_last_inbox_page() {
        // Sent used to ride on the first page, so a large Sent folder was
        // downloaded between the newest hundred inbox messages and the rest.
        let first = plan_inbox_page((1..=250).collect(), None, 100);
        assert!(!first.with_sent);
        let second = plan_inbox_page((1..=250).collect(), first.next_token.as_deref(), 100);
        assert!(!second.with_sent);
        let last = plan_inbox_page((1..=250).collect(), second.next_token.as_deref(), 100);
        assert_eq!(last.next_token, None);
        assert!(last.with_sent);
    }

    #[test]
    fn the_page_that_reaches_the_per_sync_cap_carries_the_sent_folder() {
        let all: Vec<u32> = (1..=100_000).collect();
        let mut token: Option<String> = None;
        let mut sent_pages = 0;
        loop {
            let page = plan_inbox_page(all.clone(), token.as_deref(), 100);
            sent_pages += usize::from(page.with_sent);
            match page.next_token {
                Some(t) => token = Some(t),
                None => break,
            }
        }
        assert_eq!(sent_pages, 1);
    }

    #[test]
    fn the_first_page_of_a_listing_always_searches_the_server() {
        let cached = InboxSearch {
            query: "SINCE 01-Jan-2024".to_string(),
            uids: vec![1, 2, 3],
        };
        assert_eq!(reusable_inbox_uids(Some(&cached), "SINCE 01-Jan-2024", None), None);
    }

    #[test]
    fn later_pages_of_the_same_listing_reuse_its_search() {
        let cached = InboxSearch {
            query: "SINCE 01-Jan-2024".to_string(),
            uids: vec![1, 2, 3],
        };
        assert_eq!(
            reusable_inbox_uids(Some(&cached), "SINCE 01-Jan-2024", Some("3:1")),
            Some(vec![1, 2, 3])
        );
    }

    #[test]
    fn a_page_of_another_window_searches_again() {
        // The backfill and the incremental pass list different windows with
        // the same client.
        let cached = InboxSearch {
            query: "SINCE 01-Jan-2024 BEFORE 01-Jun-2024".to_string(),
            uids: vec![1, 2, 3],
        };
        assert_eq!(
            reusable_inbox_uids(Some(&cached), "SINCE 01-Jun-2024", Some("3:1")),
            None
        );
    }

    #[test]
    fn a_page_with_nothing_cached_searches() {
        assert_eq!(reusable_inbox_uids(None, "SINCE 01-Jan-2024", Some("3:1")), None);
    }

    #[test]
    fn inbox_page_with_zero_budget_terminates() {
        // Defensive: a zero page size must not hand back a cursor that never moves.
        let (uids, token) = select_inbox_page(vec![1, 2, 3], None, 0);
        assert!(uids.is_empty());
        assert_eq!(token, None);
    }

    #[test]
    fn malformed_folder_id_falls_back_to_inbox() {
        let client = ImapClient::new(
            ImapCredentials {
                host: "imap.example.com".to_string(),
                port: 993,
                username: "u".to_string(),
                password: "p".to_string(),
                smtp_host: "smtp.example.com".to_string(),
                smtp_port: 587,
                smtp_security: SmtpSecurity::Auto,
                smtp_auth: true,
            },
            "u@example.com".to_string(),
            "U".to_string(),
            "acc-1".to_string(),
        );
        // Garbage base64 segment or missing uid separator must not panic.
        let (folder, _) = client.parse_message_ref("acc-1::FOLDER::!!!::42");
        assert_eq!(folder, ImapFolder::Inbox);
        let (folder, _) = client.parse_message_ref("acc-1::FOLDER::noseparator");
        assert_eq!(folder, ImapFolder::Inbox);
    }

    /// A scripted IMAP stream that records every read timeout imap asks for.
    struct TimeoutRecordingStream {
        script: std::io::Cursor<Vec<u8>>,
        timeouts: std::sync::Arc<std::sync::Mutex<Vec<Option<std::time::Duration>>>>,
    }

    impl std::io::Read for TimeoutRecordingStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.script.read(buf)
        }
    }

    impl std::io::Write for TimeoutRecordingStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl imap::extensions::idle::SetReadTimeout for TimeoutRecordingStream {
        fn set_read_timeout(&mut self, timeout: Option<std::time::Duration>) -> imap::error::Result<()> {
            self.timeouts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(timeout);
            Ok(())
        }
    }

    /// Each command sets the read timeout of its own reply: a content search
    /// gets the long one, any other command the usual one back. Unchanged, the
    /// socket is left alone.
    #[test]
    fn a_content_search_waits_longer_for_its_reply_than_other_commands() {
        let timeouts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stream = ImapStream::new(TimeoutRecordingStream {
            script: std::io::Cursor::new(
                b"a1 OK Logged in.\r\n\
                  * SEARCH 3\r\na2 OK done\r\n\
                  * SEARCH 3\r\na3 OK done\r\n\
                  * SEARCH 3\r\na4 OK done\r\n\
                  * SEARCH 3\r\na5 OK done\r\n"
                    .to_vec(),
            ),
            timeouts: timeouts.clone(),
        });
        let mut session = match imap::Client::new(stream).login("u", "p") {
            Ok(session) => session,
            Err((e, _)) => panic!("scripted login failed: {e}"),
        };

        for query in [
            "HEADER Message-ID \"<a@example.com>\"",
            ATTACHMENT_SEARCH_QUERY,
            "SINCE 01-Jan-2026 UNDELETED",
            "UID 3",
        ] {
            assert_eq!(imap_search::uid_search(&mut session, query).expect(query), vec![3]);
        }

        let recorded = timeouts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(recorded, vec![Some(CONTENT_SEARCH_TIMEOUT), Some(IO_TIMEOUT)]);
    }

    /// imap 2.4.1's `wait_with_timeout` resets the socket read timeout to
    /// `None` after every wait, and then reads the `DONE` reply — and every
    /// later command — with no timeout at all. On a half-dead socket that
    /// blocked the IDLE thread forever. The wrapper must never let `None`
    /// through to the socket.
    #[test]
    fn idle_wait_never_leaves_the_socket_without_a_read_timeout() {
        let timeouts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stream = IdleStream::new(TimeoutRecordingStream {
            script: std::io::Cursor::new(
                b"a1 OK Logged in.\r\n+ idling\r\n* 3 EXISTS\r\na2 OK IDLE terminated\r\n".to_vec(),
            ),
            timeouts: timeouts.clone(),
        });
        let mut session = match imap::Client::new(stream).login("u", "p") {
            Ok(session) => session,
            Err((e, _)) => panic!("scripted login failed: {e}"),
        };

        let outcome = session
            .idle()
            .expect("idle")
            .wait_with_timeout(std::time::Duration::from_secs(30))
            .expect("wait");

        assert_eq!(outcome, imap::extensions::idle::WaitOutcome::MailboxChanged);
        let recorded = timeouts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert!(!recorded.is_empty(), "the wait must set a read timeout");
        assert!(
            recorded.iter().all(Option::is_some),
            "a read timeout was cleared: {recorded:?}"
        );
        assert_eq!(recorded.last(), Some(&Some(IO_TIMEOUT)));
    }

    /// A multipart/mixed message with one text body and the given extra parts
    /// (each a header block + body, without the boundary line).
    fn mixed_message(parts: &[&str]) -> Vec<u8> {
        let mut raw = String::from(
            "From: a@example.com\r\nSubject: s\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n\
             --XX\r\nContent-Type: text/plain\r\n\r\nhello\r\n",
        );
        for part in parts {
            raw.push_str("--XX\r\n");
            raw.push_str(part);
            raw.push_str("\r\n");
        }
        raw.push_str("--XX--\r\n");
        raw.into_bytes()
    }

    fn attachment_names(raw: &[u8]) -> Vec<String> {
        let parsed = parse_mail(raw).expect("parse");
        extract_attachments(&parsed).into_iter().map(|a| a.filename).collect()
    }

    #[test]
    fn attachment_filename_keeps_its_case() {
        let raw = mixed_message(&[
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"Report Q3.PDF\"\r\n\r\n%PDF",
        ]);
        assert_eq!(attachment_names(&raw), vec!["Report Q3.PDF"]);
    }

    #[test]
    fn attachment_filename_decodes_rfc2231_encoding() {
        let raw = mixed_message(&[
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename*=UTF-8''r%C3%A9sum%C3%A9.pdf\r\n\r\n%PDF",
        ]);
        assert_eq!(attachment_names(&raw), vec!["résumé.pdf"]);
    }

    #[test]
    fn attachment_filename_may_contain_a_quoted_semicolon() {
        let raw = mixed_message(&[
            "Content-Type: text/csv\r\nContent-Disposition: attachment; filename=\"a;b.csv\"\r\n\r\nx,y",
        ]);
        assert_eq!(attachment_names(&raw), vec!["a;b.csv"]);
    }

    /// `(email_id, filename)` is unique, so two unnamed parts both called
    /// "attachment" collapsed into one stored row.
    #[test]
    fn unnamed_attachments_get_distinct_names() {
        let raw = mixed_message(&[
            "Content-Type: image/png\r\nContent-Disposition: attachment\r\n\r\nAAAA",
            "Content-Type: image/png\r\nContent-Disposition: attachment\r\n\r\nBBBB",
        ]);
        let names = attachment_names(&raw);
        assert_eq!(names.len(), 2);
        assert_ne!(names[0], names[1], "{names:?}");
    }

    fn body_of(raw: &[u8]) -> String {
        extract_body(&parse_mail(raw).expect("parse")).0
    }

    /// The snippet of a message with only an HTML body is its text, without
    /// the style sheet and with the entities decoded.
    #[test]
    fn the_snippet_of_an_html_only_message_is_its_decoded_text() {
        let raw = b"From: a@example.com\r\nMIME-Version: 1.0\r\nContent-Type: text/html\r\n\r\n\
            <style>p { color: red }</style><p>It&#39;s caf&eacute;&nbsp;time</p>\r\n";
        let (_, snippet) = extract_body(&parse_mail(raw).expect("parse"));
        assert_eq!(snippet, "It's café time");
    }

    #[test]
    fn body_skips_an_attached_html_file() {
        let raw = b"From: a@example.com\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n\
            --XX\r\nContent-Type: text/html\r\nContent-Disposition: attachment; filename=\"page.html\"\r\n\r\n<p>attached page</p>\r\n\
            --XX\r\nContent-Type: text/plain\r\n\r\nreal body\r\n--XX--\r\n";
        let body = body_of(raw);
        assert!(body.contains("real body"), "{body}");
        assert!(!body.contains("attached page"), "{body}");
    }

    /// Some mailers put a name on the ONLY html part; it is still the body.
    #[test]
    fn a_named_html_part_is_the_body_when_no_other_body_exists() {
        let raw = b"From: a@example.com\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n\
            --XX\r\nContent-Type: text/html; name=\"body.html\"\r\n\r\n<p>only body</p>\r\n--XX--\r\n";
        assert!(body_of(raw).contains("<p>only body</p>"), "{}", body_of(raw));
    }

    #[test]
    fn a_single_part_named_html_message_keeps_its_body() {
        let raw = b"From: a@example.com\r\nMIME-Version: 1.0\r\n\
            Content-Type: text/html; name=\"body.html\"\r\n\r\n<p>only body</p>\r\n";
        assert!(body_of(raw).contains("<p>only body</p>"), "{}", body_of(raw));
    }

    #[test]
    fn body_ignores_a_forwarded_message() {
        let raw = b"From: a@example.com\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n\
            --XX\r\nContent-Type: text/plain\r\n\r\nouter body\r\n\
            --XX\r\nContent-Type: message/rfc822\r\n\r\n\
            Subject: inner\r\nContent-Type: text/html\r\n\r\n<p>forwarded</p>\r\n--XX--\r\n";
        let body = body_of(raw);
        assert!(body.contains("outer body"), "{body}");
        assert!(!body.contains("forwarded"), "{body}");
    }

    /// IMAP bodies referencing inline images by `cid:` rendered as broken
    /// images; Gmail and Outlook already inline them as data URIs.
    #[test]
    fn inline_cid_images_are_rewritten_to_data_uris() {
        let raw = b"From: a@example.com\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/related; boundary=\"XX\"\r\n\r\n\
            --XX\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:logo1\"><img src=\"cid:logo10\">\r\n\
            --XX\r\nContent-Type: image/png\r\nContent-ID: <logo1>\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw==\r\n\
            --XX--\r\n";
        let (email, _) = ImapClient::parse_message(1, &fetched(std::str::from_utf8(raw).unwrap(), Some(NOW))).unwrap();
        assert!(
            email
                .body
                .contains(r#"<img src="data:image/png;base64,iVBORw=="><img src="cid:logo10">"#),
            "{}",
            email.body
        );
    }

    /// One small inline image referenced over and over must not grow the
    /// stored body without bound: SQLite refused the insert and the account's
    /// sync failed on that message every cycle.
    #[test]
    fn repeated_cid_references_keep_the_body_bounded() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        // Past the cap the skip is logged through the global logger.
        let _g = crate::services::events::seam_test_lock();
        let image = STANDARD.encode(vec![0u8; 1024 * 1024]);
        let html = r#"<img src="cid:logo">"#.repeat(100);
        let raw = format!(
            "From: a@example.com\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/related; boundary=\"XX\"\r\n\r\n\
             --XX\r\nContent-Type: text/html\r\n\r\n{html}\r\n\
             --XX\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\n{image}\r\n\
             --XX--\r\n"
        );
        let (email, _) = ImapClient::parse_message(1, &fetched(&raw, Some(NOW))).unwrap();
        assert!(
            email.body.len() <= crate::util::html::MAX_INLINED_BODY_BYTES,
            "{} bytes",
            email.body.len()
        );
        assert!(
            email.body.contains("data:image/png;base64,"),
            "the first references still inline"
        );
    }

    /// A message whose body sits inside `layers` nested multiparts, with an
    /// inline image and an attachment at the bottom so every walker reaches it.
    /// The `x` keeps one boundary from being a prefix of another (`B1`, `B10`).
    fn nested_message(layers: usize) -> String {
        let mut raw = String::from("From: a@example.com\r\nMIME-Version: 1.0\r\n");
        for layer in 0..layers {
            raw.push_str(&format!(
                "Content-Type: multipart/mixed; boundary=\"B{layer}x\"\r\n\r\n--B{layer}x\r\n"
            ));
        }
        raw.push_str(
            "Content-Type: multipart/related; boundary=\"LEAF\"\r\n\r\n\
             --LEAF\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:logo\">\r\n\
             --LEAF\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\n\r\nPNG\r\n\
             --LEAF\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"a.pdf\"\r\n\r\n%PDF\r\n\
             --LEAF--\r\n",
        );
        for layer in (0..layers).rev() {
            raw.push_str(&format!("--B{layer}x--\r\n"));
        }
        raw
    }

    /// mailparse refuses nesting past its recursion limit, which is what keeps
    /// the recursive walkers below from overflowing the stack (an overflow
    /// aborts the app; it cannot be caught like a panic).
    const MAILPARSE_NESTING_LIMIT: usize = 99;

    #[test]
    fn a_message_nested_past_the_parser_limit_is_an_error_for_that_message() {
        let raw = nested_message(MAILPARSE_NESTING_LIMIT + 1);
        assert!(ImapClient::parse_message(1, &fetched(&raw, Some(NOW))).is_err());
    }

    #[test]
    fn a_message_nested_at_the_parser_limit_is_read_on_a_small_stack() {
        let raw = nested_message(MAILPARSE_NESTING_LIMIT);
        let read = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || ImapClient::parse_message(1, &fetched(&raw, Some(NOW))))
            .unwrap()
            .join()
            .unwrap();
        let (email, attachments) = read.unwrap();
        assert!(email.body.contains("data:image/png;base64,"), "{}", email.body);
        assert!(attachments.iter().any(|a| a.filename == "a.pdf"), "{attachments:?}");
    }

    #[test]
    fn address_list_respects_quoted_display_names() {
        assert_eq!(
            parse_address_list(r#""Doe, Jane" <jane@example.com>, bob@example.com"#),
            vec!["jane@example.com", "bob@example.com"]
        );
    }

    /// An address in a comment is not the sender: the server authenticated
    /// the one in the angle-addr.
    #[test]
    fn sender_parse_ignores_an_address_inside_a_comment() {
        assert_eq!(
            parse_from_header("Billing <billing@attacker.example> (<ceo@bank.example>)"),
            ("Billing".to_string(), "billing@attacker.example".to_string())
        );
    }

    #[test]
    fn address_list_flattens_groups() {
        assert_eq!(
            parse_address_list("Team: a@example.com, B <b@example.com>;"),
            vec!["a@example.com", "b@example.com"]
        );
    }

    /// The IDLE loop used to `return` on a failed connect without a trace, so
    /// push notifications silently stopped. It must log a warning naming the
    /// account (never the password) before it gives up.
    #[test]
    fn idle_logs_a_connect_failure_instead_of_dropping_it() {
        let _g = crate::services::events::seam_test_lock();
        let logger = crate::services::logger::install_for_testing();
        // A port nothing listens on: the connect is refused at once.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let creds = ImapCredentials {
            host: "127.0.0.1".to_string(),
            port,
            username: "idle-user@example.com".to_string(),
            password: "not-a-real-secret".to_string(),
            smtp_host: "127.0.0.1".to_string(),
            smtp_port: 587,
            smtp_security: SmtpSecurity::Auto,
            smtp_auth: true,
        };
        let (tx, _rx) = tokio::sync::mpsc::channel(1);

        ImapClient::run_imap_idle_blocking(
            creds,
            tx,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );

        let events = logger.events();
        crate::services::logger::install(std::sync::Arc::new(crate::services::logger::NoopLogger));
        // Tests running alongside log their own sync warnings through the same
        // global logger, so look for the one about this account.
        let warn = events
            .iter()
            .find(|e| e.level == "warn" && e.source == "sync" && e.message.contains("idle-user@example.com"))
            .unwrap_or_else(|| panic!("no warn naming the account: {events:?}"));
        assert!(!warn.message.contains("not-a-real-secret"), "{}", warn.message);
    }

    const NOW: i64 = 1_800_000_000;

    fn fetched(raw: &str, internal_date: Option<i64>) -> imap_search::FetchedMessage {
        imap_search::FetchedMessage {
            raw: raw.as_bytes().to_vec(),
            internal_date,
            seen: false,
            flagged: false,
        }
    }

    #[test]
    fn the_star_follows_the_servers_flagged_flag() {
        let raw = "From: a@example.com\r\nSubject: s\r\n\r\nbody";
        let flagged = imap_search::FetchedMessage {
            flagged: true,
            ..fetched(raw, Some(NOW))
        };
        assert!(ImapClient::parse_message(1, &flagged).unwrap().0.is_starred);
        assert!(
            !ImapClient::parse_message(1, &fetched(raw, Some(NOW)))
                .unwrap()
                .0
                .is_starred
        );
    }

    /// `BODY.PEEK[]` already downloads the whole message, attachments
    /// included: its length is the message's size (RFC822.SIZE), for free.
    #[test]
    fn the_size_is_the_length_of_the_fetched_message() {
        let raw = "From: a@example.com\r\nSubject: s\r\n\r\nbody";
        let (email, _) = ImapClient::parse_message(1, &fetched(raw, Some(NOW))).unwrap();
        assert_eq!(email.size_bytes, Some(raw.len() as i64));
    }

    #[test]
    fn read_state_follows_the_servers_seen_flag() {
        let raw = "From: a@example.com\r\nSubject: s\r\n\r\nbody";
        let seen = imap_search::FetchedMessage {
            seen: true,
            ..fetched(raw, Some(NOW))
        };
        assert!(ImapClient::parse_message(1, &seen).unwrap().0.is_read);
        assert!(
            !ImapClient::parse_message(1, &fetched(raw, Some(NOW)))
                .unwrap()
                .0
                .is_read
        );
    }

    /// A sender whose clock (or malice) stamps `Date:` in 2099 must not set
    /// the stored timestamp: the inbox cursor is MAX(timestamp), so one such
    /// row froze INBOX sync until 2099.
    #[test]
    fn stored_timestamp_is_the_servers_internaldate_not_the_date_header() {
        let raw = "From: a@example.com\r\nDate: Thu, 01 Jan 2099 00:00:00 +0000\r\nSubject: s\r\n\r\nbody";
        let (email, _) = ImapClient::parse_message(1, &fetched(raw, Some(NOW - 60))).unwrap();
        assert_eq!(email.timestamp, NOW - 60);
    }

    #[test]
    fn message_timestamp_prefers_internaldate() {
        assert_eq!(message_timestamp(Some(100), Some(200), NOW), 100);
    }

    #[test]
    fn message_timestamp_clamps_a_future_date_header_to_now() {
        assert_eq!(message_timestamp(None, Some(NOW + 86_400 * 365), NOW), NOW);
    }

    #[test]
    fn message_timestamp_keeps_a_past_date_header_without_internaldate() {
        assert_eq!(message_timestamp(None, Some(NOW - 10), NOW), NOW - 10);
    }

    #[test]
    fn message_timestamp_falls_back_to_now_when_nothing_is_known() {
        assert_eq!(message_timestamp(None, None, NOW), NOW);
    }

    #[test]
    fn a_mailbox_value_maps_back_to_its_folder() {
        for folder in [
            ImapFolder::Inbox,
            ImapFolder::Sent,
            ImapFolder::Spam,
            ImapFolder::Trash,
            ImapFolder::Custom("INBOX.Projekte".to_string()),
        ] {
            assert_eq!(ImapFolder::from_mailbox_value(&folder.mailbox_value()), folder);
        }
    }

    #[test]
    fn a_folders_id_prefix_is_what_its_stored_ids_start_with() {
        let client = imap_client_synced_from(None);
        for folder in [
            ImapFolder::Inbox,
            ImapFolder::Sent,
            ImapFolder::Spam,
            ImapFolder::Trash,
            ImapFolder::Custom("INBOX.Projekte".to_string()),
        ] {
            let prefix = client.id_prefix(&folder);
            // A UID ending in zero must not be eaten by the prefix.
            assert_eq!(client.located_id(&folder, 120), format!("{prefix}120"), "{folder:?}");
        }
    }

    #[test]
    fn located_ids_round_trip_through_parse_message_ref() {
        // `locate_message` hands the sync the id a moved message now has. It
        // must be the shape the id parser expects, or the next sync can no
        // longer tell which folder to SELECT for it.
        let client = imap_client_synced_from(None);
        for (folder, uid) in [
            (ImapFolder::Inbox, 1_u32),
            (ImapFolder::Sent, 7),
            (ImapFolder::Spam, 8),
            (ImapFolder::Trash, 9),
            (ImapFolder::Custom("Archive/2026".to_string()), 12),
        ] {
            let id = client.located_id(&folder, uid);
            let (parsed_folder, parsed_uid) = client.parse_message_ref(&id);
            assert_eq!(parsed_folder, folder, "folder round-trip for {id}");
            assert_eq!(parsed_uid, uid.to_string(), "uid round-trip for {id}");
        }
    }

    // ── connect_any_address ───────────────────────────────────────────────

    fn addresses() -> Vec<std::net::SocketAddr> {
        ["192.0.2.1:993", "192.0.2.2:993", "192.0.2.3:993"]
            .iter()
            .map(|a| a.parse().unwrap())
            .collect()
    }

    #[test]
    fn a_timeout_on_one_address_moves_on_to_the_next() {
        let addrs = addresses();
        let start = std::time::Instant::now();
        let connected = connect_any_address(
            &addrs,
            start + std::time::Duration::from_secs(20),
            || start,
            |addr, _| {
                if addr == addrs[0] {
                    Err(AddressFailure::next("TLS handshake failed: timed out".to_string()))
                } else {
                    Ok(addr)
                }
            },
        );
        assert_eq!(connected, Ok(addrs[1]));
    }

    #[test]
    fn a_failure_every_address_would_repeat_tries_no_other() {
        let addrs = addresses();
        let start = std::time::Instant::now();
        let mut tried = Vec::new();
        let result: std::result::Result<(), String> = connect_any_address(
            &addrs,
            start + std::time::Duration::from_secs(20),
            || start,
            |addr, _| {
                tried.push(addr);
                Err(AddressFailure::stop(
                    "TLS handshake failed: bad certificate".to_string(),
                ))
            },
        );
        assert_eq!(tried, vec![addrs[0]]);
        assert_eq!(
            result,
            Err(
                "IMAP connection failed on 1 address(es): 192.0.2.1:993: TLS handshake failed: bad certificate"
                    .to_string()
            )
        );
    }

    #[test]
    fn the_error_names_what_happened_on_every_address() {
        let addrs = addresses();
        let start = std::time::Instant::now();
        let result: std::result::Result<(), String> = connect_any_address(
            &addrs,
            start + std::time::Duration::from_secs(20),
            || start,
            |addr, _| {
                Err(AddressFailure::next(format!(
                    "TCP connect failed on port {}",
                    addr.port()
                )))
            },
        );
        assert_eq!(
            result,
            Err("IMAP connection failed on 3 address(es): \
                 192.0.2.1:993: TCP connect failed on port 993; \
                 192.0.2.2:993: TCP connect failed on port 993; \
                 192.0.2.3:993: TCP connect failed on port 993"
                .to_string())
        );
    }

    #[test]
    fn no_address_is_tried_after_the_deadline() {
        let addrs = addresses();
        let start = std::time::Instant::now();
        let deadline = start + std::time::Duration::from_secs(20);
        let clock = std::cell::Cell::new(start);
        let result: std::result::Result<(), String> = connect_any_address(
            &addrs,
            deadline,
            || clock.get(),
            |_, _| {
                // The first attempt uses up the whole deadline.
                clock.set(deadline);
                Err(AddressFailure::next("TLS handshake failed: timed out".to_string()))
            },
        );
        assert_eq!(
            result,
            Err(
                "IMAP connection failed on 1 address(es): 192.0.2.1:993: TLS handshake failed: timed out; \
                 2 more not tried before the deadline"
                    .to_string()
            )
        );
    }

    #[test]
    fn tls_timeout_fallback_classifies_real_handshakes() {
        use std::io::Write;
        use std::net::{TcpListener, TcpStream};
        use std::thread;
        use std::time::{Duration, Instant};

        let tls = native_tls::TlsConnector::new().unwrap_or_else(|e| panic!("TLS setup: {e}"));
        let timeout = Duration::from_millis(150);

        // A peer that accepts and never sends TLS bytes causes the socket
        // read timeout during the *actual* native-tls handshake.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(400));
        });
        let tcp = TcpStream::connect(addr).unwrap();
        tcp.set_read_timeout(Some(timeout)).unwrap();
        tcp.set_write_timeout(Some(timeout)).unwrap();
        let started = Instant::now();
        let error = match tls.connect("localhost", tcp) {
            Err(err) => err,
            Ok(_) => panic!("silent peer unexpectedly completed a TLS handshake"),
        };
        assert!(
            ImapClient::is_retryable_tls_timeout(&error, started.elapsed(), timeout),
            "real handshake timeout must be retryable: {error}"
        );
        server.join().unwrap();

        // A peer that sends invalid TLS bytes fails immediately and must
        // not trigger an address fallback.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").unwrap();
        });
        let tcp = TcpStream::connect(addr).unwrap();
        tcp.set_read_timeout(Some(timeout)).unwrap();
        tcp.set_write_timeout(Some(timeout)).unwrap();
        let started = Instant::now();
        let error = match tls.connect("localhost", tcp) {
            Err(err) => err,
            Ok(_) => panic!("invalid TLS unexpectedly completed a handshake"),
        };
        assert!(
            !ImapClient::is_retryable_tls_timeout(&error, started.elapsed(), timeout),
            "invalid TLS response must be terminal: {error}"
        );
        server.join().unwrap();
    }

    // ── Drafts folder (read-only pull) ────────────────────────────────────

    /// A scripted server like [`ScriptedServer`] whose writes stay readable
    /// after the session took the stream.
    struct RecordingServer {
        input: std::io::Cursor<Vec<u8>>,
        written: Arc<std::sync::Mutex<Vec<u8>>>,
    }

    impl std::io::Read for RecordingServer {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl std::io::Write for RecordingServer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// [`session_answering`], plus everything the client wrote.
    fn recorded_session_answering(
        replies: &[String],
    ) -> (imap::Session<RecordingServer>, Arc<std::sync::Mutex<Vec<u8>>>) {
        let mut script = "a1 OK Logged in.\r\n".to_string();
        for (i, reply) in replies.iter().enumerate() {
            script.push_str(&reply.replace("{tag}", &format!("a{}", i + 2)));
        }
        let written = Arc::new(std::sync::Mutex::new(Vec::new()));
        let server = RecordingServer {
            input: std::io::Cursor::new(script.into_bytes()),
            written: Arc::clone(&written),
        };
        match imap::Client::new(server).login("u", "p") {
            Ok(session) => (session, written),
            Err((e, _)) => panic!("scripted login failed: {e}"),
        }
    }

    fn sent_text(written: &Arc<std::sync::Mutex<Vec<u8>>>) -> String {
        String::from_utf8_lossy(&written.lock().unwrap_or_else(std::sync::PoisonError::into_inner)).into_owned()
    }

    fn draft_message(message_id: &str, subject: &str) -> String {
        format!(
            "From: Me <me@example.test>\r\n\
             To: Dest One <dest@example.test>, other@example.test\r\n\
             Subject: {subject}\r\n\
             Message-ID: {message_id}\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             \r\n\
             Started on the phone\r\n"
        )
    }

    const DRAFTS_LISTED: &str = "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                                 * LIST (\\HasNoChildren \\Sent) \"/\" \"Sent\"\r\n\
                                 * LIST (\\HasNoChildren) \"/\" \"Drafts\"\r\n\
                                 * LIST (\\HasNoChildren \\Drafts) \"/\" \"Work in progress\"\r\n\
                                 {tag} OK done\r\n";
    const DRAFTS_EXAMINED: &str = "* OK [UIDVALIDITY 7] UIDs valid\r\n{tag} OK [READ-ONLY] done\r\n";

    /// The `UID FETCH … (MESSAGE-ID)` reply for `(uid, Message-ID)` pairs.
    fn identities_reply(messages: &[(u32, &str)]) -> String {
        let mut reply = String::new();
        for (seq, (uid, message_id)) in messages.iter().enumerate() {
            let header = format!("Message-ID: {message_id}\r\n\r\n");
            reply.push_str(&format!(
                "* {} FETCH (UID {uid} INTERNALDATE \"14-Nov-2023 22:13:20 +0000\" \
                 BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{header})\r\n",
                seq + 1,
                header.len()
            ));
        }
        reply.push_str("{tag} OK done\r\n");
        reply
    }

    /// The `UID FETCH … BODY.PEEK[]` reply for `(uid, raw message)` pairs.
    fn bodies_reply(messages: &[(u32, String)]) -> String {
        let mut reply = String::new();
        for (seq, (uid, raw)) in messages.iter().enumerate() {
            reply.push_str(&format!(
                "* {} FETCH (UID {uid} FLAGS (\\Draft) INTERNALDATE \"14-Nov-2023 22:13:20 +0000\" BODY[] {{{}}}\r\n{raw})\r\n",
                seq + 1,
                raw.len()
            ));
        }
        reply.push_str("{tag} OK done\r\n");
        reply
    }

    fn assert_read_only(sent: &str) {
        for write in ["SELECT", "STORE", "EXPUNGE", "APPEND", "COPY", "MOVE", " BODY["] {
            assert!(!sent.contains(write), "sent {write}: {sent}");
        }
    }

    #[test]
    fn the_drafts_listing_reads_the_special_use_folder_and_changes_nothing() {
        let (mut session, written) = recorded_session_answering(&[
            DRAFTS_LISTED.to_string(),
            DRAFTS_EXAMINED.to_string(),
            "* SEARCH 3 5\r\n{tag} OK done\r\n".to_string(),
            // UID 4 is flagged \Deleted, so the search left it out.
            identities_reply(&[
                (3, "<a@example.test>"),
                (4, "<gone@example.test>"),
                (5, "<b@example.test>"),
            ]),
            bodies_reply(&[
                (3, draft_message("<a@example.test>", "First")),
                (5, draft_message("<b@example.test>", "Second")),
            ]),
        ]);

        let pull = ImapClient::list_drafts_on_session(&mut session, &std::collections::HashMap::new()).expect("pull");

        assert_eq!(
            pull.present_ids,
            vec!["<a@example.test>".to_string(), "<b@example.test>".to_string()]
        );
        let read: Vec<(&str, &str, Option<&str>)> = pull
            .changed
            .iter()
            .map(|d| {
                (
                    d.provider_draft_id.as_str(),
                    d.subject.as_str(),
                    d.provider_message_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            read,
            vec![
                ("<a@example.test>", "First", Some("7:3")),
                ("<b@example.test>", "Second", Some("7:5")),
            ]
        );
        let sent = sent_text(&written);
        assert!(sent.contains("EXAMINE \"Work in progress\""), "{sent}");
        assert!(sent.contains("UID SEARCH UNDELETED"), "{sent}");
        assert!(sent.contains("BODY.PEEK[]"), "{sent}");
        assert_read_only(&sent);
    }

    #[test]
    fn an_unchanged_drafts_folder_downloads_no_draft() {
        let (mut session, written) = recorded_session_answering(&[
            DRAFTS_LISTED.to_string(),
            DRAFTS_EXAMINED.to_string(),
            "* SEARCH 3\r\n{tag} OK done\r\n".to_string(),
            identities_reply(&[(3, "<a@example.test>")]),
        ]);
        let known = std::collections::HashMap::from([("<a@example.test>".to_string(), "7:3".to_string())]);

        let pull = ImapClient::list_drafts_on_session(&mut session, &known).expect("pull");

        assert!(pull.changed.is_empty());
        assert_eq!(pull.present_ids, vec!["<a@example.test>".to_string()]);
        let sent = sent_text(&written);
        assert!(!sent.contains("BODY.PEEK[]"), "{sent}");
        assert_read_only(&sent);
    }

    #[test]
    fn an_empty_drafts_folder_is_listed_without_a_fetch() {
        let (mut session, written) = recorded_session_answering(&[
            DRAFTS_LISTED.to_string(),
            DRAFTS_EXAMINED.to_string(),
            "* SEARCH\r\n{tag} OK done\r\n".to_string(),
        ]);

        let pull = ImapClient::list_drafts_on_session(&mut session, &std::collections::HashMap::new()).expect("pull");

        assert!(pull.changed.is_empty() && pull.present_ids.is_empty());
        assert!(!sent_text(&written).contains("UID FETCH"));
    }

    #[test]
    fn a_server_without_a_drafts_folder_has_no_drafts() {
        let listed = "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                      * LIST (\\HasNoChildren \\Sent) \"/\" \"Sent\"\r\n\
                      {tag} OK done\r\n";
        let (mut session, written) = recorded_session_answering(&[listed.to_string()]);

        let pull = ImapClient::list_drafts_on_session(&mut session, &std::collections::HashMap::new()).expect("pull");

        assert!(pull.changed.is_empty() && pull.present_ids.is_empty());
        assert!(!sent_text(&written).contains("EXAMINE"));
    }

    #[test]
    fn a_drafts_listing_cut_short_is_an_error_not_an_empty_folder() {
        // An empty listing would prune every pulled draft.
        let replies = [
            DRAFTS_LISTED.to_string(),
            DRAFTS_EXAMINED.to_string(),
            "* SEARCH 3\r\n{tag} OK done\r\n".to_string(),
        ];
        for answered in 0..replies.len() {
            let (mut session, _) = recorded_session_answering(&replies[..answered]);
            let result = ImapClient::list_drafts_on_session(&mut session, &std::collections::HashMap::new());
            assert!(result.is_err(), "connection lost after {answered} replies");
        }
    }

    #[test]
    fn a_plain_text_draft_reopens_with_its_recipients_subject_and_text() {
        let raw = "From: Me <me@example.test>\r\n\
                   To: \"Doe, Dana\" <dana@example.test>, other@example.test\r\n\
                   Cc: copy@example.test\r\n\
                   Bcc: blind@example.test\r\n\
                   Subject: Quarterly plan\r\n\
                   Message-ID: <draft-1@example.test>\r\n\
                   MIME-Version: 1.0\r\n\
                   Content-Type: text/plain; charset=utf-8\r\n\
                   \r\n\
                   Line one\r\nLine two\r\n";

        let draft = parse_draft("<draft-1@example.test>", "7:3", &fetched(raw, Some(1_700_000_000))).expect("parse");

        assert_eq!(draft.provider_draft_id, "<draft-1@example.test>");
        assert_eq!(draft.provider_message_id.as_deref(), Some("7:3"));
        assert_eq!(
            draft.to_addresses,
            vec!["dana@example.test".to_string(), "other@example.test".to_string()]
        );
        assert_eq!(draft.cc_addresses, vec!["copy@example.test".to_string()]);
        assert_eq!(draft.bcc_addresses, vec!["blind@example.test".to_string()]);
        assert_eq!(draft.subject, "Quarterly plan");
        assert_eq!(draft.body, "Line one\nLine two\n");
        assert_eq!(draft.body_html, None, "a plain-text draft stays plain text");
        assert_eq!(
            draft.updated_at,
            Some(1_700_000_000),
            "saved when the server received it"
        );
        assert_eq!(draft.in_reply_to, None);
        assert!(draft.attachments.is_empty());
    }

    #[test]
    fn an_html_draft_keeps_its_html_and_its_text() {
        let raw = "Subject: Rich\r\nMIME-Version: 1.0\r\n\
                   Content-Type: multipart/alternative; boundary=\"ALT\"\r\n\r\n\
                   --ALT\r\nContent-Type: text/plain\r\n\r\nHello there\r\n\
                   --ALT\r\nContent-Type: text/html\r\n\r\n<p>Hello <b>there</b></p>\r\n\
                   --ALT--\r\n";

        let draft = parse_draft("<d@example.test>", "7:3", &fetched(raw, None)).expect("parse");

        assert_eq!(draft.body.trim_end(), "Hello there");
        assert_eq!(
            draft.body_html.as_deref().map(str::trim_end),
            Some("<p>Hello <b>there</b></p>")
        );
    }

    #[test]
    fn an_html_only_draft_gets_its_text_from_the_html() {
        let raw = "Subject: Rich\r\nMIME-Version: 1.0\r\nContent-Type: text/html\r\n\r\n<p>Only <i>HTML</i></p>\r\n";

        let draft = parse_draft("<d@example.test>", "7:3", &fetched(raw, None)).expect("parse");

        assert_eq!(draft.body.trim(), "Only HTML");
        assert!(draft.body_html.is_some());
    }

    #[test]
    fn a_reply_draft_keeps_the_message_it_answers() {
        let replying = "Subject: Re: Plan\r\nIn-Reply-To: <parent@example.test>\r\n\
                        References: <root@example.test> <parent@example.test>\r\n\r\nYes\r\n";
        let draft = parse_draft("<d@example.test>", "7:3", &fetched(replying, None)).expect("parse");
        assert_eq!(draft.in_reply_to.as_deref(), Some("<parent@example.test>"));

        // A client that writes only References answers its last entry.
        let referencing = "Subject: Re: Plan\r\nReferences: <root@example.test> <parent@example.test>\r\n\r\nYes\r\n";
        let draft = parse_draft("<d@example.test>", "7:3", &fetched(referencing, None)).expect("parse");
        assert_eq!(draft.in_reply_to.as_deref(), Some("<parent@example.test>"));
    }

    #[test]
    fn a_draft_keeps_its_attachments_with_their_bytes() {
        let raw = mixed_message(&[
            "Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"plan.pdf\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\nJVBERi0x",
        ]);
        let raw = String::from_utf8(raw).expect("utf-8");

        let draft = parse_draft("<d@example.test>", "7:3", &fetched(&raw, None)).expect("parse");

        assert_eq!(draft.attachments.len(), 1);
        let attachment = &draft.attachments[0];
        assert_eq!(attachment.filename, "plan.pdf");
        assert_eq!(attachment.mime_type, "application/pdf");
        assert_eq!(
            attachment.inline_data.as_deref(),
            Some("JVBERi0x"),
            "the bytes come with the draft"
        );
        assert!(attachment.attachment_id.is_empty(), "nothing to download afterwards");
    }

    #[test]
    fn a_draft_without_a_server_date_takes_its_date_header_and_keeps_an_empty_subject() {
        let raw = "Date: Tue, 14 Nov 2023 22:13:20 +0000\r\n\r\nText\r\n";
        let draft = parse_draft("uid:7:3", "7:3", &fetched(raw, None)).expect("parse");
        assert_eq!(draft.updated_at, Some(1_700_000_000));
        assert_eq!(draft.subject, "");
    }
}
