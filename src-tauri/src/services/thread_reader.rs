//! The one way an email thread is read for a model.
//!
//! A reply usually carries the whole conversation before it as quoted text.
//! Reading each message whole therefore re-reads every earlier message once
//! per reply: a 7-message thread costs ~28 message-reads, and a model that
//! extracts facts from each reply extracts the same facts again and again.
//! This module reads a thread once, as a unit:
//!
//! - each message is reduced to its **new content**: a quoted block or a
//!   signature goes only when an earlier message of the thread already
//!   contains it, and an own paragraph only when it repeats one
//!   (`thread_clean::new_text`) — a forward, or a quote of mail that was never
//!   synced, stays;
//! - one **total** character budget is shared across the messages
//!   ([`allocate_budget`]): short messages whole, long ones a fair share, the
//!   oldest dropped when a share would be too small to be useful, and an
//!   optional **focus** message (the one a draft answers) served first;
//! - [`render_thread`] is the format the chat shows a thread in, and
//!   [`render_thread_markdown`] the one a thread is copied in for another app.
//!
//! Every feature that shows a thread — or one message of a thread — to a
//! model goes through here: the chat's thread context and `get_thread`,
//! reply drafts, research, and the per-email extractors (memory, tasks,
//! lenses) via [`message_new_content`]. Pure core, thin loaders at the end.

use std::collections::HashMap;

use crate::db::Database;
use crate::models::Email;
use crate::services::thread_clean::{clean_email_body, new_text, normalize_body, History};

/// One message of a thread as stored: raw body, before any cleaning.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadMessage {
    pub id: String,
    pub sender: String,
    pub sender_email: String,
    pub timestamp: i64,
    pub subject: String,
    /// Raw body (HTML or text).
    pub body: String,
    /// List preview, used when the body is missing.
    pub snippet: String,
}

impl ThreadMessage {
    pub fn from_email(email: &Email, body: String) -> Self {
        Self {
            id: email.id.clone(),
            sender: email.sender.clone(),
            sender_email: email.sender_email.clone(),
            timestamp: email.timestamp,
            subject: email.subject.clone(),
            body,
            snippet: email.snippet.clone(),
        }
    }
}

/// One message as the model reads it: its new content, cut to its share.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadMessage {
    /// 1-based position in the full thread (omitted messages included).
    pub position: usize,
    pub id: String,
    pub sender: String,
    pub sender_email: String,
    pub timestamp: i64,
    pub subject: String,
    pub text: String,
}

/// A thread read for a model: the kept messages, oldest first, and how many
/// of the oldest were dropped to fit the budget.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThreadRead {
    pub messages: Vec<ReadMessage>,
    pub omitted: usize,
}

/// How much of a thread to read.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadOptions {
    /// Characters of message text for the whole thread.
    pub budget_chars: usize,
    /// Below this share a message is dropped rather than cut to nothing.
    pub min_chars_per_message: usize,
    /// A message served first (up to `focus_max_chars`): the one a reply answers.
    pub focus_id: Option<String>,
    pub focus_max_chars: usize,
}

impl ReadOptions {
    /// A budget shared evenly, no focus.
    pub fn budget(budget_chars: usize) -> Self {
        Self {
            budget_chars,
            min_chars_per_message: MIN_CHARS_PER_MESSAGE,
            focus_id: None,
            focus_max_chars: 0,
        }
    }
}

/// Default share floor: a few sentences.
pub const MIN_CHARS_PER_MESSAGE: usize = 300;
/// The chat's thread budget (open email, conversation about a thread,
/// `get_thread`).
pub const CHAT_THREAD_BUDGET: usize = 16_000;
/// Each message's new content: what it adds to the thread. Pure.
///
/// Every message is compared with the ones before it ([`History`] holds their
/// whole bodies, quotes included): quoted text, signatures and paragraphs the
/// thread already has are dropped, anything else — a forward, a quote of mail
/// that was never synced, a first signature — stays. A message with no body
/// falls back to its list preview.
pub fn new_content(messages: &[ThreadMessage]) -> Vec<String> {
    let mut history = History::default();
    let mut out = Vec::with_capacity(messages.len());
    for m in messages {
        let normalized = normalize_body(&m.body);
        if normalized.trim().is_empty() {
            out.push(m.snippet.trim().to_string());
            continue;
        }
        out.push(new_text(&normalized, &history));
        history.add(&normalized);
    }
    out
}

