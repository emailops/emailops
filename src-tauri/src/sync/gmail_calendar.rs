//! Google Calendar v3 client for the calendar sync. Fetches expanded event
//! instances (`singleEvents=true`) over a time window from the account's
//! primary calendar. Parsing is a pure function ([`parse_google_event`]) so it
//! is unit-testable without HTTP.

use async_trait::async_trait;
use reqwest::{Client, Response, StatusCode};
use std::time::Duration;
use tokio::time::sleep;

use crate::models::error::{AppError, Result};
use crate::services::calendar::import::{EventTime, ImportableEvent};
use crate::sync::calendar_provider::{
    CalendarProvider, FoundEvent, ProviderCalendar, ProviderCalendarEvent, RsvpResponse,
};
use crate::sync::http_retry::{classify_attempt, Attempt, RetryDecision, RetryPolicy};

const CALENDAR_API_BASE: &str = "https://www.googleapis.com/calendar/v3";
/// Private extended property stamped on every event EmailOps imports.
pub(crate) const EMAILOPS_IMPORT_MARKER: &str = "emailopsImported";
const MAX_RETRIES: u32 = 3;
const INITIAL_BACKOFF_MS: u64 = 1_000;

pub struct GoogleCalendarClient {
    client: Client,
    access_token: std::sync::Mutex<String>,
    refresh_token: std::sync::Mutex<Option<String>>,
    account_id: Option<String>,
    base_url: String,
}

impl GoogleCalendarClient {
    pub fn new(access_token: String, refresh_token: Option<String>, account_id: Option<String>) -> Self {
        Self {
            client: crate::sync::http_client::provider_http_client(crate::sync::http_client::API_REQUEST_TIMEOUT),
            access_token: std::sync::Mutex::new(access_token),
            refresh_token: std::sync::Mutex::new(refresh_token),
            account_id,
            base_url: CALENDAR_API_BASE.to_string(),
        }
    }

    /// Test-only base URL override (wiremock).
    #[allow(dead_code)]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Refresh the access token in place via per-account singleflight,
    /// preserving any rotated refresh token.
    async fn refresh_access_token(&self) -> Result<()> {
        let Some(account_id) = &self.account_id else {
            return Err(AppError::AuthError(
                "Google Calendar token refresh failed: account ID unknown.".to_string(),
            ));
        };
        let failed_access = self
            .access_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let fallback_refresh = self
            .refresh_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if fallback_refresh.is_none() {
            return Err(AppError::AuthError(
                "Google Calendar session expired and no refresh token is stored. Please re-authenticate.".to_string(),
            ));
        }
        let mut new_tokens = crate::services::accounts::refresh_oauth_tokens_singleflight(
            account_id,
            "gmail",
            Some(&failed_access),
            fallback_refresh.as_deref(),
        )
        .await?;
        *self
            .access_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = std::mem::take(&mut new_tokens.access_token);
        if let Some(rotated) = new_tokens.refresh_token.take() {
            *self
                .refresh_token
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rotated);
        }
        Ok(())
    }

    async fn send_get_with_retry(&self, url: &str, operation: &str) -> Result<Response> {
        self.send_request_with_retry(operation, |client, token| client.get(url).bearer_auth(token))
            .await
    }

    /// POST for creates and actions that email attendees (create, cancel,
    /// RSVP): never re-sent after the server may have acted on it.
    async fn send_post_json_no_resend(&self, url: &str, body: &serde_json::Value, operation: &str) -> Result<Response> {
        self.send_request_with_policy(operation, RetryPolicy::NoRetryAfterSend, |client, token| {
            client.post(url).bearer_auth(token).json(body)
        })
        .await
    }

    /// Shared retry loop: transparent 401 refresh (once), exponential backoff
    /// on 429/5xx and transport errors. The builder closure re-creates the
    /// request each attempt so retried requests carry the refreshed token.
    async fn send_request_with_retry<F>(&self, operation: &str, build: F) -> Result<Response>
    where
        F: Fn(&Client, &str) -> reqwest::RequestBuilder,
    {
        self.send_request_with_policy(operation, RetryPolicy::Idempotent, build)
            .await
    }

    /// The retry loop, under an explicit [`RetryPolicy`]: creates and sends go
    /// through [`RetryPolicy::NoRetryAfterSend`] so a 5xx never duplicates them.
    async fn send_request_with_policy<F>(&self, operation: &str, policy: RetryPolicy, build: F) -> Result<Response>
    where
        F: Fn(&Client, &str) -> reqwest::RequestBuilder,
    {
        let mut backoff_ms = INITIAL_BACKOFF_MS;
        let mut refreshed = false;
        // Carried so the give-up error names the real cause instead of a bare
        // "failed after N retries".
        let mut last_cause = String::from("no attempt was made");

        for attempt in 0..=MAX_RETRIES {
            let token = self
                .access_token
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let response = build(&self.client, &token).send().await;

            let outcome = match &response {
                Ok(resp) => Attempt::Status(resp.status().as_u16()),
                Err(e) if e.is_connect() => Attempt::ConnectError,
                Err(_) => Attempt::TransportError,
            };
            match &response {
                Ok(resp) => last_cause = format!("HTTP {}", resp.status()),
                Err(e) => last_cause = e.to_string(),
            }

            match classify_attempt(outcome, attempt, MAX_RETRIES, refreshed, policy) {
                // Only a genuine success reaches the caller. A throttled or 5xx
                // response must never be handed back as a valid payload.
                RetryDecision::Return => {
                    return response
                        .map_err(|e| AppError::SyncError(format!("Google Calendar {operation} failed: {e}")))
                }
                RetryDecision::RefreshAndRetry => {
                    refreshed = true;
                    self.refresh_access_token().await?;
                }
                RetryDecision::Backoff => {
                    sleep(Duration::from_millis(backoff_ms)).await;
                    backoff_ms *= 2;
                }
                RetryDecision::GiveUp => break,
            }
        }

        Err(AppError::SyncError(format!(
            "Google Calendar {operation} failed after {} attempts: {last_cause}",
            MAX_RETRIES + 1
        )))
    }
}

