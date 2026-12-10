// Model manager — download, verify, and inventory local GGUF files.
//
// Models are stored in:
//   <app_data_dir>/models/chat/<id>.gguf
//   <app_data_dir>/models/embed/<id>.gguf
//
// Downloads are resumable (HTTP Range header) and SHA-256 verified.
// In-progress downloads use a `.partial` suffix; the file is renamed
// atomically only after the hash checks out.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ai::model_catalog::ModelKind;
use crate::models::error::{AppError, Result};

/// Information about a GGUF that has been downloaded locally.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModel {
    pub id: String,
    pub display_name: String,
    pub kind: ModelKind,
    pub path: String,
    pub size_bytes: u64,
    /// True when this model is a symlink to a file elsewhere on disk (via
    /// `link_local_model`) rather than a file downloaded/copied into the
    /// managed models directory.
    pub is_linked: bool,
}

/// Progress event emitted during a download.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadProgress {
    pub model_id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    /// "downloading" | "verifying" | "complete" | "error" | "cancelled"
    pub status: String,
    pub error: Option<String>,
}

/// Root directory for all model files inside `app_data_dir`.
pub fn models_dir(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("models")
}

pub fn chat_models_dir(app_data_dir: &Path) -> PathBuf {
    models_dir(app_data_dir).join("chat")
}

pub fn embed_models_dir(app_data_dir: &Path) -> PathBuf {
    models_dir(app_data_dir).join("embed")
}

pub fn model_path(app_data_dir: &Path, kind: ModelKind, id: &str) -> PathBuf {
    match kind {
        ModelKind::Chat => chat_models_dir(app_data_dir).join(format!("{}.gguf", id)),
        ModelKind::Embedding => embed_models_dir(app_data_dir).join(format!("{}.gguf", id)),
    }
}

/// List all locally available models by scanning `app_data_dir/models/`.
pub fn list_local_models(app_data_dir: &Path) -> Vec<LocalModel> {
    let mut models = Vec::new();
    for (kind, dir) in [
        (ModelKind::Chat, chat_models_dir(app_data_dir)),
        (ModelKind::Embedding, embed_models_dir(app_data_dir)),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("gguf") {
                continue;
            }
            // `std::fs::metadata` follows symlinks, so a linked model reports
            // its real target size. A dangling symlink (target moved/deleted)
            // errors here and is skipped entirely rather than reported with a
            // bogus size of 0.
            let Ok(size_bytes) = std::fs::metadata(&path).map(|m| m.len()) else {
                continue;
            };
            let is_linked = std::fs::symlink_metadata(&path)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            // Look up display name from catalog; fall back to the file stem.
            let display_name = crate::ai::model_catalog::find(&id)
                .map(|m| m.display_name.to_string())
                .unwrap_or_else(|| id.clone());
            models.push(LocalModel {
                id,
                display_name,
                kind,
                path: path.to_string_lossy().into_owned(),
                size_bytes,
                is_linked,
            });
        }
    }
    models
}

/// Copy a model file shipped with the app bundle into the user's models
/// directory, if it isn't there yet. Returns `true` if a copy happened,
/// `false` if the destination already existed (and was left untouched —
/// the user may have downloaded their own copy with the same id).
///
/// Used at startup to seed models flagged `bundled: true` in the catalog
/// (currently the Nomic embedding model). The source lives under Tauri's
/// `resource_dir()`; the destination is the same path the download flow
/// writes to, so the rest of the runtime treats it as an ordinary local
/// model.
pub fn seed_bundled_model(src: &Path, app_data_dir: &Path, kind: ModelKind, id: &str) -> Result<bool> {
    if !src.exists() {
        return Err(AppError::NotFound(format!(
            "Bundled model source for '{}' not found at {}",
            id,
            src.display()
        )));
    }
    let dest = model_path(app_data_dir, kind, id);
    if dest.exists() {
        return Ok(false);
    }
    // `dest` is `<app_data_dir>/models/<kind>/<file>` — parent is always present
    // in the type, but the directory may not exist on first launch.
    #[allow(clippy::expect_used)]
    let dir = dest.parent().expect("model path always has a parent");
    std::fs::create_dir_all(dir)
        .map_err(|e| AppError::IoError(format!("Cannot create models directory for bundled '{}': {}", id, e)))?;
    std::fs::copy(src, &dest).map_err(|e| {
        AppError::IoError(format!(
            "Failed to seed bundled model '{}' from {} to {}: {}",
            id,
            src.display(),
            dest.display(),
            e
        ))
    })?;
    Ok(true)
}

/// Delete a local model file. Returns an error if the file doesn't exist or
/// cannot be removed.
pub fn delete_local_model(app_data_dir: &Path, kind: ModelKind, id: &str) -> Result<()> {
    let path = model_path(app_data_dir, kind, id);
    if !path.exists() {
        return Err(AppError::NotFound(format!("model {id} is not downloaded")));
    }
    std::fs::remove_file(&path).map_err(|e| AppError::IoError(format!("Failed to delete model '{}': {}", id, e)))
}

// ── Download ─────────────────────────────────────────────────────────────────

/// Token to cancel an in-flight download.
///
/// Construct with [`CancelToken::new`] which returns the token (sender side)
/// plus a [`CancelHandle`] receiver that the download loop polls between
/// chunks. Calling `.cancel()` flips the watch value to `true`; the next
/// chunk read in `download_model` observes it via `CancelHandle::is_cancelled`
/// and returns [`AppError::Cancelled`] cleanly. The `.partial` file is
/// preserved on cancel so a future download resumes where the user stopped.
#[derive(Clone)]
pub struct CancelToken(tokio::sync::watch::Sender<bool>);

