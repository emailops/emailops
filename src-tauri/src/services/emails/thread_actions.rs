//! Thread-level mailbox actions — mark read/unread, star/unstar, archive,
//! move back to the inbox and delete — with their provider write-back.
//!
//! Every action takes a list of threads, so one call serves the reading pane
//! (one thread) and bulk selection (many). Each thread is planned on its own
//! ([`plan_thread_action`], pure) and executed against the account's provider;
//! one thread failing never stops the others, and the report names the ones
//! that failed so the UI can roll back exactly those.
//!
//! The two families order their writes differently, following the actions
//! they extend (`mailbox_state`):
//!
//! - **read state and star** are local-first: the row changes immediately and
//!   is marked pending until the provider has it; the sync retries what is
//!   pending. An account whose provider cannot be reached still changes
//!   locally (the push waits for the next sync).
//! - **archive, move to inbox and delete** are provider-first, like folder
//!   moves: on IMAP and Graph they re-key the message, so a local-only change
//!   would leave a row the provider no longer knows under that id. A failure
//!   leaves the thread where it was and is reported.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
#[cfg(feature = "ts")]
use ts_rs::TS;

use crate::db::Database;
use crate::models::error::{AppError, Result};
use crate::models::{Account, Email};
use crate::services::app_handle::AppHandle;
use crate::services::logger;
use crate::sync::provider::{provider_supports_mailbox_writes, EmailProvider, MessageLocation, MoveTarget};

use super::folders::refile_moved_row;
use super::mailbox_state::{
    delete_email_with_provider, push_flag_to_provider, set_flag, set_flag_local, PushVia, PushedFlag,
};
use super::optimistic::LOCAL_SENT_ID_PREFIX;

/// One conversation of one account — thread ids are only unique per account.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct ThreadRef {
    pub account_id: String,
    pub thread_id: String,
}

/// What to do to a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub enum ThreadAction {
    MarkRead,
    MarkUnread,
    Star,
    Unstar,
    Archive,
    MoveToInbox,
    /// Take every Spam message of the conversation back to the inbox and
    /// record that it is not junk, so the detector never re-flags it.
    NotSpam,
    /// Move every message of the conversation to the provider's Trash.
    Delete,
}

/// A thread an action could not be applied to, with the error in the same
/// `{code, params, message}` shape `AppError` has at the command boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct ThreadActionFailure {
    pub account_id: String,
    pub thread_id: String,
    pub code: String,
    pub params: BTreeMap<String, String>,
    pub message: String,
}

/// The outcome of one action over many threads: every thread not listed in
/// `failed` was applied.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct ThreadActionReport {
    pub failed: Vec<ThreadActionFailure>,
}

impl ThreadActionFailure {
    pub(crate) fn new(thread: &ThreadRef, error: &AppError) -> Self {
        Self {
            account_id: thread.account_id.clone(),
            thread_id: thread.thread_id.clone(),
            code: error.code().to_string(),
            params: error.params().into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
            message: error.to_string(),
        }
    }
}