#[async_trait]
impl CalendarProvider for GoogleCalendarClient {
    async fn list_calendars(&self) -> Result<Vec<ProviderCalendar>> {
        const MAX_PAGES: usize = 500;
        let mut calendars = Vec::new();
        let mut page_token: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        let mut pages = 0usize;
        loop {
            pages += 1;
            if pages > MAX_PAGES {
                return Err(AppError::SyncError(format!(
                    "Google Calendar list exceeded pagination limit ({MAX_PAGES} pages)"
                )));
            }
            let mut url = format!("{}/users/me/calendarList?maxResults=250", self.base_url);
            if let Some(token) = &page_token {
                url.push_str(&format!("&pageToken={}", urlencoding::encode(token)));
            }
            let response = self.send_get_with_retry(&url, "list calendars").await?;
            if !response.status().is_success() {
                let status = response.status().as_u16();
                let error_text = response.text().await.unwrap_or_default();
                return Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
                    "Google",
                    status,
                    &error_text,
                    self.account_id.as_deref(),
                ));
            }
            let page: serde_json::Value = response.json().await?;
            if let Some(items) = page.get("items").and_then(|v| v.as_array()) {
                calendars.extend(items.iter().filter_map(parse_google_calendar));
            }
            page_token = page
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            match &page_token {
                Some(t) if !seen.insert(t.clone()) => {
                    return Err(AppError::SyncError(
                        "Google Calendar list returned a repeated nextPageToken".to_string(),
                    ));
                }
                None => break,
                _ => {}
            }
        }
        Ok(calendars)
    }

    async fn list_events(
        &self,
        calendar_id: &str,
        window_start: i64,
        window_end: i64,
    ) -> Result<Vec<ProviderCalendarEvent>> {
        const MAX_PAGES: usize = 500;
        let time_min = epoch_to_rfc3339(window_start)?;
        let time_max = epoch_to_rfc3339(window_end)?;
        let mut events = Vec::new();
        let mut page_token: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        let mut pages = 0usize;
        loop {
            pages += 1;
            if pages > MAX_PAGES {
                return Err(AppError::SyncError(format!(
                    "Google Calendar events exceeded pagination limit ({MAX_PAGES} pages)"
                )));
            }
            let mut url = format!(
                "{}/calendars/{}/events?singleEvents=true&maxResults=250&timeMin={}&timeMax={}",
                self.base_url,
                urlencoding::encode(calendar_id),
                urlencoding::encode(&time_min),
                urlencoding::encode(&time_max),
            );
            if let Some(token) = &page_token {
                url.push_str(&format!("&pageToken={}", urlencoding::encode(token)));
            }
            let response = self.send_get_with_retry(&url, "list events").await?;
            if !response.status().is_success() {
                let status = response.status().as_u16();
                let error_text = response.text().await.unwrap_or_default();
                return Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
                    "Google",
                    status,
                    &error_text,
                    self.account_id.as_deref(),
                ));
            }
            let page: serde_json::Value = response.json().await?;
            if let Some(items) = page.get("items").and_then(|v| v.as_array()) {
                events.extend(items.iter().filter_map(parse_google_event));
            }
            page_token = page
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            match &page_token {
                Some(t) if !seen.insert(t.clone()) => {
                    return Err(AppError::SyncError(
                        "Google Calendar events returned a repeated nextPageToken".to_string(),
                    ));
                }
                None => break,
                _ => {}
            }
        }
        Ok(events)
    }

    async fn create_event(
        &self,
        event: &crate::sync::calendar_provider::NewCalendarEvent,
    ) -> Result<ProviderCalendarEvent> {
        let (query, body) = build_google_create_request(event)?;
        let url = format!("{}/calendars/primary/events{}", self.base_url, query);
        let response = self.send_post_json_no_resend(&url, &body, "create event").await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let error_text = response.text().await.unwrap_or_default();
            return Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
                "Google",
                status,
                &error_text,
                self.account_id.as_deref(),
            ));
        }
        let raw: serde_json::Value = response.json().await?;
        parse_google_event(&raw)
            .ok_or_else(|| AppError::SyncError("Google Calendar returned an unparseable created event".to_string()))
    }

    async fn delete_event(
        &self,
        calendar_id: &str,
        provider_event_id: &str,
        notify: bool,
        _message: &str,
    ) -> Result<()> {
        // Google's API sends its standard cancellation email; a custom message
        // is not supported (`_message` intentionally unused).
        let url = format!(
            "{}/calendars/{}/events/{}?sendUpdates={}",
            self.base_url,
            urlencoding::encode(calendar_id),
            urlencoding::encode(provider_event_id),
            if notify { "all" } else { "none" },
        );
        let response = self
            .send_request_with_retry("delete event", |client, token| client.delete(&url).bearer_auth(token))
            .await?;
        let status = response.status();
        // 404/410: already gone upstream — the local mirror should still drop it.
        if status.is_success() || status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
            return Ok(());
        }
        let error_text = response.text().await.unwrap_or_default();
        Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
            "Google",
            status.as_u16(),
            &error_text,
            self.account_id.as_deref(),
        ))
    }

    async fn truncate_recurring_event(
        &self,
        calendar_id: &str,
        master_id: &str,
        first_removed_start: i64,
        notify: bool,
    ) -> Result<()> {
        // Fetch the master's recurrence, rewrite the RRULEs with an UNTIL just
        // before the first removed occurrence, and PATCH it back.
        let master_url = format!(
            "{}/calendars/{}/events/{}",
            self.base_url,
            urlencoding::encode(calendar_id),
            urlencoding::encode(master_id)
        );
        let response = self.send_get_with_retry(&master_url, "get recurring master").await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let error_text = response.text().await.unwrap_or_default();
            return Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
                "Google",
                status,
                &error_text,
                self.account_id.as_deref(),
            ));
        }
        let master: serde_json::Value = response.json().await?;
        let recurrence: Vec<String> = master
            .get("recurrence")
            .and_then(|v| v.as_array())
            .map(|list| list.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        if recurrence.is_empty() {
            return Err(AppError::SyncError(
                "event series has no recurrence rule to truncate".to_string(),
            ));
        }
        let body = serde_json::json!({ "recurrence": rrule_with_until(&recurrence, first_removed_start) });
        let patch_url = format!("{}?sendUpdates={}", master_url, if notify { "all" } else { "none" });
        let response = self
            .send_request_with_retry("truncate series", |client, token| {
                client.patch(&patch_url).bearer_auth(token).json(&body)
            })
            .await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let error_text = response.text().await.unwrap_or_default();
            return Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
                "Google",
                status,
                &error_text,
                self.account_id.as_deref(),
            ));
        }
        Ok(())
    }

    async fn rsvp_by_ical_uid(
        &self,
        ical_uid: &str,
        response: crate::sync::calendar_provider::RsvpResponse,
        self_email: &str,
    ) -> Result<()> {
        // Resolve the invite's UID to the event in this account's calendar
        // (providers auto-add invitations as needsAction events).
        let lookup_url = format!(
            "{}/calendars/primary/events?iCalUID={}&maxResults=1",
            self.base_url,
            urlencoding::encode(ical_uid)
        );
        let lookup = self.send_get_with_retry(&lookup_url, "find invite event").await?;
        if !lookup.status().is_success() {
            let status = lookup.status().as_u16();
            let error_text = lookup.text().await.unwrap_or_default();
            return Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
                "Google",
                status,
                &error_text,
                self.account_id.as_deref(),
            ));
        }
        let page: serde_json::Value = lookup.json().await?;
        let event = page
            .get("items")
            .and_then(|v| v.as_array())
            .and_then(|items| items.first())
            .ok_or_else(|| {
                AppError::NotFound(
                    "This invitation hasn't reached your calendar yet — try again in a moment.".to_string(),
                )
            })?;
        let event_id = event
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::SyncError("invite event has no id".to_string()))?;

        // Google's PATCH replaces the whole attendees array — send it back
        // with only our own responseStatus changed.
        let attendees = attendees_with_self_response(event.get("attendees"), self_email, response.as_google_status());
        let patch_url = format!(
            "{}/calendars/primary/events/{}?sendUpdates=all",
            self.base_url,
            urlencoding::encode(event_id)
        );
        let body = serde_json::json!({ "attendees": attendees });
        let patched = self
            .send_request_with_retry("rsvp", |client, token| {
                client.patch(&patch_url).bearer_auth(token).json(&body)
            })
            .await?;
        if !patched.status().is_success() {
            let status = patched.status().as_u16();
            let error_text = patched.text().await.unwrap_or_default();
            return Err(crate::sync::calendar_provider::classify_calendar_fetch_error(
                "Google",
                status,
                &error_text,
                self.account_id.as_deref(),
            ));
        }
        Ok(())
    }

    async fn find_event_by_uid(&self, ical_uid: &str) -> Result<Option<FoundEvent>> {
        let url = format!(
            "{}/calendars/primary/events?iCalUID={}&maxResults=1",
            self.base_url,
            urlencoding::encode(ical_uid)
        );
        let response = self.send_get_with_retry(&url, "find event by uid").await?;
        if !response.status().is_success() {
            return Err(self.http_error(response).await);
        }
        let page: serde_json::Value = response.json().await?;
        let Some(event) = page.get("items").and_then(|v| v.as_array()).and_then(|a| a.first()) else {
            return Ok(None);
        };
        let provider_event_id = event
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::SyncError("found event has no id".to_string()))?
            .to_string();
        let imported_by_emailops = event
            .pointer(&format!("/extendedProperties/private/{EMAILOPS_IMPORT_MARKER}"))
            .and_then(|v| v.as_str())
            == Some("1");
        let sequence = event
            .get("sequence")
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        Ok(Some(FoundEvent {
            provider_event_id,
            imported_by_emailops,
            sequence,
        }))
    }

    async fn update_imported_event(&self, provider_event_id: &str, event: &ImportableEvent) -> Result<()> {
        let url = format!(
            "{}/calendars/primary/events/{}?sendUpdates=none",
            self.base_url,
            urlencoding::encode(provider_event_id)
        );
        let body = build_google_update_body(event);
        let patched = self
            .send_request_with_retry("update imported event", |client, token| {
                client.patch(&url).bearer_auth(token).json(&body)
            })
            .await?;
        if !patched.status().is_success() {
            return Err(self.http_error(patched).await);
        }
        Ok(())
    }

    async fn import_event(&self, event: &ImportableEvent) -> Result<String> {
        let url = format!("{}/calendars/primary/events/import", self.base_url);
        let master_id = self.post_import(&url, &build_google_import_body(event)).await?;
        for over in &event.overrides {
            let body = build_google_override_body(over, &master_id);
            if let Err(error) = self.post_import(&url, &body).await {
                // All or nothing: drop the half-imported series. The rollback
                // is best effort; the import error is what the caller needs.
                if let Err(rollback) = self.delete_event("primary", &master_id, false, "").await {
                    // Code only: the error text can embed a provider response body.
                    crate::services::logger::log(
                        "error",
                        "sync",
                        format!(
                            "Google Calendar import rollback failed ({}); an orphan event may remain",
                            rollback.code()
                        ),
                    );
                }
                return Err(error);
            }
        }
        Ok(master_id)
    }

    async fn respond_to_event(
        &self,
        calendar_id: &str,
        provider_event_id: &str,
        response: RsvpResponse,
        self_email: &str,
        notify: bool,
    ) -> Result<()> {
        let event_url = format!(
            "{}/calendars/{}/events/{}",
            self.base_url,
            urlencoding::encode(calendar_id),
            urlencoding::encode(provider_event_id)
        );
        let fetched = self.send_get_with_retry(&event_url, "read event").await?;
        if !fetched.status().is_success() {
            return Err(self.http_error(fetched).await);
        }
        let event: serde_json::Value = fetched.json().await?;
        // Google's PATCH replaces the whole attendees array.
        let attendees = attendees_with_self_response(event.get("attendees"), self_email, response.as_google_status());
        let patch_url = format!("{event_url}?sendUpdates={}", if notify { "all" } else { "none" });
        let body = serde_json::json!({ "attendees": attendees });
        let patched = self
            .send_request_with_retry("respond to event", |client, token| {
                client.patch(&patch_url).bearer_auth(token).json(&body)
            })
            .await?;
        if !patched.status().is_success() {
            return Err(self.http_error(patched).await);
        }
        Ok(())
    }
}