#[derive(Clone)]
pub struct CancelHandle(tokio::sync::watch::Receiver<bool>);

impl CancelToken {
    /// Create a paired token + handle. The sender lives in the commands
    /// module's `ACTIVE_DOWNLOADS` map; the receiver travels into
    /// `download_model` so the streaming loop can poll it.
    pub fn new() -> (Self, CancelHandle) {
        let (tx, rx) = tokio::sync::watch::channel(false);
        (CancelToken(tx), CancelHandle(rx))
    }

    pub fn cancel(&self) {
        let _ = self.0.send(true);
    }
}

impl CancelHandle {
    /// Non-blocking check used inside the download loop.
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }
}

/// Download a catalog model to `<app_data_dir>/models/{chat,embed}/<id>.gguf`.
///
/// - Resumes interrupted downloads via the HTTP `Range` header.
/// - Verifies the SHA-256 hash of the final file (when the catalog entry has one).
/// - Emits `ModelDownloadProgress` events via `on_progress`.
/// - Returns the final file path on success.
/// - Returns `AppError::Cancelled` if `cancel` is provided and the user
///   cancels mid-download. The `.partial` file is preserved so a subsequent
///   call resumes from where it stopped (HTTP Range header).
pub async fn download_model<F>(
    app_data_dir: &Path,
    model_id: &str,
    cancel: Option<CancelHandle>,
    on_progress: F,
) -> Result<PathBuf>
where
    F: Fn(ModelDownloadProgress) + Send + 'static,
{
    let entry = crate::ai::model_catalog::find(model_id)
        .ok_or_else(|| AppError::NotFound(format!("Model '{}' not in catalog", model_id)))?;

    let dest = model_path(app_data_dir, entry.kind, model_id);

    // Already fully downloaded.
    if dest.exists() {
        return Ok(dest);
    }

    // Ensure the target directory exists.
    // `dest` is `<app_data_dir>/models/<kind>/<file>`; the parent is always
    // present (we never call this with a root path).
    #[allow(clippy::expect_used)]
    let dir = dest.parent().expect("model path always has a parent");
    std::fs::create_dir_all(dir).map_err(|e| AppError::IoError(format!("Cannot create model directory: {}", e)))?;

    // `.partial` file for resumable writes.
    let partial = dest.with_extension("gguf.partial");
    let already_downloaded = partial_bytes(app_data_dir, model_id).unwrap_or(0);

    let (downloaded, total_bytes) = match plan_download_start(already_downloaded, entry.size_bytes) {
        // A previous attempt finished the transfer but not the verification.
        DownloadStart::VerifyOnly => (already_downloaded, entry.size_bytes),
        DownloadStart::Request { resume_from } => {
            fetch_to_partial(entry, model_id, &partial, resume_from, cancel.as_ref(), &on_progress).await?
        }
    };

    // ── Completeness check (independent of SHA-256) ───────────────────────────
    // The HTTP stream can end prematurely without surfacing an error chunk —
    // proxies, mid-flight TCP resets, or the server dropping connection mid-LFS-
    // redirect all produce a truncated `.partial` file that would silently get
    // renamed as if complete. For catalog entries without a pinned SHA this is
    // the only line of defence: refuse to finalise a partial file that doesn't
    // match the expected byte count.
    validate_download_size(downloaded, total_bytes, model_id).inspect_err(|_| {
        // Drop the partial file so the next attempt starts clean rather than
        // resuming from a truncated state that just produced an error.
        let _ = std::fs::remove_file(&partial);
    })?;

    // ── SHA-256 verification (if hash is known) ───────────────────────────────
    if !entry.sha256.is_empty() {
        on_progress(ModelDownloadProgress {
            model_id: model_id.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            status: "verifying".to_string(),
            error: None,
        });

        // Hash the entire file (handles resumed downloads correctly). A
        // cancellation here (or any IO error) leaves the `.partial` file in
        // place — the download itself already completed, so a future attempt
        // resumes straight into re-verifying rather than re-downloading.
        // Hashing a multi-GB file is blocking IO: keep it off the async
        // worker threads.
        let hash = {
            let partial = partial.clone();
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || hash_file_sha256(&partial, cancel.as_ref()))
                .await
                .map_err(|e| AppError::IoError(format!("Model verification task failed: {e}")))??
        };

        if hash != entry.sha256 {
            // Remove the corrupted file so the user can retry.
            let _ = std::fs::remove_file(&partial);
            return Err(AppError::AiError(format!(
                "SHA-256 mismatch for '{}': expected {}, got {}",
                model_id, entry.sha256, hash
            )));
        }
    }

    // ── Atomic rename partial → final ─────────────────────────────────────────
    std::fs::rename(&partial, &dest).map_err(|e| AppError::IoError(format!("Failed to finalise model file: {}", e)))?;

    Ok(dest)
}

/// Bytes an earlier download of the catalog model `model_id` left in its
/// `.partial` file; `None` when there is no such file or no such model.
pub fn partial_bytes(app_data_dir: &Path, model_id: &str) -> Option<u64> {
    let entry = crate::ai::model_catalog::find(model_id)?;
    let partial = model_path(app_data_dir, entry.kind, model_id).with_extension("gguf.partial");
    partial.metadata().ok().map(|m| m.len())
}