/// Where an action's provider writes go for one account.
pub enum ProviderAccess<'a> {
    /// The account's provider has no mailbox writes: changes stay local.
    LocalOnly,
    /// It has them, but could not be reached (offline, expired credentials).
    Unreachable(&'a AppError),
    Ready(&'a dyn EmailProvider),
}

/// Pure: which messages of a thread (as `get_thread` returns it: live rows,
/// oldest first) `action` changes.
///
/// - **Mark read** reads every unread message.
/// - **Mark unread** marks the latest received message unread — what Gmail
///   does — and nothing when the thread already has an unread message.
/// - **Star** stars the latest message, unless one is starred already; a
///   thread is starred when any of its messages is.
/// - **Unstar** unstars every starred message.
/// - **Archive** takes every inbox message out of the inbox; Sent, Spam,
///   Trash and folder copies stay where they are.
/// - **Move to inbox** brings back every archived message, and on IMAP every
///   message filed in a folder (the archive folder is one).
/// - **Not spam** brings back every message filed in Spam.
/// - **Delete** trashes every message, as deleting a conversation always has
///   (on IMAP, copies of one message go to Trash once:
///   [`copies_deleted_locally`]).
pub fn plan_thread_action(action: ThreadAction, messages: &[Email]) -> Vec<String> {
    let ids = |pred: &dyn Fn(&Email) -> bool| -> Vec<String> {
        messages.iter().filter(|m| pred(m)).map(|m| m.id.clone()).collect()
    };
    match action {
        ThreadAction::MarkRead => ids(&|m| !m.is_read),
        ThreadAction::MarkUnread => {
            if messages.iter().any(|m| !m.is_read) {
                return Vec::new();
            }
            latest(messages, |m| !m.is_sent && !in_spam_or_trash(m))
                .map(|m| vec![m.id.clone()])
                .unwrap_or_default()
        }
        ThreadAction::Star => {
            if messages.iter().any(|m| m.is_starred) {
                return Vec::new();
            }
            latest(messages, |m| !in_spam_or_trash(m))
                .map(|m| vec![m.id.clone()])
                .unwrap_or_default()
        }
        ThreadAction::Unstar => ids(&|m| m.is_starred),
        ThreadAction::Archive => ids(&|m| m.mailbox == "inbox"),
        ThreadAction::MoveToInbox => ids(&|m| m.mailbox == "archive" || m.mailbox.starts_with("folder:")),
        ThreadAction::NotSpam => ids(&|m| m.mailbox == "spam"),
        ThreadAction::Delete => ids(&|_| true),
    }
}

/// Pure: the messages a Delete takes out of the list without moving them to
/// Trash at the provider, because they are copies (same Message-ID) of a
/// message already in Trash or that another copy takes there.
///
/// A message sent to yourself is listed in Inbox and in Sent, as two UIDs on
/// IMAP. Proton Mail Bridge keeps them as one message, and moving the second
/// copy to a Trash that already holds it deletes the message for good (issue
/// #277). So one copy per Message-ID is moved, the received one when there is
/// a choice; on a server that stores two real copies, the other one stays
/// where it is. Messages without a Message-ID are each moved.
pub fn copies_deleted_locally(messages: &[Email]) -> Vec<String> {
    fn header(m: &Email) -> Option<&str> {
        m.message_id.as_deref().map(str::trim).filter(|h| !h.is_empty())
    }
    let mut local = Vec::new();
    for m in messages {
        let Some(h) = header(m) else {
            continue;
        };
        let copies: Vec<&Email> = messages.iter().filter(|c| header(c) == Some(h)).collect();
        let moved = copies
            .iter()
            .find(|c| c.mailbox == "trash")
            .or_else(|| copies.iter().find(|c| c.mailbox != "sent"))
            .or_else(|| copies.first());
        if moved.is_some_and(|c| c.id != m.id) {
            local.push(m.id.clone());
        }
    }
    local
}

/// Pure: whether `email` is a copy (same Message-ID) of a message already in
/// Trash. Deleting it on its own then stays local: moving it to a Trash that
/// already holds it deletes the message for good on Proton Mail Bridge
/// ([`copies_deleted_locally`], issue #277).
pub fn has_copy_in_trash(email: &Email, messages: &[Email]) -> bool {
    let header = |m: &Email| {
        m.message_id
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(str::to_owned)
    };
    let Some(h) = header(email) else {
        return false;
    };
    messages
        .iter()
        .any(|c| c.id != email.id && c.mailbox == "trash" && header(c).as_deref() == Some(h.as_str()))
}

fn in_spam_or_trash(m: &Email) -> bool {
    m.mailbox == "spam" || m.mailbox == "trash"
}

/// The newest message matching `preferred`, else the newest of all.
fn latest(messages: &[Email], preferred: impl Fn(&Email) -> bool) -> Option<&Email> {
    let order = |a: &&Email, b: &&Email| (a.timestamp, &a.id).cmp(&(b.timestamp, &b.id));
    messages
        .iter()
        .filter(|m| preferred(m))
        .max_by(order)
        .or_else(|| messages.iter().max_by(order))
}

/// Command entry point: apply `action` to every thread, resolving each
/// account's provider once. Never fails as a whole — the report lists the
/// threads that could not be changed.
pub async fn apply_thread_action(
    db: &Arc<Database>,
    threads: &[ThreadRef],
    action: ThreadAction,
    app: Option<AppHandle>,
) -> ThreadActionReport {
    let mut report = ThreadActionReport::default();
    for (account_id, group) in group_by_account(threads) {
        let account = match db.get_account(account_id) {
            Ok(Some(account)) => account,
            Ok(None) => {
                let e = AppError::NotFound(format!("Account {account_id} not found"));
                report
                    .failed
                    .extend(group.iter().map(|t| ThreadActionFailure::new(t, &e)));
                continue;
            }
            Err(e) => {
                report
                    .failed
                    .extend(group.iter().map(|t| ThreadActionFailure::new(t, &e)));
                continue;
            }
        };
        if !provider_supports_mailbox_writes(&account.provider) {
            apply_to_account(db, &account, &group, action, ProviderAccess::LocalOnly, &mut report).await;
            continue;
        }
        match super::build_provider(&account, app.clone()).await {
            Ok(provider) => {
                apply_to_account(
                    db,
                    &account,
                    &group,
                    action,
                    ProviderAccess::Ready(provider.as_ref()),
                    &mut report,
                )
                .await;
            }
            Err(e) => {
                apply_to_account(
                    db,
                    &account,
                    &group,
                    action,
                    ProviderAccess::Unreachable(&e),
                    &mut report,
                )
                .await;
            }
        }
    }
    report
}

/// Threads grouped per account, in the order the accounts first appear.
fn group_by_account(threads: &[ThreadRef]) -> Vec<(&str, Vec<&ThreadRef>)> {
    let mut groups: Vec<(&str, Vec<&ThreadRef>)> = Vec::new();
    for thread in threads {
        match groups.iter_mut().find(|(id, _)| *id == thread.account_id) {
            Some((_, group)) => group.push(thread),
            None => groups.push((thread.account_id.as_str(), vec![thread])),
        }
    }
    groups
}

/// Conservative concurrency cap for flag-push HTTP calls on REST providers
/// (Gmail / Outlook) during a bulk mark-read / star operation. Keeps bulk
/// actions responsive without tripping rate limits; individual requests still
/// back off through `send_post_json_with_retry`. IMAP runs strictly serially
/// (`1`) because a single mailbox connection cannot pipeline flag mutations.
const BULK_HTTP_FLAG_CONCURRENCY: usize = 4;

fn bulk_flag_concurrency(provider: &str) -> usize {
    match provider {
        "gmail" | "outlook" => BULK_HTTP_FLAG_CONCURRENCY,
        _ => 1,
    }
}

fn flag_spec(action: ThreadAction) -> Option<(PushedFlag, bool)> {
    match action {
        ThreadAction::MarkRead => Some((PushedFlag::Read, true)),
        ThreadAction::MarkUnread => Some((PushedFlag::Read, false)),
        ThreadAction::Star => Some((PushedFlag::Star, true)),
        ThreadAction::Unstar => Some((PushedFlag::Star, false)),
        _ => None,
    }
}

/// Apply `action` to one account's threads through `access`, logging one
/// summary line and recording each failure.
///
/// For local-first flag actions (`MarkRead`, `MarkUnread`, `Star`, `Unstar`),
/// every thread's local SQLite update runs first (phase 1, milliseconds) so
/// unread counters, tab switches, and concurrent syncs immediately see the new
/// state; provider pushes then run in phase 2 (with bounded concurrency for
/// Gmail/Outlook, sequential for IMAP).
pub async fn apply_to_account(
    db: &Arc<Database>,
    account: &Account,
    threads: &[&ThreadRef],
    action: ThreadAction,
    access: ProviderAccess<'_>,
    report: &mut ThreadActionReport,
) {
    let mut done = 0usize;
    let mut failed = 0usize;

    if let Some((flag, on)) = flag_spec(action) {
        let via = push_via(&access);
        let mut to_push: Vec<String> = Vec::new();
        for thread in threads {
            let result: Result<()> = (|| {
                let messages = db.get_thread(&account.id, &thread.thread_id)?;
                if messages.is_empty() {
                    return Err(AppError::NotFound(format!(
                        "Conversation {} not found",
                        thread.thread_id
                    )));
                }
                let targets = plan_thread_action(action, &messages);
                for id in &targets {
                    if set_flag_local(db, id, flag, on, &via)? {
                        to_push.push(id.clone());
                    }
                }
                if action == ThreadAction::MarkRead {
                    for id in &targets {
                        crate::services::tasks::on_email_read(db, id);
                    }
                }
                Ok(())
            })();
            match result {
                Ok(()) => done += 1,
                Err(e) => {
                    failed += 1;
                    logger::log(
                        "error",
                        "sync",
                        format!("[{}] Could not {} a conversation: {e}", account.email, verb(action)),
                    );
                    report.failed.push(ThreadActionFailure::new(thread, &e));
                }
            }
        }

        if let ProviderAccess::Ready(provider) = access {
            if !to_push.is_empty() {
                let concurrency = bulk_flag_concurrency(&account.provider);
                use futures::stream::{self, StreamExt};
                stream::iter(to_push)
                    .map(|id| async move {
                        if let Err(e) = push_flag_to_provider(db, &id, flag, on, provider).await {
                            logger::log(
                                "error",
                                "sync",
                                format!("[{}] Failed to settle flag push for {id}: {e}", account.email),
                            );
                        }
                    })
                    .buffer_unordered(concurrency)
                    .collect::<Vec<()>>()
                    .await;
            }
        }
    } else {
        for thread in threads {
            match apply_to_thread(db, account, &thread.thread_id, action, &access).await {
                Ok(()) => done += 1,
                Err(e) => {
                    failed += 1;
                    logger::log(
                        "error",
                        "sync",
                        format!("[{}] Could not {} a conversation: {e}", account.email, verb(action)),
                    );
                    report.failed.push(ThreadActionFailure::new(thread, &e));
                }
            }
        }
    }

    if done > 0 {
        logger::log(
            "success",
            "sync",
            format!("[{}] {} {done} conversation(s)", account.email, past_tense(action)),
        );
    }
    if failed > 0 && matches!(access, ProviderAccess::Unreachable(_)) {
        logger::log(
            "error",
            "sync",
            format!(
                "[{}] The mail provider could not be reached: {failed} conversation(s) left unchanged",
                account.email
            ),
        );
    }
}

fn verb(action: ThreadAction) -> &'static str {
    match action {
        ThreadAction::MarkRead => "mark as read",
        ThreadAction::MarkUnread => "mark as unread",
        ThreadAction::Star => "star",
        ThreadAction::Unstar => "unstar",
        ThreadAction::Archive => "archive",
        ThreadAction::MoveToInbox => "move to the inbox",
        ThreadAction::NotSpam => "take out of spam",
        ThreadAction::Delete => "delete",
    }
}