impl GoogleCalendarClient {
    /// The typed error for a failed calendar response.
    async fn http_error(&self, response: Response) -> AppError {
        let status = response.status().as_u16();
        let error_text = response.text().await.unwrap_or_default();
        crate::sync::calendar_provider::classify_calendar_fetch_error(
            "Google",
            status,
            &error_text,
            self.account_id.as_deref(),
        )
    }

    /// POST one event to `events.import` (never re-sent after a 5xx) and
    /// return its id.
    async fn post_import(&self, url: &str, body: &serde_json::Value) -> Result<String> {
        let response = self.send_post_json_no_resend(url, body, "import event").await?;
        if !response.status().is_success() {
            return Err(self.http_error(response).await);
        }
        let raw: serde_json::Value = response.json().await?;
        raw.get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| AppError::SyncError("Google Calendar returned an imported event without an id".to_string()))
    }
}

/// Google start/end/originalStartTime shape: `{"date"}` or `{"dateTime","timeZone"}`.
fn google_time(time: &EventTime) -> serde_json::Value {
    match time {
        EventTime::AllDay(date) => serde_json::json!({ "date": date.format("%Y-%m-%d").to_string() }),
        EventTime::Timed { local, tz } => serde_json::json!({
            "dateTime": local.format("%Y-%m-%dT%H:%M:%S").to_string(),
            "timeZone": tz,
        }),
    }
}

fn google_exdate_line(time: &EventTime) -> String {
    match time {
        EventTime::AllDay(date) => format!("EXDATE;VALUE=DATE:{}", date.format("%Y%m%d")),
        EventTime::Timed { local, tz } if tz == "UTC" => format!("EXDATE:{}Z", local.format("%Y%m%dT%H%M%S")),
        EventTime::Timed { local, tz } => format!("EXDATE;TZID={tz}:{}", local.format("%Y%m%dT%H%M%S")),
    }
}

/// The `events.import` body for one VEVENT. Pure.
pub(crate) fn build_google_import_body(event: &ImportableEvent) -> serde_json::Value {
    let mut body = serde_json::json!({
        "iCalUID": event.uid,
        "summary": event.summary,
        "description": event.description,
        "location": event.location,
        "start": google_time(&event.start),
        "end": google_time(&event.end),
        "sequence": event.sequence,
        "extendedProperties": { "private": { EMAILOPS_IMPORT_MARKER: "1" } },
    });
    let mut recurrence: Vec<String> = Vec::new();
    if let Some(rrule) = &event.rrule {
        recurrence.push(format!("RRULE:{rrule}"));
    }
    recurrence.extend(event.exdates.iter().map(google_exdate_line));
    recurrence.extend(event.rdates.iter().cloned());
    if !recurrence.is_empty() {
        body["recurrence"] = serde_json::json!(recurrence);
    }
    if let Some(organizer) = &event.organizer {
        body["organizer"] = serde_json::json!({ "email": organizer });
    }
    if !event.attendees.is_empty() {
        body["attendees"] = event
            .attendees
            .iter()
            .map(|a| serde_json::json!({ "email": a.email, "responseStatus": a.response }))
            .collect();
    }
    body
}

/// The PATCH body moving an imported single event to `event`. Pure.
pub(crate) fn build_google_update_body(event: &ImportableEvent) -> serde_json::Value {
    serde_json::json!({
        "summary": event.summary,
        "description": event.description,
        "location": event.location,
        "start": google_time(&event.start),
        "end": google_time(&event.end),
        "sequence": event.sequence,
    })
}

