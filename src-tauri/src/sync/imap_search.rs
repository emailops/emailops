//! Tolerant handling of untagged IMAP responses that `imap` 2.4.1 parses too
//! strictly.
//!
//! `imap::Session::uid_search`, `::select` and `::uid_fetch` all fail the
//! *entire* command when the server interleaves any untagged response their
//! typed parser does not specifically expect (`parse_ids` / `parse_mailbox` /
//! `parse_fetches`, respectively). Each has its own allowlist — e.g.
//! `parse_ids`'s `handle_unilateral` only tolerates `STATUS`, `RECENT`,
//! `FLAGS`, `EXISTS` and `EXPUNGE` — and anything outside it, most commonly an
//! unsolicited `* n FETCH (FLAGS (\Seen) UID n)` emitted when another client
//! touches the same mailbox, is turned into
//! `Error::Parse(ParseError::Unexpected(_))`, which renders as the opaque
//! *"Encountered unexpected parse response"*.
//!
//! RFC 3501 §7 is explicit that "the client MUST be prepared to accept any
//! response at all times", so the strictness is a bug in the client library,
//! not a server fault. This module works around each command differently,
//! chosen by how safe it is to bypass the typed parser for that command:
//!
//! - [`uid_search`]: reads the raw response and picks out `* SEARCH` lines
//!   itself. Safe because a SEARCH response is plain whitespace-separated
//!   decimal ids — no literals, nothing that needs protocol-aware parsing.
//! - [`select`]: reads the raw response and checks only for the tagged
//!   completion, discarding the untagged `Mailbox` payload (UIDVALIDITY,
//!   UIDNEXT, flags, …) unparsed. Safe because none of this codebase's
//!   `select_folder_blocking` callers use that payload — they only care
//!   whether SELECT succeeded.
//! - [`uid_fetch_body`]: still calls the crate's typed `uid_fetch` (and
//!   therefore its literal-boundary-aware parsing of the message body — the
//!   one piece of this bug class it is not safe to hand-roll, since getting a
//!   `{n}` byte count wrong risks silently truncating or corrupting email
//!   content), but retries on `ParseError::Unexpected`. The interleave is a
//!   race against another client mutating the mailbox at that instant, so an
//!   immediate retry essentially never repeats it.
//!
//! - [`uid_store_seen`]: sends the command raw and checks only the tagged
//!   completion, for the same reason as [`select`].
//!
//! - [`uid_fetch_flags`]: reads the raw response and picks out the UID and
//!   FLAGS of each FETCH line itself — like SEARCH, a FLAGS-only reply has no
//!   literals.
//!
//! - [`examine_uid_validity`]: raw, like [`select`], but it keeps the one
//!   response code it is after.
//!
//! - [`advertises`]: reads the raw `CAPABILITY` reply and picks out its atoms
//!   itself. The crate's parser rejects the whole reply over a space before
//!   CRLF, which a real server sends (issue #243).
//!
//! `imap` is our fork of 2.4.1 (see `docs/DECISIONS.md`). A line its parser
//! rejects stays in the raw response, which is where the readers above find it,
//! and fails a typed command only once the whole response has been read, so the
//! session stays usable. [`describe_error`] reports such a line masked.
//!
//! Every body fetch here goes out as [`FETCH_BODY_PEEK`]. Read its docs before
//! changing the attribute: the non-`PEEK` form mutates the user's mailbox.

use std::io::{Read, Write};

use crate::models::error::{AppError, Result};

/// Run `UID SEARCH <query>` on an open session, tolerating any untagged
/// response the server interleaves.
///
/// Use this instead of [`imap::Session::uid_search`] — see the module docs for
/// why that method fails whole syncs. `run_command_and_read_response` still
/// turns a tagged `NO`/`BAD` into an `Err`, so reaching the parser means the
/// server reported the search as successful and its result is authoritative
/// (including "no matches").
pub(crate) fn uid_search<T: Read + Write>(session: &mut imap::Session<T>, query: &str) -> Result<Vec<u32>> {
    let raw = session
        .run_command_and_read_response(format!("UID SEARCH {query}"))
        .map_err(|e| AppError::SyncError(format!("IMAP SEARCH failed: {}", describe_error(&e))))?;

    let parsed = parse_search_response(&raw);

    // Interleaved untagged responses are ordinary protocol traffic, so they are
    // dropped silently — a chatty server emits them on most syncs and logging
    // each one would only bury the output panel.
    //
    // A search that returned no result line *and* something we could not
    // classify is a different matter: it is not a genuine empty mailbox, and
    // treating it as one is how a sync silently stops fetching mail.
    if !parsed.saw_search_line {
        if let Some(line) = parsed.ignored.first() {
            return Err(AppError::SyncError(format!(
                "IMAP SEARCH returned no result line; server said: {}",
                truncate_for_error(line)
            )));
        }
    }

    Ok(parsed.ids)
}

/// SELECT a mailbox, tolerating any untagged response the server interleaves.
/// See the module docs for why this bypasses the crate's typed `Mailbox`
/// parsing rather than making it lenient.
pub(crate) fn select<T: Read + Write>(session: &mut imap::Session<T>, mailbox_name: &str) -> Result<()> {
    let quoted = quote_mailbox("SELECT", mailbox_name)?;
    session
        .run_command_and_read_response(format!("SELECT {quoted}"))
        .map(|_| ())
        .map_err(|e| AppError::SyncError(format!("IMAP SELECT failed: {}", describe_error(&e))))
}

/// Pure: `Ok(false)` when the server refused the mailbox, an error when the
/// answer could not be obtained at all. A refusal that carries an RFC 5530 code
/// other than `NONEXISTENT` (`UNAVAILABLE`, `INUSE`…) says why the mailbox did
/// not open right now, not that it is missing.
fn select_outcome(outcome: std::result::Result<(), imap::Error>) -> Result<bool> {
    match outcome {
        Ok(()) => Ok(true),
        Err(imap::Error::No(reason)) if !reason.starts_with('[') || reason.starts_with("[NONEXISTENT]") => Ok(false),
        Err(e) => Err(AppError::SyncError(format!(
            "IMAP SELECT failed: {}",
            describe_error(&e)
        ))),
    }
}

/// [`select`] for callers that treat a missing folder as an empty one: a
/// connection that dropped must not look like a mailbox with nothing in it.
pub(crate) fn select_if_exists<T: Read + Write>(session: &mut imap::Session<T>, mailbox_name: &str) -> Result<bool> {
    let quoted = quote_mailbox("SELECT", mailbox_name)?;
    select_outcome(
        session
            .run_command_and_read_response(format!("SELECT {quoted}"))
            .map(|_| ()),
    )
}

/// Open a mailbox read-only and report its `UIDVALIDITY`.
///
/// UIDs are only meaningful together with this value (RFC 3501 §2.3.1.1): when
/// a server rebuilds a mailbox it hands out a new one, and every UID stored
/// before then may now name a different message — or none. `None` when the
/// server did not send the response code, which RFC 3501 allows only for a
/// mailbox without persistent UIDs.
///
/// `EXAMINE` rather than `SELECT` because this is a pure probe: it must not
/// clear `\Recent` or take a write lock. Raw for the same reason as
/// [`select`].
pub(crate) fn examine_uid_validity<T: Read + Write>(
    session: &mut imap::Session<T>,
    mailbox_name: &str,
) -> Result<Option<u32>> {
    let quoted = quote_mailbox("EXAMINE", mailbox_name)?;
    let raw = session
        .run_command_and_read_response(format!("EXAMINE {quoted}"))
        .map_err(|e| AppError::SyncError(format!("IMAP EXAMINE failed: {}", describe_error(&e))))?;
    Ok(parse_uid_validity(&raw))
}

/// The `UIDNEXT` of a mailbox that is not the selected one: every UID the
/// mailbox hands out from now on is at least this (RFC 3501 §2.3.1.1). `None`
/// when the reply does not carry it. Raw for the same reason as [`select`].
pub(crate) fn status_uid_next<T: Read + Write>(
    session: &mut imap::Session<T>,
    mailbox_name: &str,
) -> Result<Option<u32>> {
    let quoted = quote_mailbox("STATUS", mailbox_name)?;
    let raw = session
        .run_command_and_read_response(format!("STATUS {quoted} (UIDNEXT)"))
        .map_err(|e| AppError::SyncError(format!("IMAP STATUS failed: {}", describe_error(&e))))?;
    Ok(parse_status_uid_next(&raw))
}

/// The `UIDNEXT` value of the `* STATUS` line of a raw response. It is read
/// from the last parenthesised list of the line, the attribute list: a quoted
/// mailbox name before it may hold anything.
fn parse_status_uid_next(raw: &[u8]) -> Option<u32> {
    String::from_utf8_lossy(raw).lines().find_map(|line| {
        let rest = strip_keyword(line.strip_prefix('*')?.trim_start(), "STATUS")?;
        let (_, attributes) = rest.rsplit_once('(')?;
        let mut words = attributes.trim_end().trim_end_matches(')').split_whitespace();
        while let Some(name) = words.next() {
            let value = words.next()?;
            if name.eq_ignore_ascii_case("UIDNEXT") {
                return value.parse().ok();
            }
        }
        None
    })
}

/// Find the `[UIDVALIDITY n]` response code among the untagged lines of a
/// `SELECT` / `EXAMINE` response.
pub(crate) fn parse_uid_validity(raw: &[u8]) -> Option<u32> {
    let text = String::from_utf8_lossy(raw);
    let (_, after) = split_once_ignore_ascii_case(&text, "[UIDVALIDITY ")?;
    after.split(']').next()?.trim().parse::<u32>().ok()
}

/// What identifies one message of a mailbox independently of its UID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FetchedIdentity {
    pub uid: u32,
    /// The RFC 5322 `Message-ID` header, trimmed the way the sync stores it.
    pub message_id: Option<String>,
    /// The server's INTERNALDATE, epoch seconds.
    pub internal_date: Option<i64>,
}