/// The last progress event a download emitted.
struct EmitMark {
    status: String,
    percent: u8,
    at: std::time::Instant,
}

impl EmitMark {
    fn of(progress: &ModelDownloadProgress, at: std::time::Instant) -> Self {
        EmitMark {
            status: progress.status.clone(),
            percent: download_percent(progress),
            at,
        }
    }
}

fn download_percent(progress: &ModelDownloadProgress) -> u8 {
    if progress.total_bytes == 0 {
        return 0;
    }
    (progress.downloaded_bytes.saturating_mul(100) / progress.total_bytes).min(100) as u8
}

/// Whether `next` is worth an event: a new status, a whole percentage point
/// more, or half a second since the last one. One event per network chunk
/// sent the webview a few hundred thousand events for a large model.
fn progress_emit_due(last: Option<&EmitMark>, next: &ModelDownloadProgress, now: std::time::Instant) -> bool {
    let Some(last) = last else {
        return true;
    };
    last.status != next.status
        || download_percent(next) > last.percent
        || now.duration_since(last.at) >= std::time::Duration::from_millis(500)
}

/// How a download starts, given what an earlier attempt left in `.partial`.
#[derive(Debug, PartialEq, Eq)]
enum DownloadStart {
    /// Fetch from the server, from byte `resume_from` when set.
    Request { resume_from: Option<u64> },
    /// The partial file already holds every byte: only verify it. Asking the
    /// server for bytes past the end answers 416.
    VerifyOnly,
}

fn plan_download_start(partial_len: u64, expected_size: u64) -> DownloadStart {
    if expected_size > 0 && partial_len >= expected_size {
        DownloadStart::VerifyOnly
    } else if partial_len > 0 {
        DownloadStart::Request {
            resume_from: Some(partial_len),
        }
    } else {
        DownloadStart::Request { resume_from: None }
    }
}

/// What to do with the server's answer to a download request.
#[derive(Debug, PartialEq, Eq)]
enum ResponsePlan {
    /// Write the body after what the partial file holds.
    Append,
    /// The server ignored `Range` and sent the whole file: start the partial
    /// file over.
    Restart,
    /// 416 on a resume: nothing lies past what the partial file holds.
    AlreadyComplete,
    Fail,
}

fn plan_response(status: u16, resumed_from: u64) -> ResponsePlan {
    match status {
        206 => ResponsePlan::Append,
        200 if resumed_from > 0 => ResponsePlan::Restart,
        200..=299 => ResponsePlan::Append,
        416 if resumed_from > 0 => ResponsePlan::AlreadyComplete,
        _ => ResponsePlan::Fail,
    }
}

/// A stalled transfer (no bytes for this long) fails instead of hanging the
/// download forever. Resets on every read, so a slow link is fine.
const DOWNLOAD_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Stream `entry` from the server into `partial`, resuming from
/// `resume_from`. Returns the bytes the partial file holds afterwards and the
/// file's full size.
async fn fetch_to_partial<F>(
    entry: &crate::ai::model_catalog::CatalogModel,
    model_id: &str,
    partial: &Path,
    resume_from: Option<u64>,
    cancel: Option<&CancelHandle>,
    on_progress: &F,
) -> Result<(u64, u64)>
where
    F: Fn(ModelDownloadProgress),
{
    use futures::StreamExt;
    use std::io::Write as _;

    let already_downloaded = resume_from.unwrap_or(0);
    let client = reqwest::Client::builder()
        // connect_timeout only covers TCP connection establishment.
        // Do NOT set .timeout() here — that caps the entire transfer duration,
        // which kills large GGUF downloads (4-10 GB) after just 30 seconds.
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(DOWNLOAD_READ_TIMEOUT)
        .build()
        .map_err(|e| AppError::AiError(format!("Failed to build HTTP client: {}", e)))?;

    let mut req = client.get(entry.url);
    if already_downloaded > 0 {
        req = req.header("Range", format!("bytes={}-", already_downloaded));
    }

    let resp = req
        .send()
        .await
        .map_err(|e| AppError::AiError(format!("Download request failed: {}", e)))?;

    let status = resp.status().as_u16();
    let append = match plan_response(status, already_downloaded) {
        ResponsePlan::Append => true,
        ResponsePlan::Restart => false,
        ResponsePlan::AlreadyComplete => return Ok((already_downloaded, entry.size_bytes)),
        ResponsePlan::Fail => {
            return Err(AppError::AiError(format!(
                "Download failed with HTTP {}: {}",
                status, entry.display_name
            )))
        }
    };
    let start = if append { already_downloaded } else { 0 };

    // Content-Length gives the size of the *remaining* chunk; add already-downloaded.
    let total_bytes = resp.content_length().map(|len| len + start).unwrap_or(entry.size_bytes);

    // ── Stream to file ────────────────────────────────────────────────────────
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(append)
        .write(true)
        .truncate(!append)
        .open(partial)
        .map_err(|e| AppError::IoError(format!("Cannot open partial file for writing: {}", e)))?;

    let mut stream = resp.bytes_stream();
    let mut downloaded = start;
    let mut last_emit: Option<EmitMark> = None;

    while let Some(chunk) = stream.next().await {
        // Check for user cancellation between chunks. Bail out cleanly so
        // the `.partial` file is left intact for resume on next download.
        if let Some(h) = cancel {
            if h.is_cancelled() {
                if let Err(e) = file.flush() {
                    crate::services::logger::log(
                        "warn",
                        "ai",
                        format!("model download: flushing the partial file on cancel failed: {e}"),
                    );
                }
                return Err(AppError::Cancelled);
            }
        }

        let chunk = chunk.map_err(|e| AppError::AiError(format!("Download stream error: {}", e)))?;

        file.write_all(&chunk)
            .map_err(|e| AppError::IoError(format!("Failed to write chunk: {}", e)))?;

        downloaded += chunk.len() as u64;

        let progress = ModelDownloadProgress {
            model_id: model_id.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            status: "downloading".to_string(),
            error: None,
        };
        let now = std::time::Instant::now();
        if progress_emit_due(last_emit.as_ref(), &progress, now) {
            last_emit = Some(EmitMark::of(&progress, now));
            on_progress(progress);
        }
    }

    // Flush and close before hashing.
    file.flush()
        .map_err(|e| AppError::IoError(format!("Failed to flush model file: {}", e)))?;
    Ok((downloaded, total_bytes))
}