/// The body for an override: the import body pointed at its master instance.
pub(crate) fn build_google_override_body(over: &ImportableEvent, master_id: &str) -> serde_json::Value {
    let mut body = build_google_import_body(over);
    body["recurringEventId"] = serde_json::json!(master_id);
    if let Some(original) = &over.recurrence_id {
        body["originalStartTime"] = google_time(original);
    }
    body
}

/// Google `accessRole` values we store. Anything unrecognised degrades to the
/// least-privileged role rather than failing the sync (the DB column has a
/// CHECK constraint, so an unknown value would abort the whole batch).
fn normalize_access_role(raw: &str) -> String {
    match raw {
        "owner" | "writer" | "reader" | "freeBusyReader" => raw.to_string(),
        _ => "reader".to_string(),
    }
}

/// Parse one `calendarList` entry. Returns `None` for entries that carry no
/// usable id, and for calendars the user has removed (`deleted: true`).
///
/// Pure so it is unit-testable without HTTP.
fn parse_google_calendar(raw: &serde_json::Value) -> Option<ProviderCalendar> {
    let provider_calendar_id = raw.get("id").and_then(|v| v.as_str())?.to_string();
    if raw.get("deleted").and_then(|v| v.as_bool()).unwrap_or(false) {
        return None;
    }
    // `summaryOverride` is the user's own rename and is what Google's UI shows.
    let name = raw
        .get("summaryOverride")
        .and_then(|v| v.as_str())
        .or_else(|| raw.get("summary").and_then(|v| v.as_str()))
        .unwrap_or_default()
        .to_string();
    Some(ProviderCalendar {
        provider_calendar_id,
        name,
        color: raw
            .get("backgroundColor")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        is_primary: raw.get("primary").and_then(|v| v.as_bool()).unwrap_or(false),
        access_role: normalize_access_role(raw.get("accessRole").and_then(|v| v.as_str()).unwrap_or_default()),
        owner_email: raw.get("dataOwner").and_then(|v| v.as_str()).map(str::to_string),
        // Only an explicit `false` hides a calendar: a missing flag must never
        // make a calendar silently vanish from the app.
        selected: raw.get("selected").and_then(|v| v.as_bool()).unwrap_or(true),
    })
}

fn epoch_to_rfc3339(epoch_seconds: i64) -> Result<String> {
    chrono::DateTime::from_timestamp(epoch_seconds, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .ok_or_else(|| AppError::InvalidInput(format!("timestamp {epoch_seconds} out of range")))
}

/// Recurrence preset → Google RRULE. Weekly deliberately omits `BYDAY`: the
/// weekday derives from the event start in its `timeZone`, which keeps
/// occurrences on the user's local weekday across DST.
pub(crate) fn google_rrule(recurrence: crate::sync::calendar_provider::EventRecurrence) -> Option<&'static str> {
    use crate::sync::calendar_provider::EventRecurrence as R;
    match recurrence {
        R::None => None,
        R::Daily => Some("RRULE:FREQ=DAILY"),
        R::Weekly => Some("RRULE:FREQ=WEEKLY"),
        R::Weekdays => Some("RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR"),
        R::Monthly => Some("RRULE:FREQ=MONTHLY"),
        R::Yearly => Some("RRULE:FREQ=YEARLY"),
    }
}

/// Build the `events.insert` request: `(query-string, JSON body)`. Pure except
/// for the conference `requestId` (random by API contract), so tests assert on
/// everything else.
pub(crate) fn build_google_create_request(
    event: &crate::sync::calendar_provider::NewCalendarEvent,
) -> Result<(String, serde_json::Value)> {
    let mut query: Vec<&str> = Vec::new();
    let mut body = serde_json::json!({
        "summary": event.title,
        "start": {"dateTime": epoch_to_rfc3339(event.start_time)?},
        "end": {"dateTime": epoch_to_rfc3339(event.end_time)?},
    });
    if !event.description.is_empty() {
        body["description"] = serde_json::json!(event.description);
    }
    if !event.attendees.is_empty() {
        body["attendees"] = serde_json::json!(event
            .attendees
            .iter()
            .map(|a| serde_json::json!({"email": a}))
            .collect::<Vec<_>>());
        // Without this Google records attendees but never emails them.
        query.push("sendUpdates=all");
    }
    if let Some(rrule) = google_rrule(event.recurrence) {
        body["recurrence"] = serde_json::json!([rrule]);
        // Google requires an explicit timeZone on recurring events; it also
        // anchors occurrences to local wall time across DST.
        body["start"]["timeZone"] = serde_json::json!(event.time_zone);
        body["end"]["timeZone"] = serde_json::json!(event.time_zone);
    }
    if event.request_meet_link {
        // conferenceDataVersion=1 is required or the createRequest is
        // silently dropped and no Meet link is generated.
        query.push("conferenceDataVersion=1");
        body["conferenceData"] = serde_json::json!({
            "createRequest": {
                "requestId": uuid::Uuid::new_v4().to_string(),
                "conferenceSolutionKey": {"type": "hangoutsMeet"}
            }
        });
    }
    let query = if query.is_empty() {
        String::new()
    } else {
        format!("?{}", query.join("&"))
    };
    Ok((query, body))
}

