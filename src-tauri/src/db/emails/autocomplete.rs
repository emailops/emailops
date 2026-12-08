use super::*;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

/// Maximum number of accounts cached simultaneously in [`AutocompleteCache`].
const MAX_CACHED_ACCOUNTS: usize = 16;

#[derive(Debug, Clone)]
struct CachedSender {
    email: String,
    email_lc: String,
    name: String,
    name_lc: String,
    latest: i64,
}

#[derive(Debug, Clone)]
struct CachedRecipient {
    email: String,
    name: String,
    name_lc: String,
    direct_contact: bool,
    freq: u32,
    latest: i64,
}

#[derive(Debug)]
struct AccountCorrespondents {
    write_epoch: u64,
    /// Pre-filtered (`!is_machine_generated_address`) and sorted by `latest DESC`.
    senders: Vec<CachedSender>,
    /// Pre-filtered (`!is_machine_generated_address && !is_no_reply_address`)
    /// and sorted by `(direct_contact DESC, freq DESC, latest DESC)`.
    recipients: Vec<CachedRecipient>,
}

/// Per-account correspondent index cached in memory on [`Database`] so typing
/// in Compose or Search does not re-scan 47k+ emails and `json_each` on every
/// keystroke. Invalidated automatically whenever `Database::write_epoch`
/// advances.
#[derive(Debug, Default)]
pub(crate) struct AutocompleteCache {
    entries: HashMap<String, Arc<AccountCorrespondents>>,
}

/// Parse one entry from `recipients_json` identically to the original SQL
/// expression: `"Name <addr@host>"` -> `("Name", "addr@host")`, plain
/// `"addr@host"` -> `("", "addr@host")`.
fn split_recipient_entry(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.len() <= 3 {
        return None;
    }
    if let Some(lt) = trimmed.find('<') {
        let rest = &trimmed[lt + 1..];
        let gt = rest.find('>')?;
        let email = rest[..gt].to_lowercase();
        let name = trimmed[..lt].trim().to_string();
        Some((name, email))
    } else {
        Some((String::new(), trimmed.to_lowercase()))
    }
}

/// A separator-delimited run this long, with digits scattered through it, is a
/// generated token — no human picks one as a mailbox name.
const OPAQUE_TOKEN_MIN: usize = 20;
/// Below this many digits, the numerals are decoration ("cloudnative4devs"),
/// not entropy.
const OPAQUE_TOKEN_MIN_DIGITS: usize = 3;
/// A pure-hex run this long is a UUID or a digest (16 hex chars = 64 bits).
const HEX_BLOB_MIN: usize = 16;

/// Does this local-part segment read as a randomly generated token?
///
/// The discriminator against a human address is WHERE the digits sit. Humans
/// append them — `robertaquinnbarlow90`, `roselynhartfordbaum70` — so stripping
/// the trailing run leaves a pure word. A generated token scatters them —
/// `7kqmz3wtbnvxrjhdyplsc48`, `3bxwqmzpvrt58k2ndhguf` — so digits survive the
/// strip. Length alone would eat both, which is why it is not the test.
fn is_opaque_token(seg: &str) -> bool {
    if seg.len() < OPAQUE_TOKEN_MIN || !seg.chars().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    if !seg.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    if seg.chars().filter(|c| c.is_ascii_digit()).count() < OPAQUE_TOKEN_MIN_DIGITS {
        return false;
    }
    seg.trim_end_matches(|c: char| c.is_ascii_digit())
        .chars()
        .any(|c| c.is_ascii_digit())
}

/// Is this an address that mail infrastructure generated rather than a person?
///
/// Covers the shapes that reach the contact pool through ordinary, non-spam
/// mail and then surface in autocomplete because they happen to embed the
/// user's own address:
///
/// - **VERP return paths** — `bounce-<token>-user=example.com@esp.net`. The
///   `=` encodes a recipient address in the local part, so a prefix search for
///   the user's own name matches the envelope of every bulk message they got.
/// - **Per-notification plus tags and unsubscribe links** —
///   `noreply+<64 hex>@…`, `unsubscribe-<70 char token>@…`.
/// - **Digest/UUID mailboxes** — `<8-4-4-4-12 uuid>@reply.example.com`.
///
/// Deliberately NOT a vendor domain blocklist: ESP hostnames change constantly,
/// and the token shape is the durable signal. Deliberately not a length rule
/// either — long *word* addresses are real mailing lists
/// (`city-cloud-computing-meetup-list@…`) and long name-plus-digit addresses
/// are real people (`robertaquinnbarlow90@…`); both must survive.
pub(super) fn is_machine_generated_address(email: &str) -> bool {
    let Some((local, domain)) = email.rsplit_once('@') else {
        return false;
    };
    let local = local.trim();

    // A `bounce`/`bounces` label is the conventional name for a return-path
    // subdomain (`calendar-server.bounces.example.com`). Nobody's mailbox lives
    // under one.
    if domain.split('.').any(|label| label == "bounce" || label == "bounces") {
        return true;
    }

    // VERP: an address encoded inside the local part.
    if local.contains('=') {
        return true;
    }

    // A randomly generated run, anywhere in the local part.
    if local.split(['-', '+', '.', '_']).any(is_opaque_token) {
        return true;
    }

    // A hex blob, once the hyphens/underscores inside one `.`/`+` chunk are
    // removed — this is what catches UUID tags, whose individual groups are
    // each too short to look opaque on their own.
    local.split(['+', '.']).any(|chunk| {
        let compact_len = chunk.chars().filter(|c| *c != '-' && *c != '_').count();
        compact_len >= HEX_BLOB_MIN && chunk.chars().all(|c| c.is_ascii_hexdigit() || c == '-' || c == '_')
    })
}