/// Share `budget` chars across message lengths (`lens`, oldest first). Pure.
///
/// The focus message, when there is one, is served first (up to
/// `focus_max_chars`). The others then split what is left: the newest ones
/// that still get a useful share (`min_chars_per_message`, or their whole
/// length when shorter) are kept, the older ones get 0, and the kept ones are
/// water-filled — short messages whole, long ones an equal share of the rest.
pub fn allocate_budget(lens: &[usize], opts: &ReadOptions, focus: Option<usize>) -> Vec<usize> {
    let mut alloc = vec![0; lens.len()];
    let mut remaining = opts.budget_chars;
    if let Some(f) = focus.filter(|f| *f < lens.len()) {
        alloc[f] = lens[f].min(opts.focus_max_chars).min(remaining);
        remaining -= alloc[f];
    }
    let others: Vec<usize> = (0..lens.len()).filter(|i| Some(*i) != focus).collect();
    // Keep the newest messages that still leave each a useful share.
    let mut first_kept = others.len();
    while first_kept > 0 {
        let n = others.len() - first_kept + 1;
        let useful = opts.min_chars_per_message.min(lens[others[first_kept - 1]]);
        if remaining / n < useful {
            break;
        }
        first_kept -= 1;
    }
    let mut kept: Vec<usize> = others[first_kept..].to_vec();
    kept.sort_by_key(|&i| lens[i]);
    let mut slots = kept.len();
    for i in kept {
        let take = lens[i].min(remaining / slots);
        alloc[i] = take;
        remaining -= take;
        slots -= 1;
    }
    alloc
}

/// Char-aware cut with a "…" marker so the model knows the text continues.
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Read a thread: new content per message, the budget applied. Pure.
///
/// A message whose new content is empty (a reply that only quoted) is kept
/// with empty text — who answered, and when, is still part of the thread.
pub fn read_thread(messages: &[ThreadMessage], opts: &ReadOptions) -> ThreadRead {
    let texts = new_content(messages);
    let lens: Vec<usize> = texts.iter().map(|t| t.chars().count()).collect();
    let focus = opts
        .focus_id
        .as_ref()
        .and_then(|id| messages.iter().position(|m| &m.id == id));
    let alloc = allocate_budget(&lens, opts, focus);
    let mut read = ThreadRead::default();
    for (i, ((m, text), share)) in messages.iter().zip(&texts).zip(&alloc).enumerate() {
        if *share == 0 && lens[i] > 0 {
            read.omitted += 1;
            continue;
        }
        read.messages.push(ReadMessage {
            position: i + 1,
            id: m.id.clone(),
            sender: m.sender.clone(),
            sender_email: m.sender_email.clone(),
            timestamp: m.timestamp,
            subject: m.subject.clone(),
            text: truncate_chars(text, *share),
        });
    }
    read
}

