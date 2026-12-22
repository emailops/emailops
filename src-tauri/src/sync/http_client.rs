//! One constructor for the provider HTTP clients (Gmail, Graph, both
//! calendars, OAuth token endpoints). `reqwest::Client::new()` has no timeout
//! at all, so a half-open connection stalled a sync or a send forever.

use std::time::Duration;

/// How long to wait for the TCP/TLS connection itself.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Whole-request budget for API calls that move small JSON payloads
/// (calendar, OAuth token exchange/refresh/revoke).
pub(crate) const API_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Whole-request budget for the mail clients. They share one client for
/// sends with attachments and attachment downloads, which can legitimately
/// take minutes on a slow link.
pub(crate) const MAIL_REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

/// A client builder with a connect timeout and a whole-request timeout.
pub(crate) fn timed_client_builder(request_timeout: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(request_timeout)
}

/// A `reqwest::Client` with a connect timeout and a whole-request timeout.
pub(crate) fn provider_http_client(request_timeout: Duration) -> reqwest::Client {
    match timed_client_builder(request_timeout).build() {
        Ok(client) => client,
        Err(e) => {
            // Only fails when the TLS backend cannot initialise, which the
            // default client would hit too; keep going but leave a trace.
            crate::services::logger::log(
                "error",
                "system",
                format!("HTTP client with timeouts could not be built, using defaults: {e}"),
            );
            reqwest::Client::new()
        }
    }
}

/// The body of `response`, or `None` once it passes `max_bytes`: the rest is
/// not read.
pub(crate) async fn read_body_up_to(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> reqwest::Result<Option<Vec<u8>>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > max_bytes {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

/// A server whose downloads (`…/attachments/<id>…`) announce 1 GB, send 8 KB
/// and hang up: only a reader that stops early gets by. Any other path answers
/// `listing`. Returns its base URL.
#[cfg(test)]
pub(crate) fn server_with_an_oversized_download(listing: serde_json::Value) -> String {
    use std::io::{BufRead, BufReader, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let head: Vec<String> = BufReader::new(&stream)
                .lines()
                .map_while(|line| line.ok().filter(|line| !line.is_empty()))
                .collect();
            let is_download = head.first().is_some_and(|line| line.contains("/attachments/"));
            let (length, body) = if is_download {
                (1_000_000_000, "x".repeat(8 * 1024))
            } else {
                let body = listing.to_string();
                (body.len(), body)
            };
            // The client may already have hung up.
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: {length}\r\n\r\n{body}"
            );
        }
    });
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A server that accepts the connection and then never answers.
    fn silent_server() -> (String, std::net::TcpListener) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        (url, listener)
    }

    #[tokio::test]
    async fn a_request_to_a_server_that_never_answers_times_out() {
        let (url, _listener) = silent_server();
        let client = provider_http_client(Duration::from_millis(300));

        let started = Instant::now();
        let err = client.get(&url).send().await.expect_err("must not hang");

        assert!(err.is_timeout(), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn a_body_is_read_up_to_the_limit_and_not_past_it() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("12345"))
            .mount(&server)
            .await;

        for (max_bytes, expected) in [(5, Some(b"12345".to_vec())), (4, None)] {
            let response = reqwest::get(server.uri()).await.unwrap();
            assert_eq!(read_body_up_to(response, max_bytes).await.unwrap(), expected);
        }
    }
}