/// List every message of the selected mailbox as `(UID, Message-ID,
/// INTERNALDATE)` — what lets stored rows be matched to their new UIDs after a
/// `UIDVALIDITY` change. One command for the whole mailbox; only the one
/// header field travels, and `.PEEK` keeps the fetch from marking anything
/// read (see [`FETCH_BODY_PEEK`]).
///
/// The header comes back as a literal, so this goes through the crate's typed
/// parser with the same retry as [`uid_fetch_body`].
pub(crate) fn uid_fetch_identities<T: Read + Write>(session: &mut imap::Session<T>) -> Result<Vec<FetchedIdentity>> {
    uid_fetch_identities_in(session, "1:*")
}

/// [`uid_fetch_identities`] for the messages of `uid_set` only. A UID the
/// mailbox does not hold is simply absent from the answer.
pub(crate) fn uid_fetch_identities_in<T: Read + Write>(
    session: &mut imap::Session<T>,
    uid_set: &str,
) -> Result<Vec<FetchedIdentity>> {
    let mut last_err: Option<imap::Error> = None;
    for attempt in 1..=FETCH_RETRY_ATTEMPTS {
        match session.uid_fetch(uid_set, "(UID INTERNALDATE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])") {
            Ok(messages) => {
                return Ok(messages
                    .iter()
                    .filter_map(|fetch| {
                        Some(FetchedIdentity {
                            uid: fetch.uid?,
                            message_id: fetch.header().and_then(message_id_in_header),
                            internal_date: fetch.internal_date().map(|d| d.timestamp()),
                        })
                    })
                    .collect());
            }
            Err(imap::Error::Parse(imap::error::ParseError::Unexpected(_))) if attempt < FETCH_RETRY_ATTEMPTS => {}
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    Err(AppError::SyncError(format!(
        "IMAP FETCH failed: {}",
        last_err
            .map(|e| describe_error(&e))
            .unwrap_or_else(|| "server kept returning interleaved responses".to_string())
    )))
}

/// The `Message-ID` value in a fetched header block, trimmed exactly like the
/// value the message parser stores, so the two compare equal.
fn message_id_in_header(header: &[u8]) -> Option<String> {
    use mailparse::MailHeaderMap;
    let (headers, _) = mailparse::parse_headers(header).ok()?;
    headers
        .get_first_value("Message-ID")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// `UID COPY <uid_set> <mailbox>` with the mailbox quoted. imap 2.4.1's own
/// `uid_copy` sends the name raw (its `uid_mv` quotes it), so the COPY-based
/// move fallback failed on any folder name with a space or quote.
pub(crate) fn uid_copy<T: Read + Write>(
    session: &mut imap::Session<T>,
    uid_set: &str,
    mailbox_name: &str,
) -> Result<()> {
    let quoted = quote_mailbox("COPY", mailbox_name)?;
    session
        .run_command_and_check_ok(format!("UID COPY {uid_set} {quoted}"))
        .map_err(|e| AppError::SyncError(format!("IMAP COPY to '{mailbox_name}' failed: {}", describe_error(&e))))
}

/// Set or clear `\Seen` on one message: `UID STORE <uid> ±FLAGS.SILENT (\Seen)`.
///
/// Goes out as a raw command rather than through the crate's `uid_store`,
/// which parses the reply as FETCH data and so fails on any interleaved
/// untagged response (see the module docs). `.SILENT` asks the server not to
/// echo the new flags; a server that echoes them anyway is tolerated. A UID
/// the mailbox no longer holds is not an error in IMAP — the command succeeds
/// and changes nothing.
pub(crate) fn uid_store_seen<T: Read + Write>(session: &mut imap::Session<T>, uid: u32, seen: bool) -> Result<()> {
    uid_store_flag(session, uid, "\\Seen", seen)
}

/// Set or clear `\Flagged` — the star — on one message, the same way as
/// [`uid_store_seen`].
pub(crate) fn uid_store_flagged<T: Read + Write>(
    session: &mut imap::Session<T>,
    uid: u32,
    flagged: bool,
) -> Result<()> {
    uid_store_flag(session, uid, "\\Flagged", flagged)
}

/// Set or clear `\\Deleted` on every message of `uid_set`, the same way as
/// [`uid_store_seen`]. Only an expunge then removes them.
pub(crate) fn uid_store_deleted<T: Read + Write>(
    session: &mut imap::Session<T>,
    uid_set: &str,
    on: bool,
) -> Result<()> {
    let sign = if on { '+' } else { '-' };
    session
        .run_command_and_check_ok(format!("UID STORE {uid_set} {sign}FLAGS.SILENT (\\Deleted)"))
        .map_err(|e| AppError::SyncError(format!("IMAP STORE failed: {}", describe_error(&e))))
}

fn uid_store_flag<T: Read + Write>(session: &mut imap::Session<T>, uid: u32, flag: &str, on: bool) -> Result<()> {
    let sign = if on { '+' } else { '-' };
    session
        .run_command_and_check_ok(format!("UID STORE {uid} {sign}FLAGS.SILENT ({flag})"))
        .map_err(|e| AppError::SyncError(format!("IMAP STORE failed: {}", describe_error(&e))))
}

/// Render a mailbox name as an IMAP quoted string. A raw line break would let
/// the name inject a second command, so it is rejected before the wire.
fn quote_mailbox(command: &str, mailbox_name: &str) -> Result<String> {
    quoted_string(mailbox_name).ok_or_else(|| {
        AppError::SyncError(format!(
            "IMAP {command} rejected: mailbox name contains a line break or NUL"
        ))
    })
}

/// Whether `command_line` is a `SEARCH` / `UID SEARCH` on message content: a
/// key the server can only answer by reading the messages (RFC 3501 §6.4.4:
/// `BCC`, `BODY`, `CC`, `FROM`, `HEADER`, `SUBJECT`, `TEXT`, `TO`), unlike
/// flags, dates, sizes and UIDs, which its index holds.
pub(crate) fn is_content_search(command_line: &[u8]) -> bool {
    const CONTENT_KEYS: [&str; 8] = ["BCC", "BODY", "CC", "FROM", "HEADER", "SUBJECT", "TEXT", "TO"];
    let first_line = command_line.split(|&b| b == b'\n').next().unwrap_or_default();
    let line = String::from_utf8_lossy(first_line);
    // The first word is the tag.
    let mut words = line.split_whitespace().skip(1);
    let mut command = words.next();
    if command.is_some_and(|w| w.eq_ignore_ascii_case("UID")) {
        command = words.next();
    }
    command.is_some_and(|w| w.eq_ignore_ascii_case("SEARCH"))
        && words.any(|w| CONTENT_KEYS.iter().any(|key| w.eq_ignore_ascii_case(key)))
}

/// The `UID SEARCH` key that finds a message by its `Message-ID` header.
/// `None` when the value cannot be sent: the header is sender-controlled, and
/// a line break in it would end the command and run the rest as a second one.
pub(crate) fn message_id_search_key(message_id: &str) -> Option<String> {
    quoted_string(message_id).map(|quoted| format!("HEADER Message-ID {quoted}"))
}

/// `value` as an RFC 3501 quoted string, `\` and `"` escaped. `None` when it
/// holds a CR, LF or NUL, which a quoted string cannot carry.
fn quoted_string(value: &str) -> Option<String> {
    if value.contains(['\r', '\n', '\0']) {
        return None;
    }
    Some(format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// The FETCH attribute used for every body download.
///
/// **`.PEEK` is load-bearing, not a style choice.** RFC 3501 §6.4.5: `RFC822`
/// is "functionally equivalent to `BODY[]`", and fetching a body section
/// without `.PEEK` "implicitly sets the `\Seen` flag". Requesting `RFC822` (as
/// this module did until the fix) therefore marked every message the sync
/// downloaded as read *on the server* — in the user's phone, their webmail and
/// every other client — and nothing here records what was unread beforehand, so
/// there is no undo. A first backfill of a large mailbox wiped the unread state
/// of the whole account.
///
/// `Fetch::body()` reads both `BODY[]` and `RFC822` responses, so the parser is
/// indifferent; only the request changes.
///
/// `FLAGS` carries the read state (`\Seen`); `INTERNALDATE` rides along because it — not the sender-controlled `Date:`
/// header — is the timestamp the incremental cursor can trust.
const FETCH_BODY_PEEK: &str = "(UID FLAGS INTERNALDATE BODY.PEEK[])";

/// One message as the server returned it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FetchedMessage {
    /// The full RFC 5322 bytes.
    pub raw: Vec<u8>,
    /// The server's INTERNALDATE (arrival time), epoch seconds. `None` when
    /// the server omitted it or sent an unparseable value.
    pub internal_date: Option<i64>,
    /// Whether the server reports `\Seen` — the message's read state.
    pub seen: bool,
    /// Whether the server reports `\Flagged` — the message's star.
    pub flagged: bool,
}

impl FetchedMessage {
    fn from_fetch(fetch: &imap::types::Fetch) -> Option<Self> {
        Some(Self {
            raw: fetch.body()?.to_vec(),
            internal_date: fetch.internal_date().map(|d| d.timestamp()),
            seen: fetch.flags().contains(&imap::types::Flag::Seen),
            flagged: fetch.flags().contains(&imap::types::Flag::Flagged),
        })
    }
}

/// How many times to retry `UID FETCH … BODY.PEEK[]` after the typed parser
/// rejects an interleaved untagged response before giving up. See the module
/// docs for why this is a retry rather than a reimplementation.
const FETCH_RETRY_ATTEMPTS: u32 = 3;

/// Fetch the raw message body of `uid` without marking it read on the server
/// (see [`FETCH_BODY_PEEK`]), retrying past interleaved-response failures. See
/// the module docs for the tradeoff behind this approach.
pub(crate) fn uid_fetch_body<T: Read + Write>(session: &mut imap::Session<T>, uid: u32) -> Result<FetchedMessage> {
    let mut last_err: Option<imap::Error> = None;
    for attempt in 1..=FETCH_RETRY_ATTEMPTS {
        match session.uid_fetch(uid.to_string(), FETCH_BODY_PEEK) {
            Ok(messages) => {
                return messages
                    .iter()
                    .next()
                    .and_then(FetchedMessage::from_fetch)
                    .ok_or_else(|| AppError::NotFound(format!("IMAP UID {uid}: body not found")));
            }
            // Interleaved untagged responses are ordinary protocol traffic
            // (see the module docs) — not logged, for the same reason
            // `uid_search` doesn't log its ignored lines: a chatty server
            // would bury the output panel on most syncs.
            Err(imap::Error::Parse(imap::error::ParseError::Unexpected(_))) if attempt < FETCH_RETRY_ATTEMPTS => {}
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    Err(AppError::SyncError(format!(
        "IMAP FETCH failed: {}",
        last_err
            .map(|e| describe_error(&e))
            .unwrap_or_else(|| "server kept returning interleaved responses".to_string())
    )))
}

/// Fetch the bodies of `uids` in **one** `UID FETCH`, keyed by UID.
///
/// The sync loop pulls messages in chunks of twenty; fetching them one command
/// at a time costs a round trip each, and (before this) a whole TCP + TLS
/// handshake and LOGIN each, which is what made IMAP sync slow and what made
/// servers with login throttling start refusing connections mid-sync.
///
/// A UID the server does not return is simply absent from the map rather than
/// an error for the whole chunk: messages get deleted between SEARCH and FETCH,
/// and one gap must not cost the other nineteen. Retries follow the same rule
/// as [`uid_fetch_body`] — an interleaved untagged response makes the crate
/// reject an otherwise good reply, so the command is re-issued.
pub(crate) fn uid_fetch_body_batch<T: Read + Write>(
    session: &mut imap::Session<T>,
    uids: &[u32],
) -> Result<std::collections::HashMap<u32, FetchedMessage>> {
    if uids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }

    let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let mut last_err: Option<imap::Error> = None;
    for attempt in 1..=FETCH_RETRY_ATTEMPTS {
        match session.uid_fetch(&set, FETCH_BODY_PEEK) {
            Ok(messages) => {
                let mut bodies = std::collections::HashMap::with_capacity(uids.len());
                for fetch in messages.iter() {
                    if let (Some(uid), Some(message)) = (fetch.uid, FetchedMessage::from_fetch(fetch)) {
                        bodies.insert(uid, message);
                    }
                }
                return Ok(bodies);
            }
            Err(imap::Error::Parse(imap::error::ParseError::Unexpected(_))) if attempt < FETCH_RETRY_ATTEMPTS => {}
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    Err(AppError::SyncError(format!(
        "IMAP FETCH failed: {}",
        last_err
            .map(|e| describe_error(&e))
            .unwrap_or_else(|| "server kept returning interleaved responses".to_string())
    )))
}

/// Most UIDs named in one `UID FETCH … (UID FLAGS)`. Keeps the command line
/// well under the ~8 KB many servers cap a line at.
const FLAGS_FETCH_CHUNK: usize = 200;

/// The system flags the state refresh reads for one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MessageFlags {
    /// `\Seen`: read.
    pub seen: bool,
    /// `\Flagged`: starred.
    pub flagged: bool,
}

/// Read the `\Seen` / `\Flagged` state of `uids` in the selected mailbox,
/// keyed by UID.
///
/// A UID the mailbox no longer holds is simply absent from the result — that
/// absence is the signal the caller is after (the message was deleted or moved
/// in another client), not an error.
///
/// Goes out raw and is parsed by [`parse_flags_response`]: a FLAGS-only reply
/// carries no literals, so there is nothing protocol-aware to get wrong, and
/// the crate's typed `uid_fetch` would fail the whole command on any
/// interleaved untagged response (see the module docs).
pub(crate) fn uid_fetch_flags<T: Read + Write>(
    session: &mut imap::Session<T>,
    uids: &[u32],
) -> Result<std::collections::HashMap<u32, MessageFlags>> {
    let mut seen_by_uid = std::collections::HashMap::with_capacity(uids.len());
    for chunk in uids.chunks(FLAGS_FETCH_CHUNK) {
        let set = chunk.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let raw = session
            .run_command_and_read_response(format!("UID FETCH {set} (UID FLAGS)"))
            .map_err(|e| AppError::SyncError(format!("IMAP FETCH FLAGS failed: {}", describe_error(&e))))?;
        // An unsolicited FETCH about some other message must not be read as an
        // answer about one of ours.
        seen_by_uid.extend(
            parse_flags_response(&raw)
                .into_iter()
                .filter(|(uid, _)| chunk.contains(uid)),
        );
    }
    Ok(seen_by_uid)
}

/// Scan the untagged lines of a `FETCH (UID FLAGS)` response for
/// `(uid, flags)` pairs. Lines that are not FETCH data, or that carry no
/// UID or no FLAGS list, are skipped: without both there is nothing to say
/// about a stored message.
pub(crate) fn parse_flags_response(raw: &[u8]) -> Vec<(u32, MessageFlags)> {
    let text = String::from_utf8_lossy(raw);
    text.split("\r\n")
        .flat_map(|l| l.split('\n'))
        .filter_map(|line| {
            let data = line.trim().strip_prefix('*')?;
            let (_, attributes) = split_once_ignore_ascii_case(data, " FETCH (")?;
            let (_, after_uid) = split_once_ignore_ascii_case(attributes, "UID ")?;
            let uid = after_uid
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|digits| digits.parse::<u32>().ok())?;
            let (_, after_flags) = split_once_ignore_ascii_case(attributes, "FLAGS (")?;
            let flags = after_flags.split(')').next()?;
            let has = |name: &str| flags.split_whitespace().any(|flag| flag.eq_ignore_ascii_case(name));
            Some((
                uid,
                MessageFlags {
                    seen: has("\\Seen"),
                    flagged: has("\\Flagged"),
                },
            ))
        })
        .collect()
}

/// `str::split_once` with an ASCII-case-insensitive needle.
fn split_once_ignore_ascii_case<'a>(haystack: &'a str, needle: &str) -> Option<(&'a str, &'a str)> {
    // ASCII-only lowering keeps byte offsets identical to the original.
    let at = haystack.to_ascii_lowercase().find(&needle.to_ascii_lowercase())?;
    Some((&haystack[..at], &haystack[at + needle.len()..]))
}

/// Outcome of scanning the untagged portion of a `SEARCH` response.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchResponse {
    /// Message ids (UIDs for `UID SEARCH`), sorted ascending and deduplicated.
    pub ids: Vec<u32>,
    /// Whether at least one untagged `* SEARCH` line was present. A compliant
    /// server always sends one — bare (`* SEARCH\r\n`) when nothing matched.
    pub saw_search_line: bool,
    /// Untagged lines that were not `* SEARCH` results, kept verbatim for
    /// diagnostics. Never surfaced wholesale to the user.
    pub ignored: Vec<String>,
}

/// Scan the untagged lines of a `SEARCH` response.
///
/// `raw` is what `Session::run_command_and_read_response` returns: every
/// untagged line of the response, with the tagged completion line already
/// stripped. A tagged `NO`/`BAD` has already been turned into an `Err` by the
/// caller, so reaching this function means the server executed the search.
///
/// Lines are split on CRLF. A literal (`{n}`) payload inside an interleaved
/// response would therefore be scanned as if it were response lines; during a
/// `SEARCH` no server sends unsolicited literals, and the worst case is an
/// extra entry in `ignored`.
pub(crate) fn parse_search_response(raw: &[u8]) -> SearchResponse {
    let text = String::from_utf8_lossy(raw);
    let mut out = SearchResponse::default();

    for line in text.split("\r\n").flat_map(|l| l.split('\n')) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match search_ids_in_line(line) {
            Some(ids) => {
                out.saw_search_line = true;
                out.ids.extend(ids);
            }
            None => out.ignored.push(line.to_string()),
        }
    }

    out.ids.sort_unstable();
    out.ids.dedup();
    out
}

/// Parse one untagged line, returning its ids when it is a `* SEARCH` result
/// line and `None` for every other response.
fn search_ids_in_line(line: &str) -> Option<Vec<u32>> {
    let rest = line.strip_prefix('*')?.trim_start();
    let rest = strip_keyword(rest, "SEARCH")?;

    let mut ids = Vec::new();
    for token in rest.split_whitespace() {
        // RFC 4551 appends a `(MODSEQ n)` trailer to the SEARCH response when
        // the search used a MODSEQ key. Anything parenthesised ends the ids.
        if token.starts_with('(') {
            break;
        }
        match token.parse::<u32>() {
            Ok(id) => ids.push(id),
            // A non-numeric token means this is not a plain result line after
            // all (e.g. a future extension). Keep what we read and let the
            // caller see the line in `ignored`.
            Err(_) => return None,
        }
    }
    Some(ids)
}

/// Consume `keyword` case-insensitively when it is followed by whitespace or
/// the end of the line, returning the remainder. `None` when the line starts
/// with a different (or longer) atom — `SEARCHRES` must not match `SEARCH`.
fn strip_keyword<'a>(input: &'a str, keyword: &str) -> Option<&'a str> {
    let (head, tail) = input.split_at_checked(keyword.len())?;
    if !head.eq_ignore_ascii_case(keyword) {
        return None;
    }
    if tail.is_empty() || tail.starts_with(char::is_whitespace) {
        Some(tail)
    } else {
        None
    }
}