/// Parse one Google Calendar `Event` resource into the provider-neutral shape.
/// Returns `None` for items we can't render (missing id or times) — e.g.
/// cancelled *thin* instances, which carry only `id` + `status`.
pub(crate) fn parse_google_event(raw: &serde_json::Value) -> Option<ProviderCalendarEvent> {
    let id = raw.get("id")?.as_str()?.to_string();
    let status = raw
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("confirmed")
        .to_string();
    let start = raw.get("start")?;
    let end = raw.get("end")?;
    let is_all_day = start.get("date").is_some();
    let start_time = parse_google_time(start)?;
    let end_time = parse_google_time(end)?;
    let timezone = start
        .get("timeZone")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    let str_field = |key: &str| raw.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_string();

    let mut structured_meeting_urls = Vec::new();
    if let Some(entry_points) = raw
        .get("conferenceData")
        .and_then(|c| c.get("entryPoints"))
        .and_then(|v| v.as_array())
    {
        // Video entry points first — a conference also lists phone/SIP entries.
        for ep in entry_points {
            let kind = ep.get("entryPointType").and_then(|v| v.as_str()).unwrap_or_default();
            if kind == "video" {
                if let Some(uri) = ep.get("uri").and_then(|v| v.as_str()) {
                    structured_meeting_urls.push(uri.to_string());
                }
            }
        }
    }
    if let Some(hangout) = raw.get("hangoutLink").and_then(|v| v.as_str()) {
        structured_meeting_urls.push(hangout.to_string());
    }

    let attendees = raw
        .get("attendees")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    let email = a.get("email").and_then(|v| v.as_str())?.to_string();
                    // Google's responseStatus values match our normalized set;
                    // the organizer carries a separate boolean flag.
                    let response = if a.get("organizer").and_then(|v| v.as_bool()).unwrap_or(false) {
                        "organizer".to_string()
                    } else {
                        match a.get("responseStatus").and_then(|v| v.as_str()) {
                            Some(s @ ("accepted" | "declined" | "tentative")) => s.to_string(),
                            _ => "needsAction".to_string(),
                        }
                    };
                    Some(crate::models::CalendarAttendee { email, response })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(ProviderCalendarEvent {
        provider_event_id: id,
        title: str_field("summary"),
        description: str_field("description"),
        location: str_field("location"),
        start_time,
        end_time,
        is_all_day,
        timezone,
        organizer: raw
            .get("organizer")
            .and_then(|o| o.get("email"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        attendees,
        structured_meeting_urls,
        status,
        html_link: raw.get("htmlLink").and_then(|v| v.as_str()).map(|s| s.to_string()),
        recurring_event_id: raw
            .get("recurringEventId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    })
}

/// Return the event's attendees array with `self_email`'s `responseStatus`
/// set to `status` (appending an entry when the user isn't listed yet —
/// forwarded invites). Pure for tests; email match is case-insensitive.
pub(crate) fn attendees_with_self_response(
    attendees: Option<&serde_json::Value>,
    self_email: &str,
    status: &str,
) -> serde_json::Value {
    let mut list: Vec<serde_json::Value> = attendees
        .and_then(|v| v.as_array())
        .map(|a| a.to_vec())
        .unwrap_or_default();
    let mut found = false;
    for attendee in &mut list {
        let matches = attendee
            .get("email")
            .and_then(|v| v.as_str())
            .is_some_and(|email| email.eq_ignore_ascii_case(self_email));
        if matches {
            attendee["responseStatus"] = serde_json::json!(status);
            found = true;
        }
    }
    if !found {
        list.push(serde_json::json!({"email": self_email, "responseStatus": status}));
    }
    serde_json::Value::Array(list)
}

/// Rewrite a Google `recurrence` array so the series ends strictly before
/// `first_removed_start` (epoch seconds): every RRULE line loses any COUNT and
/// gains `UNTIL=<first_removed_start - 1s>` in the required UTC basic format.
/// Non-RRULE lines (EXDATE/RDATE) pass through untouched.
pub(crate) fn rrule_with_until(recurrence: &[String], first_removed_start: i64) -> Vec<String> {
    let until = chrono::DateTime::from_timestamp(first_removed_start.saturating_sub(1), 0)
        .map(|dt| dt.format("%Y%m%dT%H%M%SZ").to_string())
        .unwrap_or_default();
    recurrence
        .iter()
        .map(|line| {
            let Some(rule) = line.strip_prefix("RRULE:") else {
                return line.clone();
            };
            let kept: Vec<&str> = rule
                .split(';')
                .filter(|part| !part.starts_with("UNTIL=") && !part.starts_with("COUNT="))
                .collect();
            format!("RRULE:{};UNTIL={}", kept.join(";"), until)
        })
        .collect()
}

/// Google start/end object: `{"dateTime": RFC3339}` for timed events,
/// `{"date": "YYYY-MM-DD"}` for all-day (parsed as UTC midnight).
fn parse_google_time(time: &serde_json::Value) -> Option<i64> {
    if let Some(date_time) = time.get("dateTime").and_then(|v| v.as_str()) {
        return chrono::DateTime::parse_from_rfc3339(date_time)
            .ok()
            .map(|dt| dt.timestamp());
    }
    let date = time.get("date").and_then(|v| v.as_str())?;
    let naive = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    Some(naive.and_hms_opt(0, 0, 0)?.and_utc().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── parse_google_calendar ──────────────────────────────────────────────

    #[test]
    fn parses_a_shared_calendar_with_its_colour_and_access_role() {
        let raw = serde_json::json!({
            "id": "team123@group.calendar.google.com",
            "summary": "Team calendar",
            "backgroundColor": "#33b679",
            "foregroundColor": "#000000",
            "colorId": "8",
            "selected": true,
            "accessRole": "reader",
        });

        let calendar = parse_google_calendar(&raw).expect("parse");

        assert_eq!(calendar.provider_calendar_id, "team123@group.calendar.google.com");
        assert_eq!(calendar.name, "Team calendar");
        assert_eq!(calendar.color, "#33b679");
        assert_eq!(calendar.access_role, "reader");
        assert!(!calendar.is_primary);
        assert!(calendar.selected);
    }

    #[test]
    fn a_secondary_calendar_carries_its_data_owner() {
        let raw = serde_json::json!({
            "id": "team123@group.calendar.google.com",
            "summary": "Team calendar",
            "dataOwner": "colleague@example.com",
            "accessRole": "writer",
        });

        let calendar = parse_google_calendar(&raw).expect("parse");

        assert_eq!(calendar.owner_email.as_deref(), Some("colleague@example.com"));
    }

    #[test]
    fn a_calendar_without_data_owner_has_no_owner() {
        // Google sets dataOwner only on secondary calendars, so another
        // person's primary calendar shared with the user carries none.
        let raw = serde_json::json!({
            "id": "colleague@example.com",
            "summary": "colleague@example.com",
            "accessRole": "reader",
        });

        assert_eq!(parse_google_calendar(&raw).expect("parse").owner_email, None);
    }

    #[test]
    fn primary_calendar_is_flagged() {
        let raw = serde_json::json!({
            "id": "someone@example.com",
            "summary": "someone@example.com",
            "primary": true,
            "accessRole": "owner",
        });

        let calendar = parse_google_calendar(&raw).expect("parse");

        assert!(calendar.is_primary);
        assert_eq!(calendar.access_role, "owner");
    }

    #[test]
    fn a_renamed_calendar_uses_the_users_own_name() {
        // summaryOverride is what Google's own UI shows for a calendar the
        // user renamed locally.
        let raw = serde_json::json!({
            "id": "shared@group.calendar.google.com",
            "summary": "Original owner's name",
            "summaryOverride": "What I call it",
            "accessRole": "reader",
        });

        assert_eq!(parse_google_calendar(&raw).expect("parse").name, "What I call it");
    }

    #[test]
    fn deleted_calendars_are_skipped() {
        let raw = serde_json::json!({
            "id": "gone@group.calendar.google.com",
            "summary": "Removed",
            "deleted": true,
            "accessRole": "reader",
        });

        assert!(parse_google_calendar(&raw).is_none());
    }

    #[test]
    fn a_missing_selected_flag_keeps_the_calendar_visible() {
        // Only an explicit false hides a calendar — a calendar must never
        // vanish from the app just because the field was omitted.
        let raw = serde_json::json!({
            "id": "cal@group.calendar.google.com",
            "summary": "No selected field",
            "accessRole": "owner",
        });

        assert!(parse_google_calendar(&raw).expect("parse").selected);
    }

    #[test]
    fn a_calendar_hidden_in_google_starts_hidden() {
        let raw = serde_json::json!({
            "id": "holidays@group.v.calendar.google.com",
            "summary": "Holidays",
            "selected": false,
            "accessRole": "reader",
        });

        assert!(!parse_google_calendar(&raw).expect("parse").selected);
    }

    #[test]
    fn an_unknown_access_role_degrades_to_reader() {
        // The DB column has a CHECK constraint; an unrecognised role must not
        // abort the whole calendar batch.
        let raw = serde_json::json!({
            "id": "cal@group.calendar.google.com",
            "summary": "Odd",
            "accessRole": "somethingNew",
        });

        assert_eq!(parse_google_calendar(&raw).expect("parse").access_role, "reader");
    }

    #[test]
    fn a_calendar_without_a_colour_parses_with_an_empty_colour() {
        let raw = serde_json::json!({ "id": "cal@group.calendar.google.com", "summary": "Plain" });

        assert_eq!(parse_google_calendar(&raw).expect("parse").color, "");
    }

    #[test]
    fn an_entry_without_an_id_is_skipped() {
        assert!(parse_google_calendar(&serde_json::json!({ "summary": "Nameless" })).is_none());
    }

    #[test]
    fn parses_timed_event_with_meet_conference() {
        let raw = serde_json::json!({
            "id": "ev-google-1",
            "status": "confirmed",
            "summary": "Weekly sync",
            "description": "Agenda in the doc",
            "location": "HQ / video",
            "start": {"dateTime": "2026-07-22T10:00:00+02:00", "timeZone": "Europe/Madrid"},
            "end": {"dateTime": "2026-07-22T10:30:00+02:00", "timeZone": "Europe/Madrid"},
            "organizer": {"email": "organizer@example.com"},
            "attendees": [
                {"email": "a@example.com", "responseStatus": "accepted"},
                {"email": "b@example.com", "responseStatus": "needsAction"}
            ],
            "conferenceData": {"entryPoints": [
                {"entryPointType": "video", "uri": "https://meet.google.com/abc-defg-hij"},
                {"entryPointType": "phone", "uri": "tel:+34-000-000-000"}
            ]},
            "hangoutLink": "https://meet.google.com/abc-defg-hij",
            "htmlLink": "https://www.google.com/calendar/event?eid=xyz"
        });

        let event = parse_google_event(&raw).expect("parse");
        assert_eq!(event.provider_event_id, "ev-google-1");
        assert_eq!(event.title, "Weekly sync");
        // 10:00+02:00 == 08:00Z
        assert_eq!(event.start_time, 1784707200);
        assert_eq!(event.end_time - event.start_time, 1800);
        assert!(!event.is_all_day);
        assert_eq!(event.timezone, "Europe/Madrid");
        assert_eq!(event.organizer, "organizer@example.com");
        let emails: Vec<&str> = event.attendees.iter().map(|a| a.email.as_str()).collect();
        assert_eq!(emails, vec!["a@example.com", "b@example.com"]);
        assert_eq!(event.attendees[0].response, "accepted");
        assert_eq!(event.attendees[1].response, "needsAction");
        // Video entry point first, hangoutLink second; phone entry excluded.
        assert_eq!(
            event.structured_meeting_urls,
            vec![
                "https://meet.google.com/abc-defg-hij",
                "https://meet.google.com/abc-defg-hij"
            ]
        );
        assert_eq!(event.status, "confirmed");
        assert_eq!(
            event.html_link.as_deref(),
            Some("https://www.google.com/calendar/event?eid=xyz")
        );
    }

    #[test]
    fn parses_all_day_event_from_date_fields() {
        let raw = serde_json::json!({
            "id": "ev-allday",
            "summary": "Company offsite",
            "start": {"date": "2026-07-23"},
            "end": {"date": "2026-07-24"}
        });

        let event = parse_google_event(&raw).expect("parse");
        assert!(event.is_all_day);
        assert_eq!(event.start_time, 1784764800); // 2026-07-23T00:00:00Z
        assert_eq!(event.end_time - event.start_time, 86_400);
        assert!(event.structured_meeting_urls.is_empty());
    }

    #[test]
    fn skips_thin_cancelled_instance_without_times() {
        // Incremental-style cancelled instances carry only id + status.
        let raw = serde_json::json!({"id": "ev-cancelled", "status": "cancelled"});
        assert!(parse_google_event(&raw).is_none());
    }

    #[test]
    fn keeps_cancelled_status_when_times_present() {
        let raw = serde_json::json!({
            "id": "ev-c",
            "status": "cancelled",
            "start": {"dateTime": "2026-07-22T10:00:00Z"},
            "end": {"dateTime": "2026-07-22T11:00:00Z"}
        });
        let event = parse_google_event(&raw).expect("parse");
        assert_eq!(event.status, "cancelled");
    }

    // ── build_google_create_request ────────────────────────────────────────

    fn new_event() -> crate::sync::calendar_provider::NewCalendarEvent {
        crate::sync::calendar_provider::NewCalendarEvent {
            title: "Planning".to_string(),
            description: String::new(),
            attendees: Vec::new(),
            start_time: 1784707200, // 2026-07-22T08:00:00Z (a Wednesday)
            end_time: 1784710800,
            time_zone: "Europe/Madrid".to_string(),
            recurrence: crate::sync::calendar_provider::EventRecurrence::None,
            request_meet_link: false,
        }
    }

    /// Creating an event with attendees emails them the invite; a 5xx
    /// retry could create (and send) it twice.
    #[tokio::test]
    async fn a_create_that_fails_with_a_server_error_is_not_resent() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("{}", "application/json"))
            .mount(&server)
            .await;

        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        let result = client.create_event(&new_event()).await;

        assert!(result.is_err(), "a failed create must surface");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[test]
    fn minimal_event_body_has_no_optional_fields_or_query() {
        let (query, body) = build_google_create_request(&new_event()).expect("build");
        assert_eq!(query, "");
        assert_eq!(body["summary"], "Planning");
        assert_eq!(body["start"]["dateTime"], "2026-07-22T08:00:00Z");
        assert!(body.get("description").is_none());
        assert!(body.get("attendees").is_none());
        assert!(body.get("recurrence").is_none());
        assert!(body.get("conferenceData").is_none());
    }

    #[test]
    fn attendees_add_invite_emails_and_send_updates() {
        let mut event = new_event();
        event.attendees = vec!["ana@example.com".to_string(), "bo@example.org".to_string()];
        let (query, body) = build_google_create_request(&event).expect("build");
        assert_eq!(
            query, "?sendUpdates=all",
            "invitees must actually receive the invitation email"
        );
        assert_eq!(body["attendees"][0]["email"], "ana@example.com");
        assert_eq!(body["attendees"][1]["email"], "bo@example.org");
    }

    #[test]
    fn recurrence_adds_rrule_and_required_timezone() {
        let mut event = new_event();
        event.recurrence = crate::sync::calendar_provider::EventRecurrence::Weekly;
        let (_, body) = build_google_create_request(&event).expect("build");
        assert_eq!(body["recurrence"][0], "RRULE:FREQ=WEEKLY");
        // Google mandates an explicit timeZone on recurring events — it keeps
        // occurrences on local wall time across DST.
        assert_eq!(body["start"]["timeZone"], "Europe/Madrid");
        assert_eq!(body["end"]["timeZone"], "Europe/Madrid");
    }

    #[test]
    fn meet_link_and_attendees_combine_both_query_params() {
        let mut event = new_event();
        event.attendees = vec!["ana@example.com".to_string()];
        event.request_meet_link = true;
        let (query, body) = build_google_create_request(&event).expect("build");
        assert_eq!(query, "?sendUpdates=all&conferenceDataVersion=1");
        assert_eq!(
            body["conferenceData"]["createRequest"]["conferenceSolutionKey"]["type"],
            "hangoutsMeet"
        );
    }

    #[test]
    fn description_is_included_when_present() {
        let mut event = new_event();
        event.description = "Agenda: budget".to_string();
        let (_, body) = build_google_create_request(&event).expect("build");
        assert_eq!(body["description"], "Agenda: budget");
    }

    #[test]
    fn parses_recurring_instance_master_link() {
        let raw = serde_json::json!({
            "id": "master_20260728T053000Z",
            "recurringEventId": "master",
            "start": {"dateTime": "2026-07-28T07:30:00+02:00"},
            "end": {"dateTime": "2026-07-28T08:30:00+02:00"}
        });
        let event = parse_google_event(&raw).expect("parse");
        assert_eq!(event.recurring_event_id.as_deref(), Some("master"));
    }

    // ── attendees_with_self_response ───────────────────────────────────────

    #[test]
    fn rsvp_updates_own_entry_case_insensitively_and_keeps_others() {
        let attendees = serde_json::json!([
            {"email": "Me@Example.com", "responseStatus": "needsAction"},
            {"email": "other@example.com", "responseStatus": "accepted", "optional": true}
        ]);
        let updated = attendees_with_self_response(Some(&attendees), "me@example.com", "declined");
        assert_eq!(updated[0]["responseStatus"], "declined");
        assert_eq!(updated[1]["responseStatus"], "accepted");
        assert_eq!(updated[1]["optional"], true, "unrelated attendee fields survive");
    }

    #[test]
    fn rsvp_appends_self_when_not_listed() {
        let updated = attendees_with_self_response(None, "me@example.com", "tentative");
        assert_eq!(updated[0]["email"], "me@example.com");
        assert_eq!(updated[0]["responseStatus"], "tentative");
    }

    // ── rrule_with_until ───────────────────────────────────────────────────

    #[test]
    fn until_replaces_count_and_existing_until() {
        // 1784707200 = 2026-07-22T08:00:00Z → UNTIL is one second earlier.
        let rules = vec![
            "RRULE:FREQ=WEEKLY;BYDAY=TU;COUNT=30".to_string(),
            "RRULE:FREQ=DAILY;UNTIL=20301231T000000Z".to_string(),
            "EXDATE;TZID=Europe/Madrid:20260721T073000".to_string(),
        ];
        let rewritten = rrule_with_until(&rules, 1784707200);
        assert_eq!(
            rewritten,
            vec![
                "RRULE:FREQ=WEEKLY;BYDAY=TU;UNTIL=20260722T075959Z",
                "RRULE:FREQ=DAILY;UNTIL=20260722T075959Z",
                "EXDATE;TZID=Europe/Madrid:20260721T073000",
            ]
        );
    }

    #[test]
    fn rrule_table_covers_all_presets() {
        use crate::sync::calendar_provider::EventRecurrence as R;
        assert_eq!(google_rrule(R::None), None);
        assert_eq!(google_rrule(R::Daily), Some("RRULE:FREQ=DAILY"));
        assert_eq!(google_rrule(R::Weekly), Some("RRULE:FREQ=WEEKLY"));
        assert_eq!(
            google_rrule(R::Weekdays),
            Some("RRULE:FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR")
        );
        assert_eq!(google_rrule(R::Monthly), Some("RRULE:FREQ=MONTHLY"));
        assert_eq!(google_rrule(R::Yearly), Some("RRULE:FREQ=YEARLY"));
    }

    #[test]
    fn missing_optional_fields_default_to_empty() {
        let raw = serde_json::json!({
            "id": "ev-min",
            "start": {"dateTime": "2026-07-22T10:00:00Z"},
            "end": {"dateTime": "2026-07-22T11:00:00Z"}
        });
        let event = parse_google_event(&raw).expect("parse");
        assert_eq!(event.title, "");
        assert_eq!(event.organizer, "");
        assert!(event.attendees.is_empty());
        assert_eq!(event.status, "confirmed");
        assert_eq!(event.html_link, None);
    }

    // ── import / find / respond ────────────────────────────────────────────

    use crate::models::CalendarAttendee;
    use crate::services::calendar::import::{EventTime, ImportableEvent};
    use serde_json::json;

    fn timed(day: u32, hour: u32, tz: &str) -> EventTime {
        EventTime::Timed {
            local: chrono::NaiveDate::from_ymd_opt(2026, 12, day)
                .and_then(|d| d.and_hms_opt(hour, 0, 0))
                .expect("datetime"),
            tz: tz.to_string(),
        }
    }

    fn importable() -> ImportableEvent {
        ImportableEvent {
            uid: "uid-1@example.com".into(),
            summary: "Planning".into(),
            description: "Agenda".into(),
            location: "Room 1".into(),
            start: timed(1, 10, "Europe/Madrid"),
            end: timed(1, 11, "Europe/Madrid"),
            rrule: Some("FREQ=WEEKLY;BYDAY=TU".into()),
            exdates: vec![timed(8, 10, "Europe/Madrid")],
            rdates: Vec::new(),
            recurrence_id: None,
            overrides: Vec::new(),
            organizer: Some("boss@example.com".into()),
            attendees: vec![CalendarAttendee {
                email: "me@example.com".into(),
                response: "needsAction".into(),
            }],
            sequence: 2,
            fallback_tz: "Europe/Madrid".into(),
        }
    }

    #[test]
    fn google_import_body_keeps_uid_rules_and_zone() {
        let body = build_google_import_body(&importable());
        assert_eq!(body["iCalUID"], "uid-1@example.com");
        assert_eq!(body["summary"], "Planning");
        assert_eq!(body["sequence"], 2);
        assert_eq!(
            body["start"],
            json!({"dateTime": "2026-12-01T10:00:00", "timeZone": "Europe/Madrid"})
        );
        assert_eq!(
            body["recurrence"],
            json!([
                "RRULE:FREQ=WEEKLY;BYDAY=TU",
                "EXDATE;TZID=Europe/Madrid:20261208T100000"
            ])
        );
        assert_eq!(body["extendedProperties"]["private"]["emailopsImported"], "1");
        assert_eq!(body["organizer"]["email"], "boss@example.com");
        assert_eq!(body["attendees"][0]["email"], "me@example.com");
        assert_eq!(body["attendees"][0]["responseStatus"], "needsAction");
    }

    #[test]
    fn google_import_body_omits_empty_optional_fields() {
        let mut event = importable();
        event.rrule = None;
        event.exdates.clear();
        event.organizer = None;
        event.attendees.clear();
        let body = build_google_import_body(&event);
        assert!(body.get("recurrence").is_none());
        assert!(body.get("organizer").is_none());
        assert!(body.get("attendees").is_none());
    }

    #[test]
    fn google_recurrence_covers_utc_all_day_exdates_and_verbatim_rdates() {
        let mut event = importable();
        event.exdates = vec![
            timed(8, 10, "UTC"),
            EventTime::AllDay(chrono::NaiveDate::from_ymd_opt(2026, 12, 15).expect("date")),
        ];
        event.rdates = vec!["RDATE;TZID=Europe/Madrid:20261220T100000".into()];
        let body = build_google_import_body(&event);
        assert_eq!(
            body["recurrence"],
            json!([
                "RRULE:FREQ=WEEKLY;BYDAY=TU",
                "EXDATE:20261208T100000Z",
                "EXDATE;VALUE=DATE:20261215",
                "RDATE;TZID=Europe/Madrid:20261220T100000"
            ])
        );
    }

    #[test]
    fn google_utc_times_carry_no_z_and_name_the_zone() {
        let mut event = importable();
        event.start = timed(1, 10, "UTC");
        let body = build_google_import_body(&event);
        assert_eq!(
            body["start"],
            json!({"dateTime": "2026-12-01T10:00:00", "timeZone": "UTC"})
        );
    }

    #[test]
    fn google_all_day_uses_date_fields() {
        let mut event = importable();
        event.start = EventTime::AllDay(chrono::NaiveDate::from_ymd_opt(2026, 12, 5).expect("date"));
        let body = build_google_import_body(&event);
        assert_eq!(body["start"], json!({"date": "2026-12-05"}));
    }

    #[test]
    fn google_override_body_targets_the_master() {
        let mut over = importable();
        over.rrule = None;
        over.exdates.clear();
        over.recurrence_id = Some(timed(8, 10, "Europe/Madrid"));
        let body = build_google_override_body(&over, "master-1");
        assert_eq!(body["recurringEventId"], "master-1");
        assert_eq!(
            body["originalStartTime"],
            json!({"dateTime": "2026-12-08T10:00:00", "timeZone": "Europe/Madrid"})
        );
    }

    fn event_with_override() -> ImportableEvent {
        let mut event = importable();
        let mut over = importable();
        over.rrule = None;
        over.exdates.clear();
        over.recurrence_id = Some(timed(15, 10, "Europe/Madrid"));
        over.start = timed(15, 12, "Europe/Madrid");
        over.end = timed(15, 13, "Europe/Madrid");
        event.overrides = vec![over];
        event
    }

    #[tokio::test]
    async fn google_import_posts_to_the_import_endpoint() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/calendars/primary/events/import"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "master-1"})))
            .mount(&server)
            .await;

        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        let id = client.import_event(&event_with_override()).await.expect("import");

        assert_eq!(id, "master-1");
        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 2, "master plus one override");
        let second: serde_json::Value = serde_json::from_slice(&requests[1].body).expect("json");
        assert_eq!(second["recurringEventId"], "master-1");
    }

    #[tokio::test]
    async fn google_import_rolls_back_when_an_override_fails() {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/calendars/primary/events/import"))
            .and(body_partial_json(json!({"recurringEventId": "master-1"})))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/calendars/primary/events/import"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "master-1"})))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/calendars/primary/events/master-1"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        let result = client.import_event(&event_with_override()).await;

        assert!(result.is_err(), "a failed override fails the import");
        let requests = server.received_requests().await.expect("requests");
        let deletes: Vec<_> = requests.iter().filter(|r| r.method.as_str() == "DELETE").collect();
        assert_eq!(deletes.len(), 1);
        assert_eq!(
            deletes[0].url.query(),
            Some("sendUpdates=none"),
            "the rollback must not notify anyone"
        );
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // the guard serializes the global logger across the await
    async fn a_failed_rollback_is_logged_without_event_content() {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let _guard = crate::services::events::seam_test_lock();
        let logger = crate::services::logger::install_for_testing();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/calendars/primary/events/import"))
            .and(body_partial_json(json!({"recurringEventId": "master-1"})))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/calendars/primary/events/import"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "master-1"})))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/calendars/primary/events/master-1"))
            .respond_with(ResponseTemplate::new(500).set_body_string("Planning leaked body"))
            .mount(&server)
            .await;

        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        let result = client.import_event(&event_with_override()).await;

        let imports = server
            .received_requests()
            .await
            .expect("requests")
            .iter()
            .filter(|r| r.method.as_str() == "POST")
            .count();
        assert_eq!(imports, 2, "the override error, not the rollback, is returned");
        assert!(result.is_err());
        let entries = logger.events();
        let errors: Vec<_> = entries
            .iter()
            .filter(|e| {
                e.level == "error" && e.source == "sync" && e.message.contains("Google Calendar import rollback")
            })
            .collect();
        // Other tests log to the global logger too, so look only at ours.
        assert_eq!(errors.len(), 1, "got: {entries:?}");
        assert!(!errors[0].message.contains("Planning"), "no event or body content");
        crate::services::logger::install(std::sync::Arc::new(crate::services::logger::NoopLogger));
    }

    #[tokio::test]
    async fn google_update_rewrites_our_copy_without_notifying() {
        use wiremock::matchers::{body_json, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/calendars/primary/events/e1"))
            .and(query_param("sendUpdates", "none"))
            .and(body_json(json!({
                "summary": "Planning",
                "description": "Agenda",
                "location": "Room 1",
                "start": {"dateTime": "2026-12-01T10:00:00", "timeZone": "Europe/Madrid"},
                "end": {"dateTime": "2026-12-01T11:00:00", "timeZone": "Europe/Madrid"},
                "sequence": 2,
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "e1"})))
            .expect(1)
            .mount(&server)
            .await;

        let mut event = importable();
        event.rrule = None;
        event.exdates = Vec::new();
        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        client.update_imported_event("e1", &event).await.expect("update");
    }

    #[tokio::test]
    async fn google_update_surfaces_a_refusal() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .respond_with(ResponseTemplate::new(403).set_body_json(json!({"error": {"code": 403}})))
            .mount(&server)
            .await;
        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        client
            .update_imported_event("e1", &importable())
            .await
            .expect_err("refused");
    }

    #[tokio::test]
    async fn google_find_flags_emailops_copies() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let lookup = |uid: &'static str, body: serde_json::Value| {
            Mock::given(method("GET"))
                .and(path("/calendars/primary/events"))
                .and(query_param("iCalUID", uid))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
        };
        lookup(
            "ours@example.com",
            json!({"items": [{"id": "e1", "sequence": 3, "extendedProperties": {"private": {"emailopsImported": "1"}}}]}),
        )
        .mount(&server)
        .await;
        lookup("theirs@example.com", json!({"items": [{"id": "e2"}]}))
            .mount(&server)
            .await;
        lookup("none@example.com", json!({"items": []})).mount(&server).await;

        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        let ours = client.find_event_by_uid("ours@example.com").await.expect("find");
        assert_eq!(
            ours,
            Some(FoundEvent {
                provider_event_id: "e1".into(),
                imported_by_emailops: true,
                sequence: 3
            })
        );
        let theirs = client.find_event_by_uid("theirs@example.com").await.expect("find");
        assert_eq!(
            theirs,
            Some(FoundEvent {
                provider_event_id: "e2".into(),
                imported_by_emailops: false,
                sequence: 0
            })
        );
        assert_eq!(client.find_event_by_uid("none@example.com").await.expect("find"), None);
    }

    #[tokio::test]
    async fn google_respond_patches_my_status_with_updates() {
        use wiremock::matchers::{body_json, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/calendars/primary/events/ev1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "ev1",
                "attendees": [
                    {"email": "me@example.com", "responseStatus": "needsAction"},
                    {"email": "boss@example.com", "responseStatus": "accepted"}
                ]
            })))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/calendars/primary/events/ev1"))
            .and(query_param("sendUpdates", "all"))
            .and(body_json(json!({"attendees": [
                {"email": "me@example.com", "responseStatus": "tentative"},
                {"email": "boss@example.com", "responseStatus": "accepted"}
            ]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "ev1"})))
            .expect(1)
            .mount(&server)
            .await;

        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        client
            .respond_to_event(
                "primary",
                "ev1",
                crate::sync::calendar_provider::RsvpResponse::Tentative,
                "me@example.com",
                true,
            )
            .await
            .expect("respond");
    }

    #[tokio::test]
    async fn google_respond_without_notify_sends_no_updates() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/calendars/primary/events/ev1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "ev1",
                "attendees": [{"email": "me@example.com", "responseStatus": "accepted"}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/calendars/primary/events/ev1"))
            .and(query_param("sendUpdates", "none"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "ev1"})))
            .expect(1)
            .mount(&server)
            .await;

        let client = GoogleCalendarClient::new("tok".into(), None, None).with_base_url(server.uri());
        client
            .respond_to_event(
                "primary",
                "ev1",
                crate::sync::calendar_provider::RsvpResponse::Tentative,
                "me@example.com",
                false,
            )
            .await
            .expect("respond");
    }
}