fn past_tense(action: ThreadAction) -> &'static str {
    match action {
        ThreadAction::MarkRead => "Marked as read",
        ThreadAction::MarkUnread => "Marked as unread",
        ThreadAction::Star => "Starred",
        ThreadAction::Unstar => "Unstarred",
        ThreadAction::Archive => "Archived",
        ThreadAction::MoveToInbox => "Moved to the inbox",
        ThreadAction::NotSpam => "Moved out of spam",
        ThreadAction::Delete => "Deleted",
    }
}

/// Apply `action` to one thread. Stops at the first message that fails; the
/// messages before it keep their change (each one is complete on its own).
pub async fn apply_to_thread(
    db: &Arc<Database>,
    account: &Account,
    thread_id: &str,
    action: ThreadAction,
    access: &ProviderAccess<'_>,
) -> Result<()> {
    let account_id = account.id.as_str();
    let messages = db.get_thread(account_id, thread_id)?;
    if messages.is_empty() {
        return Err(AppError::NotFound(format!("Conversation {thread_id} not found")));
    }
    let targets = plan_thread_action(action, &messages);
    // Deleted after the copies that go to Trash, so a refused move leaves
    // every copy listed.
    let local_copies = if action == ThreadAction::Delete && account.provider == "imap" {
        copies_deleted_locally(&messages)
    } else {
        Vec::new()
    };
    for id in &targets {
        if local_copies.contains(id) {
            continue;
        }
        let id = id.as_str();
        let Some(email) = messages.iter().find(|m| m.id == id) else {
            continue;
        };
        match action {
            ThreadAction::MarkRead | ThreadAction::MarkUnread => {
                set_flag(
                    db,
                    id,
                    PushedFlag::Read,
                    action == ThreadAction::MarkRead,
                    push_via(access),
                )
                .await?
            }
            ThreadAction::Star | ThreadAction::Unstar => {
                set_flag(db, id, PushedFlag::Star, action == ThreadAction::Star, push_via(access)).await?
            }
            ThreadAction::Archive => archive_message(db, email, writable(access)?).await?,
            ThreadAction::MoveToInbox => move_message_to_inbox(db, email, writable(access)?).await?,
            ThreadAction::NotSpam => not_spam_message(db, email, writable(access)?).await?,
            ThreadAction::Delete => delete_email_with_provider(db, id, writable(access)?).await?,
        }
    }
    for id in &local_copies {
        delete_email_with_provider(db, id, None).await?;
    }
    // A conversation the user archives or deletes is done with: its snooze
    // ends too (as in Gmail), so it neither lingers in the Snoozed view nor
    // wakes later.
    if matches!(action, ThreadAction::Archive | ThreadAction::Delete) {
        db.unsnooze_threads(&[(account_id, thread_id)])?;
    }
    // The same interaction signals the single-message read and delete
    // commands record (thread state, follow-up tasks).
    match action {
        ThreadAction::MarkRead => {
            for id in &targets {
                crate::services::tasks::on_email_read(db, id);
            }
        }
        ThreadAction::Archive if !targets.is_empty() => {
            if let Some(latest) = db.get_thread(account_id, thread_id)?.last() {
                crate::services::tasks::on_archived(db, &latest.id);
            }
        }
        // A soft delete keeps the rows, so `on_archived` still resolves them
        // (as the single-message `delete_email` command relies on).
        ThreadAction::Delete => {
            if let Some(latest) = targets.last() {
                crate::services::tasks::on_archived(db, latest);
            }
        }
        _ => {}
    }
    Ok(())
}

/// Mark one message read and take it out of the inbox: the rest of its
/// conversation and any snooze on it stay as they are. A message that has left
/// the inbox since it was fetched stays where it went. Records the read and
/// archive signals [`apply_to_thread`] records, which the chat's memory header
/// shows.
pub async fn read_and_archive_message(db: &Arc<Database>, email_id: &str, access: &ProviderAccess<'_>) -> Result<()> {
    let Some(email) = db.get_email(email_id)?.filter(|e| e.mailbox == "inbox") else {
        return Ok(());
    };
    if !email.is_read {
        set_flag(db, email_id, PushedFlag::Read, true, push_via(access)).await?;
        crate::services::tasks::on_email_read(db, email_id);
    }
    archive_message(db, &email, writable(access)?).await?;
    // Through the thread: IMAP and Graph re-key the row it just moved.
    if let Some(latest) = db.get_thread(&email.account_id, &email.thread_id)?.last() {
        crate::services::tasks::on_archived(db, &latest.id);
    }
    Ok(())
}

/// Local-first writes: an unreachable provider queues the push.
fn push_via<'a>(access: &ProviderAccess<'a>) -> PushVia<'a> {
    match access {
        ProviderAccess::LocalOnly => PushVia::Never,
        ProviderAccess::Unreachable(_) => PushVia::NextSync,
        ProviderAccess::Ready(provider) => PushVia::Now(*provider),
    }
}

/// Provider-first writes: an unreachable provider is the action's error.
fn writable<'a>(access: &ProviderAccess<'a>) -> Result<Option<&'a dyn EmailProvider>> {
    match access {
        ProviderAccess::LocalOnly => Ok(None),
        ProviderAccess::Unreachable(e) => Err(AppError::SyncError(format!(
            "the mail provider could not be reached: {e}"
        ))),
        ProviderAccess::Ready(provider) => Ok(Some(*provider)),
    }
}

/// Locally-composed Sent rows carry a synthetic id the provider never saw.
fn pushable<'a>(provider: Option<&'a dyn EmailProvider>, email: &Email) -> Option<&'a dyn EmailProvider> {
    provider.filter(|_| !email.id.starts_with(LOCAL_SENT_ID_PREFIX))
}