// ── Link (use an already-downloaded file in place) ────────────────────────────

/// Reverse lookup: does `hash` belong to a *different* catalog entry than
/// the one the caller was trying to match? Used to turn a bare hash
/// mismatch into a pointed error ("this file is actually model X").
pub(crate) fn find_catalog_id_by_hash(hash: &str) -> Option<&'static crate::ai::model_catalog::CatalogModel> {
    crate::ai::model_catalog::CATALOG.iter().find(|m| m.sha256 == hash)
}

/// Adopt a user-supplied GGUF, already sitting somewhere on disk, as the
/// local copy of `entry` — without copying it. Verifies `source`'s SHA-256
/// against `entry.sha256`, then symlinks
/// `<app_data_dir>/models/{chat,embed}/<entry.id>.gguf` to `source`. The
/// user's original file is only ever read (to hash it), never moved,
/// modified, or deleted, so it survives even if the app's data directory is
/// later removed.
///
/// No-ops (`Ok(dest)`) if the destination already exists — same idempotency
/// as `download_model`. Rejects entries with no pinned hash: there would be
/// nothing to verify a local file against.
pub async fn link_local_model<F>(
    app_data_dir: &Path,
    entry: &crate::ai::model_catalog::CatalogModel,
    source: &Path,
    cancel: Option<CancelHandle>,
    on_progress: F,
) -> Result<PathBuf>
where
    F: Fn(ModelDownloadProgress) + Send + 'static,
{
    if entry.sha256.is_empty() {
        return Err(AppError::InvalidInput(format!(
            "Model '{}' has no pinned checksum to verify a local file against",
            entry.id
        )));
    }

    let dest = model_path(app_data_dir, entry.kind, entry.id);
    if dest.exists() || std::fs::symlink_metadata(&dest).is_ok() {
        return Ok(dest);
    }

    // Validate the `.gguf` extension before probing the filesystem so the IPC
    // boundary cannot be used as an existence oracle for arbitrary local files.
    let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if extension != "gguf" {
        return Err(AppError::InvalidInput(format!(
            "Expected a .gguf file, got: {}",
            source.display()
        )));
    }
    if !source.is_file() {
        return Err(AppError::NotFound(format!("File not found: {}", source.display())));
    }

    on_progress(ModelDownloadProgress {
        model_id: entry.id.to_string(),
        downloaded_bytes: 0,
        total_bytes: 0,
        status: "verifying".to_string(),
        error: None,
    });

    // Seconds of disk reads for a multi-GB file: off the async executor, as
    // `download_model` does.
    let hash = {
        let source = source.to_path_buf();
        tokio::task::spawn_blocking(move || hash_file_sha256(&source, cancel.as_ref()))
            .await
            .map_err(|e| AppError::IoError(format!("Model verification task failed: {e}")))??
    };
    if hash != entry.sha256 {
        let detail = match find_catalog_id_by_hash(&hash) {
            Some(other) => format!(
                "This file matches '{}', not '{}'. Pick the correct file for this model.",
                other.display_name, entry.display_name
            ),
            // Do not echo the computed digest back to IPC callers so
            // `link_local_model` cannot act as an arbitrary file-hash oracle.
            None => format!(
                "SHA-256 mismatch for '{}': the selected file does not match the expected checksum",
                entry.id
            ),
        };
        return Err(AppError::AiError(detail));
    }

    // `dest` is `<app_data_dir>/models/<kind>/<file>` — parent is always
    // present in the type, but the directory may not exist on first launch.
    #[allow(clippy::expect_used)]
    let dir = dest.parent().expect("model path always has a parent");
    std::fs::create_dir_all(dir).map_err(|e| AppError::IoError(format!("Cannot create models directory: {}", e)))?;

    crate::util::fs_link::link_file(source, &dest).map_err(|e| {
        AppError::IoError(format!(
            "Failed to link model file: {}. {}",
            e,
            crate::util::fs_link::link_failure_hint(std::env::consts::OS)
        ))
    })?;

    Ok(dest)
}

/// Verify a finished download matches the expected total byte count.
///
/// Pure helper so the truncation-detection logic is unit-testable without
/// having to spin up an HTTP server. Returns [`AppError::AiError`] with a
/// human-readable message when the sizes disagree.
fn validate_download_size(downloaded: u64, expected: u64, model_id: &str) -> Result<()> {
    if downloaded != expected {
        return Err(AppError::AiError(format!(
            "Download incomplete for '{}': got {} bytes, expected {}. The connection was likely interrupted — try again.",
            model_id, downloaded, expected
        )));
    }
    Ok(())
}