fn format_date(unix_secs: i64) -> String {
    use chrono::TimeZone;
    chrono::Utc
        .timestamp_opt(unix_secs, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// The chat's thread format: a header, then each message with its id (so the
/// model can cite or reply to it), sender, date and new content. Pure.
pub fn render_thread(read: &ThreadRead) -> String {
    let Some(first) = read.messages.first() else {
        return String::new();
    };
    let total = read.messages.len() + read.omitted;
    let mut out = format!(
        "EMAIL THREAD CONTEXT\nSubject: {}\nMessages: {total}\n---\n\n",
        first.subject
    );
    if read.omitted > 0 {
        out.push_str(&format!("[{} earlier messages omitted]\n\n", read.omitted));
    }
    for m in &read.messages {
        let body = if m.text.is_empty() { "(no new content)" } else { &m.text };
        out.push_str(&format!(
            "[{n}] (id: {id}) From: {sender} <{addr}>\n    Date: {date}\n    Subject: {subj}\n\n{body}\n\n",
            n = m.position,
            id = m.id,
            sender = m.sender,
            addr = m.sender_email,
            date = format_date(m.timestamp),
            subj = m.subject,
        ));
    }
    out
}

/// A thread as Markdown, for pasting into another app: a title, the message
/// count, then one numbered block per message with its sender, date, new
/// content and the names of its attachments (`attachments` is keyed by email
/// id). The body goes in as written. Pure.
pub fn render_thread_markdown(read: &ThreadRead, attachments: &HashMap<String, Vec<String>>) -> String {
    let Some(first) = read.messages.first() else {
        return String::new();
    };
    let total = read.messages.len() + read.omitted;
    let noun = if total == 1 { "message" } else { "messages" };
    let mut out = format!("# {}\n\n{total} {noun}\n", first.subject);
    for m in &read.messages {
        let body = if m.text.is_empty() { "(no new content)" } else { &m.text };
        let from = if m.sender_email.is_empty() {
            m.sender.clone()
        } else {
            format!("{} <{}>", m.sender, m.sender_email)
        };
        out.push_str(&format!(
            "\n## {n}. {from} — {date}\n\n{body}\n",
            n = m.position,
            date = format_date(m.timestamp),
        ));
        if let Some(names) = attachments.get(&m.id).filter(|names| !names.is_empty()) {
            out.push_str(&format!("\nAttachments: {}\n", names.join(", ")));
        }
    }
    out
}

// ── Without names ───────────────────────────────────────────────────────────

/// Someone named in a thread's headers: a sender or a recipient.
#[derive(Debug, Clone, PartialEq)]
pub struct Party {
    pub name: String,
    pub email: String,
}

/// Up to three initials of a name; of the address's local part when there is
/// no name (or the name is itself an address).
fn initials(party: &Party) -> String {
    let source = if party.name.trim().is_empty() || party.name.contains('@') {
        party.email.split('@').next().unwrap_or_default()
    } else {
        &party.name
    };
    let letters: String = name_parts(source)
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .take(3)
        .collect();
    if letters.is_empty() {
        "?".to_string()
    } else {
        letters
    }
}

fn name_parts(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// The replacements that take the `parties` out of a text, in the order they
/// apply: their addresses, any other address, their full names, then each
/// word of a name of three letters or more (as capitalised in the name, so a
/// sender called "Support" does not rewrite the word "support").
fn name_rules(parties: &[Party]) -> Vec<(regex::Regex, String)> {
    let mut people: Vec<(&Party, String)> = Vec::new();
    for party in parties {
        let known = people.iter().any(|(p, _)| {
            if party.email.is_empty() {
                p.name == party.name
            } else {
                p.email.eq_ignore_ascii_case(&party.email)
            }
        });
        if known {
            continue;
        }
        let base = initials(party);
        let taken = |label: &str| people.iter().any(|(_, l)| l == label);
        let mut label = base.clone();
        let mut n = 2;
        while taken(&label) {
            label = format!("{base}{n}");
            n += 1;
        }
        people.push((party, label));
    }

    let rule = |pattern: String, label: &str| regex::Regex::new(&pattern).ok().map(|re| (re, label.to_string()));
    let mut rules = Vec::new();
    for (party, label) in &people {
        if !party.email.is_empty() {
            rules.extend(rule(format!("(?i){}", regex::escape(&party.email)), label));
        }
    }
    rules.extend(rule(
        r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}".to_string(),
        "[email]",
    ));
    let named = || people.iter().filter(|(p, _)| !p.name.contains('@'));
    for (party, label) in named() {
        let words: Vec<String> = name_parts(&party.name).map(regex::escape).collect();
        if words.len() > 1 {
            rules.extend(rule(format!(r"(?i)\b{}\b", words.join(r"\W+")), label));
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for (party, label) in named() {
        for word in name_parts(&party.name).filter(|w| w.chars().count() >= 3) {
            if !seen.contains(&word) {
                seen.push(word);
                rules.extend(rule(format!(r"\b{}\b", regex::escape(word)), label));
            }
        }
    }
    rules
}

/// The thread with its people taken out: each of the `parties` becomes their
/// initials (numbered when two share them) in the headings, the subject, the
/// text and the attachment names, and headings carry no address. Only people
/// in `parties` are recognised — a name that appears just in the text stays.
/// Pure.
pub fn without_names(
    read: &ThreadRead,
    attachments: &HashMap<String, Vec<String>>,
    parties: &[Party],
) -> (ThreadRead, HashMap<String, Vec<String>>) {
    let rules = name_rules(parties);
    let scrub = |text: &str| {
        rules.iter().fold(text.to_string(), |acc, (re, label)| {
            re.replace_all(&acc, label.as_str()).into_owned()
        })
    };
    let messages = read
        .messages
        .iter()
        .map(|m| ReadMessage {
            sender: scrub(if m.sender_email.is_empty() {
                &m.sender
            } else {
                &m.sender_email
            }),
            sender_email: String::new(),
            subject: scrub(&m.subject),
            text: scrub(&m.text),
            ..m.clone()
        })
        .collect();
    let attachments = attachments
        .iter()
        .map(|(id, names)| (id.clone(), names.iter().map(|n| scrub(n)).collect()))
        .collect();
    (
        ThreadRead {
            messages,
            omitted: read.omitted,
        },
        attachments,
    )
}

// ── Loaders ─────────────────────────────────────────────────────────────────

/// A thread's messages, oldest first, with their raw bodies.
pub fn load_thread(
    db: &Database,
    account_id: &str,
    thread_id: &str,
) -> crate::models::error::Result<Vec<ThreadMessage>> {
    let emails = db.get_thread(account_id, thread_id)?;
    Ok(emails
        .iter()
        .map(|e| ThreadMessage::from_email(e, db.get_email_body(&e.id).unwrap_or_default()))
        .collect())
}

/// What one message adds to its thread, keyed by the message.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageText {
    pub email_id: String,
    pub text: String,
}

/// Every message of a thread, oldest first, with its new content: a forward
/// of the whole conversation reads each message once, whether or not the
/// replies quoted what came before.
pub fn thread_new_content(
    db: &Database,
    account_id: &str,
    thread_id: &str,
) -> crate::models::error::Result<Vec<MessageText>> {
    let messages = load_thread(db, account_id, thread_id)?;
    Ok(messages
        .iter()
        .zip(new_content(&messages))
        .map(|(m, text)| MessageText {
            email_id: m.id.clone(),
            text,
        })
        .collect())
}

/// A whole thread as Markdown ([`render_thread_markdown`]), never cut: what
/// the email menu copies for another app. A message whose body is not stored
/// is read from its list preview and says so, so the copy never passes a
/// preview off as the message. `nameless` takes the senders and recipients
/// out ([`without_names`]).
pub fn thread_markdown(
    db: &Database,
    account_id: &str,
    thread_id: &str,
    nameless: bool,
) -> crate::models::error::Result<String> {
    let emails = db.get_thread(account_id, thread_id)?;
    if emails.is_empty() {
        return Err(crate::models::error::AppError::NotFound(format!(
            "thread {thread_id} for account {account_id}"
        )));
    }
    let mut messages = Vec::with_capacity(emails.len());
    let mut attachments = HashMap::new();
    for e in &emails {
        messages.push(ThreadMessage::from_email(e, db.get_email_body(&e.id)?));
        let names: Vec<String> = db
            .get_email_attachment_metas(&e.id)?
            .into_iter()
            .map(|a| a.filename)
            .collect();
        attachments.insert(e.id.clone(), names);
    }
    let mut read = read_thread(&messages, &ReadOptions::budget(usize::MAX));
    for (m, source) in read.messages.iter_mut().zip(&messages) {
        if source.body.trim().is_empty() && !m.text.is_empty() {
            m.text
                .push_str("\n\n(preview only: the body of this message is not downloaded)");
        }
    }
    if nameless {
        let parties: Vec<Party> = emails
            .iter()
            .flat_map(|e| {
                let sender = Party {
                    name: e.sender.clone(),
                    email: e.sender_email.clone(),
                };
                let others = e.recipients.iter().chain(&e.cc).map(|raw| {
                    let (name, email) = crate::util::email_addr::split_name_addr(raw);
                    Party { name, email }
                });
                std::iter::once(sender).chain(others)
            })
            .collect();
        let (read, attachments) = without_names(&read, &attachments, &parties);
        return Ok(render_thread_markdown(&read, &attachments));
    }
    Ok(render_thread_markdown(&read, &attachments))
}

/// One message's new content, read in the context of its thread: what an
/// extractor should read instead of a reply's full body with its quoted
/// history. Falls back to the message's own cleaned body when the thread
/// cannot be loaded.
pub fn message_new_content(db: &Database, email: &Email, raw_body: &str) -> String {
    let thread = match db.get_thread(&email.account_id, &email.thread_id) {
        Ok(t) if t.len() > 1 => t,
        _ => return clean_email_body(raw_body, usize::MAX),
    };
    // Earlier messages (and this one) only: later replies are not history.
    let mut messages: Vec<ThreadMessage> = Vec::new();
    for e in &thread {
        if e.id == email.id {
            messages.push(ThreadMessage::from_email(email, raw_body.to_string()));
            break;
        }
        messages.push(ThreadMessage::from_email(
            e,
            db.get_email_body(&e.id).unwrap_or_default(),
        ));
    }
    if messages.last().map(|m| m.id != email.id).unwrap_or(true) {
        return clean_email_body(raw_body, usize::MAX);
    }
    new_content(&messages).pop().unwrap_or_default()
}

/// One message's whole body as plain text, nothing removed (quotes,
/// signature): what forwarding that message on its own carries.
pub fn message_text(db: &Database, email_id: &str) -> crate::models::error::Result<String> {
    Ok(crate::services::thread_clean::body_to_plain_text(
        &db.get_email_body(email_id)?,
    ))
}

/// Test fixture shared by the extractors' tests: account `acct`, thread `t1`
/// with a request (`e1`) and a reply (`e2`) that quotes it.
#[cfg(test)]
pub(crate) mod fixtures {
    use crate::db::Database;

    pub const REQUEST: &str = "The first message asks for a budget for the customer portal before Friday.";
    pub const REPLY_NEW: &str = "We accept the budget of 4,000 EUR and start on Monday.";

    pub fn seed_quoting_thread(db: &Database) {
        use rusqlite::params;
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES ('acct', 'gmail', 'me@example.com', 'Me', 0)",
            [],
        )
        .unwrap();
        let reply = format!("{REPLY_NEW}\n\nOn Mon, 1 Jun 2017, Ana wrote:\n> {REQUEST}");
        for (id, ts, body) in [("e1", 100, REQUEST.to_string()), ("e2", 200, reply)] {
            conn.execute(
                "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
                 VALUES (?1,'acct','t1','Portal budget','Ana','ana@example.com','example.com',
                         '[]','[]','snip',?2,0,'primary',0)",
                params![id, ts],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO email_bodies(email_id, body) VALUES (?1, ?2)",
                params![id, body],
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_messages_new_content_in_its_thread_leaves_out_what_it_quotes() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        let email = db.get_email_by_id("e2").unwrap().expect("e2");
        let raw = db.get_email_body("e2").unwrap();
        assert_eq!(message_new_content(&db, &email, &raw), fixtures::REPLY_NEW);
    }

    fn set_body(db: &Database, id: &str, body: &str) {
        db.connection()
            .execute(
                "UPDATE email_bodies SET body = ?2 WHERE email_id = ?1",
                rusqlite::params![id, body],
            )
            .unwrap();
    }

    #[test]
    fn a_messages_text_keeps_what_it_quotes() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        let text = message_text(&db, "e2").unwrap();
        assert!(text.contains(fixtures::REPLY_NEW), "{text}");
        assert!(text.contains(fixtures::REQUEST), "{text}");
    }

    #[test]
    fn a_messages_text_leaves_out_its_stylesheet() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        set_body(
            &db,
            "e1",
            "<html><head><style>body{color:red}</style></head><body><p>Hello</p></body></html>",
        );
        let text = message_text(&db, "e1").unwrap();
        assert_eq!(text.trim(), "Hello");
    }

    #[test]
    fn a_plain_text_messages_text_keeps_bracketed_addresses() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        set_body(&db, "e1", "Write to Ana <ana@example.com>");
        let text = message_text(&db, "e1").unwrap();
        assert!(text.contains("ana@example.com"), "{text}");
    }

    #[test]
    fn a_threads_new_content_has_every_message_once_oldest_first() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        let texts = thread_new_content(&db, "acct", "t1").unwrap();
        assert_eq!(
            texts,
            vec![
                MessageText {
                    email_id: "e1".into(),
                    text: fixtures::REQUEST.into()
                },
                MessageText {
                    email_id: "e2".into(),
                    text: fixtures::REPLY_NEW.into()
                },
            ]
        );
    }

    fn msg(id: &str, ts: i64, body: &str) -> ThreadMessage {
        ThreadMessage {
            id: id.into(),
            sender: format!("Sender {id}"),
            sender_email: format!("{id}@example.com"),
            timestamp: ts,
            subject: "Budget for the portal".into(),
            body: body.into(),
            snippet: format!("snippet {id}"),
        }
    }

    const ASK: &str = "Could you send me a budget for the customer portal mock-up? We need it before Friday.";
    const ANSWER: &str = "Sure, the budget for the portal mock-up is 4,000 EUR, delivery in three weeks.";

    // ── new content ──

    #[test]
    fn a_reply_keeps_only_what_it_adds_when_the_quote_is_marked() {
        let thread = vec![
            msg("m1", 1, ASK),
            msg("m2", 2, &format!("{ANSWER}\n\nOn Mon, 1 Jun 2017, Ana wrote:\n> {ASK}")),
        ];
        let new = new_content(&thread);
        assert_eq!(new[0], ASK);
        assert_eq!(new[1], ANSWER);
    }

    #[test]
    fn a_repeated_paragraph_without_any_quote_marker_is_dropped() {
        // Clients that forward or paste the previous message without an
        // attribution line: the marker-based cut sees nothing to cut.
        let thread = vec![msg("m1", 1, ASK), msg("m2", 2, &format!("{ANSWER}\n\n{ASK}"))];
        assert_eq!(new_content(&thread)[1], ANSWER);
    }

    #[test]
    fn interleaved_quote_lines_go_only_when_the_thread_has_them() {
        // `ASK` is m1's text; "Anything else?" quotes something this thread
        // never had, so it is the only copy and stays.
        let body = format!("> {ASK}\nThe budget is 4,000 EUR.\n> Anything else?\nNo, that is all.");
        let new = new_content(&[msg("m1", 1, ASK), msg("m2", 2, &body)]);
        assert_eq!(new[1], "The budget is 4,000 EUR.\n> Anything else?\nNo, that is all.");
    }

    #[test]
    fn a_forward_quotes_what_was_written_without_the_app_footer() {
        // `get_thread_new_content` is what a forward quotes. A message sent
        // from the app stores the footer of its send, and a second one would
        // follow the quote out.
        use crate::services::i18n::Language;
        use crate::sync::provider::{email_footer_html, email_footer_plain};
        for footer in [email_footer_html(Language::En), email_footer_plain(Language::Es)] {
            let sent = msg("e1", 1, &format!("It is on its way.\n\nBest regards,\nUlises{footer}"));
            let texts = new_content(&[sent]);
            assert_eq!(texts, vec!["It is on its way.\n\nBest regards,\nUlises"], "{footer}");
        }
    }

    #[test]
    fn a_one_message_thread_keeps_a_forwarded_message() {
        let body = "FYI\n\n---------- Forwarded message ---------\nFrom: Ana <ana@example.com>\nSubject: Budget\n\nThe budget is 4,000 EUR.";
        assert!(new_content(&[msg("m1", 1, body)])[0].contains("The budget is 4,000 EUR."));
    }

    #[test]
    fn short_lines_that_repeat_are_kept() {
        let thread = vec![
            msg("m1", 1, &format!("{ASK}\n\nThanks!")),
            msg("m2", 2, &format!("{ANSWER}\n\nThanks!")),
        ];
        assert!(new_content(&thread)[1].ends_with("Thanks!"));
    }

    #[test]
    fn an_empty_body_falls_back_to_the_preview() {
        assert_eq!(new_content(&[msg("m1", 1, "")])[0], "snippet m1");
    }

    // ── budget ──

    #[test]
    fn short_messages_are_kept_whole_and_long_ones_share_the_rest() {
        assert_eq!(
            allocate_budget(&[100, 5000, 5000], &ReadOptions::budget(2100), None),
            vec![100, 1000, 1000]
        );
    }

    #[test]
    fn the_oldest_are_dropped_when_a_share_would_be_too_small() {
        // 6 long messages, 1000 chars: 166 each is below the 300 floor, so
        // only the newest three are read (333 each).
        let alloc = allocate_budget(&[5000; 6], &ReadOptions::budget(1000), None);
        assert_eq!(alloc, vec![0, 0, 0, 333, 333, 334]);
    }

    #[test]
    fn a_focus_message_is_served_first() {
        let opts = ReadOptions {
            focus_max_chars: 6000,
            ..ReadOptions::budget(7000)
        };
        let alloc = allocate_budget(&[5000, 5000, 8000], &opts, Some(2));
        assert_eq!(alloc[2], 6000);
        assert_eq!(alloc[0] + alloc[1], 1000);
    }

    #[test]
    fn nothing_to_share_nothing_allocated() {
        assert!(allocate_budget(&[], &ReadOptions::budget(1000), None).is_empty());
    }

    // ── read + render ──

    #[test]
    fn reading_a_thread_applies_new_content_and_the_budget() {
        let thread = vec![
            msg("m1", 1, ASK),
            msg("m2", 2, &format!("{ANSWER}\n\nOn Mon, 1 Jun 2017, Ana wrote:\n> {ASK}")),
        ];
        let read = read_thread(&thread, &ReadOptions::budget(10_000));
        assert_eq!(read.omitted, 0);
        assert_eq!(read.messages.len(), 2);
        assert_eq!(read.messages[1].text, ANSWER);
        let total: usize = read.messages.iter().map(|m| m.text.chars().count()).sum();
        assert!(total <= 10_000);
    }

    #[test]
    fn the_rendered_thread_names_each_message_by_id_and_notes_what_was_omitted() {
        let thread: Vec<ThreadMessage> = (1..=6)
            .map(|i| {
                msg(
                    &format!("m{i}"),
                    i,
                    &format!("message {i} says something new. ").repeat(160),
                )
            })
            .collect();
        let read = read_thread(&thread, &ReadOptions::budget(1000));
        assert_eq!(read.omitted, 3);
        let text = render_thread(&read);
        assert!(
            text.starts_with("EMAIL THREAD CONTEXT\nSubject: Budget for the portal\nMessages: 6\n"),
            "{text}"
        );
        assert!(text.contains("[3 earlier messages omitted]"), "{text}");
        assert!(text.contains("[4] (id: m4) From: Sender m4 <m4@example.com>"), "{text}");
        assert!(!text.contains("(id: m1)"), "{text}");
    }

    // ── markdown (sharing a thread with another app) ──

    fn read_msg(position: usize, id: &str, text: &str) -> ReadMessage {
        ReadMessage {
            position,
            id: id.into(),
            sender: "Ana".into(),
            sender_email: "ana@example.com".into(),
            timestamp: 100,
            subject: "Portal budget".into(),
            text: text.into(),
        }
    }

    fn no_attachments() -> HashMap<String, Vec<String>> {
        HashMap::new()
    }

    #[test]
    fn markdown_has_a_title_a_count_and_one_block_per_message() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        let expected = format!(
            "# Portal budget\n\n2 messages\n\n## 1. Ana <ana@example.com> — 1970-01-01 00:01 UTC\n\n{}\n\n## 2. Ana <ana@example.com> — 1970-01-01 00:03 UTC\n\n{}\n",
            fixtures::REQUEST,
            fixtures::REPLY_NEW
        );
        assert_eq!(thread_markdown(&db, "acct", "t1", false).unwrap(), expected);
    }

    #[test]
    fn a_single_message_thread_says_1_message() {
        let read = ThreadRead {
            messages: vec![read_msg(1, "e1", "Hello.")],
            omitted: 0,
        };
        let text = render_thread_markdown(&read, &no_attachments());
        assert!(text.starts_with("# Portal budget\n\n1 message\n\n## 1. "), "{text}");
    }

    #[test]
    fn a_reply_that_only_quotes_says_no_new_content() {
        let read = ThreadRead {
            messages: vec![read_msg(1, "e1", "Hello."), read_msg(2, "e2", "")],
            omitted: 0,
        };
        let text = render_thread_markdown(&read, &no_attachments());
        assert!(text.ends_with("UTC\n\n(no new content)\n"), "{text}");
    }

    #[test]
    fn attachment_names_follow_the_message_that_carries_them() {
        let read = ThreadRead {
            messages: vec![read_msg(1, "e1", "See attached."), read_msg(2, "e2", "Got it.")],
            omitted: 0,
        };
        let attachments = HashMap::from([("e1".to_string(), vec!["spec.pdf".to_string(), "shot.png".to_string()])]);
        let text = render_thread_markdown(&read, &attachments);
        assert!(
            text.contains("See attached.\n\nAttachments: spec.pdf, shot.png\n\n## 2. "),
            "{text}"
        );
        assert_eq!(text.matches("Attachments:").count(), 1, "{text}");
    }

    #[test]
    fn body_headings_do_not_pose_as_message_headings() {
        let read = ThreadRead {
            messages: vec![read_msg(1, "e1", "# Notes\nplain")],
            omitted: 0,
        };
        let text = render_thread_markdown(&read, &no_attachments());
        assert!(text.ends_with("UTC\n\n# Notes\nplain\n"), "{text}");
        assert_eq!(text.lines().filter(|l| l.starts_with("## 1. ")).count(), 1, "{text}");
    }

    fn seed_message(db: &Database, account: &str, id: &str, ts: i64, body: &str) {
        use rusqlite::params;
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES (?1, 'gmail', ?2, 'Me', 0)",
            params![account, format!("{account}@example.com")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails
             (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
              recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1,?2,'long','Release notes','Ana','ana@example.com','example.com',
                     '[]','[]','snip',?3,0,'primary',0)",
            params![id, account, ts],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO email_bodies(email_id, body) VALUES (?1, ?2)",
            params![id, body],
        )
        .unwrap();
    }

    // ── markdown without names or addresses ──

    fn party(name: &str, email: &str) -> Party {
        Party {
            name: name.into(),
            email: email.into(),
        }
    }

    fn read_from(position: usize, id: &str, sender: &str, email: &str, text: &str) -> ReadMessage {
        ReadMessage {
            sender: sender.into(),
            sender_email: email.into(),
            ..read_msg(position, id, text)
        }
    }

    fn nameless(messages: Vec<ReadMessage>, parties: &[Party]) -> String {
        let read = ThreadRead { messages, omitted: 0 };
        let (read, attachments) = without_names(&read, &no_attachments(), parties);
        render_thread_markdown(&read, &attachments)
    }

    #[test]
    fn a_nameless_heading_carries_initials_and_no_address() {
        let text = nameless(
            vec![read_from(1, "e1", "Ada Example", "ada@example.com", "hello")],
            &[party("Ada Example", "ada@example.com")],
        );
        assert!(text.contains("\n## 1. AE — 1970-01-01 00:01 UTC\n"), "{text}");
    }

    #[test]
    fn names_and_addresses_in_the_body_become_initials() {
        let text = nameless(
            vec![read_from(
                1,
                "e1",
                "Ada Example",
                "ada@example.com",
                "Hi Bob, I am Ada Example. Write to Ada@Example.com or to bob@example.org.",
            )],
            &[
                party("Ada Example", "ada@example.com"),
                party("Bob Stone", "bob@example.org"),
            ],
        );
        assert!(text.contains("Hi BS, I am AE. Write to AE or to BS."), "{text}");
    }

    #[test]
    fn an_address_of_someone_outside_the_thread_is_dropped() {
        let text = nameless(
            vec![read_from(
                1,
                "e1",
                "Ada Example",
                "ada@example.com",
                "ask carol@example.net",
            )],
            &[party("Ada Example", "ada@example.com")],
        );
        assert!(text.contains("ask [email]"), "{text}");
    }

    #[test]
    fn two_people_with_the_same_initials_stay_apart() {
        let text = nameless(
            vec![
                read_from(1, "e1", "Ada Example", "ada@example.com", "one"),
                read_from(2, "e2", "Alan Evans", "alan@example.com", "two"),
            ],
            &[
                party("Ada Example", "ada@example.com"),
                party("Alan Evans", "alan@example.com"),
            ],
        );
        assert!(text.contains("## 1. AE — "), "{text}");
        assert!(text.contains("## 2. AE2 — "), "{text}");
    }

    #[test]
    fn a_sender_without_a_name_gets_initials_from_the_address() {
        let text = nameless(
            vec![read_from(1, "e1", "", "dana.lopez@example.com", "hello")],
            &[party("", "dana.lopez@example.com")],
        );
        assert!(text.contains("## 1. DL — "), "{text}");
    }

    #[test]
    fn the_subject_and_attachment_names_lose_names_too() {
        let read = ThreadRead {
            messages: vec![ReadMessage {
                subject: "Feedback from Ada Example".into(),
                ..read_from(1, "e1", "Ada Example", "ada@example.com", "hello")
            }],
            omitted: 0,
        };
        let attachments = HashMap::from([("e1".to_string(), vec!["Ada-notes.pdf".to_string()])]);
        let (read, attachments) = without_names(&read, &attachments, &[party("Ada Example", "ada@example.com")]);
        let text = render_thread_markdown(&read, &attachments);
        assert!(text.starts_with("# Feedback from AE\n"), "{text}");
        assert!(text.contains("Attachments: AE-notes.pdf"), "{text}");
    }

    #[test]
    fn a_nameless_thread_markdown_names_nobody_from_its_headers() {
        let db = Database::new_for_testing().unwrap();
        seed_message(&db, "acct", "e1", 60, "Hi Bob, Ana here. Reply to ana@example.com.");
        db.connection()
            .execute(
                "UPDATE emails SET recipients_json = ?1 WHERE id = 'e1'",
                rusqlite::params![r#"["Bob Stone <bob@example.com>"]"#],
            )
            .unwrap();
        let text = thread_markdown(&db, "acct", "long", true).unwrap();
        assert!(text.contains("## 1. A — "), "{text}");
        assert!(text.contains("Hi BS, A here. Reply to A."), "{text}");
        assert!(!text.contains("example.com"), "{text}");
    }

    #[test]
    fn a_long_thread_is_never_cut() {
        let db = Database::new_for_testing().unwrap();
        for i in 0..40 {
            let body = format!("Entry {i} of the changelog reads as follows. ").repeat(45);
            seed_message(&db, "acct", &format!("m{i:02}"), 100 + i, &body);
        }
        let text = thread_markdown(&db, "acct", "long", false).unwrap();
        assert!(text.contains("\n40 messages\n"), "missing count");
        assert!(text.contains("\n## 1. "), "first message dropped");
        assert!(text.contains("\n## 40. "), "last message dropped");
        assert!(!text.contains('…'), "a message was cut");
        assert!(!text.contains("omitted"), "messages were omitted");
        assert!(text.chars().count() > 40 * 1_900, "{}", text.chars().count());
    }

    #[test]
    fn a_message_whose_body_is_not_downloaded_is_marked_as_a_preview() {
        let db = Database::new_for_testing().unwrap();
        seed_message(&db, "acct", "m1", 100, "The release notes are attached for review.");
        seed_message(&db, "acct", "m2", 200, "");
        let text = thread_markdown(&db, "acct", "long", false).unwrap();
        assert!(
            text.ends_with("UTC\n\nsnip\n\n(preview only: the body of this message is not downloaded)\n"),
            "{text}"
        );
        assert_eq!(text.matches("(preview only").count(), 1, "{text}");
    }

    #[test]
    fn thread_markdown_lists_the_attachments_recorded_for_a_message() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        db.insert_email_attachment_meta("e2", "acct", "att-1", "budget.pdf", "application/pdf", 10)
            .unwrap();
        let text = thread_markdown(&db, "acct", "t1", false).unwrap();
        assert!(
            text.ends_with(&format!("{}\n\nAttachments: budget.pdf\n", fixtures::REPLY_NEW)),
            "{text}"
        );
    }

    #[test]
    fn thread_markdown_errors_for_an_unknown_thread() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        let err = thread_markdown(&db, "acct", "t-missing", false).expect_err("no such thread");
        assert!(matches!(err, crate::models::error::AppError::NotFound(_)), "{err:?}");
    }

    #[test]
    fn thread_markdown_is_scoped_to_its_account() {
        let db = Database::new_for_testing().unwrap();
        fixtures::seed_quoting_thread(&db);
        seed_message(&db, "other", "o1", 100, "Nothing to see.");
        let err = thread_markdown(&db, "other", "t1", false).expect_err("another account's thread");
        assert!(matches!(err, crate::models::error::AppError::NotFound(_)), "{err:?}");
    }
}