/// Take one message out of the inbox at the provider, then file the row where
/// the provider put it (re-keyed on IMAP and Graph). "No such message" means
/// the provider lost it under this id: the row is archived locally and the
/// state refresh follows it from there.
async fn archive_message(db: &Database, email: &Email, provider: Option<&dyn EmailProvider>) -> Result<()> {
    let local = || MessageLocation {
        id: email.id.clone(),
        mailbox: "archive".to_string(),
    };
    let location = match pushable(provider, email) {
        None => local(),
        Some(provider) => match provider.archive_message(&email.id, email.message_id.as_deref()).await {
            Ok(location) => location,
            Err(AppError::NotFound(_)) => local(),
            Err(e) => return Err(e),
        },
    };
    refile_moved_row(db, &email.id, &location.id, &location.mailbox)
}

/// Bring one archived (or foldered) message back to the inbox — the inverse
/// of [`archive_message`].
async fn move_message_to_inbox(db: &Database, email: &Email, provider: Option<&dyn EmailProvider>) -> Result<()> {
    let new_id = match pushable(provider, email) {
        None => email.id.clone(),
        Some(provider) => {
            match provider
                .move_message(&email.id, email.message_id.as_deref(), &MoveTarget::Inbox)
                .await
            {
                Ok(Some(moved)) => moved.id,
                Ok(None) | Err(AppError::NotFound(_)) => email.id.clone(),
                Err(e) => return Err(e),
            }
        }
    };
    refile_moved_row(db, &email.id, &new_id, "inbox")
}

/// Bring one Spam message back to the inbox — the inverse of "Confirm junk" —
/// and record the user's judgement under the id the message has now (IMAP
/// and Graph re-key a moved message). The move comes first: a refused move
/// leaves the message in Spam and records nothing.
async fn not_spam_message(db: &Arc<Database>, email: &Email, provider: Option<&dyn EmailProvider>) -> Result<()> {
    let new_id = super::spam::restore_from_spam(db, email, pushable(provider, email)).await?;
    crate::services::junk::set_feedback(db, &email.account_id, &new_id, false).await
}

/// Widen each row's star to its thread's: in the thread-deduped lists a row
/// stands for its conversation, which is starred when any message is.
pub fn widen_stars_to_threads(db: &Database, emails: &mut [Email]) -> Result<()> {
    let keys: Vec<(&str, &str)> = emails
        .iter()
        .filter(|e| !e.is_starred)
        .map(|e| (e.account_id.as_str(), e.thread_id.as_str()))
        .collect();
    if keys.is_empty() {
        return Ok(());
    }
    let starred = db.starred_threads(&keys)?;
    for email in emails.iter_mut() {
        if starred.contains(&(email.account_id.clone(), email.thread_id.clone())) {
            email.is_starred = true;
        }
    }
    Ok(())
}