/// Local-part markers for an unattended mailbox, in the locales the app ships
/// plus the `mailer-daemon` convention. Compared against the local part with
/// its separators removed, so `no-reply`, `no_reply`, `no.reply` and `noreply`
/// all collapse to the same marker.
const NO_REPLY_MARKERS: &[&str] = &[
    "noreply",
    "donotreply",
    "noresponder",
    "nepasrepondre",
    "nichtantworten",
    "mailerdaemon",
];

/// Is this an unattended mailbox that discards anything sent to it?
///
/// Matched two ways, because the marker is not always at the front:
/// `no-reply-<token>@…` collapses to a `noreply` PREFIX, while
/// `photos-noreply+<uuid>@…` carries `noreply` as its own SEGMENT.
///
/// Matching is deliberately anchored rather than a substring search — a
/// contains-check would eat `bouncehouseparties@…` and `noreen.smith@…`.
///
/// Applied to the recipient pool only. On the search side a no-reply sender is
/// a useful filter ("everything from that notifier"), so
/// [`Database::autocomplete_senders`] keeps them.
pub(super) fn is_no_reply_address(email: &str) -> bool {
    let Some((local, _domain)) = email.rsplit_once('@') else {
        return false;
    };
    let local = local.trim().to_ascii_lowercase();

    let compact: String = local.chars().filter(|c| !matches!(c, '-' | '_' | '.')).collect();
    if NO_REPLY_MARKERS.iter().any(|m| compact.starts_with(m)) {
        return true;
    }

    local
        .split(['-', '+', '.', '_'])
        .any(|seg| NO_REPLY_MARKERS.contains(&seg))
}