/// Compute the hex-encoded SHA-256 of a file. When `cancel` is provided and
/// flipped mid-hash, returns `AppError::Cancelled` without reading the rest
/// of the file — matters for `link_local_model`, where hashing (not a
/// network transfer) is the entire operation and can take real time on a
/// multi-GB file.
fn hash_file_sha256(path: &Path, cancel: Option<&CancelHandle>) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read as _;

    let mut file =
        std::fs::File::open(path).map_err(|e| AppError::IoError(format!("Failed to open file to hash: {}", e)))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024]; // 1 MiB read buffer

    loop {
        if let Some(h) = cancel {
            if h.is_cancelled() {
                return Err(AppError::Cancelled);
            }
        }
        let n = file
            .read(&mut buf)
            .map_err(|e| AppError::IoError(format!("Failed to read file while hashing: {}", e)))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }

    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── resume planning ──────────────────────────────────────────────────────

    #[test]
    fn no_partial_file_downloads_from_the_start() {
        assert_eq!(
            plan_download_start(0, 1000),
            DownloadStart::Request { resume_from: None }
        );
    }

    #[test]
    fn a_partial_file_resumes_where_it_stopped() {
        assert_eq!(
            plan_download_start(400, 1000),
            DownloadStart::Request { resume_from: Some(400) }
        );
    }

    /// A download that finished but failed (or was cancelled during)
    /// verification leaves a complete `.partial`. Asking for `bytes=N-` past
    /// the end got HTTP 416 and failed forever.
    #[test]
    fn a_complete_partial_file_goes_straight_to_verification() {
        assert_eq!(plan_download_start(1000, 1000), DownloadStart::VerifyOnly);
        assert_eq!(plan_download_start(1200, 1000), DownloadStart::VerifyOnly);
    }

    #[test]
    fn a_resumed_request_appends_a_206() {
        assert_eq!(plan_response(206, 400), ResponsePlan::Append);
        assert_eq!(plan_response(200, 0), ResponsePlan::Append);
    }

    #[test]
    fn a_416_on_resume_means_the_partial_file_is_already_complete() {
        assert_eq!(plan_response(416, 400), ResponsePlan::AlreadyComplete);
        assert_eq!(plan_response(416, 0), ResponsePlan::Fail);
    }

    /// A server that ignores `Range` answers 200 with the whole file;
    /// appending it to the partial would corrupt the model.
    #[test]
    fn a_full_body_answer_to_a_resume_restarts_the_file() {
        assert_eq!(plan_response(200, 400), ResponsePlan::Restart);
    }

    #[test]
    fn other_statuses_fail() {
        assert_eq!(plan_response(404, 0), ResponsePlan::Fail);
        assert_eq!(plan_response(500, 400), ResponsePlan::Fail);
    }

    #[test]
    fn validate_download_size_rejects_truncated() {
        // Reproduces the production bug: HuggingFace responded with 3 013 027 808
        // bytes total but the stream ended after 2 871 743 520 (~141 MB short).
        // Without this check the partial file got renamed and llama.cpp failed
        // later with "null result" — far from the actual root cause.
        let err = validate_download_size(2_871_743_520, 3_013_027_808, "qwen3.5-4b-q4_k_m").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("incomplete"), "expected truncation error, got: {msg}");
        assert!(
            msg.contains("qwen3.5-4b-q4_k_m"),
            "error should mention model id: {msg}"
        );
    }

    #[test]
    fn validate_download_size_accepts_exact_match() {
        validate_download_size(3_013_027_808, 3_013_027_808, "qwen3.5-4b-q4_k_m").unwrap();
    }

    #[test]
    fn validate_download_size_rejects_overrun() {
        // A response that delivers more bytes than Content-Length advertised is
        // also wrong — silently accepting it would mask server / proxy bugs.
        let err = validate_download_size(3_013_027_900, 3_013_027_808, "qwen3.5-4b-q4_k_m").unwrap_err();
        assert!(err.to_string().contains("incomplete"));
    }

    #[test]
    fn validate_download_size_accepts_zero_byte_model() {
        // Degenerate but valid: catalog has size_bytes = 0 (placeholder entry).
        validate_download_size(0, 0, "placeholder").unwrap();
    }

    // ── hash_file_sha256 cancellation ────────────────────────────────────────

    #[test]
    fn hash_file_sha256_returns_cancelled_when_flagged_before_start() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("big.gguf");
        // Several MiB so a real (non-cancelled) hash would need multiple chunks.
        std::fs::write(&path, vec![7u8; 3 * 1024 * 1024]).unwrap();

        let (token, handle) = CancelToken::new();
        token.cancel();

        let err = hash_file_sha256(&path, Some(&handle)).unwrap_err();
        assert!(matches!(err, AppError::Cancelled), "expected Cancelled, got: {err:?}");
    }

    #[test]
    fn hash_file_sha256_without_cancel_handle_hashes_normally() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("small.gguf");
        std::fs::write(&path, b"hello world").unwrap();

        let hash = hash_file_sha256(&path, None).unwrap();
        assert_eq!(hash.len(), 64, "sha256 hex digest must be 64 chars");
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    // ── find_catalog_id_by_hash ──────────────────────────────────────────────

    #[test]
    fn find_catalog_id_by_hash_resolves_known_pinned_hash() {
        let entry = find_catalog_id_by_hash("13c16f426047e2de38cd075bdade4a7bcbc8c774384876f677740cda65f8a983")
            .expect("must resolve the real qwen3.5-4b-q4_k_m pinned hash");
        assert_eq!(entry.id, "qwen3.5-4b-q4_k_m");
    }

    #[test]
    fn find_catalog_id_by_hash_returns_none_for_unknown_hash() {
        assert!(find_catalog_id_by_hash("0000000000000000000000000000000000000000000000000000000000000").is_none());
    }

    // ── link_local_model ──────────────────────────────────────────────────────

    fn write_fixture_gguf(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn fixture_entry(id: &'static str, sha256: &'static str) -> crate::ai::model_catalog::CatalogModel {
        crate::ai::model_catalog::CatalogModel {
            id,
            display_name: "Fixture Model",
            kind: ModelKind::Chat,
            size_bytes: 0,
            context_window: 0,
            sha256,
            url: "https://example.invalid/fixture.gguf",
            license: "test",
            min_ram_gb: 0,
            recommended: false,
            supports_tools: true,
            bundled: false,
        }
    }

    #[tokio::test]
    async fn link_local_model_symlinks_dest_to_source_on_hash_match() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("downloads");
        std::fs::create_dir_all(&src_dir).unwrap();
        let data_dir = tmp.path().join("data");

        let content = b"fake gguf content for testing";
        let source = write_fixture_gguf(&src_dir, "my-model.gguf", content);
        let hash = hash_file_sha256(&source, None).unwrap();
        let entry = fixture_entry("fixture-chat", Box::leak(hash.into_boxed_str()));

        let dest = link_local_model(&data_dir, &entry, &source, None, |_| {})
            .await
            .unwrap();

        assert_eq!(dest, model_path(&data_dir, ModelKind::Chat, "fixture-chat"));
        // Platform-independent: the link resolves to the source's bytes and
        // costs no second copy.
        assert_eq!(std::fs::read(&dest).unwrap(), content);
        // Source is untouched.
        assert_eq!(std::fs::read(&source).unwrap(), content);

        if produced_a_symlink(&dest) {
            assert_eq!(std::fs::read_link(&dest).unwrap(), source);
        }
    }

    /// Hashing a multi-GB GGUF takes seconds; on the async executor it would
    /// stall every other task on that thread meanwhile.
    #[tokio::test(flavor = "current_thread")]
    async fn hashing_a_linked_model_lets_other_tasks_run() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("downloads");
        std::fs::create_dir_all(&src_dir).unwrap();
        let source = write_fixture_gguf(&src_dir, "my-model.gguf", b"some weights");
        let entry = fixture_entry("fixture-chat", Box::leak("0".repeat(64).into_boxed_str()));
        let other_task_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&other_task_ran);
        tokio::spawn(async move { flag.store(true, std::sync::atomic::Ordering::SeqCst) });

        let _ = link_local_model(&tmp.path().join("data"), &entry, &source, None, |_| {}).await;

        assert!(other_task_ran.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn link_local_model_rejects_hash_mismatch_and_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("downloads");
        std::fs::create_dir_all(&src_dir).unwrap();
        let data_dir = tmp.path().join("data");

        let source = write_fixture_gguf(&src_dir, "my-model.gguf", b"actual content");
        let entry = fixture_entry(
            "fixture-chat",
            "0000000000000000000000000000000000000000000000000000000000000",
        );

        let err = link_local_model(&data_dir, &entry, &source, None, |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::AiError(_)), "expected AiError, got: {err:?}");
        let dest = model_path(&data_dir, ModelKind::Chat, "fixture-chat");
        assert!(!dest.exists() && std::fs::symlink_metadata(&dest).is_err());
    }

    #[tokio::test]
    async fn link_local_model_rejects_missing_source_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let source = tmp.path().join("does-not-exist.gguf");
        let entry = fixture_entry("fixture-chat", Box::leak("a".repeat(64).into_boxed_str()));

        let err = link_local_model(&data_dir, &entry, &source, None, |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)), "expected NotFound, got: {err:?}");
    }

    #[tokio::test]
    async fn link_local_model_rejects_non_gguf_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("downloads");
        std::fs::create_dir_all(&src_dir).unwrap();
        let data_dir = tmp.path().join("data");

        let content = b"actual content";
        let source = write_fixture_gguf(&src_dir, "my-model.bin", content);
        let hash = hash_file_sha256(&source, None).unwrap();
        let entry = fixture_entry("fixture-chat", Box::leak(hash.into_boxed_str()));

        let err = link_local_model(&data_dir, &entry, &source, None, |_| {})
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::InvalidInput(_)),
            "expected InvalidInput, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn link_local_model_rejects_entry_with_empty_sha256_before_touching_source() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        // Bogus, nonexistent source — proves the empty-hash rejection happens
        // before any attempt to read or validate `source`.
        let source = tmp.path().join("nonexistent.gguf");
        let entry = fixture_entry("fixture-chat", "");

        let err = link_local_model(&data_dir, &entry, &source, None, |_| {})
            .await
            .unwrap_err();
        assert!(
            matches!(err, AppError::InvalidInput(_)),
            "expected InvalidInput, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn link_local_model_is_noop_when_destination_already_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let dest = model_path(&data_dir, ModelKind::Chat, "fixture-chat");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, b"already here").unwrap();

        // A source that would fail validation (wrong extension) if it were
        // ever actually processed — proves the existing-destination
        // short-circuit happens before source validation.
        let source = tmp.path().join("would-fail.bin");
        let entry = fixture_entry("fixture-chat", Box::leak("a".repeat(64).into_boxed_str()));

        let result = link_local_model(&data_dir, &entry, &source, None, |_| {})
            .await
            .unwrap();
        assert_eq!(result, dest);
        assert_eq!(std::fs::read(&dest).unwrap(), b"already here");
    }

    /// Whether `link_file` produced a real symlink at `path`.
    ///
    /// On Unix it always does. On Windows a symlink needs Developer Mode or an
    /// elevated process, so an ordinary user gets the hard-link fallback
    /// instead — which is fine for linking a model, but is not a symlink and
    /// therefore cannot dangle or be reported via `read_link`. Tests that pin
    /// symlink-specific behaviour consult this rather than assuming.
    fn produced_a_symlink(path: &Path) -> bool {
        std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }

    // ── list_local_models symlink-awareness ──────────────────────────────────

    #[test]
    fn list_local_models_reports_symlink_target_size_and_is_linked() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let chat_dir = chat_models_dir(&data_dir);
        std::fs::create_dir_all(&chat_dir).unwrap();

        let external_dir = tmp.path().join("external");
        std::fs::create_dir_all(&external_dir).unwrap();
        let target = external_dir.join("real.gguf");
        std::fs::write(&target, vec![1u8; 12345]).unwrap();

        let link_path = chat_dir.join("linked-model.gguf");
        crate::util::fs_link::link_file(&target, &link_path).unwrap();

        let models = list_local_models(&data_dir);
        let linked = models
            .iter()
            .find(|m| m.id == "linked-model")
            .expect("linked model present");
        assert_eq!(
            linked.size_bytes, 12345,
            "must report the target's size, not the symlink's"
        );
        if produced_a_symlink(&link_path) {
            assert!(linked.is_linked, "symlinked entry must be flagged is_linked");
        }
    }

    #[test]
    fn list_local_models_flags_regular_downloaded_file_as_not_linked() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let chat_dir = chat_models_dir(&data_dir);
        std::fs::create_dir_all(&chat_dir).unwrap();
        std::fs::write(chat_dir.join("downloaded-model.gguf"), vec![2u8; 999]).unwrap();

        let models = list_local_models(&data_dir);
        let downloaded = models
            .iter()
            .find(|m| m.id == "downloaded-model")
            .expect("downloaded model present");
        assert_eq!(downloaded.size_bytes, 999);
        assert!(!downloaded.is_linked, "regular file must not be flagged is_linked");
    }

    #[test]
    fn list_local_models_excludes_dangling_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let chat_dir = chat_models_dir(&data_dir);
        std::fs::create_dir_all(&chat_dir).unwrap();

        let external_dir = tmp.path().join("external");
        std::fs::create_dir_all(&external_dir).unwrap();
        let target = external_dir.join("real.gguf");
        std::fs::write(&target, b"content").unwrap();
        let link_path = chat_dir.join("dangling-model.gguf");
        crate::util::fs_link::link_file(&target, &link_path).unwrap();
        let was_symlink = produced_a_symlink(&link_path);

        // Now remove the target.
        std::fs::remove_file(&target).unwrap();

        let models = list_local_models(&data_dir);
        let listed = models.iter().any(|m| m.id == "dangling-model");

        if was_symlink {
            assert!(!listed, "a dangling symlink must be excluded, not reported with size 0");
        } else {
            // A hard link keeps the file alive after its other name is
            // removed, so there is nothing dangling and the model is still
            // genuinely usable. Listing it is the correct answer, not a bug.
            assert!(listed, "a hard link outlives the removal of its target");
            assert_eq!(std::fs::read(&link_path).unwrap(), b"content");
        }
    }

    #[test]
    fn deleting_a_missing_model_names_the_model_not_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let err = delete_local_model(tmp.path(), ModelKind::Chat, "absent-model").expect_err("missing model");
        let text = err.to_string();
        assert!(matches!(err, AppError::NotFound(_)), "got {err:?}");
        assert!(text.contains("absent-model"), "{text}");
        assert!(!text.contains(&tmp.path().display().to_string()), "path leaked: {text}");
    }

    // ── delete_local_model on a linked entry ─────────────────────────────────

    #[test]
    fn delete_local_model_removes_symlink_but_preserves_external_target() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let chat_dir = chat_models_dir(&data_dir);
        std::fs::create_dir_all(&chat_dir).unwrap();

        let external_dir = tmp.path().join("external");
        std::fs::create_dir_all(&external_dir).unwrap();
        let target = external_dir.join("real.gguf");
        std::fs::write(&target, b"user's original model bytes").unwrap();
        let link_path = chat_dir.join("fixture-chat.gguf");
        crate::util::fs_link::link_file(&target, &link_path).unwrap();

        delete_local_model(&data_dir, ModelKind::Chat, "fixture-chat").unwrap();

        assert!(!link_path.exists() && std::fs::symlink_metadata(&link_path).is_err());
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"user's original model bytes",
            "the external target file must survive deleting the link"
        );
    }

    // ── seed_bundled_model ───────────────────────────────────────────────────

    #[test]
    fn seed_bundled_model_copies_when_destination_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("resources");
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&src_dir).unwrap();
        let src = src_dir.join("test-embed-q4.gguf");
        std::fs::write(&src, b"fake gguf bytes").unwrap();

        let copied = seed_bundled_model(&src, &data_dir, ModelKind::Embedding, "test-embed-q4").unwrap();
        assert!(copied, "should report copied=true on first seed");

        let dest = model_path(&data_dir, ModelKind::Embedding, "test-embed-q4");
        assert!(dest.exists(), "destination must exist after seed");
        assert_eq!(std::fs::read(&dest).unwrap(), b"fake gguf bytes");
    }

    #[test]
    fn seed_bundled_model_is_noop_when_destination_already_present() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("resources");
        let data_dir = tmp.path().join("data");
        std::fs::create_dir_all(&src_dir).unwrap();
        let src = src_dir.join("test-embed-q4.gguf");
        std::fs::write(&src, b"new bundled bytes").unwrap();

        // Pre-existing file at the destination — a user-downloaded copy that
        // we must not stomp on, even if it differs from the bundled one.
        let dest_dir = embed_models_dir(&data_dir);
        std::fs::create_dir_all(&dest_dir).unwrap();
        let dest = dest_dir.join("test-embed-q4.gguf");
        std::fs::write(&dest, b"user-installed bytes").unwrap();

        let copied = seed_bundled_model(&src, &data_dir, ModelKind::Embedding, "test-embed-q4").unwrap();
        assert!(!copied, "should report copied=false when destination exists");
        assert_eq!(
            std::fs::read(&dest).unwrap(),
            b"user-installed bytes",
            "must leave the existing file untouched"
        );
    }

    #[test]
    fn seed_bundled_model_errors_when_source_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("does-not-exist.gguf");
        let data_dir = tmp.path().join("data");

        let err = seed_bundled_model(&src, &data_dir, ModelKind::Embedding, "ghost")
            .expect_err("missing source should error");
        let msg = err.to_string();
        assert!(msg.contains("ghost"), "error must mention model id: {msg}");
    }

    #[test]
    fn seed_bundled_model_creates_parent_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("nomic.gguf");
        std::fs::write(&src, b"x").unwrap();
        let data_dir = tmp.path().join("brand-new-data-dir");
        // Note: data_dir does NOT exist yet. seed must create models/embed/ under it.

        seed_bundled_model(&src, &data_dir, ModelKind::Embedding, "nomic").unwrap();
        assert!(embed_models_dir(&data_dir).exists(), "models/embed/ must be created");
    }

    // ── progress spacing ─────────────────────────────────────────────────────

    fn progress(status: &str, downloaded: u64, total: u64) -> ModelDownloadProgress {
        ModelDownloadProgress {
            model_id: "m".to_string(),
            downloaded_bytes: downloaded,
            total_bytes: total,
            status: status.to_string(),
            error: None,
        }
    }

    fn mark(status: &str, percent: u8, at: std::time::Instant) -> EmitMark {
        EmitMark {
            status: status.to_string(),
            percent,
            at,
        }
    }

    #[test]
    fn the_first_progress_event_is_emitted() {
        let now = std::time::Instant::now();
        assert!(progress_emit_due(None, &progress("downloading", 1, 1000), now));
    }

    #[test]
    fn a_new_status_is_emitted_at_once() {
        let now = std::time::Instant::now();
        let last = mark("downloading", 40, now);
        assert!(progress_emit_due(Some(&last), &progress("verifying", 400, 1000), now));
    }

    #[test]
    fn a_whole_percentage_point_is_emitted() {
        let now = std::time::Instant::now();
        let last = mark("downloading", 40, now);
        assert!(progress_emit_due(Some(&last), &progress("downloading", 410, 1000), now));
    }

    /// One event per network chunk flooded the webview: a few hundred
    /// thousand events for a large model.
    #[test]
    fn chunks_within_the_same_percentage_point_are_held_back() {
        let now = std::time::Instant::now();
        let last = mark("downloading", 40, now);
        let soon = now + std::time::Duration::from_millis(100);
        assert!(!progress_emit_due(
            Some(&last),
            &progress("downloading", 405, 1000),
            soon
        ));
    }

    #[test]
    fn a_slow_download_still_reports_every_half_second() {
        let now = std::time::Instant::now();
        let last = mark("downloading", 40, now);
        let later = now + std::time::Duration::from_millis(500);
        assert!(progress_emit_due(
            Some(&last),
            &progress("downloading", 401, 1000),
            later
        ));
    }

    #[test]
    fn an_unknown_total_counts_as_zero_percent() {
        let now = std::time::Instant::now();
        let last = mark("downloading", 0, now);
        assert!(!progress_emit_due(Some(&last), &progress("downloading", 5000, 0), now));
    }

    // ── partial file size ────────────────────────────────────────────────────

    #[test]
    fn partial_bytes_reads_the_size_of_a_catalog_models_partial_file() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "qwen3.5-9b-q4_k_m";
        let dest = model_path(tmp.path(), ModelKind::Chat, id);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest.with_extension("gguf.partial"), vec![0u8; 1234]).unwrap();

        assert_eq!(partial_bytes(tmp.path(), id), Some(1234));
    }

    #[test]
    fn partial_bytes_is_none_without_a_partial_file_or_outside_the_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(partial_bytes(tmp.path(), "qwen3.5-9b-q4_k_m"), None);
        assert_eq!(partial_bytes(tmp.path(), "not-in-the-catalog"), None);
    }
}