/// Widen each row's unread state to its thread's, like
/// [`widen_stars_to_threads`]: a conversation is unread when any message is.
pub fn widen_unread_to_threads(db: &Database, emails: &mut [Email]) -> Result<()> {
    let keys: Vec<(&str, &str)> = emails
        .iter()
        .filter(|e| e.is_read)
        .map(|e| (e.account_id.as_str(), e.thread_id.as_str()))
        .collect();
    if keys.is_empty() {
        return Ok(());
    }
    let unread = db.unread_threads(&keys)?;
    for email in emails.iter_mut() {
        if unread.contains(&(email.account_id.clone(), email.thread_id.clone())) {
            email.is_read = false;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::provider::{
        EmailCategory, FakeEmailProvider, FakeFolderOp, FakeLatency, FakeMailboxOp, MessageRef,
    };

    fn message(id: &str, ts: i64, mailbox: &str) -> Email {
        Email {
            id: id.to_string(),
            account_id: "acc-1".to_string(),
            thread_id: "t-1".to_string(),
            message_id: Some(format!("<{id}@example.com>")),
            references: None,
            subject: "s".to_string(),
            sender: "Ana".to_string(),
            sender_email: "ana@example.com".to_string(),
            recipients: vec!["me@example.com".to_string()],
            cc: vec![],
            body: "body".to_string(),
            snippet: "body".to_string(),
            timestamp: ts,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: mailbox.to_string(),
            is_sent: mailbox == "sent",
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    fn with(mut email: Email, change: impl FnOnce(&mut Email)) -> Email {
        change(&mut email);
        email
    }

    fn ids(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    // ── planner ───────────────────────────────────────────────────────────

    #[test]
    fn mark_read_reads_every_unread_message() {
        let thread = [
            with(message("a", 1, "inbox"), |m| m.is_read = false),
            message("b", 2, "inbox"),
            with(message("c", 3, "inbox"), |m| m.is_read = false),
        ];
        assert_eq!(plan_thread_action(ThreadAction::MarkRead, &thread), ids(&["a", "c"]));
    }

    #[test]
    fn mark_unread_marks_the_latest_received_message_only_when_all_are_read() {
        let thread = [
            message("a", 1, "inbox"),
            message("b", 2, "inbox"),
            message("reply", 3, "sent"),
        ];
        assert_eq!(
            plan_thread_action(ThreadAction::MarkUnread, &thread),
            ids(&["b"]),
            "the user's own reply is not the one to mark"
        );

        let already_unread = [
            with(message("a", 1, "inbox"), |m| m.is_read = false),
            message("b", 2, "inbox"),
        ];
        assert!(plan_thread_action(ThreadAction::MarkUnread, &already_unread).is_empty());

        let only_sent = [message("s", 1, "sent")];
        assert_eq!(plan_thread_action(ThreadAction::MarkUnread, &only_sent), ids(&["s"]));
    }

    #[test]
    fn star_stars_the_latest_message_unless_the_thread_is_starred() {
        let thread = [
            message("a", 1, "inbox"),
            message("b", 2, "sent"),
            message("junk", 3, "spam"),
        ];
        assert_eq!(plan_thread_action(ThreadAction::Star, &thread), ids(&["b"]));

        let starred = [
            with(message("a", 1, "inbox"), |m| m.is_starred = true),
            message("b", 2, "inbox"),
        ];
        assert!(plan_thread_action(ThreadAction::Star, &starred).is_empty());
    }

    #[test]
    fn same_second_messages_pick_the_latest_by_id() {
        let thread = [message("a", 5, "inbox"), message("b", 5, "inbox")];
        assert_eq!(plan_thread_action(ThreadAction::Star, &thread), ids(&["b"]));
    }

    #[test]
    fn unstar_unstars_every_starred_message() {
        let thread = [
            with(message("a", 1, "inbox"), |m| m.is_starred = true),
            message("b", 2, "inbox"),
            with(message("c", 3, "archive"), |m| m.is_starred = true),
        ];
        assert_eq!(plan_thread_action(ThreadAction::Unstar, &thread), ids(&["a", "c"]));
    }

    #[test]
    fn archive_takes_only_inbox_messages_and_move_to_inbox_brings_back_archived_and_foldered_ones() {
        let thread = [
            message("in", 1, "inbox"),
            message("sent", 2, "sent"),
            message("arch", 3, "archive"),
            message("filed", 4, "folder:Archive"),
            message("bin", 5, "trash"),
            message("junk", 6, "spam"),
        ];
        assert_eq!(plan_thread_action(ThreadAction::Archive, &thread), ids(&["in"]));
        assert_eq!(
            plan_thread_action(ThreadAction::MoveToInbox, &thread),
            ids(&["arch", "filed"])
        );
    }

    #[test]
    fn not_spam_takes_only_the_spam_messages() {
        let thread = [
            message("in", 1, "inbox"),
            message("sent", 2, "sent"),
            message("junk1", 3, "spam"),
            message("arch", 4, "archive"),
            message("junk2", 5, "spam"),
        ];
        assert_eq!(
            plan_thread_action(ThreadAction::NotSpam, &thread),
            ids(&["junk1", "junk2"])
        );
    }

    #[test]
    fn delete_takes_every_message_of_the_thread() {
        let thread = [
            message("in", 1, "inbox"),
            message("sent", 2, "sent"),
            message("arch", 3, "archive"),
        ];
        assert_eq!(
            plan_thread_action(ThreadAction::Delete, &thread),
            ids(&["in", "sent", "arch"])
        );
    }

    #[test]
    fn copies_of_one_message_are_trashed_once_and_the_received_copy_goes() {
        let header = |h: &str| Some(format!("<{h}@example.com>"));
        let thread = [
            with(message("SENT::7", 1, "sent"), |m| m.message_id = header("self")),
            with(message("a", 1, "inbox"), |m| m.message_id = header("self")),
            message("reply", 2, "sent"),
            with(message("b", 3, "inbox"), |m| m.message_id = None),
            with(message("c", 4, "inbox"), |m| m.message_id = None),
        ];
        assert_eq!(copies_deleted_locally(&thread), ids(&["SENT::7"]));
    }

    #[test]
    fn a_message_already_in_trash_is_not_moved_there_again() {
        let header = || Some("<self@example.com>".to_string());
        let thread = [
            with(message("a", 1, "inbox"), |m| m.message_id = header()),
            with(message("TRASH::3", 1, "trash"), |m| m.message_id = header()),
            with(message("SENT::7", 1, "sent"), |m| m.message_id = header()),
        ];
        assert_eq!(copies_deleted_locally(&thread), ids(&["a", "SENT::7"]));
    }

    #[test]
    fn a_copy_of_a_message_already_in_trash_is_one_to_delete_alone_locally() {
        let header = || Some("<self@example.com>".to_string());
        let sent = with(message("SENT::7", 1, "sent"), |m| m.message_id = header());
        let thread = [
            with(message("TRASH::3", 1, "trash"), |m| m.message_id = header()),
            sent.clone(),
        ];
        assert!(has_copy_in_trash(&sent, &thread));
    }

    #[test]
    fn a_message_whose_copies_are_not_in_trash_goes_there() {
        let header = || Some("<self@example.com>".to_string());
        let sent = with(message("SENT::7", 1, "sent"), |m| m.message_id = header());
        let thread = [
            with(message("a", 1, "inbox"), |m| m.message_id = header()),
            sent.clone(),
        ];
        assert!(!has_copy_in_trash(&sent, &thread));
    }

    #[test]
    fn a_message_without_message_id_has_no_copies() {
        let lone = with(message("b", 1, "inbox"), |m| m.message_id = None);
        let thread = [
            with(message("TRASH::3", 1, "trash"), |m| m.message_id = None),
            lone.clone(),
        ];
        assert!(!has_copy_in_trash(&lone, &thread));
    }

    // ── executor ──────────────────────────────────────────────────────────

    fn test_db(rows: &[Email]) -> Arc<Database> {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc-1");
        db.insert_emails_batch(rows).unwrap();
        Arc::new(db)
    }

    fn row(db: &Database, id: &str) -> Option<Email> {
        db.get_email(id).unwrap()
    }

    async fn run(db: &Arc<Database>, action: ThreadAction, access: ProviderAccess<'_>) -> Result<()> {
        let account = db.get_account("acc-1").unwrap().unwrap();
        apply_to_thread(db, &account, "t-1", action, &access).await
    }

    #[tokio::test]
    async fn mark_unread_writes_locally_and_pushes_to_the_provider() {
        let db = test_db(&[message("a", 1, "inbox"), message("b", 2, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::MarkUnread, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert!(!row(&db, "b").unwrap().is_read);
        assert!(row(&db, "a").unwrap().is_read);
        assert_eq!(
            provider.mailbox_ops(),
            vec![FakeMailboxOp::SetReadState {
                message_id: "b".to_string(),
                read: false
            }]
        );
        assert!(db.pending_read_pushes("acc-1", 10).unwrap().is_empty());
    }

    #[tokio::test]
    async fn mark_unread_with_an_unreachable_provider_is_queued_for_the_sync() {
        let db = test_db(&[message("a", 1, "inbox")]);
        let offline = AppError::SyncError("offline".to_string());

        run(&db, ThreadAction::MarkUnread, ProviderAccess::Unreachable(&offline))
            .await
            .unwrap();

        assert!(!row(&db, "a").unwrap().is_read);
        let pending = db.pending_read_pushes("acc-1", 10).unwrap();
        assert_eq!(pending.len(), 1);
        assert!(!pending[0].is_read);
    }

    #[tokio::test]
    async fn star_and_unstar_push_the_star() {
        let db = test_db(&[message("a", 1, "inbox"), message("b", 2, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::Star, ProviderAccess::Ready(&provider))
            .await
            .unwrap();
        assert!(row(&db, "b").unwrap().is_starred);
        run(&db, ThreadAction::Unstar, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert!(!row(&db, "b").unwrap().is_starred);
        assert_eq!(
            provider.mailbox_ops(),
            vec![
                FakeMailboxOp::SetStarred {
                    message_id: "b".to_string(),
                    starred: true
                },
                FakeMailboxOp::SetStarred {
                    message_id: "b".to_string(),
                    starred: false
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_star_push_keeps_the_local_star_and_stays_pending() {
        let db = test_db(&[message("a", 1, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.fail_mailbox_writes("503");

        run(&db, ThreadAction::Star, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert!(row(&db, "a").unwrap().is_starred);
        assert_eq!(db.pending_star_pushes("acc-1", 10).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn archive_files_the_inbox_messages_under_archive_and_leaves_sent_alone() {
        let db = test_db(&[message("a", 1, "inbox"), message("reply", 2, "sent")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::Archive, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(row(&db, "a").unwrap().mailbox, "archive");
        assert_eq!(row(&db, "reply").unwrap().mailbox, "sent");
        assert_eq!(
            provider.mailbox_ops(),
            vec![FakeMailboxOp::Archive {
                message_id: "a".to_string()
            }]
        );
        let inbox = db
            .get_emails(
                crate::db::AccountScope::Account("acc-1"),
                50,
                0,
                None,
                Some("inbox"),
                None,
                false,
            )
            .unwrap();
        assert!(inbox.is_empty(), "the thread left the inbox");
    }

    #[tokio::test]
    async fn archive_re_keys_the_row_when_the_provider_moves_the_message() {
        let db = test_db(&[message("acc-1::7", 1, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.set_archive_location(MessageLocation {
            id: "acc-1::FOLDER::QXJjaGl2ZQ::3".to_string(),
            mailbox: "folder:Archive".to_string(),
        });

        run(&db, ThreadAction::Archive, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert!(row(&db, "acc-1::7").is_none());
        assert_eq!(
            row(&db, "acc-1::FOLDER::QXJjaGl2ZQ::3").unwrap().mailbox,
            "folder:Archive"
        );
    }

    #[tokio::test]
    async fn a_refused_archive_leaves_the_thread_in_the_inbox() {
        let db = test_db(&[message("a", 1, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.fail_mailbox_writes("503");

        let err = run(&db, ThreadAction::Archive, ProviderAccess::Ready(&provider))
            .await
            .unwrap_err();

        assert!(err.to_string().contains("503"), "{err}");
        assert_eq!(row(&db, "a").unwrap().mailbox, "inbox");
    }

    #[tokio::test]
    async fn archive_with_an_unreachable_provider_is_refused_not_queued() {
        let db = test_db(&[message("a", 1, "inbox")]);
        let offline = AppError::SyncError("offline".to_string());

        assert!(run(&db, ThreadAction::Archive, ProviderAccess::Unreachable(&offline))
            .await
            .is_err());
        assert_eq!(row(&db, "a").unwrap().mailbox, "inbox");
    }

    #[tokio::test]
    async fn archive_of_a_message_the_provider_lost_is_archived_locally() {
        let db = test_db(&[message("a", 1, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.fail_mailbox_writes_as_not_found();

        run(&db, ThreadAction::Archive, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(row(&db, "a").unwrap().mailbox, "archive");
    }

    #[tokio::test]
    async fn local_only_accounts_archive_and_move_back_without_provider_calls() {
        let db = test_db(&[message("a", 1, "inbox")]);

        run(&db, ThreadAction::Archive, ProviderAccess::LocalOnly)
            .await
            .unwrap();
        assert_eq!(row(&db, "a").unwrap().mailbox, "archive");
        run(&db, ThreadAction::MoveToInbox, ProviderAccess::LocalOnly)
            .await
            .unwrap();
        assert_eq!(row(&db, "a").unwrap().mailbox, "inbox");
    }

    #[tokio::test]
    async fn archiving_or_deleting_a_snoozed_thread_ends_its_snooze() {
        for action in [ThreadAction::Archive, ThreadAction::Delete] {
            let db = test_db(&[message("a", 1, "inbox")]);
            db.snooze_threads(&[("acc-1", "t-1")], 9_999_999_999, 1).unwrap();
            run(&db, action, ProviderAccess::LocalOnly).await.unwrap();
            assert!(
                db.pending_snoozes().unwrap().is_empty(),
                "{action:?} must end the snooze (Gmail does the same)"
            );
        }
        // Other actions leave it snoozed.
        let db = test_db(&[message("a", 1, "inbox")]);
        db.snooze_threads(&[("acc-1", "t-1")], 9_999_999_999, 1).unwrap();
        run(&db, ThreadAction::Star, ProviderAccess::LocalOnly).await.unwrap();
        assert_eq!(db.pending_snoozes().unwrap().len(), 1);
    }

    fn interactions(db: &Database, kind: &str) -> Vec<Option<String>> {
        db.recent_interaction_events("acc-1", 50)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == kind)
            .map(|e| e.email_id)
            .collect()
    }

    #[tokio::test]
    async fn mark_read_records_a_read_signal_for_each_message_it_reads() {
        let unread = |m: Email| with(m, |e| e.is_read = false);
        let db = test_db(&[
            unread(message("a", 1, "inbox")),
            unread(message("b", 2, "inbox")),
            message("c", 3, "inbox"),
        ]);
        run(&db, ThreadAction::MarkRead, ProviderAccess::LocalOnly)
            .await
            .unwrap();
        let mut read = interactions(&db, "read");
        read.sort();
        assert_eq!(read, vec![Some("a".to_string()), Some("b".to_string())]);
    }

    #[tokio::test]
    async fn archive_resolves_the_thread_through_its_latest_message() {
        let db = test_db(&[message("a", 1, "inbox"), message("b", 2, "inbox")]);
        run(&db, ThreadAction::Archive, ProviderAccess::LocalOnly)
            .await
            .unwrap();
        assert_eq!(interactions(&db, "archive"), vec![Some("b".to_string())]);
        assert_eq!(
            db.get_thread_state("acc-1", "t-1").unwrap().unwrap().awaiting,
            "resolved"
        );
    }

    #[tokio::test]
    async fn archiving_a_thread_with_nothing_in_the_inbox_records_no_archive() {
        let db = test_db(&[message("a", 1, "archive")]);
        run(&db, ThreadAction::Archive, ProviderAccess::LocalOnly)
            .await
            .unwrap();
        assert!(interactions(&db, "archive").is_empty());
        assert!(db.get_thread_state("acc-1", "t-1").unwrap().is_none());
    }

    #[tokio::test]
    async fn delete_resolves_the_thread_like_an_archive() {
        let db = test_db(&[message("a", 1, "inbox"), message("b", 2, "inbox")]);
        run(&db, ThreadAction::Delete, ProviderAccess::LocalOnly).await.unwrap();
        assert_eq!(interactions(&db, "archive"), vec![Some("b".to_string())]);
        assert_eq!(
            db.get_thread_state("acc-1", "t-1").unwrap().unwrap().awaiting,
            "resolved"
        );
    }

    #[tokio::test]
    async fn move_to_inbox_brings_an_archived_thread_back_through_the_provider() {
        let archived = message("a", 1, "archive");
        let db = test_db(std::slice::from_ref(&archived));
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(archived, EmailCategory::Primary, vec![]);

        run(&db, ThreadAction::MoveToInbox, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(row(&db, "a").unwrap().mailbox, "inbox");
        assert_eq!(
            provider.folder_ops(),
            vec![FakeFolderOp::Move {
                message_id: "a".to_string(),
                mailbox_value: "inbox".to_string()
            }]
        );
    }

    fn junk_override(db: &Database, id: &str) -> Option<String> {
        db.get_junk_verdicts_batch(&[id.to_string()])
            .unwrap()
            .remove(id)
            .and_then(|v| v.user_override)
    }

    #[tokio::test]
    async fn not_spam_moves_the_spam_messages_to_the_inbox_and_records_not_junk() {
        let junk = message("a", 1, "spam");
        let db = test_db(&[junk.clone(), message("b", 2, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(junk, EmailCategory::Primary, vec![]);

        run(&db, ThreadAction::NotSpam, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(row(&db, "a").unwrap().mailbox, "inbox");
        assert_eq!(
            provider.folder_ops(),
            vec![FakeFolderOp::Move {
                message_id: "a".to_string(),
                mailbox_value: "inbox".to_string()
            }]
        );
        assert_eq!(junk_override(&db, "a").as_deref(), Some("not_junk"));
        assert_eq!(junk_override(&db, "b"), None);
    }

    #[tokio::test]
    async fn not_spam_records_not_junk_under_the_id_the_provider_gave_the_message() {
        let junk = message("a", 1, "spam");
        let db = test_db(std::slice::from_ref(&junk));
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(junk, EmailCategory::Primary, vec![]);
        provider.set_move_result(Some(MessageRef {
            id: "a-moved".to_string(),
            thread_id: "t-1".to_string(),
        }));

        run(&db, ThreadAction::NotSpam, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(row(&db, "a-moved").unwrap().mailbox, "inbox");
        assert_eq!(junk_override(&db, "a-moved").as_deref(), Some("not_junk"));
    }

    #[tokio::test]
    async fn not_spam_of_a_message_the_provider_lost_is_moved_locally() {
        // The fake provider has never seen "a": its move answers NotFound.
        let db = test_db(&[message("a", 1, "spam")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::NotSpam, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(row(&db, "a").unwrap().mailbox, "inbox");
        assert_eq!(junk_override(&db, "a").as_deref(), Some("not_junk"));
    }

    #[tokio::test]
    async fn not_spam_with_an_unreachable_provider_leaves_the_thread_in_spam() {
        let db = test_db(&[message("a", 1, "spam")]);
        let offline = AppError::SyncError("offline".to_string());

        let err = run(&db, ThreadAction::NotSpam, ProviderAccess::Unreachable(&offline))
            .await
            .unwrap_err();

        assert!(matches!(err, AppError::SyncError(_)), "{err:?}");
        assert_eq!(row(&db, "a").unwrap().mailbox, "spam");
        assert_eq!(junk_override(&db, "a"), None);
    }

    #[tokio::test]
    async fn not_spam_on_a_local_only_account_moves_without_provider_calls() {
        let db = test_db(&[message("a", 1, "spam")]);

        run(&db, ThreadAction::NotSpam, ProviderAccess::LocalOnly)
            .await
            .unwrap();

        assert_eq!(row(&db, "a").unwrap().mailbox, "inbox");
        assert_eq!(junk_override(&db, "a").as_deref(), Some("not_junk"));
    }

    #[tokio::test]
    async fn a_missing_thread_is_not_found() {
        let db = test_db(&[]);
        let err = run(&db, ThreadAction::Star, ProviderAccess::LocalOnly)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "{err:?}");
    }

    #[tokio::test]
    async fn the_report_lists_only_the_threads_that_failed() {
        let db = Database::new_for_testing().unwrap();
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at)
                 VALUES ('acc-1', 'exchange-ews', 'me@example.com', 'Me', 0)",
                [],
            )
            .unwrap();
        db.insert_emails_batch(&[message("a", 1, "inbox")]).unwrap();
        let db = Arc::new(db);
        let threads = vec![
            ThreadRef {
                account_id: "acc-1".to_string(),
                thread_id: "t-1".to_string(),
            },
            ThreadRef {
                account_id: "acc-1".to_string(),
                thread_id: "t-missing".to_string(),
            },
            ThreadRef {
                account_id: "acc-gone".to_string(),
                thread_id: "t-1".to_string(),
            },
        ];

        let report = apply_thread_action(&db, &threads, ThreadAction::Archive, None).await;

        let failed: Vec<(&str, &str, &str)> = report
            .failed
            .iter()
            .map(|f| (f.account_id.as_str(), f.thread_id.as_str(), f.code.as_str()))
            .collect();
        assert_eq!(
            failed,
            vec![("acc-1", "t-missing", "not_found"), ("acc-gone", "t-1", "not_found")]
        );
        assert_eq!(
            row(&db, "a").unwrap().mailbox,
            "archive",
            "the account keeps its mail local"
        );
    }

    #[test]
    fn a_failure_carries_the_error_in_its_wire_shape() {
        let failure = ThreadActionFailure::new(
            &ThreadRef {
                account_id: "acc-1".to_string(),
                thread_id: "t-1".to_string(),
            },
            &AppError::NoArchiveFolder,
        );
        assert_eq!(failure.code, "no_archive_folder");
        assert!(failure.params.is_empty());
        assert!(failure.message.contains("Archive"));
    }

    #[test]
    fn a_thread_row_is_starred_when_any_of_its_messages_is() {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account("acc-1");
        let older_starred = with(message("old", 1, "inbox"), |m| m.is_starred = true);
        let other_thread = with(message("x", 1, "inbox"), |m| m.thread_id = "t-2".to_string());
        db.insert_emails_batch(&[older_starred, message("new", 2, "inbox"), other_thread.clone()])
            .unwrap();
        let mut rows = vec![message("new", 2, "inbox"), other_thread];

        widen_stars_to_threads(&db, &mut rows).unwrap();

        assert!(rows[0].is_starred, "the thread has a starred message");
        assert!(!rows[1].is_starred);
    }

    // ── delete ────────────────────────────────────────────────────────────

    fn live_thread(db: &Database) -> Vec<String> {
        db.get_thread("acc-1", "t-1")
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect()
    }

    #[tokio::test]
    async fn delete_trashes_every_message_at_the_provider_then_locally() {
        let db = test_db(&[message("a", 1, "inbox"), message("reply", 2, "sent")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::Delete, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert!(live_thread(&db).is_empty(), "the thread is gone");
        let trashed: Vec<String> = provider
            .mailbox_ops()
            .into_iter()
            .filter_map(|op| match op {
                FakeMailboxOp::Trash { message_id, .. } => Some(message_id),
                _ => None,
            })
            .collect();
        assert_eq!(trashed, ids(&["a", "reply"]));
    }

    #[tokio::test]
    async fn a_refused_delete_keeps_the_thread() {
        let db = test_db(&[message("a", 1, "inbox")]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.fail_mailbox_writes("503");

        assert!(run(&db, ThreadAction::Delete, ProviderAccess::Ready(&provider))
            .await
            .is_err());
        assert_eq!(live_thread(&db), ids(&["a"]));
    }

    #[tokio::test]
    async fn delete_with_an_unreachable_provider_is_refused_not_queued() {
        let db = test_db(&[message("a", 1, "inbox")]);
        let offline = AppError::SyncError("offline".to_string());

        assert!(run(&db, ThreadAction::Delete, ProviderAccess::Unreachable(&offline))
            .await
            .is_err());
        assert_eq!(live_thread(&db), ids(&["a"]));
    }

    #[tokio::test]
    async fn local_only_accounts_delete_without_provider_calls() {
        let db = test_db(&[message("a", 1, "inbox")]);

        run(&db, ThreadAction::Delete, ProviderAccess::LocalOnly).await.unwrap();

        assert!(live_thread(&db).is_empty());
    }

    /// A message sent to yourself is listed in Inbox and Sent: on IMAP, two
    /// UIDs with one Message-ID.
    fn sent_to_self() -> [Email; 2] {
        let header = || Some("<self@example.com>".to_string());
        [
            with(message("SENT::7", 1, "sent"), |m| m.message_id = header()),
            with(message("a", 1, "inbox"), |m| m.message_id = header()),
        ]
    }

    fn imap_db(rows: &[Email]) -> Arc<Database> {
        let db = Database::new_for_testing().unwrap();
        db.seed_test_account_with_provider("acc-1", "imap");
        db.insert_emails_batch(rows).unwrap();
        Arc::new(db)
    }

    fn trashed(provider: &FakeEmailProvider) -> Vec<String> {
        provider
            .mailbox_ops()
            .into_iter()
            .filter_map(|op| match op {
                FakeMailboxOp::Trash { message_id, .. } => Some(message_id),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn delete_on_imap_moves_a_message_listed_in_inbox_and_sent_to_trash_once() {
        // Issue #277: Proton Mail Bridge deletes a message for good when a
        // second copy of it is moved to a Trash that already holds it.
        let db = imap_db(&sent_to_self());
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::Delete, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(trashed(&provider), ids(&["a"]), "the received copy goes, once");
        assert!(live_thread(&db).is_empty(), "both copies leave the list");
    }

    #[tokio::test]
    async fn delete_on_imap_does_not_move_a_copy_whose_message_is_already_in_trash() {
        let header = || Some("<self@example.com>".to_string());
        let db = imap_db(&[
            with(message("TRASH::3", 1, "trash"), |m| m.message_id = header()),
            with(message("SENT::7", 1, "sent"), |m| m.message_id = header()),
        ]);
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::Delete, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(trashed(&provider), ids(&["TRASH::3"]), "the Sent copy is not moved");
        assert!(live_thread(&db).is_empty());
    }

    #[tokio::test]
    async fn a_refused_imap_delete_keeps_every_copy_of_the_message() {
        let db = imap_db(&sent_to_self());
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.fail_mailbox_writes("503");

        assert!(run(&db, ThreadAction::Delete, ProviderAccess::Ready(&provider))
            .await
            .is_err());
        assert_eq!(live_thread(&db), ids(&["SENT::7", "a"]));
    }

    #[tokio::test]
    async fn delete_on_gmail_still_trashes_every_copy() {
        let db = test_db(&sent_to_self());
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        run(&db, ThreadAction::Delete, ProviderAccess::Ready(&provider))
            .await
            .unwrap();

        assert_eq!(trashed(&provider), ids(&["SENT::7", "a"]));
    }

    #[tokio::test]
    async fn bulk_delete_reports_only_the_threads_that_failed() {
        let db = Database::new_for_testing().unwrap();
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at)
                 VALUES ('acc-1', 'exchange-ews', 'me@example.com', 'Me', 0)",
                [],
            )
            .unwrap();
        let mut other = message("b", 2, "inbox");
        other.thread_id = "t-2".to_string();
        db.insert_emails_batch(&[message("a", 1, "inbox"), other]).unwrap();
        let db = Arc::new(db);
        let thread = |id: &str| ThreadRef {
            account_id: "acc-1".to_string(),
            thread_id: id.to_string(),
        };

        let report = apply_thread_action(
            &db,
            &[thread("t-1"), thread("t-2"), thread("t-missing")],
            ThreadAction::Delete,
            None,
        )
        .await;

        let failed: Vec<&str> = report.failed.iter().map(|f| f.thread_id.as_str()).collect();
        assert_eq!(failed, vec!["t-missing"]);
        assert!(live_thread(&db).is_empty());
        assert!(db.get_thread("acc-1", "t-2").unwrap().is_empty());
    }

    #[tokio::test]
    async fn bulk_mark_read_writes_all_threads_locally_first_and_pushes_to_gmail() {
        let mut msgs = Vec::new();
        for i in 0..10 {
            let mut m = message(&format!("m-{i}"), i + 1, "inbox");
            m.thread_id = format!("t-{i}");
            m.is_read = false;
            msgs.push(m);
        }
        let db = test_db(&msgs);
        let account = db.get_account("acc-1").unwrap().unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.set_latency(FakeLatency {
            flag_write: std::time::Duration::from_millis(15),
            ..Default::default()
        });
        let refs: Vec<ThreadRef> = (0..10)
            .map(|i| ThreadRef {
                account_id: "acc-1".to_string(),
                thread_id: format!("t-{i}"),
            })
            .collect();
        let ref_ptrs: Vec<&ThreadRef> = refs.iter().collect();
        let mut report = ThreadActionReport::default();

        apply_to_account(
            &db,
            &account,
            &ref_ptrs,
            ThreadAction::MarkRead,
            ProviderAccess::Ready(&provider),
            &mut report,
        )
        .await;

        assert!(report.failed.is_empty());
        for i in 0..10 {
            assert!(db.get_email(&format!("m-{i}")).unwrap().unwrap().is_read);
        }
        // Pending markers cleared once Gmail push succeeded.
        assert!(db.pending_read_pushes("acc-1", 50).unwrap().is_empty());
        let pushed: usize = provider.calls().into_iter().filter(|c| c == "set_read_state").count();
        assert_eq!(pushed, 10);
        let peak = provider.max_concurrent_flag_writes();
        assert!(
            peak > 1 && peak <= BULK_HTTP_FLAG_CONCURRENCY,
            "expected bounded concurrent Gmail flag pushes (2..={BULK_HTTP_FLAG_CONCURRENCY}), got {peak}"
        );
    }

    #[tokio::test]
    async fn bulk_mark_read_on_imap_pushes_strictly_serially() {
        let mut msgs = Vec::new();
        for i in 0..5 {
            let mut m = message(&format!("m-{i}"), i + 1, "inbox");
            m.thread_id = format!("t-{i}");
            m.is_read = false;
            msgs.push(m);
        }
        let db = imap_db(&msgs);
        let account = db.get_account("acc-1").unwrap().unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.set_latency(FakeLatency {
            flag_write: std::time::Duration::from_millis(10),
            ..Default::default()
        });
        let refs: Vec<ThreadRef> = (0..5)
            .map(|i| ThreadRef {
                account_id: "acc-1".to_string(),
                thread_id: format!("t-{i}"),
            })
            .collect();
        let ref_ptrs: Vec<&ThreadRef> = refs.iter().collect();
        let mut report = ThreadActionReport::default();

        apply_to_account(
            &db,
            &account,
            &ref_ptrs,
            ThreadAction::MarkRead,
            ProviderAccess::Ready(&provider),
            &mut report,
        )
        .await;

        assert!(report.failed.is_empty());
        for i in 0..5 {
            assert!(db.get_email(&format!("m-{i}")).unwrap().unwrap().is_read);
        }
        assert!(db.pending_read_pushes("acc-1", 50).unwrap().is_empty());
        let pushed: usize = provider.calls().into_iter().filter(|c| c == "set_read_state").count();
        assert_eq!(pushed, 5);
        assert_eq!(provider.max_concurrent_flag_writes(), 1);
    }
}