/// How a server line looks with its text masked, which is all a log line or
/// a bug report may carry: a rejected line can hold a folder name, and one that
/// is no response at all can be message text. Letters become `A`/`a` and digits
/// `9`; punctuation and spacing stay, since that is usually what the parser
/// tripped on, and so does the response keyword, which is protocol. Only the
/// first line, and a bounded part of it.
pub(crate) fn rejected_line_shape(line: &[u8]) -> String {
    let first = line.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let first = first.strip_suffix(b"\r").unwrap_or(first);
    let text = String::from_utf8_lossy(first);
    let shape = match split_at_keyword(&text) {
        Some((before, keyword, after)) => format!("{}{keyword}{}", mask_text(before), mask_text(after)),
        None => mask_text(&text),
    };
    truncate_for_error(&shape)
}

/// Split an untagged line around its response keyword: `* KEYWORD …` or
/// `* 12 KEYWORD …`, in capitals.
fn split_at_keyword(line: &str) -> Option<(&str, &str, &str)> {
    let rest = line
        .strip_prefix("* ")?
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ');
    let (before, rest) = line.split_at(line.len() - rest.len());
    let (keyword, after) = rest.split_at(rest.find(' ').unwrap_or(rest.len()));
    (!keyword.is_empty() && keyword.bytes().all(|byte| byte.is_ascii_uppercase())).then_some((before, keyword, after))
}

