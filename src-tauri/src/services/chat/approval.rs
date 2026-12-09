//! Asking the user before a chat turn calls an external tool.
//!
//! The model wrote the call's arguments after reading the mailbox, and they
//! are about to leave for a third party: the turn shows them and waits. A
//! request is answered by the user (`answer`), by the turn being cancelled,
//! or by the timeout, which counts as a no. After the first no, the rest of
//! the turn's requests are refused without asking, so a turn nobody is
//! watching holds the AI queue for one timeout at most.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::services::events;

/// How long a request waits for the user. The turn holds the AI queue
/// meanwhile, so this is short.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
/// How often a waiting request checks the turn's Cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// A request waiting for its answer, and the tool it is about.
struct Pending {
    tool: String,
    answer: oneshot::Sender<bool>,
}

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Assistant message ids of the turns in which a request was not approved.
fn denied_turns() -> &'static Mutex<HashSet<String>> {
    static DENIED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    DENIED.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Lives as long as a turn: dropping it forgets that the turn was denied.
pub(crate) struct TurnScope {
    message_id: String,
}

impl Drop for TurnScope {
    fn drop(&mut self) {
        denied_turns()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.message_id);
    }
}

pub(crate) fn turn_scope(message_id: &str) -> TurnScope {
    TurnScope {
        message_id: message_id.to_string(),
    }
}

/// Ask the user to approve one call to an external tool and wait for the
/// answer. `false` unless they said yes.
pub(crate) async fn request(
    conversation_id: &str,
    message_id: &str,
    tool: &str,
    arguments: &serde_json::Value,
    cancel: &AtomicBool,
) -> bool {
    if denied_turns()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(message_id)
    {
        return false;
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    let (tx, mut rx) = oneshot::channel();
    pending().lock().unwrap_or_else(PoisonError::into_inner).insert(
        request_id.clone(),
        Pending {
            tool: tool.to_string(),
            answer: tx,
        },
    );
    events::emit(
        "chat-tool-approval",
        serde_json::json!({
            "conversationId": conversation_id,
            "messageId": message_id,
            "requestId": request_id,
            "tool": tool,
            "arguments": arguments,
        }),
    );

    let deadline = tokio::time::Instant::now() + APPROVAL_TIMEOUT;
    let approved = loop {
        if cancel.load(Ordering::Relaxed) || tokio::time::Instant::now() >= deadline {
            break false;
        }
        tokio::select! {
            answer = &mut rx => break answer.unwrap_or(false),
            () = tokio::time::sleep(CANCEL_POLL) => {}
        }
    };

    pending()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&request_id);
    events::emit(
        "chat-tool-approval-closed",
        serde_json::json!({ "messageId": message_id, "requestId": request_id }),
    );
    if !approved {
        denied_turns()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(message_id.to_string());
    }
    approved
}

/// The user's answer to a pending request. `false` when the request is gone
/// (answered, timed out, or its turn was cancelled).
pub fn answer(request_id: &str, approved: bool) -> bool {
    let sender = pending()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(request_id);
    match sender {
        Some(waiting) => waiting.answer.send(approved).is_ok(),
        None => false,
    }
}