impl Database {
    /// Autocomplete sender email addresses matching a prefix.
    /// Returns distinct sender_email values ordered by recency (most recent email wins).
    ///
    /// Spam, trash, and soft-deleted mail is excluded — the same
    /// `mailbox NOT IN ('spam','trash') AND is_deleted = 0` scope every other
    /// read path uses. A spam sender is not a correspondent, and offering one
    /// as a completion puts a phishing address one keystroke from being mailed.
    /// Custom IMAP folders (`mailbox = 'folder:…'`) are ordinary filed mail and
    /// stay in scope. Machine-generated envelope addresses are dropped after
    /// the query — see [`is_machine_generated_address`].
    fn load_account_correspondents(&self, account_id: &str) -> Result<Arc<AccountCorrespondents>> {
        let epoch_before = self.write_epoch.load(Ordering::Acquire);
        if epoch_before.is_multiple_of(2) {
            let cache = self.autocomplete_cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = cache.entries.get(account_id) {
                if entry.write_epoch == epoch_before {
                    return Ok(Arc::clone(entry));
                }
            }
        }

        // Cache miss: build both sender and recipient lists in a single streaming
        // pass over non-spam, non-trash, non-deleted rows (no SQL `json_each`).
        struct SenderAgg {
            name: String,
            latest: i64,
        }
        struct RecipAgg {
            name: String,
            direct_contact: bool,
            freq: u32,
            latest: i64,
        }

        let mut sender_map: HashMap<String, SenderAgg> = HashMap::new();
        let mut recip_map: HashMap<String, RecipAgg> = HashMap::new();

        {
            let conn = self.reader();
            let mut stmt = conn.prepare(
                "SELECT sender_email, sender, recipients_json, timestamp, is_sent, mailbox
                 FROM emails
                 WHERE account_id = ?1
                   AND is_deleted = 0
                   AND mailbox NOT IN ('spam', 'trash')",
            )?;
            let mut rows = stmt.query(params![account_id])?;
            while let Some(row) = rows.next()? {
                let sender_email: String = row.get(0)?;
                let sender_name: String = row.get(1)?;
                let recipients_json: String = row.get(2)?;
                let timestamp: i64 = row.get(3)?;
                let is_sent: i32 = row.get(4)?;
                let mailbox: String = row.get(5)?;

                // Senders branch (preserves original sender_email case; latest row wins).
                if !is_machine_generated_address(&sender_email) {
                    match sender_map.get_mut(&sender_email) {
                        Some(agg) => {
                            if timestamp >= agg.latest {
                                agg.latest = timestamp;
                                agg.name.clone_from(&sender_name);
                            }
                        }
                        None => {
                            sender_map.insert(
                                sender_email.clone(),
                                SenderAgg {
                                    name: sender_name.clone(),
                                    latest: timestamp,
                                },
                            );
                        }
                    }
                }

                // Recipients pool — sender branch (always a direct contact).
                let sender_lc = sender_email.to_lowercase();
                if !is_machine_generated_address(&sender_lc) && !is_no_reply_address(&sender_lc) {
                    let agg = recip_map.entry(sender_lc).or_insert_with(|| RecipAgg {
                        name: String::new(),
                        direct_contact: false,
                        freq: 0,
                        latest: i64::MIN,
                    });
                    agg.direct_contact = true;
                    agg.freq = agg.freq.saturating_add(1);
                    if timestamp > agg.latest {
                        agg.latest = timestamp;
                    }
                    if !sender_name.is_empty() && sender_name > agg.name {
                        agg.name = sender_name;
                    }
                }

                // Recipients pool — recipients_json branch. Fast-skip empty arrays.
                if recipients_json.len() > 2 {
                    let is_direct = is_sent != 0 || mailbox == "sent";
                    for raw in parse_addr_list(&recipients_json) {
                        let Some((name, email_lc)) = split_recipient_entry(&raw) else {
                            continue;
                        };
                        if is_machine_generated_address(&email_lc) || is_no_reply_address(&email_lc) {
                            continue;
                        }
                        let agg = recip_map.entry(email_lc).or_insert_with(|| RecipAgg {
                            name: String::new(),
                            direct_contact: false,
                            freq: 0,
                            latest: i64::MIN,
                        });
                        if is_direct {
                            agg.direct_contact = true;
                        }
                        agg.freq = agg.freq.saturating_add(1);
                        if timestamp > agg.latest {
                            agg.latest = timestamp;
                        }
                        if !name.is_empty() && name > agg.name {
                            agg.name = name;
                        }
                    }
                }
            }
        }

        let mut senders: Vec<CachedSender> = sender_map
            .into_iter()
            .map(|(email, agg)| {
                let email_lc = email.to_lowercase();
                let name_lc = agg.name.to_lowercase();
                CachedSender {
                    email,
                    email_lc,
                    name: agg.name,
                    name_lc,
                    latest: agg.latest,
                }
            })
            .collect();
        senders.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.email.cmp(&b.email)));

        let mut recipients: Vec<CachedRecipient> = recip_map
            .into_iter()
            .map(|(email, agg)| {
                let name_lc = agg.name.to_lowercase();
                CachedRecipient {
                    email,
                    name: agg.name,
                    name_lc,
                    direct_contact: agg.direct_contact,
                    freq: agg.freq,
                    latest: agg.latest,
                }
            })
            .collect();
        recipients.sort_by(|a, b| {
            b.direct_contact
                .cmp(&a.direct_contact)
                .then_with(|| b.freq.cmp(&a.freq))
                .then_with(|| b.latest.cmp(&a.latest))
                .then_with(|| a.email.cmp(&b.email))
        });

        let snapshot = Arc::new(AccountCorrespondents {
            write_epoch: epoch_before,
            senders,
            recipients,
        });

        let epoch_after = self.write_epoch.load(Ordering::Acquire);
        if epoch_before.is_multiple_of(2) && epoch_after == epoch_before {
            let mut cache = self.autocomplete_cache.lock().unwrap_or_else(PoisonError::into_inner);
            if cache.entries.len() >= MAX_CACHED_ACCOUNTS && !cache.entries.contains_key(account_id) {
                cache.entries.clear();
            }
            cache.entries.insert(account_id.to_string(), Arc::clone(&snapshot));
        }

        Ok(snapshot)
    }

    pub fn autocomplete_senders(&self, account_id: &str, prefix: &str, limit: i32) -> Result<Vec<(String, String)>> {
        let cap = limit.max(0) as usize;
        if cap == 0 {
            return Ok(Vec::new());
        }
        let correspondents = self.load_account_correspondents(account_id)?;
        let needle = prefix.to_lowercase();
        Ok(correspondents
            .senders
            .iter()
            .filter(|s| needle.is_empty() || s.email_lc.contains(&needle) || s.name_lc.contains(&needle))
            .take(cap)
            .map(|s| (s.email.clone(), s.name.clone()))
            .collect())
    }

    /// Smart autocomplete for recipients — prioritizes same-domain matches and frequent contacts.
    /// Returns (email, name, is_domain_match) tuples.
    ///
    /// Both branches of the contact union are scoped to non-spam, non-trash,
    /// non-deleted mail (see [`Database::autocomplete_senders`]). The recipients
    /// branch needs the filter just as much as the senders branch: a single spam
    /// message addressed to a harvested bcc list would otherwise inject every
    /// address on it into the user's completions.
    ///
    /// Ranking is `domain_match → direct_contact → freq → recency`.
    /// `direct_contact` separates people the user actually corresponds with
    /// (anyone who sent them mail, plus anyone they addressed in sent mail) from
    /// addresses that only ever shared a To/Cc line on RECEIVED mail — strangers
    /// on misdirected or harvested mail. Those stay suggestable but sort last,
    /// so they no longer outrank real contacts on raw frequency.
    pub fn autocomplete_recipients(
        &self,
        account_id: &str,
        prefix: &str,
        context_domain: Option<&str>,
        limit: i32,
    ) -> Result<Vec<(String, String, bool)>> {
        let cap = limit.max(0) as usize;
        if cap == 0 {
            return Ok(Vec::new());
        }
        let correspondents = self.load_account_correspondents(account_id)?;
        let needle = prefix.to_lowercase();
        let domain_suffix = context_domain
            .filter(|d| !d.is_empty())
            .map(|d| format!("@{}", d.to_lowercase()));

        let matches =
            |r: &&CachedRecipient| needle.is_empty() || r.email.contains(&needle) || r.name_lc.contains(&needle);

        let Some(suffix) = domain_suffix else {
            return Ok(correspondents
                .recipients
                .iter()
                .filter(matches)
                .take(cap)
                .map(|r| (r.email.clone(), r.name.clone(), false))
                .collect());
        };

        // Preserve `(direct_contact DESC, freq DESC, latest DESC)` order while
        // hoisting context-domain matches to the front without re-sorting.
        let mut domain_hits: Vec<(String, String, bool)> = Vec::with_capacity(cap);
        let mut other_hits: Vec<(String, String, bool)> = Vec::with_capacity(cap);
        for r in correspondents.recipients.iter().filter(matches) {
            if r.email.ends_with(&suffix) {
                if domain_hits.len() < cap {
                    domain_hits.push((r.email.clone(), r.name.clone(), true));
                }
            } else if other_hits.len() < cap {
                other_hits.push((r.email.clone(), r.name.clone(), false));
            }
            if domain_hits.len() == cap {
                break;
            }
        }
        let remaining = cap.saturating_sub(domain_hits.len());
        domain_hits.extend(other_hits.into_iter().take(remaining));
        Ok(domain_hits)
    }

    /// Get the 0-based position of an email in the inbox, grouped by thread recency.
    ///
    /// Must use the inbox-scoped predicate for consistency with the inbox view
    /// in `get_emails` — otherwise positions reference threads that the inbox
    /// view excludes (e.g. threads where the latest message is a Sent reply).
    ///
    /// Under [`AccountScope::AllEnabled`] the position is computed over the
    /// unified (all enabled accounts) inbox. The target thread is always
    /// resolved within the email's OWN account — thread ids are not globally
    /// unique, so a same-id thread in another account must not hijack the
    /// representative lookup.
    pub fn get_email_inbox_position(&self, scope: crate::db::AccountScope<'_>, email_id: &str) -> Result<i32> {
        let conn = self.reader();
        // The email id binds as ?1 in both variants; the single-account scope
        // appends its account id as ?2.
        let (list_scope_cond, account_param): (&str, Option<&str>) = match scope {
            crate::db::AccountScope::Account(id) => ("e.account_id = ?2", Some(id)),
            crate::db::AccountScope::AllEnabled => {
                ("e.account_id IN (SELECT id FROM accounts WHERE enabled = 1)", None)
            }
        };
        // A woken (snoozed, then resurfaced) conversation sorts by its wake
        // time, so the target's sort key and the two arms mirror the inbox
        // list in `get_emails`. A snoozed one is not listed: its position is
        // where it would be, which no caller asks for.
        let sql = format!(
            "WITH target AS (
                SELECT rep.id,
                       COALESCE((SELECT w.woke_at FROM thread_snoozes w
                                 WHERE w.account_id = rep.account_id AND w.thread_id = rep.thread_id
                                   AND w.woke_at IS NOT NULL),
                                rep.timestamp) AS k
                FROM emails rep
                WHERE rep.account_id = (SELECT account_id FROM emails WHERE id = ?1)
                  AND rep.thread_id = (SELECT thread_id FROM emails WHERE id = ?1)
                  AND {rep_latest}
                LIMIT 1
             )
             SELECT
               (SELECT COUNT(*)
                FROM emails e, target
                WHERE {list_scope_cond}
                  AND {e_latest}
                  AND {no_record}
                  AND (e.timestamp > target.k OR (e.timestamp = target.k AND e.id > target.id)))
             + (SELECT COUNT(*)
                FROM thread_snoozes snz CROSS JOIN emails e, target
                WHERE snz.woke_at IS NOT NULL
                  AND e.account_id = snz.account_id AND e.thread_id = snz.thread_id
                  AND {list_scope_cond}
                  AND {e_latest}
                  AND (snz.woke_at > target.k OR (snz.woke_at = target.k AND e.id > target.id)))",
            rep_latest = latest_inbox_email_predicate("rep"),
            e_latest = latest_inbox_email_predicate("e"),
            no_record = super::snoozes::no_snooze_record_predicate("e."),
        );
        let position: i32 = match account_param {
            Some(id) => conn.query_row(&sql, params![email_id, id], |row| row.get(0))?,
            None => conn.query_row(&sql, params![email_id], |row| row.get(0))?,
        };
        Ok(position)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_helpers::*;
    use super::{is_machine_generated_address, is_no_reply_address};
    use crate::db::{AccountScope, Database};

    /// Every fixture below is synthetic. They reproduce the *shape* of real
    /// infrastructure mail — token length, charset, digit placement, separator
    /// layout — with invented names, tokens, and domains throughout.
    #[test]
    fn machine_generated_addresses_are_recognised() {
        for addr in [
            // VERP return path: the local part encodes a recipient address.
            "wq7f3mzp0kdvxr2ntbjy8slgh6cauq1w-alice=example.com@mail1.esphost.test",
            "bounce-alice=example.com@mailer.example.net",
            // A `bounces` label in the domain, on its own.
            "notify-alice@calendar-server.bounces.example.com",
            // Long opaque token: letters + digits scattered, no word structure.
            "unsubscribe-k3vxq9mzbtrw7fjdhs2ypnc85gaeul40xiqvzdbnf6mkhwrst@lists.example.com",
            "alice1921+v8qzmxkw3ptrn6ydhbscf27jgleu90aivztqmrnbxhs4@example.com",
            "no-reply-7kqmz3wtbnvxrjhdyplsc48@example.com",
            "alice+3bxwqmzpvrt58k2ndhguf@example.com",
            // Hex digest tag.
            "noreply+7f3a9c1e0b52d84a6f0c3e9b1d7a45c8e2b06f91@notify.example.com",
            // A hex-encoded address embedded in the local part
            // (616c696365406578616d706c652e636f6d = "alice@example.com").
            "social-follow-616c696365406578616d706c652e636f6d-b2888@postmaster.example.com",
            // UUID tag — each hyphen group is short, only the whole blob reads as hex.
            "photos-noreply+4b81e27c-93df-4a15-b6e0-27c9fd3a8b41@example.com",
            "no-reply-general.8c42fa19-bd07-4e6a-91f3d05b7ce2a864@example.nl",
            "2841937-604812-9d3f7a1c58e02b64d7f931ac05e8b2fa@reply.example.com",
        ] {
            assert!(is_machine_generated_address(addr), "should be machine: {addr}");
        }
    }

    /// The filter must not eat real mailboxes. Mailing lists and name-plus-digit
    /// addresses are long and alphanumeric, and both are entirely legitimate to
    /// address. All fixtures are invented.
    #[test]
    fn human_addresses_survive_the_machine_filter() {
        for addr in [
            "alice@example.com",
            "alice.smith@example.com",
            "alice.smith2024@example.com",
            "alice+shopping@example.com",
            "alice+newsletter+work@example.com",
            // Mailing lists — long, hyphenated, but made of words.
            "distributed-systems-reading-group-announce@example.com",
            "city-cloud-computing-meetup-list@example.com",
            "the-weekly-dispatch-for-builders@news.example.com",
            // Short opaque-ish tags stay: below the token threshold.
            "alice+tagxyzw6281974c@example.com",
            // Name-plus-digits is THE human pattern — long, alphanumeric, but
            // the digits are a suffix, not scattered through a random token.
            "robertaquinnbarlow90@example.com",
            "roselynhartfordbaum70@example.com",
            "losvecinosdelbarrio85@example.com",
            "contactline09988776655@example.com",
            // A digit used as a letter ("4devs") is not a token either.
            "cloudnative4devsforum-list@example.com",
            "espaciodetecnologias3-space@example.com",
            // Not an address at all.
            "not-an-address",
        ] {
            assert!(!is_machine_generated_address(addr), "should be human: {addr}");
        }
    }

    /// You cannot reply to a no-reply address, so it is never a recipient the
    /// user wants. Markers are matched across the locales the app ships.
    #[test]
    fn no_reply_addresses_are_recognised() {
        for addr in [
            "noreply@example.com",
            "no-reply@example.com",
            "no_reply@example.com",
            "no.reply@example.com",
            "donotreply@example.com",
            "do-not-reply@example.com",
            "donotreplymail@notify.example.com",
            "no-responder-general@example.es",
            "ne-pas-repondre@example.fr",
            "nicht-antworten@example.de",
            "mailer-daemon@example.com",
            // Marker in the middle, not at the start.
            "photos-noreply+4b81e27c-93df-4a15-b6e0-27c9fd3a8b41@example.com",
            // The shape the token rules deliberately miss: a random tail with
            // too few digits to read as entropy.
            "no-reply-qm8wbtzvxrkdhplsnyjcfg@example.com",
        ] {
            assert!(is_no_reply_address(addr), "should be no-reply: {addr}");
        }
    }

    /// The marker must not swallow ordinary mailboxes that merely start with
    /// the same letters, nor the `bounce` word in a real business name.
    #[test]
    fn no_reply_markers_do_not_overreach() {
        for addr in [
            "reply@example.com",
            "replies@example.com",
            "noreen.smith@example.com",
            "norbert@example.com",
            "bouncehouseparties@example.com",
            "alice@example.com",
            "not-an-address",
        ] {
            assert!(!is_no_reply_address(addr), "should be addressable: {addr}");
        }
    }

    #[test]
    fn autocomplete_recipients_drops_no_reply_addresses() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alice",
            "alice@example.com",
            "[]",
            "inbox",
            100,
        );
        insert_contact_email(
            &db,
            "e2",
            "acc1",
            "t2",
            "Alerts",
            "no-reply@alice.example.com",
            "[]",
            "inbox",
            200,
        );

        let hits = db.autocomplete_recipients("acc1", "alice", None, 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@example.com"]);
    }

    /// Search filters by sender, where a no-reply address is a perfectly useful
    /// facet ("show me everything from that notifier"). Only the compose-side
    /// recipient pool drops them.
    #[test]
    fn autocomplete_senders_keeps_no_reply_addresses() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alerts",
            "no-reply@alice.example.com",
            "[]",
            "inbox",
            200,
        );

        let hits = db.autocomplete_senders("acc1", "alice", 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["no-reply@alice.example.com"]);
    }

    #[test]
    fn autocomplete_senders_drops_machine_generated_addresses() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alice",
            "alice@example.com",
            "[]",
            "inbox",
            100,
        );
        insert_contact_email(
            &db,
            "e2",
            "acc1",
            "t2",
            "Campaign",
            "wq7f3mzp0kdvxr2ntbjy8slgh6cauq1w-alice=example.com@mail1.esphost.test",
            "[]",
            "inbox",
            200,
        );

        let hits = db.autocomplete_senders("acc1", "alice", 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@example.com"]);
    }

    #[test]
    fn autocomplete_recipients_drops_machine_generated_addresses() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alice",
            "alice@example.com",
            "[]",
            "inbox",
            100,
        );
        insert_contact_email(
            &db,
            "e2",
            "acc1",
            "t2",
            "Campaign",
            "wq7f3mzp0kdvxr2ntbjy8slgh6cauq1w-alice=example.com@mail1.esphost.test",
            r#"["noreply+7f3a9c1e0b52d84a6f0c3e9b1d7a45c8e2b06f91@alice.example.com"]"#,
            "inbox",
            200,
        );

        let hits = db.autocomplete_recipients("acc1", "alice", None, 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@example.com"]);
    }

    /// Some prefixes are dominated by filtered addresses — on a typical mailbox a
    /// vendor-name prefix can be ~90% no-reply. The over-fetch has to be deep
    /// enough that a full page still comes back, not a stub of two entries.
    #[test]
    fn autocomplete_recipients_fills_page_when_most_matches_are_filtered() {
        let db = Database::new_for_testing().unwrap();
        // 30 no-reply senders, all more recent than the humans, so a shallow
        // over-fetch would return almost nothing but them.
        for i in 0..30 {
            insert_contact_email(
                &db,
                &format!("n{i}"),
                "acc1",
                &format!("tn{i}"),
                "Alerts",
                &format!("no-reply-{i}@alice.example.com"),
                "[]",
                "inbox",
                1000 + i,
            );
        }
        for i in 0..8 {
            insert_contact_email(
                &db,
                &format!("h{i}"),
                "acc1",
                &format!("th{i}"),
                "Alice",
                &format!("alice{i}@example.com"),
                "[]",
                "inbox",
                100 + i,
            );
        }

        let hits = db.autocomplete_recipients("acc1", "alice", None, 8).unwrap();
        assert_eq!(hits.len(), 8, "filtered addresses must not truncate the page");
        assert!(hits.iter().all(|(e, _, _)| !e.starts_with("no-reply")));
    }

    /// Over-fetching must actually backfill: with more machine addresses than
    /// the limit, the caller still gets a full page of real contacts.
    #[test]
    fn autocomplete_recipients_backfills_past_machine_addresses() {
        let db = Database::new_for_testing().unwrap();
        // 6 machine addresses, all more recent/frequent than the humans.
        for i in 0..6 {
            insert_contact_email(
                &db,
                &format!("m{i}"),
                "acc1",
                &format!("tm{i}"),
                "Campaign",
                &format!("bounce{i}-alice=example.com@esphost.net"),
                "[]",
                "inbox",
                900 + i,
            );
        }
        for i in 0..3 {
            insert_contact_email(
                &db,
                &format!("h{i}"),
                "acc1",
                &format!("th{i}"),
                "Alice",
                &format!("alice{i}@example.com"),
                "[]",
                "inbox",
                100 + i,
            );
        }

        let hits = db.autocomplete_recipients("acc1", "alice", None, 3).unwrap();
        assert_eq!(hits.len(), 3, "machine addresses must not eat the page");
        assert!(hits.iter().all(|(e, _, _)| !e.contains('=')));
    }

    /// Spam/trash senders are not people the user corresponds with — suggesting
    /// them in a compose "To" field is how a phishing address ends up one
    /// keystroke away from being mailed.
    #[test]
    fn autocomplete_senders_excludes_spam_trash_and_deleted() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alice",
            "alice@example.com",
            "[]",
            "inbox",
            100,
        );
        insert_contact_email(&db, "e2", "acc1", "t2", "Bot", "alice@spam.test", "[]", "spam", 200);
        insert_contact_email(&db, "e3", "acc1", "t3", "Bot", "alice@trash.test", "[]", "trash", 300);
        insert_contact_email(&db, "e4", "acc1", "t4", "Bot", "alice@gone.test", "[]", "inbox", 400);
        set_email_deleted(&db, "e4");

        let hits = db.autocomplete_senders("acc1", "alice", 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@example.com"]);
    }

    #[test]
    fn autocomplete_recipients_excludes_spam_trash_and_deleted_senders() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alice",
            "alice@example.com",
            "[]",
            "inbox",
            100,
        );
        insert_contact_email(&db, "e2", "acc1", "t2", "Bot", "alice@spam.test", "[]", "spam", 200);
        insert_contact_email(&db, "e3", "acc1", "t3", "Bot", "alice@trash.test", "[]", "trash", 300);
        insert_contact_email(&db, "e4", "acc1", "t4", "Bot", "alice@gone.test", "[]", "inbox", 400);
        set_email_deleted(&db, "e4");

        let hits = db.autocomplete_recipients("acc1", "alice", None, 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@example.com"]);
    }

    /// The recipients branch of the union has to be filtered too — a spam mail
    /// addressed to a bcc list would otherwise leak every address on it.
    #[test]
    fn autocomplete_recipients_excludes_recipients_of_spam_trash_and_deleted() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Me",
            "me@example.com",
            r#"["Alice Ok <alice@example.com>"]"#,
            "sent",
            100,
        );
        insert_contact_email(
            &db,
            "e2",
            "acc1",
            "t2",
            "Bot",
            "bot@spam.test",
            r#"["alice@spam.test"]"#,
            "spam",
            200,
        );
        insert_contact_email(
            &db,
            "e3",
            "acc1",
            "t3",
            "Bot",
            "bot@trash.test",
            r#"["alice@trash.test"]"#,
            "trash",
            300,
        );
        insert_contact_email(
            &db,
            "e4",
            "acc1",
            "t4",
            "Bot",
            "bot@gone.test",
            r#"["alice@gone.test"]"#,
            "inbox",
            400,
        );
        set_email_deleted(&db, "e4");

        let hits = db.autocomplete_recipients("acc1", "alice", None, 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@example.com"]);
    }

    /// An address that only ever appeared on the To/Cc line of mail the user
    /// RECEIVED is not a correspondent — it is a stranger the user happened to
    /// be co-addressed with (misdirected mail, harvested lists). It stays in the
    /// pool but must rank below real contacts, however often it appears.
    #[test]
    fn autocomplete_recipients_ranks_direct_contacts_above_inbound_co_recipients() {
        let db = Database::new_for_testing().unwrap();
        // Stranger: only ever a co-recipient on received mail — but on 3 of them,
        // so raw frequency would otherwise float it to the top.
        for (i, id) in ["s1", "s2", "s3"].iter().enumerate() {
            insert_contact_email(
                &db,
                id,
                "acc1",
                &format!("t-{id}"),
                "Newsletter",
                "bot@news.test",
                r#"["alice@stranger.test"]"#,
                "inbox",
                100 + i as i64,
            );
        }
        // Addressed once, by the user, in mail the user sent.
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Me",
            "me@example.com",
            r#"["Alice Sent <alice@sent.test>"]"#,
            "sent",
            200,
        );
        // Wrote to the user once — a real correspondent via the senders branch.
        insert_contact_email(
            &db,
            "e2",
            "acc1",
            "t2",
            "Alice In",
            "alice@inbound.test",
            "[]",
            "inbox",
            300,
        );

        let hits = db.autocomplete_recipients("acc1", "alice", None, 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert_eq!(
            emails,
            vec!["alice@inbound.test", "alice@sent.test", "alice@stranger.test"],
            "direct contacts must outrank an inbound-only co-recipient"
        );
    }

    /// Ranking the context domain first is pre-existing behavior — the new
    /// direct-contact tiebreak slots in behind it, not in front.
    #[test]
    fn autocomplete_recipients_keeps_domain_match_as_primary_sort() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Newsletter",
            "bot@news.test",
            r#"["alice@acme.test"]"#,
            "inbox",
            100,
        );
        insert_contact_email(
            &db,
            "e2",
            "acc1",
            "t2",
            "Me",
            "me@example.com",
            r#"["alice@other.test"]"#,
            "sent",
            200,
        );

        let hits = db
            .autocomplete_recipients("acc1", "alice", Some("acme.test"), 10)
            .unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@acme.test", "alice@other.test"]);
        assert!(hits[0].2, "context-domain hit must report domain_match");
    }

    /// Custom IMAP folders are ordinary filed mail — their correspondents must
    /// still be suggested.
    #[test]
    fn autocomplete_recipients_keeps_custom_folder_contacts() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alice",
            "alice@example.com",
            "[]",
            "folder:Clients/Acme",
            100,
        );

        let hits = db.autocomplete_recipients("acc1", "alice", None, 10).unwrap();
        let emails: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert_eq!(emails, vec!["alice@example.com"]);
    }

    #[test]
    fn inbox_position_single_account_counts_newer_threads() {
        let db = Database::new_for_testing().unwrap();
        insert_email(&db, "e1", "acc1", "t1", 100);
        insert_email(&db, "e2", "acc1", "t2", 200);
        insert_email(&db, "e3", "acc1", "t3", 300);

        assert_eq!(
            db.get_email_inbox_position(AccountScope::Account("acc1"), "e3")
                .unwrap(),
            0
        );
        assert_eq!(
            db.get_email_inbox_position(AccountScope::Account("acc1"), "e1")
                .unwrap(),
            2
        );
    }

    #[test]
    fn inbox_position_all_enabled_counts_across_accounts() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@ex.com");
        insert_account(&db, "acc2", "a2@ex.com");
        insert_account(&db, "acc3", "a3@ex.com");

        insert_email(&db, "e1", "acc1", "t1", 100);
        insert_email(&db, "e2", "acc2", "t2", 200);
        insert_email(&db, "e3", "acc1", "t3", 300);
        // Disabled account's threads must not shift positions.
        insert_email(&db, "e4", "acc3", "t4", 400);
        set_account_enabled(&db, "acc3", false);

        // Unified order: e3 (300), e2 (200), e1 (100).
        assert_eq!(db.get_email_inbox_position(AccountScope::AllEnabled, "e3").unwrap(), 0);
        assert_eq!(db.get_email_inbox_position(AccountScope::AllEnabled, "e2").unwrap(), 1);
        assert_eq!(db.get_email_inbox_position(AccountScope::AllEnabled, "e1").unwrap(), 2);
    }

    #[test]
    fn inbox_position_all_enabled_thread_collision_scopes_target_to_own_account() {
        let db = Database::new_for_testing().unwrap();
        insert_account(&db, "acc1", "a1@ex.com");
        insert_account(&db, "acc2", "a2@ex.com");

        // Same thread_id string in both accounts. acc2's copy is newer, so it
        // must NOT be picked as the representative for acc1's email.
        insert_email(&db, "e1a", "acc1", "shared", 100);
        insert_email(&db, "e2a", "acc2", "shared", 300);
        insert_email(&db, "e-mid", "acc1", "t-mid", 200);

        // Unified order: e2a (300), e-mid (200), e1a (100).
        assert_eq!(db.get_email_inbox_position(AccountScope::AllEnabled, "e1a").unwrap(), 2);
    }

    #[test]
    fn autocomplete_cache_hits_on_repeat_and_invalidates_on_write() {
        let db = Database::new_for_testing().unwrap();
        insert_contact_email(
            &db,
            "e1",
            "acc1",
            "t1",
            "Alice",
            "alice@example.com",
            r#"["Bob <bob@example.com>"]"#,
            "sent",
            100,
        );

        let first = db.autocomplete_recipients("acc1", "bob", None, 10).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, "bob@example.com");

        // Cache entry should now be populated for acc1.
        assert!(db.autocomplete_cache.lock().unwrap().entries.contains_key("acc1"));

        // A second query with a different prefix reuses the cached snapshot.
        let second = db.autocomplete_senders("acc1", "alice", 10).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].0, "alice@example.com");

        // Writing a new email advances write_epoch and invalidates the cache immediately.
        insert_contact_email(
            &db,
            "e2",
            "acc1",
            "t2",
            "Carol",
            "carol@example.com",
            "[]",
            "inbox",
            200,
        );
        let third = db.autocomplete_recipients("acc1", "carol", None, 10).unwrap();
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].0, "carol@example.com");
    }
}