fn mask_text(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            c if c.is_uppercase() => 'A',
            c if c.is_alphabetic() => 'a',
            c if c.is_numeric() => '9',
            ' '..='~' => c,
            _ => '?',
        })
        .collect()
}

/// `e` for a log line or an error message. A rejected line is the only evidence
/// of what a server really sends, so its masked shape goes along. A socket
/// timeout reads as one, not as the OS error behind it.
pub(crate) fn describe_error(e: &imap::Error) -> String {
    match e {
        imap::Error::Parse(imap::error::ParseError::Invalid(line)) => {
            format!("{e} (server sent {:?})", rejected_line_shape(line))
        }
        // How an expired socket timeout surfaces: WouldBlock on Unix ("os
        // error 11" on Linux), TimedOut on Windows.
        imap::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
            "timed out waiting for the server".to_string()
        }
        _ => e.to_string(),
    }
}

/// Whether the server advertises `capability`. A failed `CAPABILITY` counts as
/// not advertised: every caller has a plain IMAP4rev1 path.
pub(crate) fn advertises<T: Read + Write>(session: &mut imap::Session<T>, capability: &str) -> bool {
    match session.run_command_and_read_response("CAPABILITY") {
        Ok(raw) => response_advertises(&raw, capability),
        Err(e) => {
            crate::services::logger::log(
                "debug",
                "sync",
                format!("IMAP CAPABILITY failed: {}", describe_error(&e)),
            );
            false
        }
    }
}

/// Whether a `* CAPABILITY` line of the raw response lists `capability`, as a
/// whole atom and in any case. Capability atoms hold no literals.
fn response_advertises(raw: &[u8], capability: &str) -> bool {
    String::from_utf8_lossy(raw)
        .lines()
        .filter_map(|line| strip_keyword(line.strip_prefix('*')?.trim_start(), "CAPABILITY"))
        .flat_map(str::split_whitespace)
        .any(|atom| atom.eq_ignore_ascii_case(capability))
}