/// The tool a pending request asks about, as the chat names it. `None` when
/// the request is gone. The caller that remembers an "always allow" reads it
/// here, so the tool is the one the turn asked for, not one a page names.
pub fn pending_tool(request_id: &str) -> Option<String> {
    pending()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(request_id)
        .map(|waiting| waiting.tool.clone())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// Runs `request` for `message_id` on a paused clock while `act` plays
    /// the user, and returns the outcome with the events emitted.
    fn run(
        message_id: &str,
        cancel: Arc<AtomicBool>,
        act: impl FnOnce(String, Arc<AtomicBool>) + Send + 'static,
    ) -> (bool, Arc<events::VecEventSink>) {
        let _lock = events::seam_test_lock();
        let sink = events::install_for_testing();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .expect("test runtime");
        let watcher = Arc::clone(&sink);
        let flag = Arc::clone(&cancel);
        let message_id = message_id.to_string();
        let approved = rt.block_on(async move {
            let args = serde_json::json!({ "id": "T-1" });
            let asking = request("conv-1", &message_id, "notes__lookup", &args, &cancel);
            let user = async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let payload = watcher.payloads_for("chat-tool-approval").pop();
                let request_id = payload
                    .and_then(|p| p["requestId"].as_str().map(String::from))
                    .unwrap_or_default();
                act(request_id, flag);
            };
            tokio::join!(asking, user).0
        });
        (approved, sink)
    }

    #[test]
    fn a_request_shows_the_tool_and_its_arguments_and_is_approved_by_the_user() {
        let _scope = turn_scope("msg-approve");

        let (approved, sink) = run("msg-approve", Arc::default(), |id, _| {
            assert!(answer(&id, true));
        });

        assert!(approved);
        let shown = sink.payloads_for("chat-tool-approval");
        assert_eq!(shown[0]["conversationId"], "conv-1");
        assert_eq!(shown[0]["messageId"], "msg-approve");
        assert_eq!(shown[0]["tool"], "notes__lookup");
        assert_eq!(shown[0]["arguments"], serde_json::json!({ "id": "T-1" }));
        assert_eq!(sink.count("chat-tool-approval-closed"), 1);
    }

    #[test]
    fn a_pending_request_knows_its_tool_until_it_is_answered() {
        let seen = Arc::new(Mutex::new((None, None)));
        let recorded = Arc::clone(&seen);
        run("msg-tool", Arc::new(AtomicBool::new(false)), move |request_id, _| {
            let before = pending_tool(&request_id);
            answer(&request_id, true);
            *recorded.lock().unwrap() = (before, pending_tool(&request_id));
        });
        assert_eq!(*seen.lock().unwrap(), (Some("notes__lookup".to_string()), None));
    }

    #[test]
    fn a_denied_request_is_not_approved_and_closes_its_card() {
        let _scope = turn_scope("msg-deny");

        let (approved, sink) = run("msg-deny", Arc::default(), |id, _| {
            assert!(answer(&id, false));
        });

        assert!(!approved);
        assert_eq!(sink.count("chat-tool-approval-closed"), 1);
    }

    #[test]
    fn an_unanswered_request_times_out_as_a_denial() {
        let _scope = turn_scope("msg-timeout");

        let (approved, sink) = run("msg-timeout", Arc::default(), |_, _| {});

        assert!(!approved);
        assert_eq!(sink.count("chat-tool-approval-closed"), 1);
    }

    #[test]
    fn cancelling_the_turn_ends_the_request() {
        let _scope = turn_scope("msg-cancel");

        let (approved, sink) = run("msg-cancel", Arc::default(), |_, cancel| {
            cancel.store(true, Ordering::Relaxed);
        });

        assert!(!approved);
        assert_eq!(sink.count("chat-tool-approval-closed"), 1);
    }

    #[test]
    fn after_a_denial_the_same_turn_is_refused_without_asking() {
        let _scope = turn_scope("msg-latch");
        run("msg-latch", Arc::default(), |id, _| {
            answer(&id, false);
        });

        let (approved, sink) = run("msg-latch", Arc::default(), |_, _| {});

        assert!(!approved);
        assert_eq!(sink.count("chat-tool-approval"), 0);
    }

    #[test]
    fn a_new_turn_asks_again_after_an_earlier_turn_was_denied() {
        {
            let _scope = turn_scope("msg-reused");
            run("msg-reused", Arc::default(), |id, _| {
                answer(&id, false);
            });
        }
        let _scope = turn_scope("msg-reused");

        let (approved, _) = run("msg-reused", Arc::default(), |id, _| {
            answer(&id, true);
        });

        assert!(approved);
    }

    #[test]
    fn answering_a_request_that_is_gone_reports_it() {
        assert!(!answer("no-such-request", true));
    }
}