/// Shorten a server response line for inclusion in a user-facing error.
/// Server text can echo mailbox names, so only a bounded prefix is kept.
pub(crate) fn truncate_for_error(line: &str) -> String {
    const MAX: usize = 120;
    let mut end = MAX.min(line.len());
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    if end < line.len() {
        format!("{}…", &line[..end])
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn select_outcome_tells_a_missing_folder_from_a_failure_to_find_out() {
        assert!(matches!(select_outcome(Ok(())), Ok(true)));
        assert!(matches!(
            select_outcome(Err(imap::Error::No("no such mailbox".into()))),
            Ok(false)
        ));
        assert!(matches!(
            select_outcome(Err(imap::Error::No("[NONEXISTENT] Unknown Mailbox".into()))),
            Ok(false)
        ));
        for failure in [
            imap::Error::ConnectionLost,
            imap::Error::Bad("try later".into()),
            imap::Error::Io(std::io::Error::from(std::io::ErrorKind::TimedOut)),
            imap::Error::No("[UNAVAILABLE] Try again later".into()),
            imap::Error::No("[INUSE] Mailbox is locked".into()),
        ] {
            assert!(select_outcome(Err(failure)).is_err());
        }
    }

    use super::*;

    /// Everything the client wrote to the socket, shared with the test so it
    /// can assert on the exact command that went out. Most tests only care
    /// about the response, but the fetch attribute is itself the behaviour
    /// under test — `BODY[]`/`RFC822` mutate `\Seen` server-side and
    /// `BODY.PEEK[]` does not, and the difference is invisible in the reply.
    #[derive(Clone, Default)]
    struct SentCommands(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl SentCommands {
        fn text(&self) -> String {
            let guard = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            String::from_utf8_lossy(&guard).into_owned()
        }
    }

    /// A canned IMAP server: hands back `script` on reads and records writes.
    /// Enough to drive `Client::login` + one command, which is all these tests
    /// need to exercise the real `imap` crate's response handling.
    struct ScriptedStream {
        script: std::io::Cursor<Vec<u8>>,
        sent: SentCommands,
    }

    impl ScriptedStream {
        fn new(script: &str, sent: SentCommands) -> Self {
            Self {
                script: std::io::Cursor::new(script.as_bytes().to_vec()),
                sent,
            }
        }
    }

    impl Read for ScriptedStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.script.read(buf)
        }
    }

    impl Write for ScriptedStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.sent
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// `login` consumes tag `a1`, so the first command under test answers to
    /// `a2`, the second (if any, concatenated in `remaining`) to `a3`, etc.
    fn session_for(remaining: &str) -> imap::Session<ScriptedStream> {
        recorded_session_for(remaining).0
    }

    /// As [`session_for`], plus the log of everything written to the socket.
    fn recorded_session_for(remaining: &str) -> (imap::Session<ScriptedStream>, SentCommands) {
        let script = format!("a1 OK Logged in.\r\n{remaining}");
        let sent = SentCommands::default();
        match imap::Client::new(ScriptedStream::new(&script, sent.clone())).login("u", "p") {
            Ok(session) => (session, sent),
            Err((e, _)) => panic!("scripted login failed: {e}"),
        }
    }

    /// The reported bug, reproduced against the real crate: an unsolicited
    /// FETCH interleaved with the results makes `Session::uid_search` fail the
    /// whole command with "Encountered unexpected parse response".
    #[test]
    fn the_crate_search_still_rejects_an_interleaved_fetch() {
        let response = "* SEARCH 1 2 3\r\n\
                        * 7 FETCH (FLAGS (\\Seen) UID 91)\r\n\
                        a2 OK Search completed.\r\n";
        let err = match session_for(response).uid_search("ALL") {
            Ok(ids) => panic!("expected the crate to reject this response, got {ids:?}"),
            Err(e) => e.to_string(),
        };
        assert_eq!(err, "Encountered unexpected parse response");
    }

    /// …and the same response goes through our path intact.
    #[test]
    fn lenient_uid_search_survives_an_interleaved_fetch() {
        let response = "* SEARCH 1 2 3\r\n\
                        * 7 FETCH (FLAGS (\\Seen) UID 91)\r\n\
                        a2 OK Search completed.\r\n";
        let ids = match uid_search(&mut session_for(response), "ALL") {
            Ok(ids) => ids,
            Err(e) => panic!("lenient search failed: {e}"),
        };
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn lenient_uid_search_reports_an_empty_mailbox_as_empty() {
        let response = "* SEARCH\r\na2 OK Search completed.\r\n";
        assert_eq!(uid_search(&mut session_for(response), "ALL").ok(), Some(vec![]));
    }

    #[test]
    fn lenient_uid_search_propagates_a_tagged_no() {
        let response = "a2 NO [SERVERBUG] Internal error\r\n";
        let err = match uid_search(&mut session_for(response), "ALL") {
            Ok(ids) => panic!("expected a failure, got {ids:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP SEARCH failed"), "got: {err}");
    }

    #[test]
    fn lenient_uid_search_errors_rather_than_reporting_a_bogus_empty_result() {
        // No `* SEARCH` line at all, but the server did say something: this is
        // not an empty mailbox, and pretending it is would silently halt sync.
        let response = "* 7 FETCH (FLAGS (\\Seen))\r\na2 OK Search completed.\r\n";
        let err = match uid_search(&mut session_for(response), "ALL") {
            Ok(ids) => panic!("expected a failure, got {ids:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("no result line"), "got: {err}");
    }

    /// The same bug class, reproduced against `Session::select`: an
    /// unsolicited FETCH mid-SELECT makes the crate reject the whole command.
    #[test]
    fn the_crate_select_still_rejects_an_interleaved_fetch() {
        let response = "* 12 EXISTS\r\n\
                        * 7 FETCH (FLAGS (\\Seen) UID 91)\r\n\
                        a2 OK [READ-WRITE] Select completed.\r\n";
        let err = match session_for(response).select("INBOX") {
            Ok(mailbox) => panic!("expected the crate to reject this response, got {mailbox:?}"),
            Err(e) => e.to_string(),
        };
        assert_eq!(err, "Encountered unexpected parse response");
    }

    #[test]
    fn lenient_select_survives_an_interleaved_fetch() {
        let response = "* 12 EXISTS\r\n\
                        * 7 FETCH (FLAGS (\\Seen) UID 91)\r\n\
                        a2 OK [READ-WRITE] Select completed.\r\n";
        assert!(select(&mut session_for(response), "INBOX").is_ok());
    }

    #[test]
    fn lenient_select_propagates_a_tagged_no() {
        let response = "a2 NO Mailbox does not exist\r\n";
        let err = match select(&mut session_for(response), "Nonexistent") {
            Ok(()) => panic!("expected a failure"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP SELECT failed"), "got: {err}");
    }

    #[test]
    fn lenient_select_rejects_a_mailbox_name_with_a_line_break() {
        // A raw newline in the mailbox name would let it inject a second IMAP
        // command; reject it before it ever reaches the wire.
        let err = match select(&mut session_for("a2 OK done\r\n"), "INBOX\r\nA2 LOGOUT") {
            Ok(()) => panic!("expected a failure"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("line break"), "got: {err}");
    }

    #[test]
    fn lenient_select_quotes_and_escapes_the_mailbox_name() {
        // A folder literally named `Alice's "Inbox"` must round-trip through
        // IMAP's quoted-string escaping without breaking the command.
        let mut session = session_for("a2 OK done\r\n");
        assert!(select(&mut session, "Alice's \"Inbox\"").is_ok());
    }

    /// imap 2.4.1's `uid_copy` sends the mailbox name raw (unlike `uid_mv`),
    /// so the non-MOVE fallback broke on any folder with a space or quote.
    #[test]
    fn uid_copy_quotes_and_escapes_the_target_mailbox() {
        let (mut session, sent) = recorded_session_for("a2 OK Copy completed.\r\n");
        assert!(uid_copy(&mut session, "7", "Projects/Q3 \"Plan\"").is_ok());
        assert!(
            sent.text().contains("UID COPY 7 \"Projects/Q3 \\\"Plan\\\"\"\r\n"),
            "sent: {}",
            sent.text()
        );
    }

    #[test]
    fn uid_copy_rejects_a_mailbox_name_with_a_line_break() {
        let err = match uid_copy(&mut session_for("a2 OK done\r\n"), "7", "INBOX\r\nA2 LOGOUT") {
            Ok(()) => panic!("expected a failure"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("line break"), "got: {err}");
    }

    #[test]
    fn a_mailbox_name_with_a_nul_is_rejected() {
        let err = match uid_copy(&mut session_for("a2 OK done\r\n"), "7", "INBOX\0") {
            Ok(()) => panic!("expected a failure"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("NUL"), "got: {err}");
    }

    #[test]
    fn a_message_id_search_key_is_an_escaped_quoted_string() {
        for (message_id, key) in [
            ("<m@example.com>", r#"HEADER Message-ID "<m@example.com>""#),
            (r#"<"m"@example.com>"#, r#"HEADER Message-ID "<\"m\"@example.com>""#),
            (r"<m\n@example.com>", r#"HEADER Message-ID "<m\\n@example.com>""#),
        ] {
            assert_eq!(message_id_search_key(message_id).as_deref(), Some(key), "{message_id}");
        }
    }

    /// The Message-ID is sender-controlled: a raw line break would end the
    /// `UID SEARCH` line and run the rest of the value as a second command.
    #[test]
    fn a_message_id_no_quoted_string_can_carry_has_no_search_key() {
        for message_id in [
            "<m@example.com>\r\nz1 EXPUNGE",
            "<m@example.com>\nz1 EXPUNGE",
            "<m@example.com>\rz1 EXPUNGE",
            "<m@example.com>\0",
        ] {
            assert_eq!(message_id_search_key(message_id), None, "{message_id:?}");
        }
    }

    #[test]
    fn marking_read_adds_the_seen_flag_without_asking_for_a_fetch_reply() {
        let (mut session, sent) = recorded_session_for("a2 OK Store completed.\r\n");
        assert!(uid_store_seen(&mut session, 91, true).is_ok());
        assert!(
            sent.text().contains("UID STORE 91 +FLAGS.SILENT (\\Seen)\r\n"),
            "sent: {}",
            sent.text()
        );
    }

    #[test]
    fn marking_unread_removes_the_seen_flag() {
        let (mut session, sent) = recorded_session_for("a2 OK Store completed.\r\n");
        assert!(uid_store_seen(&mut session, 91, false).is_ok());
        assert!(
            sent.text().contains("UID STORE 91 -FLAGS.SILENT (\\Seen)\r\n"),
            "sent: {}",
            sent.text()
        );
    }

    /// Servers that ignore `.SILENT`, or another client touching the mailbox,
    /// interleave a FETCH; the crate's typed `uid_store` rejects that.
    #[test]
    fn a_flag_store_survives_an_interleaved_fetch() {
        let response = "* 7 FETCH (FLAGS (\\Seen) UID 91)\r\na2 OK Store completed.\r\n";
        assert!(uid_store_seen(&mut session_for(response), 91, true).is_ok());
    }

    #[test]
    fn a_refused_flag_store_is_an_error() {
        // A read-only mailbox: the push did not happen and must be retried.
        let err = match uid_store_seen(&mut session_for("a2 NO [READ-ONLY] Mailbox is read-only\r\n"), 91, true) {
            Ok(()) => panic!("expected a failure"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP STORE failed"), "got: {err}");
    }

    /// The same bug class, reproduced against `Session::uid_fetch`: an
    /// unsolicited SEARCH mid-FETCH makes the crate reject the whole command,
    /// even though the FETCH data itself parsed fine.
    #[test]
    fn the_crate_fetch_still_rejects_an_interleaved_search() {
        let response = "* 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                        * SEARCH 1 2\r\n\
                        a2 OK Fetch completed.\r\n";
        let err = match session_for(response).uid_fetch("91", "RFC822") {
            Ok(fetches) => panic!("expected the crate to reject this response, got {fetches:?}"),
            Err(e) => e.to_string(),
        };
        assert_eq!(err, "Encountered unexpected parse response");
    }

    /// RFC 3501 §6.4.5: `RFC822` is "functionally equivalent to `BODY[]`", and
    /// fetching a body section without `.PEEK` "implicitly sets the `\Seen`
    /// flag". Syncing therefore used to mark every downloaded message as read
    /// on the server — in the user's phone, their webmail and every other
    /// client — with no way to restore what was unread before.
    ///
    /// The reply is identical either way, so nothing but the issued command can
    /// catch this.
    #[test]
    fn single_fetch_does_not_mark_the_message_read_on_the_server() {
        let response = "* 1 FETCH (UID 91 BODY[] {5}\r\nhello)\r\n\
                        a2 OK Fetch completed.\r\n";
        let (mut session, sent) = recorded_session_for(response);
        assert!(uid_fetch_body(&mut session, 91).is_ok());

        let sent = sent.text();
        assert!(sent.contains("BODY.PEEK[]"), "fetch must use BODY.PEEK[]; sent: {sent}");
        assert!(
            !sent.contains("RFC822"),
            "a non-PEEK body fetch sets \\Seen server-side; sent: {sent}"
        );
    }

    /// The batch path is where the damage scales: it is the one the backfill
    /// uses, twenty messages at a time.
    #[test]
    fn batch_fetch_does_not_mark_the_messages_read_on_the_server() {
        let response = "* 1 FETCH (UID 91 BODY[] {5}\r\nhello)\r\n\
                        * 2 FETCH (UID 92 BODY[] {5}\r\nworld)\r\n\
                        a2 OK Fetch completed.\r\n";
        let (mut session, sent) = recorded_session_for(response);
        assert!(uid_fetch_body_batch(&mut session, &[91, 92]).is_ok());

        let sent = sent.text();
        assert!(sent.contains("BODY.PEEK[]"), "fetch must use BODY.PEEK[]; sent: {sent}");
        assert!(
            !sent.contains("RFC822"),
            "a non-PEEK body fetch sets \\Seen server-side; sent: {sent}"
        );
    }

    /// `Fetch::body()` accepts `BODY[]` and `RFC822` alike, so switching the
    /// request attribute must not change what the parser hands back.
    #[test]
    fn a_peeked_body_section_parses_the_same_as_rfc822() {
        let response = "* 1 FETCH (UID 91 BODY[] {5}\r\nhello)\r\n\
                        a2 OK Fetch completed.\r\n";
        let body = match uid_fetch_body(&mut session_for(response), 91) {
            Ok(body) => body,
            Err(e) => panic!("peeked fetch failed: {e}"),
        };
        assert_eq!(body.raw, b"hello");
    }

    /// The sender's `Date:` header is attacker/clock-skew controlled; the
    /// server's INTERNALDATE (arrival time) is what the sync cursor must use,
    /// so it has to be requested alongside the body.
    #[test]
    fn batch_fetch_requests_and_returns_the_internaldate() {
        let response = "* 1 FETCH (UID 91 INTERNALDATE \"17-Jul-1996 02:44:25 -0700\" BODY[] {5}\r\nhello)\r\n\
                        a2 OK Fetch completed.\r\n";
        let (mut session, sent) = recorded_session_for(response);
        let fetched = match uid_fetch_body_batch(&mut session, &[91]) {
            Ok(fetched) => fetched,
            Err(e) => panic!("batch fetch failed: {e}"),
        };

        assert!(sent.text().contains("INTERNALDATE"), "sent: {}", sent.text());
        let message = fetched.get(&91).expect("uid 91 fetched");
        assert_eq!(message.raw, b"hello");
        // 1996-07-17T09:44:25Z
        assert_eq!(message.internal_date, Some(837_596_665));
    }

    /// The sync used to hard-code every IMAP message as unread; the server's
    /// `\Seen` flag is the truth and has to be fetched with the body.
    #[test]
    fn batch_fetch_requests_flags_and_reports_seen_state() {
        let response = "* 1 FETCH (UID 91 FLAGS (\\Seen \\Answered) BODY[] {5}\r\nhello)\r\n\
                        * 2 FETCH (UID 92 FLAGS () BODY[] {5}\r\nworld)\r\n\
                        a2 OK Fetch completed.\r\n";
        let (mut session, sent) = recorded_session_for(response);
        let fetched = match uid_fetch_body_batch(&mut session, &[91, 92]) {
            Ok(fetched) => fetched,
            Err(e) => panic!("batch fetch failed: {e}"),
        };

        assert!(sent.text().contains("FLAGS"), "sent: {}", sent.text());
        assert!(fetched.get(&91).expect("uid 91").seen);
        assert!(!fetched.get(&92).expect("uid 92").seen);
    }

    #[test]
    fn single_fetch_returns_the_internaldate() {
        let response = "* 1 FETCH (UID 91 INTERNALDATE \"17-Jul-1996 02:44:25 -0700\" BODY[] {5}\r\nhello)\r\n\
                        a2 OK Fetch completed.\r\n";
        let fetched = match uid_fetch_body(&mut session_for(response), 91) {
            Ok(fetched) => fetched,
            Err(e) => panic!("fetch failed: {e}"),
        };
        assert_eq!(fetched.internal_date, Some(837_596_665));
    }

    #[test]
    fn batch_fetch_returns_every_body_from_a_single_command() {
        // One round trip for the whole chunk: the point of the batch fetch.
        let response = "* 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                        * 2 FETCH (UID 92 RFC822 {5}\r\nworld)\r\n\
                        a2 OK Fetch completed.\r\n";
        let bodies = match uid_fetch_body_batch(&mut session_for(response), &[91, 92]) {
            Ok(bodies) => bodies,
            Err(e) => panic!("batch fetch failed: {e}"),
        };
        assert_eq!(bodies.get(&91).map(|m| m.raw.as_slice()), Some(&b"hello"[..]));
        assert_eq!(bodies.get(&92).map(|m| m.raw.as_slice()), Some(&b"world"[..]));
    }

    #[test]
    fn batch_fetch_retries_past_an_interleaved_response() {
        // Same leniency as the single-UID fetch: an unsolicited untagged line
        // makes the crate reject the whole command, so we re-issue it.
        let response = "* 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                        * SEARCH 1 2\r\n\
                        a2 OK Fetch completed.\r\n\
                        * 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                        a3 OK Fetch completed.\r\n";
        let bodies = match uid_fetch_body_batch(&mut session_for(response), &[91]) {
            Ok(bodies) => bodies,
            Err(e) => panic!("batch fetch failed: {e}"),
        };
        assert_eq!(bodies.get(&91).map(|m| m.raw.as_slice()), Some(&b"hello"[..]));
    }

    #[test]
    fn batch_fetch_omits_a_uid_the_server_did_not_return() {
        // A message deleted between SEARCH and FETCH: the rest of the chunk
        // must still land, with the gap reported per message by the caller.
        let response = "* 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                        a2 OK Fetch completed.\r\n";
        let bodies = match uid_fetch_body_batch(&mut session_for(response), &[91, 92]) {
            Ok(bodies) => bodies,
            Err(e) => panic!("batch fetch failed: {e}"),
        };
        assert_eq!(bodies.len(), 1);
        assert!(!bodies.contains_key(&92));
    }

    #[test]
    fn batch_fetch_of_nothing_issues_no_command() {
        // `UID FETCH ` with an empty set is a protocol error — and the session
        // here is scripted to answer nothing, so a command would hang or fail.
        let bodies = match uid_fetch_body_batch(&mut session_for(""), &[]) {
            Ok(bodies) => bodies,
            Err(e) => panic!("empty batch fetch failed: {e}"),
        };
        assert!(bodies.is_empty());
    }

    #[test]
    fn batch_fetch_propagates_a_tagged_no_without_retrying() {
        let response = "a2 NO [SERVERBUG] Internal error\r\n";
        let err = match uid_fetch_body_batch(&mut session_for(response), &[91]) {
            Ok(bodies) => panic!("expected a failure, got {bodies:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP FETCH failed"), "got: {err}");
    }

    #[test]
    fn uid_fetch_body_retries_past_an_interleaved_search_and_returns_the_body() {
        let response = "* 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                        * SEARCH 1 2\r\n\
                        a2 OK Fetch completed.\r\n\
                        * 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                        a3 OK Fetch completed.\r\n";
        let body = match uid_fetch_body(&mut session_for(response), 91) {
            Ok(body) => body,
            Err(e) => panic!("expected the retry to succeed, got: {e}"),
        };
        assert_eq!(body.raw, b"hello");
    }

    #[test]
    fn uid_fetch_body_gives_up_after_exhausting_its_retries() {
        let failing = "* 1 FETCH (UID 91 RFC822 {5}\r\nhello)\r\n\
                       * SEARCH 1 2\r\n\
                       aN OK Fetch completed.\r\n";
        // FETCH_RETRY_ATTEMPTS attempts, tags a2..a4.
        let script: String = (2..=4).map(|tag| failing.replace("aN", &format!("a{tag}"))).collect();
        let err = match uid_fetch_body(&mut session_for(&script), 91) {
            Ok(body) => panic!("expected every attempt to fail, got {body:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP FETCH failed"), "got: {err}");
    }

    #[test]
    fn uid_fetch_body_propagates_a_tagged_no_without_retrying() {
        let response = "a2 NO [SERVERBUG] Internal error\r\n";
        let err = match uid_fetch_body(&mut session_for(response), 91) {
            Ok(body) => panic!("expected a failure, got {body:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP FETCH failed"), "got: {err}");
    }

    #[test]
    fn uid_fetch_body_reports_a_missing_body_as_not_found() {
        let response = "* 1 FETCH (UID 91 FLAGS (\\Seen))\r\na2 OK Fetch completed.\r\n";
        let err = match uid_fetch_body(&mut session_for(response), 91) {
            Ok(body) => panic!("expected a failure, got {body:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("body not found"), "got: {err}");
    }

    #[test]
    fn uid_validity_is_read_from_the_examine_response() {
        let raw = b"* 172 EXISTS\r\n\
                    * 1 RECENT\r\n\
                    * OK [UNSEEN 12] Message 12 is first unseen\r\n\
                    * OK [UIDVALIDITY 3857529045] UIDs valid\r\n\
                    * OK [UIDNEXT 4392] Predicted next UID\r\n\
                    * FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n";
        assert_eq!(parse_uid_validity(raw), Some(3_857_529_045));
    }

    #[test]
    fn uid_validity_parsing_is_case_insensitive_and_tolerates_a_bare_code() {
        assert_eq!(parse_uid_validity(b"* ok [uidvalidity 7]\r\n"), Some(7));
    }

    #[test]
    fn a_response_without_uid_validity_has_none() {
        // UIDNEXT must not be mistaken for it, nor a value that is not a UID.
        assert_eq!(parse_uid_validity(b"* OK [UIDNEXT 4392] next\r\n* 3 EXISTS\r\n"), None);
        assert_eq!(parse_uid_validity(b"* OK [UIDVALIDITY abc] nope\r\n"), None);
        assert_eq!(parse_uid_validity(b"* OK [UIDVALIDITY 4294967296] too big\r\n"), None);
        assert_eq!(parse_uid_validity(b""), None);
    }

    #[test]
    fn examine_reads_uid_validity_without_selecting_read_write() {
        let response = "* 3 EXISTS\r\n\
                        * OK [UIDVALIDITY 42] UIDs valid\r\n\
                        a2 OK [READ-ONLY] Examine completed.\r\n";
        let (mut session, sent) = recorded_session_for(response);
        let validity = match examine_uid_validity(&mut session, "Projects/Q3") {
            Ok(validity) => validity,
            Err(e) => panic!("examine failed: {e}"),
        };

        assert_eq!(validity, Some(42));
        assert!(
            sent.text().contains("EXAMINE \"Projects/Q3\"\r\n"),
            "sent: {}",
            sent.text()
        );
    }

    #[test]
    fn examine_survives_an_interleaved_fetch_and_propagates_a_tagged_no() {
        let response = "* 7 FETCH (FLAGS (\\Seen) UID 91)\r\n\
                        * OK [UIDVALIDITY 42] UIDs valid\r\n\
                        a2 OK Examine completed.\r\n";
        assert_eq!(
            examine_uid_validity(&mut session_for(response), "INBOX").ok(),
            Some(Some(42))
        );

        let err = match examine_uid_validity(&mut session_for("a2 NO Mailbox does not exist\r\n"), "Gone") {
            Ok(validity) => panic!("expected a failure, got {validity:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP EXAMINE failed"), "got: {err}");
    }

    #[test]
    fn identities_carry_the_uid_message_id_and_arrival_time_of_every_message() {
        let with_id = "Message-ID: <a@example.com>\r\n\r\n";
        let without_id = "\r\n";
        let response = format!(
            "* 1 FETCH (UID 5 INTERNALDATE \"17-Jul-1996 02:44:25 -0700\" BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{with_id})\r\n\
             * 2 FETCH (UID 9 BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{without_id})\r\n\
             a2 OK Fetch completed.\r\n",
            with_id.len(),
            without_id.len()
        );
        let (mut session, sent) = recorded_session_for(&response);
        let identities = match uid_fetch_identities(&mut session) {
            Ok(identities) => identities,
            Err(e) => panic!("identity fetch failed: {e}"),
        };

        let sent = sent.text();
        assert!(sent.contains("UID FETCH 1:* "), "sent: {sent}");
        assert!(
            sent.contains("BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]"),
            "a non-PEEK header fetch would mark the whole folder read; sent: {sent}"
        );
        assert_eq!(
            identities,
            vec![
                FetchedIdentity {
                    uid: 5,
                    message_id: Some("<a@example.com>".to_string()),
                    internal_date: Some(837_596_665),
                },
                FetchedIdentity {
                    uid: 9,
                    message_id: None,
                    internal_date: None,
                },
            ]
        );
    }

    #[test]
    fn an_empty_mailbox_has_no_identities() {
        let identities = match uid_fetch_identities(&mut session_for("a2 OK Fetch completed.\r\n")) {
            Ok(identities) => identities,
            Err(e) => panic!("identity fetch failed: {e}"),
        };
        assert!(identities.is_empty());
    }

    #[test]
    fn a_refused_identity_fetch_is_an_error() {
        let err = match uid_fetch_identities(&mut session_for("a2 NO [SERVERBUG] Internal error\r\n")) {
            Ok(identities) => panic!("expected a failure, got {identities:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP FETCH failed"), "got: {err}");
    }

    fn flags(seen: bool, flagged: bool) -> MessageFlags {
        MessageFlags { seen, flagged }
    }

    #[test]
    fn starring_adds_the_flagged_flag_and_unstarring_removes_it() {
        let (mut session, sent) = recorded_session_for("a2 OK Store completed.\r\na3 OK Store completed.\r\n");
        assert!(uid_store_flagged(&mut session, 91, true).is_ok());
        assert!(uid_store_flagged(&mut session, 91, false).is_ok());
        let text = sent.text();
        assert!(
            text.contains("UID STORE 91 +FLAGS.SILENT (\\Flagged)\r\n"),
            "sent: {text}"
        );
        assert!(
            text.contains("UID STORE 91 -FLAGS.SILENT (\\Flagged)\r\n"),
            "sent: {text}"
        );
    }

    #[test]
    fn a_fetched_body_reports_the_flagged_state() {
        let response = "* 1 FETCH (UID 91 FLAGS (\\Flagged) BODY[] {5}\r\nhello)\r\n\
                        a2 OK Fetch completed.\r\n";
        let fetched = match uid_fetch_body_batch(&mut session_for(response), &[91]) {
            Ok(fetched) => fetched,
            Err(e) => panic!("batch fetch failed: {e}"),
        };
        let message = fetched.get(&91).expect("uid 91");
        assert!(message.flagged);
        assert!(!message.seen);
    }

    #[test]
    fn flags_are_read_per_uid_in_either_attribute_order() {
        let raw = b"* 1 FETCH (UID 91 FLAGS (\\Seen \\Answered))\r\n\
                    * 2 FETCH (FLAGS () UID 92)\r\n\
                    * 3 FETCH (FLAGS (\\Flagged) UID 93)\r\n";
        assert_eq!(
            parse_flags_response(raw),
            vec![
                (91, flags(true, false)),
                (92, flags(false, false)),
                (93, flags(false, true))
            ]
        );
    }

    #[test]
    fn flag_names_and_keywords_are_case_insensitive() {
        let raw = b"* 1 fetch (uid 7 flags (\\SEEN \\flagged))\r\n";
        assert_eq!(parse_flags_response(raw), vec![(7, flags(true, true))]);
    }

    #[test]
    fn a_keyword_that_merely_contains_seen_is_not_the_seen_flag() {
        let raw = b"* 1 FETCH (UID 7 FLAGS (NotSeen $Seen-later $Flagged-ish))\r\n";
        assert_eq!(parse_flags_response(raw), vec![(7, flags(false, false))]);
    }

    #[test]
    fn flag_lines_without_a_uid_or_without_flags_are_skipped() {
        let raw = b"* 4 FETCH (FLAGS (\\Seen))\r\n\
                    * 5 FETCH (UID 95)\r\n\
                    * 12 EXISTS\r\n\
                    * OK [UIDNEXT 4392] Predicted next UID\r\n";
        assert!(parse_flags_response(raw).is_empty());
    }

    #[test]
    fn a_flags_fetch_reports_the_uids_the_mailbox_still_holds() {
        // 92 was deleted in another client: the server just does not mention it.
        let response = "* 1 FETCH (UID 91 FLAGS (\\Seen))\r\n\
                        * 2 FETCH (UID 93 FLAGS ())\r\n\
                        a2 OK Fetch completed.\r\n";
        let (mut session, sent) = recorded_session_for(response);
        let flags = match uid_fetch_flags(&mut session, &[91, 92, 93]) {
            Ok(flags) => flags,
            Err(e) => panic!("flags fetch failed: {e}"),
        };

        assert!(
            sent.text().contains("UID FETCH 91,92,93 (UID FLAGS)\r\n"),
            "sent: {}",
            sent.text()
        );
        assert_eq!(flags.get(&91).map(|f| f.seen), Some(true));
        assert_eq!(flags.get(&93).map(|f| f.seen), Some(false));
        assert!(!flags.contains_key(&92));
    }

    #[test]
    fn a_flags_fetch_ignores_an_unsolicited_fetch_about_another_message() {
        let response = "* 9 FETCH (UID 500 FLAGS (\\Seen))\r\n\
                        * 1 FETCH (UID 91 FLAGS ())\r\n\
                        a2 OK Fetch completed.\r\n";
        let flags = match uid_fetch_flags(&mut session_for(response), &[91]) {
            Ok(flags) => flags,
            Err(e) => panic!("flags fetch failed: {e}"),
        };
        assert_eq!(flags.len(), 1);
        assert_eq!(flags.get(&91).map(|f| f.seen), Some(false));
    }

    #[test]
    fn a_flags_fetch_of_nothing_issues_no_command() {
        let flags = match uid_fetch_flags(&mut session_for(""), &[]) {
            Ok(flags) => flags,
            Err(e) => panic!("empty flags fetch failed: {e}"),
        };
        assert!(flags.is_empty());
    }

    #[test]
    fn a_refused_flags_fetch_is_an_error_not_a_mailbox_of_vanished_messages() {
        // Reading "nothing came back" as "everything was deleted" would wipe
        // the local mailbox on a server hiccup.
        let err = match uid_fetch_flags(&mut session_for("a2 NO [SERVERBUG] Internal error\r\n"), &[91]) {
            Ok(flags) => panic!("expected a failure, got {flags:?}"),
            Err(e) => e.to_string(),
        };
        assert!(err.contains("IMAP FETCH FLAGS failed"), "got: {err}");
    }

    #[test]
    fn collects_ids_from_a_plain_search_line() {
        let parsed = parse_search_response(b"* SEARCH 23 42 4711\r\n");
        assert_eq!(parsed.ids, vec![23, 42, 4711]);
        assert!(parsed.saw_search_line);
        assert!(parsed.ignored.is_empty());
    }

    #[test]
    fn merges_ids_split_across_several_search_lines() {
        let parsed = parse_search_response(b"* SEARCH 1 2 3\r\n* SEARCH 4 5\r\n");
        assert_eq!(parsed.ids, vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn an_empty_result_still_counts_as_a_search_line() {
        let parsed = parse_search_response(b"* SEARCH\r\n");
        assert!(parsed.ids.is_empty());
        assert!(parsed.saw_search_line);
    }

    /// The reported failure: another client touching the mailbox makes the
    /// server interleave an unsolicited FETCH, which `uid_search` rejects with
    /// "Encountered unexpected parse response".
    #[test]
    fn tolerates_an_unsolicited_fetch_between_search_lines() {
        let raw = b"* SEARCH 1 2 3\r\n\
                    * 7 FETCH (FLAGS (\\Seen) UID 91)\r\n\
                    * SEARCH 4 5\r\n";
        let parsed = parse_search_response(raw);
        assert_eq!(parsed.ids, vec![1, 2, 3, 4, 5]);
        assert_eq!(parsed.ignored, vec!["* 7 FETCH (FLAGS (\\Seen) UID 91)"]);
    }

    #[test]
    fn tolerates_the_other_untagged_responses_a_server_may_interleave() {
        let raw = b"* 12 EXISTS\r\n\
                    * 1 RECENT\r\n\
                    * OK [UIDNEXT 4392] Predicted next UID\r\n\
                    * 3 EXPUNGE\r\n\
                    * FLAGS (\\Answered \\Seen)\r\n\
                    * SEARCH 9\r\n";
        let parsed = parse_search_response(raw);
        assert_eq!(parsed.ids, vec![9]);
        assert_eq!(parsed.ignored.len(), 5);
    }

    #[test]
    fn drops_the_condstore_modseq_trailer() {
        let parsed = parse_search_response(b"* SEARCH 2 5 6 (MODSEQ 917162500)\r\n");
        assert_eq!(parsed.ids, vec![2, 5, 6]);
    }

    #[test]
    fn sorts_and_deduplicates_ids() {
        let parsed = parse_search_response(b"* SEARCH 5 1 5\r\n* SEARCH 1 3\r\n");
        assert_eq!(parsed.ids, vec![1, 3, 5]);
    }

    #[test]
    fn a_response_with_no_search_line_is_reported_as_such() {
        let parsed = parse_search_response(b"* 7 FETCH (FLAGS (\\Seen))\r\n");
        assert!(!parsed.saw_search_line);
        assert!(parsed.ids.is_empty());
        assert_eq!(parsed.ignored.len(), 1);
    }

    #[test]
    fn an_entirely_empty_response_is_an_empty_result() {
        let parsed = parse_search_response(b"");
        assert_eq!(parsed, SearchResponse::default());
    }

    #[test]
    fn matches_the_search_keyword_case_insensitively() {
        assert_eq!(parse_search_response(b"* search 8\r\n").ids, vec![8]);
    }

    #[test]
    fn does_not_treat_a_longer_atom_as_a_search_result() {
        let parsed = parse_search_response(b"* SEARCHRES 1 2\r\n");
        assert!(!parsed.saw_search_line);
        assert_eq!(parsed.ignored, vec!["* SEARCHRES 1 2"]);
    }

    #[test]
    fn a_search_line_with_a_non_numeric_token_is_not_treated_as_results() {
        // `* ESEARCH`-style extensions and anything else unforeseen must not
        // silently contribute a partial id list.
        let parsed = parse_search_response(b"* SEARCH 1 2 THREE\r\n");
        assert!(!parsed.saw_search_line);
        assert!(parsed.ids.is_empty());
    }

    #[test]
    fn tolerates_bare_lf_line_endings() {
        let parsed = parse_search_response(b"* SEARCH 1 2\n* SEARCH 3\n");
        assert_eq!(parsed.ids, vec![1, 2, 3]);
    }

    #[test]
    fn ids_at_the_u32_boundary_survive() {
        let parsed = parse_search_response(b"* SEARCH 4294967295\r\n");
        assert_eq!(parsed.ids, vec![u32::MAX]);
    }

    #[test]
    fn an_out_of_range_id_is_not_silently_dropped() {
        // 2^32 does not fit a UID; treat the line as unrecognised rather than
        // returning a short list that looks like a legitimate result.
        let parsed = parse_search_response(b"* SEARCH 4294967296\r\n");
        assert!(!parsed.saw_search_line);
    }

    #[test]
    fn truncate_for_error_bounds_long_lines() {
        let long = "* OK ".to_string() + &"x".repeat(400);
        let short = truncate_for_error(&long);
        assert!(short.len() <= 124, "got {} bytes", short.len());
        assert!(short.ends_with('…'));
    }

    #[test]
    fn truncate_for_error_leaves_short_lines_alone() {
        assert_eq!(truncate_for_error("* OK done"), "* OK done");
    }

    #[test]
    fn truncate_for_error_never_splits_a_multibyte_character() {
        let line = "á".repeat(200);
        let short = truncate_for_error(&line);
        assert!(short.ends_with('…'));
        // Would have panicked on a non-boundary slice.
        assert!(short.chars().all(|c| c == 'á' || c == '…'));
    }

    // Lines the crate's parser rejects: issue #243. Every server text below is
    // made up.

    #[test]
    fn a_capability_reply_the_parser_rejects_does_not_derail_the_next_command() {
        // CAPABILITY, then EXAMINE: the sequence behind the panic on `a3` vs `a4`.
        let mut session = session_for(
            "* CAPABILITY AUTH=PLAIN IDLE\r\n\
             a2 OK Capability completed.\r\n\
             * OK [UIDVALIDITY 7] Ok\r\n\
             a3 OK Examine completed.\r\n",
        );

        assert!(!advertises(&mut session, "MOVE"));

        assert_eq!(examine_uid_validity(&mut session, "INBOX").unwrap(), Some(7));
    }

    #[test]
    fn advertises_reads_a_capability_line_that_ends_in_a_space() {
        // The shape the server in #243 sends once logged in. The crate's parser
        // rejects the whole reply over the space before CRLF.
        let mut session = session_for(
            "* CAPABILITY IMAP4 IMAP4rev1 XLIST MOVE IDLE NAMESPACE CHILDREN ID UIDPLUS \r\n\
             a2 OK Capability completed.\r\n",
        );

        assert!(advertises(&mut session, "MOVE"));
    }

    #[test]
    fn response_advertises_matches_whole_atoms_of_capability_lines() {
        let cases: &[(&str, &str, bool)] = &[
            ("* CAPABILITY IMAP4rev1 MOVE\r\n", "MOVE", true),
            ("* CAPABILITY IMAP4rev1 move\r\n", "MOVE", true),
            ("* CAPABILITY IMAP4rev1 UIDPLUS \r\n", "UIDPLUS", true),
            ("* 3 EXISTS\r\n* CAPABILITY IMAP4rev1 MOVE\r\n", "MOVE", true),
            ("* CAPABILITY IMAP4rev1 XMOVE\r\n", "MOVE", false),
            ("* CAPABILITYX MOVE\r\n", "MOVE", false),
            ("* OK MOVE\r\n", "MOVE", false),
            ("", "MOVE", false),
        ];
        for (raw, capability, expected) in cases {
            assert_eq!(
                response_advertises(raw.as_bytes(), capability),
                *expected,
                "{raw:?} {capability}"
            );
        }
    }

    #[test]
    fn uid_search_reads_a_result_line_the_parser_rejects() {
        let mut session = session_for("* SEARCH 1 2 3 \r\na2 OK Search completed.\r\n");

        assert_eq!(uid_search(&mut session, "ALL").unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn select_ignores_a_line_the_parser_rejects() {
        let mut session = session_for("* XFOO bar baz\r\na2 OK Select completed.\r\n");

        select(&mut session, "INBOX").unwrap();
    }

    #[test]
    fn a_rejected_line_in_a_fetch_is_a_masked_error_and_the_session_stays_usable() {
        let mut session = session_for(
            "* XFOO private text\r\n\
             * 1 FETCH (UID 7 FLAGS () BODY[] {5}\r\nhello)\r\n\
             a2 OK Fetch completed.\r\n\
             a3 OK Noop completed.\r\n",
        );

        let err = uid_fetch_body(&mut session, 7).unwrap_err().to_string();

        assert!(err.contains(r#""* XFOO aaaaaaa aaaa""#), "{err}");
        assert!(!err.contains("private"), "{err}");
        session.noop().unwrap();
    }

    #[test]
    fn a_rejected_literal_leaves_a_session_the_liveness_check_refuses() {
        // What follows the announcement is message text: it must not complete
        // the command, and no later command may go out on this stream.
        let (mut session, sent) = recorded_session_for("* XFOO {16}\r\na2 OK Forged.\r\n\r\na2 OK Done.\r\n");

        assert!(uid_search(&mut session, "ALL").is_err());

        assert!(session.noop().is_err());
        assert!(!sent.text().contains("NOOP"), "{}", sent.text());
    }

    #[test]
    fn a_failed_capability_command_is_logged_and_advertises_nothing() {
        let _seam = crate::services::events::seam_test_lock();
        let logger = crate::services::logger::install_for_testing();
        let mut session = session_for("a2 BAD Command unknown.\r\n");

        assert!(!advertises(&mut session, "MOVE"));

        let events = logger.events();
        let line = events
            .iter()
            .find(|event| event.message.contains("IMAP CAPABILITY failed"))
            .expect("the failure is logged");
        assert_eq!(line.level, "debug");
    }

    #[test]
    fn rejected_line_shape_masks_text_and_keeps_the_structure() {
        let cases: &[(&[u8], &str)] = &[
            (b"* SEARCH 1 2 3 \r\n", "* SEARCH 9 9 9 "),
            (b"* LIST () \"/\" Private Folder\r\n", r#"* LIST () "/" Aaaaaaa Aaaaaa"#),
            (b"* 12 XFOO Private\r\n", "* 99 XFOO Aaaaaaa"),
            (b"* xfoo private\r\n", "* aaaa aaaaaaa"),
            (b"* Xfoo private\r\n", "* Aaaa aaaaaaa"),
            (b"*\r\n", "*"),
            // Only a keyword right after the `*` stays readable.
            (b"Subject: HELLO there\r\n", "Aaaaaaa: AAAAA aaaaa"),
            (b"a2 OK\r\n", "a9 AA"),
            // Only the first line: the rest can be a message.
            (b"* XFOO {5}\r\nhello\r\n", "* XFOO {9}"),
            (
                "* LIST () \"/\" \"Carpeta año\"\r\n".as_bytes(),
                r#"* LIST () "/" "Aaaaaaa aaa""#,
            ),
            // Not UTF-8, and control bytes.
            (b"* XFOO \xff\x07\r\n", "* XFOO ??"),
        ];
        for (line, expected) in cases {
            assert_eq!(
                rejected_line_shape(line),
                *expected,
                "{}",
                String::from_utf8_lossy(line)
            );
        }
    }

    #[test]
    fn rejected_line_shape_is_bounded() {
        let line = format!("* XFOO {}\r\n", "x".repeat(400));
        assert!(rejected_line_shape(line.as_bytes()).chars().count() <= 121);
    }

    #[test]
    fn describe_error_shows_the_shape_of_a_rejected_line_only() {
        let rejected = imap::Error::Parse(imap::error::ParseError::Invalid(b"* XFOO text\r\n".to_vec()));
        assert_eq!(
            describe_error(&rejected),
            r#"Unable to parse status response (server sent "* XFOO aaaa")"#
        );

        assert_eq!(describe_error(&imap::Error::ConnectionLost), "Connection Lost");
    }

    /// A content key makes the server read the messages; flags, dates, sizes
    /// and UIDs are in its index.
    #[test]
    fn content_searches_are_told_from_the_rest() {
        for (line, content) in [
            ("a2 UID SEARCH HEADER Message-ID \"<a@example.com>\"\r\n", true),
            (
                "a3 UID SEARCH OR HEADER Content-Type \"multipart/mixed\" HEADER Content-Type \"application/\"\r\n",
                true,
            ),
            ("a4 uid search since 01-Jan-2026 undeleted body \"x\"\r\n", true),
            ("a5 SEARCH TEXT invoice\r\n", true),
            ("a6 UID SEARCH SINCE 01-Jan-2026 UNDELETED\r\n", false),
            ("a7 UID SEARCH UID 7\r\n", false),
            ("a8 UID SEARCH DELETED\r\n", false),
            ("a9 UID FETCH 7 (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])\r\n", false),
            ("a10 UID MOVE 7 \"Header\"\r\n", false),
            ("", false),
        ] {
            assert_eq!(is_content_search(line.as_bytes()), content, "{line:?}");
        }
    }

    #[test]
    fn the_uidnext_of_a_status_reply_is_read_from_its_attribute_list() {
        for (raw, expected) in [
            ("* STATUS \"Junk\" (UIDNEXT 42)\r\n", Some(42)),
            ("* STATUS Junk (MESSAGES 3 UIDNEXT 42)\r\n", Some(42)),
            ("* status \"A (UIDNEXT 9) B\" (uidnext 42)\r\n", Some(42)),
            ("* 3 EXISTS\r\n* STATUS \"Junk\" (UIDNEXT 42)\r\n", Some(42)),
            ("* STATUS \"Junk\" (MESSAGES 3)\r\n", None),
            ("* STATUS \"Junk\" (UIDNEXT x)\r\n", None),
            ("", None),
        ] {
            assert_eq!(parse_status_uid_next(raw.as_bytes()), expected, "{raw:?}");
        }
    }

    /// An expired socket read timeout is `WouldBlock` on Unix — "Resource
    /// temporarily unavailable (os error 11)" on Linux, issue #352 — and
    /// `TimedOut` on Windows. Either is reported as the timeout it is.
    #[test]
    fn describe_error_reports_a_socket_timeout_as_a_timeout() {
        for kind in [std::io::ErrorKind::WouldBlock, std::io::ErrorKind::TimedOut] {
            assert_eq!(
                describe_error(&imap::Error::Io(std::io::Error::from(kind))),
                "timed out waiting for the server",
                "{kind:?}"
            );
        }
    }

    #[test]
    fn hostile_imap_wire_corpus_from_fixture() {
        #[derive(serde::Deserialize)]
        struct HostileImapWireCases {
            hostile_message_ids_must_reject: Vec<String>,
            valid_message_ids_must_quote: Vec<String>,
            flags_wire_response: String,
            uidvalidity_wire_response: String,
            capability_trailing_space_wire_response: String,
            omitted_internaldate_fetch_response: String,
        }

        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/hostile_corpus/imap/hostile_wire_cases.json");
        let raw = std::fs::read_to_string(&path).expect("read hostile imap fixture");
        let cases: HostileImapWireCases = serde_json::from_str(&raw).expect("parse imap fixture");

        for bad_mid in &cases.hostile_message_ids_must_reject {
            assert!(
                message_id_search_key(bad_mid).is_none(),
                "Hostile Message-ID `{bad_mid:?}` must be rejected before IMAP SEARCH"
            );
        }
        for ok_mid in &cases.valid_message_ids_must_quote {
            let quoted = message_id_search_key(ok_mid)
                .unwrap_or_else(|| panic!("Valid Message-ID `{ok_mid}` should produce a quoted IMAP SEARCH key"));
            assert!(quoted.contains("HEADER Message-ID \""));
        }

        let parsed_flags = parse_flags_response(cases.flags_wire_response.as_bytes());
        assert_eq!(parsed_flags.len(), 2);
        assert!(parsed_flags[0].1.seen);
        assert!(parsed_flags[1].1.flagged);

        assert_eq!(
            parse_uid_validity(cases.uidvalidity_wire_response.as_bytes()),
            Some(429_496_729)
        );

        // Trailing space on `* CAPABILITY ... UIDPLUS \r\n` (issue #368) must parse cleanly.
        assert!(response_advertises(
            cases.capability_trailing_space_wire_response.as_bytes(),
            "UIDPLUS"
        ));
        assert!(response_advertises(
            cases.capability_trailing_space_wire_response.as_bytes(),
            "MOVE"
        ));

        // Omitted INTERNALDATE on a FETCH reply must yield `internal_date == None` cleanly
        // so callers fall back to a clamped Date header instead of aborting the sync.
        // (Note: literal `INTERNALDATE NIL` still panics inside upstream `imap-proto`.)
        let (mut session, _) = recorded_session_for(&cases.omitted_internaldate_fetch_response);
        let msg = uid_fetch_body(&mut session, 91).expect("FETCH without INTERNALDATE must succeed");
        assert_eq!(msg.raw, b"hello");
        assert_eq!(msg.internal_date, None);
        assert!(msg.seen);
    }
}
