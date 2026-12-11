use rusqlite::Connection;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use crate::models::error::{AppError, Result};

use rusqlite::ffi::sqlite3_auto_extension;

mod embedded {
    refinery::embed_migrations!("migrations");
}

/// Highest migration version embedded in this build: the schema version
/// `Database::new` migrates a DB up to.
pub fn latest_migration_version() -> i64 {
    embedded::migrations::runner()
        .get_migrations()
        .iter()
        .map(|m| i64::from(m.version()))
        .max()
        .unwrap_or(0)
}

pub mod accounts;
pub mod attachments;
pub mod calendar;
pub mod calendar_feeds;
pub mod calendars;
pub mod chat;
pub mod drafts;
pub mod emails;
pub mod embeddings;
pub mod filters;
pub mod folders;
pub mod help_docs;
pub mod lenses;
pub mod mcp;
pub mod memory;
pub mod outbox;
pub mod sender_controls;
pub mod shared_docs;
pub mod signatures;
pub mod tags;
pub mod trusted_senders;

/// Account scope for read queries.
///
/// Reads are account-scoped by default (`Account`). `AllEnabled` is the
/// deliberate cross-account path backing the unified ("All accounts") inbox —
/// it spans every account with `accounts.enabled = 1` and exists so that
/// cross-account reads are a visible, greppable opt-in at each call site
/// rather than a silently optional parameter.
///
/// Queries that dedup or count by thread under `AllEnabled` must key on
/// `(account_id, thread_id)` — `thread_id` alone is NOT globally unique
/// (two accounts CC'd on the same thread share the same provider thread id).
#[derive(Debug, Clone, Copy)]
pub enum AccountScope<'a> {
    /// A single account by id (current behavior for all per-account views).
    Account(&'a str),
    /// Every enabled account, merged. Backs the unified inbox.
    AllEnabled,
}

impl AccountScope<'_> {
    /// The accounts the scope covers: its one account, or every enabled
    /// account in sidebar order — for per-account data (attachment rules and
    /// their suggestions) read one account at a time.
    pub fn account_ids(&self, db: &Database) -> Result<Vec<String>> {
        match self {
            AccountScope::Account(id) => Ok(vec![id.to_string()]),
            AccountScope::AllEnabled => Ok(db
                .list_accounts()?
                .into_iter()
                .filter(|a| a.enabled)
                .map(|a| a.id)
                .collect()),
        }
    }
}

/// SQL list of the mailboxes that hold the user's live mail outside custom
/// folders: the inbox, Sent and the Archive (`mailbox IN live_mailboxes_sql!()`).
/// Archived mail left only the Inbox view; every sender/domain/tag filter and
/// count reaches it, as Gmail and Outlook search and labels do (DECISIONS
/// 2026-10-02). A macro so `concat!` can build constant SQL with it.
macro_rules! live_mailboxes_sql {
    () => {
        "('inbox', 'sent', 'archive')"
    };
}
pub(crate) use live_mailboxes_sql;

/// Number of read connections in the pool. SQLite WAL mode supports unlimited
/// concurrent readers; 4 is enough to keep the UI responsive while background
/// sync and filter stats queries run in parallel.
const READ_POOL_SIZE: usize = 4;

/// Whether `Database::new` prints its per-step `[db-init]` startup timings to
/// stderr. The timings are dev-only (the `timed!` macro is
/// `#[cfg(debug_assertions)]`). Defaults to on so desktop dev builds keep them;
/// the CLI flips it off unless a `--trace` command asked for diagnostics — see
/// `cli::startup_timing_enabled`.
#[cfg(debug_assertions)]
static DB_INIT_TIMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Enable/disable the `[db-init]` startup-timing stream (see [`DB_INIT_TIMING`]).
/// Must be called before [`Database::new`]. A no-op in release builds, where the
/// timings are compiled out entirely.
pub fn set_db_init_timing(enabled: bool) {
    #[cfg(debug_assertions)]
    DB_INIT_TIMING.store(enabled, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(debug_assertions))]
    let _ = enabled;
}

/// Pool of idle read connections guarded by a `Condvar` so any reader that
/// arrives while all connections are busy receives whichever connection finishes
/// first, instead of head-of-line blocking behind `read_conns[0]`.
struct ReadPool {
    idle: Mutex<Vec<Connection>>,
    available: Condvar,
}

impl ReadPool {
    fn new(conns: Vec<Connection>) -> Self {
        Self {
            idle: Mutex::new(conns),
            available: Condvar::new(),
        }
    }

    fn checkout(&self) -> Connection {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(conn) = idle.pop() {
                return conn;
            }
            idle = self.available.wait(idle).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn checkin(&self, conn: Connection) {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        idle.push(conn);
        self.available.notify_one();
    }

    fn for_each<F>(&self, mut f: F) -> Result<()>
    where
        F: FnMut(&Connection) -> Result<()>,
    {
        let idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        for conn in idle.iter() {
            f(conn)?;
        }
        Ok(())
    }
}

/// RAII guard for the write connection. Advances `Database::write_epoch` on
/// acquire (to an odd number) and on drop (to the next even number), allowing
/// read-side caches to detect in-flight or completed writes without extra SQL.
pub struct WriteConnGuard<'a> {
    guard: MutexGuard<'a, Connection>,
    write_epoch: &'a AtomicU64,
}

impl Deref for WriteConnGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl DerefMut for WriteConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

impl Drop for WriteConnGuard<'_> {
    fn drop(&mut self) {
        self.write_epoch.fetch_add(1, Ordering::AcqRel);
    }
}

/// RAII guard for a read connection checked out from [`ReadPool`] (or the
/// single connection in test mode where in-memory DBs cannot share connections).
pub struct DbConnGuard<'a> {
    inner: DbConnGuardInner<'a>,
}

enum DbConnGuardInner<'a> {
    Pooled {
        conn: Option<Connection>,
        pool: &'a ReadPool,
    },
    Single(MutexGuard<'a, Connection>),
}

impl Deref for DbConnGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        match &self.inner {
            DbConnGuardInner::Pooled { conn: Some(conn), .. } => conn,
            DbConnGuardInner::Pooled { conn: None, .. } => {
                unreachable!("pooled connection is only taken in Drop")
            }
            DbConnGuardInner::Single(guard) => guard,
        }
    }
}

impl DerefMut for DbConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match &mut self.inner {
            DbConnGuardInner::Pooled { conn: Some(conn), .. } => conn,
            DbConnGuardInner::Pooled { conn: None, .. } => {
                unreachable!("pooled connection is only taken in Drop")
            }
            DbConnGuardInner::Single(guard) => guard,
        }
    }
}

impl Drop for DbConnGuard<'_> {
    fn drop(&mut self) {
        if let DbConnGuardInner::Pooled { conn, pool } = &mut self.inner {
            if let Some(conn) = conn.take() {
                pool.checkin(conn);
            }
        }
    }
}

pub struct Database {
    db_path: PathBuf,
    write_conn: Mutex<Connection>,
    /// True checkout/return pool of read connections so concurrent reads wake
    /// as soon as *any* reader finishes. `None` in test mode (in-memory DBs
    /// cannot share connections across handles).
    read_pool: Option<ReadPool>,
    /// Monotonic counter incremented on write-connection acquire (odd) and drop
    /// (even), used to invalidate per-account read caches cleanly.
    pub(crate) write_epoch: AtomicU64,
    /// Per-account correspondent cache backing compose/search autocomplete.
    pub(crate) autocomplete_cache: Mutex<emails::autocomplete::AutocompleteCache>,
}

/// Excludes mail the junk detector called spam or phishing, unless the user
/// overruled it. Graymail only joins them when `hide_graymail` is set: bulk
/// newsletters and receipts are the user's own mail and most of what a company
/// block legitimately holds, so dropping them is the user's call (the same
/// `junk_flagged_action` preference the inbox's "Hide junk" checkbox writes).
/// Only the `junk` band is dropped — `uncertain` and `unknown` would hide real
/// mail on a maybe. A user's `junk` override is always dropped, whatever the
/// scores say (mirrors `StoredJunkVerdict::is_flagged`).
///
/// `{alias}` is the `emails` alias to correlate against.
/// Escape SQLite `LIKE` wildcard characters (`\`, `%`, `_`) for use with
/// `LIKE ? ESCAPE '\'` so literal `%` and `_` in user queries never match
/// arbitrary substrings.
pub fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn exclude_junk_sql(alias: &str, hide_graymail: bool) -> String {
    let kinds = if hide_graymail {
        "('spam', 'phishing', 'graymail')"
    } else {
        "('spam', 'phishing')"
    };
    format!(
        "AND NOT EXISTS (
             SELECT 1 FROM email_junk j
             WHERE j.email_id = {alias}.id
               AND (j.user_override = 'junk'
                    OR (j.band = 'junk'
                        AND j.primary_kind IN {kinds}
                        AND (j.user_override IS NULL OR j.user_override <> 'not_junk')))
         )"
    )
}

/// Keeps only tagged messages that are the newest classified message (for the
/// tag type bound at `?{tag_type_idx}`) of their thread, so a thread lands under
/// exactly one tag value. Messages that are deleted or outside the live mailboxes do not
/// count as "newer": a trashed or spam-foldered reply is not what the thread is
/// about. Empty when `enabled` is false.
///
/// `{alias}` is the `emails` alias to correlate against. The probe is a point
/// lookup on `idx_emails_thread_latest (account_id, thread_id, timestamp DESC,
/// id DESC)`, so it costs one index seek per tagged row.
pub(crate) fn latest_tagged_in_thread_sql(alias: &str, tag_type_idx: usize, enabled: bool) -> String {
    if !enabled {
        return String::new();
    }
    format!(
        "AND NOT EXISTS (
             SELECT 1 FROM emails n INDEXED BY idx_emails_thread_latest
             JOIN email_tags nt ON nt.email_id = n.id AND nt.tag_type = ?{tag_type_idx}
             WHERE n.account_id = {alias}.account_id
               AND n.thread_id = {alias}.thread_id
               AND n.is_deleted = 0
               AND n.mailbox IN {live}
               AND (n.timestamp > {alias}.timestamp
                    OR (n.timestamp = {alias}.timestamp AND n.id > {alias}.id))
         )",
        live = live_mailboxes_sql!()
    )
}

impl Database {
    pub fn new(data_dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&data_dir)
            .map_err(|_| AppError::DbError(rusqlite::Error::InvalidPath(data_dir.clone())))?;
        // Keep the mailbox private to this OS user. Not fatal: a data dir on a
        // file system without Unix permissions must still open.
        if let Err(e) = crate::util::owner_only::restrict_dir_to_owner(&data_dir) {
            crate::services::logger::log(
                "error",
                "system",
                format!("could not restrict the data directory to its owner: {e}"),
            );
        }

        // Register sqlite-vec extension before opening connection
        unsafe {
            sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::os::raw::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> i32,
            >(sqlite_vec::sqlite3_vec_init as *const ())));
        }

        let db_path = data_dir.join("emailops.db");
        let write_conn = Connection::open(&db_path)?;

        let mut read_conns = Vec::with_capacity(READ_POOL_SIZE);
        for _ in 0..READ_POOL_SIZE {
            read_conns.push(Connection::open(&db_path)?);
        }

        let db = Self {
            db_path: db_path.clone(),
            write_conn: Mutex::new(write_conn),
            read_pool: Some(ReadPool::new(read_conns)),
            write_epoch: AtomicU64::new(0),
            autocomplete_cache: Mutex::new(emails::autocomplete::AutocompleteCache::default()),
        };

        macro_rules! timed {
            ($label:expr, $expr:expr) => {{
                let _t = std::time::Instant::now();
                let _r = $expr;
                // Startup timing runs before the logger seam is installed, so it
                // can only go to stderr — gate it to debug builds, and let the
                // CLI silence it (DB_INIT_TIMING) unless `--trace` is set.
                #[cfg(debug_assertions)]
                if DB_INIT_TIMING.load(std::sync::atomic::Ordering::Relaxed) {
                    eprintln!(
                        "[db-init] [{:.0}ms] {}",
                        _t.elapsed().as_secs_f64() * 1000.0,
                        $label
                    );
                }
                _r
            }};
        }

        timed!("configure_connection", db.configure_connection()?);
        timed!("configure_read_connection", db.configure_read_connection()?);
        timed!("run_migrations", db.run_migrations()?);
        timed!("ensure_virtual_tables", db.ensure_virtual_tables()?);
        timed!("populate_fts_if_empty", db.populate_fts_if_empty()?);
        timed!("index_emails_missing_from_fts", db.index_emails_missing_from_fts()?);
        // Integrity check removed — WAL mode is crash-safe and the check was
        // taking 100+ seconds on large databases, dominating startup time.
        // Corruption will surface as a DB error on the affected query.

        Ok(db)
    }

    fn configure_connection(&self) -> Result<()> {
        let conn = self.connection();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             -- NORMAL is safe against corruption in WAL mode; only risks losing the very
             -- last committed transaction on an OS crash (acceptable for a desktop app).
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             -- 32 MB page cache (negative = kibibytes). Reduces disk I/O for large mailboxes.
             PRAGMA cache_size = -32000;
             -- Memory-map up to 256 MB of the DB file so reads bypass the kernel page cache.
             PRAGMA mmap_size = 268435456;
             -- INCREMENTAL auto-vacuum tracks free pages so we can reclaim disk space
             -- after retention sweeps without running a full VACUUM (which rewrites the
             -- entire 6 GB file and locks writers). NOTE: this PRAGMA only takes effect
             -- on a *fresh* DB (the page-tracking metadata must exist before tables are
             -- created). On databases created with the previous default (auto_vacuum=NONE)
             -- the setting is a no-op until a one-time `VACUUM;` flips the mode.
             PRAGMA auto_vacuum = INCREMENTAL;
             -- Bound the WAL by triggering a PASSIVE checkpoint roughly every 1 000 pages
             -- (~4 MB). PASSIVE checkpoints don't truncate the file — they just reset the
             -- write offset — but they keep the WAL from growing unboundedly during long
             -- sync batches. `checkpoint_wal_truncate()` (below) handles the truncate side.
             PRAGMA wal_autocheckpoint = 1000;",
        )?;
        Ok(())
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)`.
    ///
    /// After a sync batch lands a few MB of new rows, the WAL file holds onto
    /// those pages until SQLite checkpoints them back into the main DB. The
    /// default PASSIVE auto-checkpoint resets the WAL's write offset but does
    /// NOT shrink the file on disk — so after a long initial backfill, the
    /// WAL can sit at hundreds of MB until the process exits. TRUNCATE both
    /// checkpoints AND truncates the WAL file to 0 bytes, reclaiming the
    /// disk space immediately.
    ///
    /// Returns silently on contention (`SQLITE_LOCKED`); callers should treat
    /// this as best-effort and never panic on failure.
    pub fn checkpoint_wal_truncate(&self) -> Result<()> {
        let conn = self.connection();
        // `PRAGMA wal_checkpoint(TRUNCATE)` returns a 3-row result; we don't
        // care about its values, only that the call doesn't error. Use
        // execute_batch so we don't have to bind to the result.
        match conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            Ok(_) => Ok(()),
            // SQLITE_BUSY / SQLITE_LOCKED: another writer holds the WAL lock.
            // The next checkpoint will catch up; do not surface as an error.
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy || e.code == rusqlite::ErrorCode::DatabaseLocked =>
            {
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Run `PRAGMA incremental_vacuum(pages)`.
    ///
    /// Only useful when `auto_vacuum=INCREMENTAL` is in effect (see
    /// `configure_connection`). On a DB still in `auto_vacuum=NONE` mode this
    /// is a no-op — no error is raised, the call just doesn't free anything.
    ///
    /// `pages == 0` means "free all available free pages"; positive values
    /// bound how much work a single call does so a periodic background
    /// caller doesn't lock writers for long.
    pub fn incremental_vacuum_pages(&self, pages: u32) -> Result<()> {
        let conn = self.connection();
        let sql = if pages == 0 {
            "PRAGMA incremental_vacuum;".to_string()
        } else {
            format!("PRAGMA incremental_vacuum({});", pages)
        };
        match conn.execute_batch(&sql) {
            Ok(_) => Ok(()),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy || e.code == rusqlite::ErrorCode::DatabaseLocked =>
            {
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }

    fn configure_read_connection(&self) -> Result<()> {
        // WAL mode is persistent at the file level; set FK enforcement defensively in case
        // a future code path accidentally routes a write through the read connection.
        if let Some(pool) = &self.read_pool {
            pool.for_each(|conn| {
                conn.execute_batch(
                    "PRAGMA query_only = ON;
                     PRAGMA foreign_keys = ON;
                     PRAGMA busy_timeout = 5000;
                     PRAGMA cache_size = -32000;
                     PRAGMA mmap_size = 268435456;",
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Re-create the vec0 virtual tables (`vec_emails`, `vec_memory_facts`,
    /// `vec_help_docs`) idempotently. Required because the demo bootstrap copies prod schema
    /// but skips vec0 tables (sqlite-vec isn't loaded in stock Python sqlite3)
    /// and also copies `refinery_schema_history`, which makes refinery skip
    /// V001 on subsequent opens. Without this step the demo DB starts up
    /// missing both vec0 tables and any embedding write fails.
    fn ensure_virtual_tables(&self) -> Result<()> {
        let conn = self.connection();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS vec_emails USING vec0(
                 embedding float[768] distance_metric=cosine
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS vec_memory_facts USING vec0(
                 embedding float[768] distance_metric=cosine
             );
             CREATE VIRTUAL TABLE IF NOT EXISTS vec_help_docs USING vec0(
                 embedding float[768] distance_metric=cosine
             );",
        )?;
        Ok(())
    }

    /// Run all pending versioned SQL migrations in `src-tauri/migrations/`.
    ///
    /// Migrations are embedded at compile time via `refinery::embed_migrations!`
    /// so no filesystem access is needed at runtime. Applied migrations are
    /// recorded in `refinery_schema_history`; subsequent calls are no-ops for
    /// already-applied versions.
    ///
    /// All statements in each migration file use `IF NOT EXISTS`, making them
    /// idempotent on databases that pre-date refinery — V001 running on an
    /// existing developer database skips tables that already exist.
    fn run_migrations(&self) -> Result<()> {
        let mut conn = self.connection();
        embedded::migrations::runner()
            .run(&mut *conn)
            .map_err(|e| AppError::IoError(format!("DB migration failed: {e}")))?;
        Ok(())
    }

    /// Highest migration version applied to this DB (`refinery_schema_history`),
    /// or `None` when none is recorded.
    pub fn applied_schema_version(&self) -> Result<Option<i64>> {
        Ok(self
            .reader()
            .query_row("SELECT MAX(version) FROM refinery_schema_history", [], |r| r.get(0))?)
    }

    /// Returns the write connection. Use for all INSERT / UPDATE / DELETE / DDL.
    pub fn connection(&self) -> WriteConnGuard<'_> {
        let guard = self.write_conn.lock().unwrap_or_else(PoisonError::into_inner);
        self.write_epoch.fetch_add(1, Ordering::AcqRel);
        WriteConnGuard {
            guard,
            write_epoch: &self.write_epoch,
        }
    }

    /// Checks out an idle read connection from the pool, blocking on a `Condvar`
    /// until *any* connection becomes available if the pool is full.
    /// Falls back to the single connection in test mode (`read_pool == None`).
    pub fn reader(&self) -> DbConnGuard<'_> {
        if let Some(pool) = &self.read_pool {
            DbConnGuard {
                inner: DbConnGuardInner::Pooled {
                    conn: Some(pool.checkout()),
                    pool,
                },
            }
        } else {
            DbConnGuard {
                inner: DbConnGuardInner::Single(self.write_conn.lock().unwrap_or_else(PoisonError::into_inner)),
            }
        }
    }

    /// Stream every email row, strip HTML, and insert into emails_fts — all
    /// inside a single transaction with prepared statements.  At 47k emails
    /// on a 6 GB DB this finishes in ~3 s instead of minutes of individual
    /// auto-commits, and never materialises the full mailbox in memory.
    ///
    /// Assumes emails_fts has already been cleared (or is empty) by the caller.
    pub(crate) fn populate_fts_from_emails(&self) -> Result<u32> {
        self.populate_fts_from_emails_inner(false)
    }

    /// Clear `emails_fts` and repopulate it from `emails` in a single atomic
    /// write transaction so concurrent readers never observe an empty index and
    /// an interrupted rebuild cannot leave `emails_fts` permanently empty.
    pub(crate) fn rebuild_fts_from_emails_atomic(&self) -> Result<u32> {
        self.populate_fts_from_emails_inner(true)
    }

    fn populate_fts_from_emails_inner(&self, clear_first: bool) -> Result<u32> {
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        if clear_first {
            tx.execute("DELETE FROM emails_fts", [])?;
        }
        let mut count: u32 = 0;
        {
            let mut read_stmt = tx.prepare(
                "SELECT e.rowid, e.id, e.subject, e.sender, COALESCE(b.body, '')
                 FROM emails e LEFT JOIN email_bodies b ON b.email_id = e.id",
            )?;
            let mut insert_stmt = tx.prepare(
                "INSERT INTO emails_fts(rowid, email_id, subject, sender, body) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut rows = read_stmt.query([])?;
            while let Some(row) = rows.next()? {
                let rowid: i64 = row.get(0)?;
                let id: String = row.get(1)?;
                let subject: String = row.get(2)?;
                let sender: String = row.get(3)?;
                let body: String = row.get(4)?;
                let body_text = crate::util::html::strip_html_for_fts(&body);
                insert_stmt.execute(rusqlite::params![rowid, id, subject, sender, body_text])?;
                count += 1;
            }
        }
        tx.commit()?;
        Ok(count)
    }

    /// Populate FTS index from emails table (called after schema init if FTS is empty).
    pub fn populate_fts_if_empty(&self) -> Result<u32> {
        // EXISTS + LIMIT 1 returns instantly; COUNT(*) on FTS5 does a full scan.
        let has_rows: bool =
            self.connection()
                .query_row("SELECT EXISTS(SELECT 1 FROM emails_fts LIMIT 1)", [], |row| row.get(0))?;
        if has_rows {
            return Ok(0);
        }
        self.populate_fts_from_emails()
    }

    /// One-time repair: index every stored email that has no FTS row.
    ///
    /// Until 5973f06 the single-row `insert_email` (failed-download retry,
    /// re-download) skipped the index, and `populate_fts_if_empty` only runs on
    /// an empty index, so that mail stayed invisible to keyword search and to
    /// chat's `search_emails` after the fix. The anti-join reads the whole index
    /// once, so the repair records a marker and later startups skip it.
    pub fn index_emails_missing_from_fts(&self) -> Result<u32> {
        const DONE_KEY: &str = "fts_missing_rows_repair_v1";
        if self.get_preference(DONE_KEY)?.is_some() {
            return Ok(0);
        }
        let mut conn = self.connection();
        let tx = conn.transaction()?;
        let mut count: u32 = 0;
        {
            let mut read_stmt = tx.prepare(
                "SELECT e.rowid, e.id, e.subject, e.sender, COALESCE(b.body, '')
                 FROM emails e LEFT JOIN email_bodies b ON b.email_id = e.id
                 WHERE e.rowid NOT IN (SELECT rowid FROM emails_fts)",
            )?;
            let mut insert_stmt = tx.prepare(
                "INSERT INTO emails_fts(rowid, email_id, subject, sender, body) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut rows = read_stmt.query([])?;
            while let Some(row) = rows.next()? {
                let rowid: i64 = row.get(0)?;
                let id: String = row.get(1)?;
                let subject: String = row.get(2)?;
                let sender: String = row.get(3)?;
                let body: String = row.get(4)?;
                let body_text = crate::util::html::strip_html_for_fts(&body);
                insert_stmt.execute(rusqlite::params![rowid, id, subject, sender, body_text])?;
                count += 1;
            }
        }
        tx.execute(
            "INSERT INTO user_preferences (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![DONE_KEY, count.to_string()],
        )?;
        tx.commit()?;
        if count > 0 {
            crate::services::logger::log(
                "info",
                "system",
                format!("Search index repaired: {count} email(s) were missing from keyword search"),
            );
        }
        Ok(count)
    }

    /// Path to the on-disk SQLite file. Empty for in-memory test databases.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Copy the live database to `backup_dir/emailops-{timestamp}.db` using
    /// the SQLite Online Backup API.  Uses a dedicated short-lived connection so
    /// neither the write nor read mutex is held during the (potentially slow) copy.
    /// After a successful backup the directory is pruned to keep only the newest
    /// `keep` files.
    pub fn backup(&self, backup_dir: &Path, keep: usize) -> Result<PathBuf> {
        if self.db_path.as_os_str().is_empty() {
            // In-memory / test DB — nothing to back up.
            return Err(crate::models::error::AppError::InvalidInput(
                "backup not supported for in-memory databases".into(),
            ));
        }
        std::fs::create_dir_all(backup_dir).map_err(|e| crate::models::error::AppError::IoError(e.to_string()))?;

        // Bound the directory *before* copying. A previous run that failed
        // (e.g. a full disk) never reached the post-copy prune below, so without
        // this an unbroken string of failures accumulates partial backups
        // forever — exactly the ~1900-file pile seen in production.
        Self::prune_backups(backup_dir, keep);

        let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let dest_path = backup_dir.join(format!("emailops-{timestamp}.db"));
        // Copy into a temp file whose name does NOT match the `emailops-` prefix,
        // so a partial copy is never mistaken for — or retained as — a real
        // backup. Promote to the final name only once the copy is complete.
        let tmp_path = backup_dir.join(".emailops-backup.tmp");
        Self::remove_backup_temp(&tmp_path);

        let copy = (|| -> Result<()> {
            // Open a fresh source connection — avoids holding either mutex during backup.
            let src = Connection::open(&self.db_path)?;
            src.execute_batch("PRAGMA busy_timeout = 5000;")?;
            let mut dst = Connection::open(&tmp_path)?;
            dst.execute_batch("PRAGMA busy_timeout = 5000;")?;
            let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
            // One step, so one read snapshot: between steps SQLite restarts the
            // copy whenever another connection has committed, which a stepped
            // copy of a large database would never outrun. Writers carry on
            // meanwhile, because the database is in WAL mode.
            backup.run_to_completion(std::os::raw::c_int::MAX, std::time::Duration::from_millis(250), None)?;
            Ok(())
        })();

        if let Err(e) = copy {
            // Delete the partial copy so failures don't accumulate on disk.
            Self::remove_backup_temp(&tmp_path);
            return Err(e);
        }

        std::fs::rename(&tmp_path, &dest_path).map_err(|e| crate::models::error::AppError::IoError(e.to_string()))?;
        Self::prune_backups(backup_dir, keep);
        Ok(dest_path)
    }

    /// Write a consistent copy of the live database to `dest` with SQLite's
    /// online backup API, which a plain file copy of a WAL database is not.
    /// `progress(done, of)` reports the fraction copied, in pages.
    ///
    /// Unlike `backup`, it copies without pausing between steps: it serves a
    /// move the user is waiting on, and WAL mode keeps the app's writers
    /// unblocked meanwhile.
    pub fn snapshot_to(&self, dest: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
        use rusqlite::backup::StepResult;
        /// 16 MB at the default 4 KB page size: a progress tick per step.
        const PAGES_PER_STEP: std::os::raw::c_int = 4096;
        // Open a fresh source connection — avoids holding either mutex during the copy.
        let src = Connection::open(&self.db_path)?;
        src.execute_batch("PRAGMA busy_timeout = 5000;")?;
        let mut dst = Connection::open(dest)?;
        dst.execute_batch("PRAGMA busy_timeout = 5000;")?;
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
        loop {
            let step = backup.step(PAGES_PER_STEP)?;
            let p = backup.progress();
            let of = u64::try_from(p.pagecount).unwrap_or(0);
            progress(of.saturating_sub(u64::try_from(p.remaining).unwrap_or(0)), of);
            match step {
                StepResult::Done => return Ok(()),
                StepResult::More => {}
                StepResult::Busy | StepResult::Locked => std::thread::sleep(std::time::Duration::from_millis(50)),
                // `StepResult` is non-exhaustive.
                _ => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        }
    }

    /// Remove a backup temp file plus any SQLite sidecar journals it may have
    /// left behind. Best-effort — a missing file (or a directory occupying the
    /// path in tests) is fine.
    fn remove_backup_temp(tmp_path: &Path) {
        let _ = std::fs::remove_file(tmp_path);
        for suffix in ["-journal", "-wal", "-shm"] {
            let mut sidecar = tmp_path.as_os_str().to_owned();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }
    }

    pub(crate) fn prune_backups(backup_dir: &Path, keep: usize) {
        let Ok(entries) = std::fs::read_dir(backup_dir) else {
            return;
        };
        let mut files: Vec<_> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("emailops-"))
            .collect();
        // Sort newest first by file name (timestamp suffix is lexicographically sortable).
        #[allow(clippy::unnecessary_sort_by)]
        files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        for old in files.into_iter().skip(keep) {
            let _ = std::fs::remove_file(old.path());
        }
    }

    pub fn get_preference(&self, key: &str) -> Result<Option<String>> {
        let conn = self.reader();
        let result = conn.query_row(
            "SELECT value FROM user_preferences WHERE key = ?1",
            rusqlite::params![key],
            |row| row.get(0),
        );
        match result {
            Ok(val) => Ok(Some(val)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn set_preference(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT OR REPLACE INTO user_preferences (key, value) VALUES (?1, ?2)",
            rusqlite::params![key, value],
        )?;
        Ok(())
    }

    /// Master AI enable/disable flag. When `false`, every AI-powered code path
    /// (chat, classification, embeddings, memory/task extraction, AI search)
    /// must short-circuit before doing real work. Stored as a string in
    /// `user_preferences` so it can share the existing key-value plumbing.
    ///
    /// Default: enabled. A missing row preserves prior behaviour for users
    /// upgrading from a release without this flag.
    pub fn is_ai_enabled(&self) -> Result<bool> {
        Ok(self
            .get_preference("ai_enabled")?
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(true))
    }

    /// Per-feature gate for the AI Memory extraction pipeline and the chat's
    /// memory tools (`memory_search`, `recall_entity`, `remember`). Mirrors the
    /// `useMemoryEnabledStore` default in `src/stores/featureToggleStore.ts` —
    /// off by default; users opt in from Settings.
    pub fn is_memory_enabled(&self) -> Result<bool> {
        Ok(self
            .get_preference("memory_enabled")?
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false))
    }

    /// Per-feature gate for the AI Tasks extraction pipeline and the chat's
    /// task tools (`list_pending_tasks`, `create_task`). Pref key is singular
    /// (`task_enabled`) to match the frontend store.
    pub fn is_tasks_enabled(&self) -> Result<bool> {
        Ok(self
            .get_preference("task_enabled")?
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false))
    }

    /// Per-feature gate for AI Lenses and the chat's lens-display tools.
    /// Default `true` (Lenses left the experimental stage) to match
    /// `useLensesEnabledStore` in `featureToggleStore.ts`.
    pub fn is_lenses_enabled(&self) -> Result<bool> {
        Ok(self
            .get_preference("lenses_enabled")?
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(true))
    }

    /// Per-feature gate for AI draft generation and the chat's draft tools.
    /// Default `true` to match `AiDraftsSettings.tsx` and the pre-existing
    /// `commands::emails::generate_draft` gate parser.
    pub fn is_ai_drafts_enabled(&self) -> Result<bool> {
        Ok(self
            .get_preference("ai_drafts_enabled")?
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(true))
    }

    /// Per-feature gate for AI translation (email reading view + compose).
    /// Default `true` to match the frontend `useTranslationEnabledStore`.
    pub fn is_ai_translation_enabled(&self) -> Result<bool> {
        Ok(self
            .get_preference("ai_translation_enabled")?
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(true))
    }

    /// Oldest email timestamp eligible for AI processing (embeddings +
    /// classification) in `account_id`.
    ///
    /// An account with at most `ai_max_email_count` live emails (default
    /// 1000) has no cutoff — it is small enough to process whole. A larger
    /// account only processes emails newer than `ai_max_email_age_days`
    /// (default 365). A count limit of 0 always applies the day cutoff; a day
    /// limit of 0 means no cutoff at all.
    ///
    /// Returns `Some(min_unix_seconds)` when a cutoff applies, or `None` when
    /// there is none. Callers pass this through to the SQL fetch functions so
    /// old emails are never selected for AI work in the first place.
    pub fn ai_processing_min_timestamp(&self, account_id: &str, now_unix_seconds: i64) -> Result<Option<i64>> {
        let days = self
            .get_preference("ai_max_email_age_days")?
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(365);
        if days <= 0 {
            return Ok(None);
        }
        let max_count = self
            .get_preference("ai_max_email_count")?
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(1000);
        if max_count > 0 {
            let count: i64 = self.reader().query_row(
                "SELECT COUNT(*) FROM emails WHERE account_id = ?1 AND is_deleted = 0",
                rusqlite::params![account_id],
                |row| row.get(0),
            )?;
            if count <= max_count {
                return Ok(None);
            }
        }
        Ok(Some(now_unix_seconds.saturating_sub(days.saturating_mul(86_400))))
    }

    /// Remove a stored preference. Idempotent — clearing an already-absent
    /// key is a no-op. Used by "reset to default" flows so subsequent reads
    /// fall back to the registry default rather than to a stale override.
    pub fn delete_preference(&self, key: &str) -> Result<()> {
        let conn = self.connection();
        conn.execute("DELETE FROM user_preferences WHERE key = ?1", rusqlite::params![key])?;
        Ok(())
    }

    /// Remove every preference whose key starts with `prefix`, returning how
    /// many rows were deleted. Used to clear a whole family of per-account
    /// watermarks at once (the set of keys is open-ended — one per custom
    /// folder — so enumerating them from the caller would go stale).
    ///
    /// `prefix` is matched literally: LIKE wildcards inside it are escaped so a
    /// key containing `%` or `_` can never widen the delete.
    pub fn delete_preferences_with_prefix(&self, prefix: &str) -> Result<usize> {
        let escaped = prefix.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let conn = self.connection();
        let deleted = conn.execute(
            "DELETE FROM user_preferences WHERE key LIKE ?1 ESCAPE '\\'",
            rusqlite::params![format!("{escaped}%")],
        )?;
        Ok(deleted)
    }

    /// Create an in-memory database for unit tests.
    ///
    /// Runs the **same** refinery migrations as production (`migrations/V*.sql`),
    /// so every table, virtual table (FTS5, vec0), trigger, and index from prod
    /// is present in the test DB by construction. This eliminates the drift
    /// class of bugs where a test passes but the same code path fails in
    /// production because a table the test DB lacks.
    ///
    /// When adding new schema, create a new versioned migration file in
    /// `src-tauri/migrations/` — the test DB will pick it up automatically.
    pub fn new_for_testing() -> Result<Self> {
        // Ensure sqlite-vec is registered so `vec_emails` / `vec_memory_facts`
        // (vec0 virtual tables) are available. Matches `Database::new`.
        unsafe {
            sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::os::raw::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> i32,
            >(sqlite_vec::sqlite3_vec_init as *const ())));
        }
        let conn = Connection::open_in_memory()?;
        let db = Self {
            db_path: PathBuf::new(),
            write_conn: Mutex::new(conn),
            read_pool: None,
            write_epoch: AtomicU64::new(0),
            autocomplete_cache: Mutex::new(emails::autocomplete::AutocompleteCache::default()),
        };
        // FK enforcement is per-connection and must be set before any DDL that
        // declares foreign-key constraints. WAL / mmap / cache pragmas from
        // `configure_connection` don't apply to `:memory:` and are skipped.
        db.connection().execute_batch("PRAGMA foreign_keys = ON;")?;
        db.run_migrations()?;
        Ok(db)
    }

    /// Idempotent helper to satisfy the `accounts(id)` FK in tests. The
    /// production schema enforces every email/sync/filter row to point at a
    /// real account; older tests used to skip this because the hand-written
    /// test schema omitted FKs. Calling this once per `account_id` referenced
    /// by a test keeps the in-memory DB consistent with prod.
    #[cfg(test)]
    pub(crate) fn seed_test_account(&self, id: &str) {
        self.seed_test_account_with_provider(id, "gmail");
    }

    /// Like [`Self::seed_test_account`] with an explicit `accounts.provider`
    /// (`"imap"` for feed-calendar fixtures).
    #[cfg(test)]
    pub(crate) fn seed_test_account_with_provider(&self, id: &str, provider: &str) {
        self.connection()
            .execute(
                "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
                 VALUES (?1, ?2, ?1, 'Test', 0)",
                rusqlite::params![id, provider],
            )
            .expect("seed test account");
    }

    /// Open an existing database read-only for benchmarks / diagnostics and
    /// the CLI's read commands. Runs no migrations.
    #[cfg(any(test, feature = "cli"))]
    pub fn open_readonly(db_path: PathBuf) -> Result<Self> {
        unsafe {
            sqlite3_auto_extension(Some(std::mem::transmute::<
                *const (),
                unsafe extern "C" fn(
                    *mut rusqlite::ffi::sqlite3,
                    *mut *mut std::os::raw::c_char,
                    *const rusqlite::ffi::sqlite3_api_routines,
                ) -> i32,
            >(sqlite_vec::sqlite3_vec_init as *const ())));
        }
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let write_conn = Connection::open_with_flags(&db_path, flags)?;
        let mut read_conns = Vec::with_capacity(READ_POOL_SIZE);
        for _ in 0..READ_POOL_SIZE {
            let rc = Connection::open_with_flags(&db_path, flags)?;
            rc.execute_batch("PRAGMA cache_size = -32000; PRAGMA mmap_size = 268435456;")?;
            read_conns.push(rc);
        }
        Ok(Self {
            db_path,
            write_conn: Mutex::new(write_conn),
            read_pool: Some(ReadPool::new(read_conns)),
            write_epoch: AtomicU64::new(0),
            autocomplete_cache: Mutex::new(emails::autocomplete::AutocompleteCache::default()),
        })
    }
}

#[cfg(test)]
mod ai_enabled_tests {
    use super::*;

    #[test]
    fn missing_pref_defaults_to_enabled() {
        // Upgrading users (no `ai_enabled` row yet) must keep the historical
        // behaviour — AI on. Verifies the `unwrap_or(true)` branch.
        let db = Database::new_for_testing().expect("create test db");
        assert!(db.is_ai_enabled().expect("read pref"));
    }

    #[test]
    fn explicit_true_is_enabled() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("ai_enabled", "true").expect("write pref");
        assert!(db.is_ai_enabled().expect("read pref"));
    }

    #[test]
    fn explicit_false_is_disabled() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("ai_enabled", "false").expect("write pref");
        assert!(!db.is_ai_enabled().expect("read pref"));
    }

    #[test]
    fn case_insensitive_true() {
        // Frontend writes lowercase but tolerate other casings to avoid a
        // silent disable if someone hand-edits the DB.
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("ai_enabled", "TRUE").expect("write pref");
        assert!(db.is_ai_enabled().expect("read pref"));
    }
}

#[cfg(test)]
mod exclude_junk_sql_tests {
    use super::*;

    fn visible_ids(db: &Database, hide_graymail: bool) -> Vec<String> {
        let conn = db.reader();
        let sql = format!(
            "SELECT e.id FROM emails e WHERE 1 = 1 {} ORDER BY e.id",
            exclude_junk_sql("e", hide_graymail)
        );
        let mut stmt = conn.prepare(&sql).expect("prepare");
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).expect("query");
        rows.collect::<rusqlite::Result<Vec<_>>>().expect("rows")
    }

    fn insert_email(db: &Database, id: &str) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
             VALUES ('acc1', 'gmail', 'me@example.com', 'Test', 0)",
            [],
        )
        .expect("insert account");
        conn.execute(
            "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1, 'acc1', ?1, 's', 'x', 'x@example.com', 'example.com', '[]', '[]', '', 1, 0, 'primary', 0)",
            rusqlite::params![id],
        )
        .expect("insert email");
    }

    // Regression: the user marking a message as junk (override on an
    // unscored or clean-scored row) must hide it, the same as the badge
    // logic in `StoredJunkVerdict::is_flagged`.
    #[test]
    fn user_marked_junk_is_excluded() {
        let db = Database::new_for_testing().expect("create test db");
        insert_email(&db, "e-marked");
        insert_email(&db, "e-clean");
        db.set_junk_override("e-marked", "acc1", Some("junk"), 10)
            .expect("override");

        assert_eq!(visible_ids(&db, false), vec!["e-clean"]);
    }
}

#[cfg(test)]
mod ai_processing_cutoff_tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    fn seed_emails(db: &Database, account_id: &str, count: usize) {
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at) VALUES (?1, 'imap', ?1, 'Test', 0)",
            rusqlite::params![account_id],
        )
        .unwrap();
        for i in 0..count {
            conn.execute(
                "INSERT INTO emails
                     (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                      recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
                 VALUES (?1, ?2, ?1, 's', 'x', 'x@ex.com', 'ex.com', '[]', '[]', 'snip', 0, 0, 'primary', 0)",
                rusqlite::params![format!("{account_id}-{i}"), account_id],
            )
            .unwrap();
        }
    }

    #[test]
    fn a_small_account_has_no_age_cutoff() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference("ai_max_email_count", "3").unwrap();
        seed_emails(&db, "small", 3);

        assert_eq!(db.ai_processing_min_timestamp("small", NOW).unwrap(), None);
    }

    #[test]
    fn a_large_account_keeps_the_day_cutoff() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference("ai_max_email_count", "3").unwrap();
        db.set_preference("ai_max_email_age_days", "30").unwrap();
        seed_emails(&db, "large", 4);

        assert_eq!(
            db.ai_processing_min_timestamp("large", NOW).unwrap(),
            Some(NOW - 30 * DAY)
        );
    }

    #[test]
    fn the_email_count_is_per_account() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference("ai_max_email_count", "3").unwrap();
        seed_emails(&db, "small", 2);
        seed_emails(&db, "large", 5);

        assert_eq!(db.ai_processing_min_timestamp("small", NOW).unwrap(), None);
        assert_eq!(
            db.ai_processing_min_timestamp("large", NOW).unwrap(),
            Some(NOW - 365 * DAY)
        );
    }

    #[test]
    fn defaults_are_1000_emails_and_365_days() {
        let db = Database::new_for_testing().unwrap();
        seed_emails(&db, "at-limit", 1000);
        seed_emails(&db, "over-limit", 1001);

        assert_eq!(db.ai_processing_min_timestamp("at-limit", NOW).unwrap(), None);
        assert_eq!(
            db.ai_processing_min_timestamp("over-limit", NOW).unwrap(),
            Some(NOW - 365 * DAY)
        );
    }

    #[test]
    fn zero_email_limit_always_applies_the_day_cutoff() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference("ai_max_email_count", "0").unwrap();
        seed_emails(&db, "tiny", 1);

        assert_eq!(
            db.ai_processing_min_timestamp("tiny", NOW).unwrap(),
            Some(NOW - 365 * DAY)
        );
    }

    #[test]
    fn zero_days_means_no_cutoff_at_all() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference("ai_max_email_count", "3").unwrap();
        db.set_preference("ai_max_email_age_days", "0").unwrap();
        seed_emails(&db, "large", 4);

        assert_eq!(db.ai_processing_min_timestamp("large", NOW).unwrap(), None);
    }

    #[test]
    fn deleted_emails_do_not_count() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference("ai_max_email_count", "3").unwrap();
        seed_emails(&db, "acct", 5);
        db.connection()
            .execute("UPDATE emails SET is_deleted = 1 WHERE id IN ('acct-3', 'acct-4')", [])
            .unwrap();

        assert_eq!(db.ai_processing_min_timestamp("acct", NOW).unwrap(), None);
    }
}

#[cfg(test)]
mod backup_tests {
    //! Regression coverage for the backup retention bug: `backup()` used to
    //! prune *only* after a successful copy, so any failing backup (e.g. a full
    //! disk) left a partial `emailops-*.db` file that was never cleaned up. In
    //! production this accumulated ~1900 partial files. The contract now is:
    //! copy into a non-`emailops-` temp file, rename on success, delete the
    //! partial on failure, and bound the directory on every call.
    use super::*;
    use std::fs;

    fn touch(path: &std::path::Path) {
        fs::write(path, b"x").expect("write fixture backup");
    }

    fn backup_count(dir: &std::path::Path) -> usize {
        fs::read_dir(dir)
            .expect("read backup dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("emailops-"))
            .count()
    }

    fn seed_stale_backups(dir: &std::path::Path, n: usize) {
        for i in 0..n {
            touch(&dir.join(format!("emailops-2020010{i:01}_00000{i:01}.db")));
        }
    }

    #[test]
    fn successful_backup_prunes_to_keep_and_leaves_no_temp() {
        let data_dir = tempfile::tempdir().expect("data dir");
        let db = Database::new(data_dir.path().to_path_buf()).expect("open db");
        let backup_dir = tempfile::tempdir().expect("backup dir");
        seed_stale_backups(backup_dir.path(), 6);

        let out = db.backup(backup_dir.path(), 3).expect("backup should succeed");

        assert!(out.exists(), "the new backup file must exist");
        assert_eq!(backup_count(backup_dir.path()), 3, "directory must be pruned to `keep`");
        assert!(
            !backup_dir.path().join(".emailops-backup.tmp").exists(),
            "no temp file should be left behind after a successful backup"
        );
    }

    #[test]
    fn backup_finishes_while_another_connection_keeps_committing() {
        let data_dir = tempfile::tempdir().expect("data dir");
        let db = std::sync::Arc::new(Database::new(data_dir.path().to_path_buf()).expect("open db"));
        let backup_dir = tempfile::tempdir().expect("backup dir");
        let writer_conn = Connection::open(db.db_path()).expect("writer connection");
        writer_conn
            .execute_batch("CREATE TABLE backup_fixture (id INTEGER PRIMARY KEY, payload BLOB)")
            .expect("create fixture table");
        // About 1,000 pages, so that a copy paced for a small database takes
        // far longer than this test waits.
        for _ in 0..1_000 {
            writer_conn
                .execute("INSERT INTO backup_fixture (payload) VALUES (zeroblob(4096))", [])
                .expect("seed fixture");
        }

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer_stop = stop.clone();
        let writer = std::thread::spawn(move || {
            while !writer_stop.load(std::sync::atomic::Ordering::Relaxed) {
                writer_conn
                    .execute("UPDATE backup_fixture SET payload = zeroblob(4096) WHERE id = 1", [])
                    .expect("commit during backup");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });

        let (done, finished) = std::sync::mpsc::channel();
        let backup_db = db.clone();
        let backup_path = backup_dir.path().to_path_buf();
        std::thread::spawn(move || done.send(backup_db.backup(&backup_path, 3)));

        let outcome = finished.recv_timeout(std::time::Duration::from_secs(10));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().expect("writer thread");

        let copy = outcome
            .expect("backup must finish while the app is writing")
            .expect("backup should succeed");
        let rows: i64 = Connection::open(copy)
            .expect("open copy")
            .query_row("SELECT COUNT(*) FROM backup_fixture", [], |row| row.get(0))
            .expect("copy holds the fixture");
        assert_eq!(rows, 1_000);
    }

    #[test]
    fn failed_backup_is_surfaced_and_leaves_no_partial() {
        let data_dir = tempfile::tempdir().expect("data dir");
        let db = Database::new(data_dir.path().to_path_buf()).expect("open db");
        let backup_dir = tempfile::tempdir().expect("backup dir");
        // Force the copy to fail without making the directory read-only (which
        // would also break pruning). Occupying the temp path with a *directory*
        // makes the destination connection fail to open, while the backup dir
        // itself stays writable — modelling a copy that fails mid-flight.
        fs::create_dir(backup_dir.path().join(".emailops-backup.tmp")).expect("occupy temp path");
        seed_stale_backups(backup_dir.path(), 6);

        let result = db.backup(backup_dir.path(), 3);

        assert!(
            result.is_err(),
            "a failed copy must be surfaced as an error, not a bogus backup"
        );
        // Even though the copy failed, the directory must stay bounded so a
        // string of failures cannot accumulate unbounded partial files.
        assert!(
            backup_count(backup_dir.path()) <= 3,
            "failed backups must still bound the directory to `keep`"
        );
    }
}

#[cfg(test)]
mod feature_flag_tests {
    //! Per-feature gates the chat tool registry consults to decide which tools
    //! to advertise. Defaults match `src/stores/featureToggleStore.ts` (memory /
    //! task / lenses default `false` — opt-in experimental features) and
    //! `src/components/Settings/AiDraftsSettings.tsx` (drafts default `true`).
    //! Frontend and backend must agree on defaults so a fresh install behaves
    //! the same whether the chat or the Settings UI reads the pref first.
    use super::*;

    #[test]
    fn is_memory_enabled_defaults_false_when_unset() {
        let db = Database::new_for_testing().expect("create test db");
        assert!(!db.is_memory_enabled().expect("read pref"));
    }

    #[test]
    fn is_memory_enabled_true_when_pref_true() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("memory_enabled", "true").expect("write pref");
        assert!(db.is_memory_enabled().expect("read pref"));
    }

    #[test]
    fn is_memory_enabled_false_when_pref_false() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("memory_enabled", "false").expect("write pref");
        assert!(!db.is_memory_enabled().expect("read pref"));
    }

    #[test]
    fn is_memory_enabled_case_insensitive() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("memory_enabled", "TRUE").expect("write pref");
        assert!(db.is_memory_enabled().expect("read pref"));
    }

    #[test]
    fn is_tasks_enabled_defaults_false_when_unset() {
        let db = Database::new_for_testing().expect("create test db");
        assert!(!db.is_tasks_enabled().expect("read pref"));
    }

    #[test]
    fn is_tasks_enabled_reads_singular_task_enabled_key() {
        // The pref key is `task_enabled` (singular) — that's what the frontend
        // `useTasksEnabledStore` writes. A previous version of this plan
        // proposed `tasks_enabled`; assert the singular key wins so the helper
        // and the Settings UI stay in lockstep.
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("task_enabled", "true").expect("write pref");
        assert!(db.is_tasks_enabled().expect("read pref"));
        // The plural key should be ignored.
        db.set_preference("tasks_enabled", "false").expect("write pref");
        assert!(db.is_tasks_enabled().expect("read pref"));
    }

    #[test]
    fn is_tasks_enabled_false_when_pref_false() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("task_enabled", "false").expect("write pref");
        assert!(!db.is_tasks_enabled().expect("read pref"));
    }

    #[test]
    fn is_lenses_enabled_defaults_true_when_unset() {
        // Lenses left the experimental stage: on unless the user turned them off.
        let db = Database::new_for_testing().expect("create test db");
        assert!(db.is_lenses_enabled().expect("read pref"));
    }

    #[test]
    fn is_lenses_enabled_true_when_pref_true() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("lenses_enabled", "true").expect("write pref");
        assert!(db.is_lenses_enabled().expect("read pref"));
    }

    #[test]
    fn is_lenses_enabled_false_when_pref_false() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("lenses_enabled", "false").expect("write pref");
        assert!(!db.is_lenses_enabled().expect("read pref"));
    }

    #[test]
    fn is_ai_drafts_enabled_defaults_true_when_unset() {
        // Drafts is the odd one out — default on for fresh installs to match
        // the existing UI behaviour (`AiDraftsSettings.tsx` initialises
        // `enabled = true` before the pref load resolves).
        let db = Database::new_for_testing().expect("create test db");
        assert!(db.is_ai_drafts_enabled().expect("read pref"));
    }

    #[test]
    fn is_ai_drafts_enabled_false_when_pref_false() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("ai_drafts_enabled", "false").expect("write pref");
        assert!(!db.is_ai_drafts_enabled().expect("read pref"));
    }

    #[test]
    fn is_ai_drafts_enabled_true_when_pref_true() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("ai_drafts_enabled", "true").expect("write pref");
        assert!(db.is_ai_drafts_enabled().expect("read pref"));
    }
}

#[cfg(test)]
mod schema_parity_tests {
    //! Guards against test-vs-prod schema drift. `Database::new_for_testing()`
    //! runs the same refinery migrations as production, so any table / virtual
    //! table / trigger / index the production code relies on must show up in
    //! the in-memory DB too. The set asserted here is a load-bearing subset —
    //! the ones whose absence has historically caused tests to silently pass
    //! while production was broken (`emails_fts`, `vec_emails`, FK targets).
    use super::*;

    fn names_of_kind(db: &Database, kind: &str) -> Vec<String> {
        let conn = db.connection();
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = ?1")
            .expect("prepare sqlite_master query");
        let rows: Vec<String> = stmt
            .query_map([kind], |row| row.get::<_, String>(0))
            .expect("query sqlite_master")
            .map(|r| r.expect("read name"))
            .collect();
        rows
    }

    /// Two branches that each add "the next" migration collide on a merge.
    /// Refinery runs both on a fresh DB, but on a DB that already applied one
    /// of them it silently skips the other, so the collision only shows up on
    /// existing installs.
    #[test]
    fn migration_versions_are_unique() {
        let runner = embedded::migrations::runner();
        let mut seen = std::collections::HashMap::new();
        for m in runner.get_migrations() {
            if let Some(other) = seen.insert(m.version(), m.name().to_string()) {
                panic!(
                    "migration version V{:03} is used by both `{other}` and `{}`",
                    m.version(),
                    m.name()
                );
            }
        }
    }

    /// V040: accounts that predate the colour column get one palette slot
    /// each, in sidebar order (sort_order, then newest first).
    #[test]
    fn existing_accounts_are_backfilled_with_distinct_colours_in_sidebar_order() {
        // Registers sqlite-vec for the raw connection below (vec0 tables).
        Database::new_for_testing().expect("create test db");
        let mut conn = Connection::open_in_memory().expect("open");
        embedded::migrations::runner()
            .set_target(refinery::Target::Version(39))
            .run(&mut conn)
            .expect("migrate to V039");
        conn.execute_batch(
            "INSERT INTO accounts (id, provider, email, name, created_at, sort_order) VALUES
             ('second', 'gmail', 'b@x.example', '', 10, 1),
             ('first', 'gmail', 'a@x.example', '', 20, 0),
             ('third', 'gmail', 'c@x.example', '', 5, 1);",
        )
        .expect("seed accounts");
        embedded::migrations::runner()
            .run(&mut conn)
            .expect("migrate to latest");
        let mut stmt = conn
            .prepare("SELECT id, color FROM accounts ORDER BY sort_order, created_at DESC")
            .expect("prepare");
        let colours: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query")
            .map(|r| r.expect("row"))
            .collect();
        assert_eq!(
            colours,
            vec![
                ("first".to_string(), "blue".to_string()),
                ("second".to_string(), "emerald".to_string()),
                ("third".to_string(), "amber".to_string()),
            ]
        );
    }

    /// Every child column that references `emails(id)` needs its own index:
    /// SQLite looks the child rows up by that column on each parent delete, so
    /// without one an account deletion full-scans the child table once per
    /// deleted email while holding the write lock.
    #[test]
    fn email_foreign_key_child_columns_are_indexed() {
        let db = Database::new_for_testing().expect("create test db");
        let conn = db.connection();
        for (table, column, index) in [
            ("drafts", "email_id", "idx_drafts_email"),
            ("chat_message_sources", "email_id", "idx_chat_sources_email"),
            ("memory_facts", "source_email_id", "idx_memory_facts_source_email"),
            ("lens_rows", "email_id", "idx_lens_rows_email"),
            ("lens_exclusions", "email_id", "idx_lens_exclusions_email"),
        ] {
            let mut stmt = conn
                .prepare(&format!("EXPLAIN QUERY PLAN SELECT 1 FROM {table} WHERE {column} = ?1"))
                .expect("prepare explain");
            let plan: Vec<String> = stmt
                .query_map(["e-1"], |row| row.get::<_, String>(3))
                .expect("explain")
                .map(|r| r.expect("plan row"))
                .collect();
            assert!(
                plan.iter().any(|step| step.contains("SEARCH") && step.contains(index)),
                "`{table}.{column}` lookup must search `{index}`, got plan: {plan:?}"
            );
        }
    }

    /// V028: a draft row written without the marker (a provider pull, a test
    /// fixture) must read as clean, so only a local edit can make it dirty.
    #[test]
    fn a_draft_row_without_a_dirty_marker_is_clean() {
        let db = Database::new_for_testing().expect("create test db");
        let conn = db.connection();
        let (not_null, default): (bool, Option<String>) = conn
            .query_row(
                "SELECT \"notnull\", dflt_value FROM pragma_table_info('drafts') WHERE name = 'dirty'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("`drafts.dirty` column");
        assert!(not_null, "`drafts.dirty` must be NOT NULL");
        assert_eq!(default.as_deref(), Some("0"));
    }

    /// V029: the pending read-state pushes of an account are read on every
    /// sync; the partial index keeps that a seek over the (normally empty)
    /// set of pending rows instead of a scan of the account's mail.
    #[test]
    fn pending_read_pushes_are_looked_up_through_their_partial_index() {
        let db = Database::new_for_testing().expect("create test db");
        let conn = db.connection();
        let mut stmt = conn
            .prepare(
                "EXPLAIN QUERY PLAN SELECT id, is_read, read_push_pending_since FROM emails
                 WHERE account_id = ?1 AND read_push_pending_since IS NOT NULL
                 ORDER BY read_push_pending_since, id",
            )
            .expect("prepare explain");
        let plan: Vec<String> = stmt
            .query_map(["acc-1"], |row| row.get::<_, String>(3))
            .expect("explain")
            .map(|r| r.expect("plan row"))
            .collect();
        assert!(
            plan.iter()
                .any(|step| step.contains("SEARCH") && step.contains("idx_emails_read_push_pending")),
            "pending read pushes must search `idx_emails_read_push_pending`, got plan: {plan:?}"
        );
    }

    #[test]
    fn test_db_has_critical_tables() {
        let db = Database::new_for_testing().expect("create test db");
        let tables = names_of_kind(&db, "table");
        for required in [
            "accounts",
            "emails",
            "email_bodies",
            "email_extraction_status",
            "email_tags",
            "drafts",
            "sync_state",
            "user_preferences",
            "memory_facts",
            "thread_states",
            "interaction_events",
            "pending_tasks",
            "embedding_chunks",
            "smart_filter_suggestions",
            "calendar_events",
            "calendar_sync_state",
            "calendars",
            "help_doc_chunks",
            "attachment_rule_suggestions",
            "folder_uid_validity",
            "thread_snoozes",
            "account_signatures",
            "blocked_senders",
            "sender_unsubscribes",
        ] {
            assert!(
                tables.iter().any(|t| t == required),
                "test DB missing required table `{required}`. Tables present: {tables:?}"
            );
        }
    }

    #[test]
    fn test_db_has_critical_virtual_tables() {
        // FTS5 + vec0 virtual tables must exist; without them search / vector
        // queries silently return zero rows and tests pass for the wrong reason.
        let db = Database::new_for_testing().expect("create test db");
        let tables = names_of_kind(&db, "table");
        for required in [
            "emails_fts",
            "memory_facts_fts",
            "vec_emails",
            "vec_memory_facts",
            "help_docs_fts",
            "vec_help_docs",
        ] {
            assert!(
                tables.iter().any(|t| t == required),
                "test DB missing required virtual table `{required}`. Tables present: {tables:?}"
            );
        }
    }

    #[test]
    fn test_db_has_critical_triggers() {
        let db = Database::new_for_testing().expect("create test db");
        let triggers = names_of_kind(&db, "trigger");
        for required in ["emails_fts_delete", "memory_facts_fts_delete"] {
            assert!(
                triggers.iter().any(|t| t == required),
                "test DB missing trigger `{required}`. Triggers present: {triggers:?}"
            );
        }
    }

    #[test]
    fn deleting_preferences_by_prefix_only_touches_that_family() {
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("extra_mailbox_backfill:acc-1:sent", "1").unwrap();
        db.set_preference("extra_mailbox_backfill:acc-1:folder:Team", "1")
            .unwrap();
        db.set_preference("extra_mailbox_backfill:acc-2:sent", "1").unwrap();
        db.set_preference("extra_mailbox_sync:acc-1:sent", "42").unwrap();

        let deleted = db
            .delete_preferences_with_prefix("extra_mailbox_backfill:acc-1:")
            .expect("delete by prefix");

        assert_eq!(deleted, 2, "both of acc-1's backfill markers");
        assert_eq!(
            db.get_preference("extra_mailbox_backfill:acc-2:sent").unwrap(),
            Some("1".into())
        );
        assert_eq!(
            db.get_preference("extra_mailbox_sync:acc-1:sent").unwrap(),
            Some("42".into())
        );
    }

    #[test]
    fn prefix_delete_treats_like_wildcards_as_literal_characters() {
        // A `_` in an unescaped LIKE pattern matches any character, which would
        // let one account's reset wipe another's keys.
        let db = Database::new_for_testing().expect("create test db");
        db.set_preference("watermark_a:x", "keep").unwrap();
        db.set_preference("watermarkXa:x", "keep").unwrap();

        let deleted = db.delete_preferences_with_prefix("watermark_a:").expect("delete");

        assert_eq!(deleted, 1);
        assert_eq!(db.get_preference("watermarkXa:x").unwrap(), Some("keep".into()));
    }

    #[test]
    fn test_db_enforces_foreign_keys() {
        // The hand-written test schema used to silently drop FK constraints,
        // hiding bugs where prod refused to insert rows that the test happily
        // accepted. Assert here so we never regress.
        let db = Database::new_for_testing().expect("create test db");
        let on: i64 = db
            .connection()
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .expect("read pragma");
        assert_eq!(on, 1, "PRAGMA foreign_keys must be ON in test DB");
    }

    #[test]
    fn ensure_virtual_tables_recreates_dropped_vec_tables() {
        // Regression test for the demo-DB embed pipeline: the demo bootstrap
        // (scripts/generate_demo_db.py) copies prod schema but skips vec0
        // virtual tables AND copies refinery_schema_history, so refinery
        // treats V001 as applied and never re-creates `vec_emails` /
        // `vec_memory_facts`. `Database::new` must therefore re-assert them
        // idempotently on every startup.
        let db = Database::new_for_testing().expect("create test db");
        db.connection()
            .execute_batch("DROP TABLE vec_emails; DROP TABLE vec_memory_facts; DROP TABLE vec_help_docs;")
            .expect("drop vec tables");
        let before = names_of_kind(&db, "table");
        assert!(!before.iter().any(|t| t == "vec_emails"));
        assert!(!before.iter().any(|t| t == "vec_memory_facts"));
        assert!(!before.iter().any(|t| t == "vec_help_docs"));

        db.ensure_virtual_tables().expect("ensure virtual tables");

        let after = names_of_kind(&db, "table");
        assert!(after.iter().any(|t| t == "vec_emails"));
        assert!(after.iter().any(|t| t == "vec_memory_facts"));
        // The guides index (V023) is a vec0 table too: a demo DB that lacks
        // it fails every help lookup with "no such table: vec_help_docs".
        assert!(after.iter().any(|t| t == "vec_help_docs"));
    }

    /// V047: a v0.7.0 database (V046) indexed mail and memory facts without
    /// an explicit FTS rowid, so after deletes and re-inserts its FTS rowids
    /// no longer match the parent rows. The migration re-aligns them before
    /// the rowid-keyed delete triggers take over; otherwise deleting one email
    /// would leave its text searchable or remove another email's index row.
    #[test]
    fn v047_realigns_fts_rowids_of_a_database_upgraded_from_v046() {
        // Registers sqlite-vec for the raw connection below (vec0 tables).
        Database::new_for_testing().expect("create test db");
        let mut conn = Connection::open_in_memory().expect("open");
        embedded::migrations::runner()
            .set_target(refinery::Target::Version(46))
            .run(&mut conn)
            .expect("migrate to V046");
        conn.execute_batch(
            "INSERT INTO accounts (id, provider, email, name, created_at) VALUES ('acc', 'imap', 'a@x.example', '', 0);
             INSERT INTO emails (id, account_id, thread_id, subject, sender, sender_email, recipients_json, snippet, timestamp, created_at) VALUES
               ('e1', 'acc', 't1', 's1', 'S', 's@x.example', '[]', '', 1, 1),
               ('e2', 'acc', 't2', 's2', 'S', 's@x.example', '[]', '', 2, 2),
               ('e3', 'acc', 't3', 's3', 'S', 's@x.example', '[]', '', 3, 3);
             -- The v0.7.0 writers: no rowid, in an order that differs from the parents',
             -- plus the row of an email that is gone.
             INSERT INTO emails_fts (email_id, subject, sender, body) VALUES
               ('e3', 's3', 'S', 'gamma_token'),
               ('gone', 'old', 'S', 'orphan_token'),
               ('e1', 's1', 'S', 'alpha_token'),
               ('e2', 's2', 'S', 'beta_token');
             INSERT INTO memory_facts (id, account_id, subject_kind, subject_key, fact, created_at, updated_at) VALUES
               ('f1', 'acc', 'contact', 'k1', 'fact one', 1, 1),
               ('f2', 'acc', 'contact', 'k2', 'fact two', 2, 2);
             INSERT INTO memory_facts_fts (fact_id, fact, subject_key) VALUES
               ('f2', 'delta_token', 'k2'),
               ('f1', 'epsilon_token', 'k1');",
        )
        .expect("seed a v0.7.0-shaped database");
        let misaligned = |conn: &Connection| -> i64 {
            conn.query_row(
                "SELECT (SELECT COUNT(*) FROM emails_fts f LEFT JOIN emails e ON e.rowid = f.rowid AND e.id = f.email_id WHERE e.rowid IS NULL)
                      + (SELECT COUNT(*) FROM memory_facts_fts f LEFT JOIN memory_facts m ON m.rowid = f.rowid AND m.id = f.fact_id WHERE m.rowid IS NULL)",
                [],
                |r| r.get(0),
            )
            .expect("count misaligned rows")
        };
        assert!(misaligned(&conn) > 0, "the fixture must start misaligned");

        embedded::migrations::runner()
            .run(&mut conn)
            .expect("migrate to latest");

        assert_eq!(misaligned(&conn), 0, "every FTS row must sit on its parent's rowid");
        let fts_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM emails_fts", [], |r| r.get(0))
            .expect("count fts");
        assert_eq!(fts_rows, 3, "the orphan row of a deleted email is dropped");

        conn.execute("DELETE FROM emails WHERE id = 'e1'", [])
            .expect("delete e1");
        conn.execute("DELETE FROM memory_facts WHERE id = 'f2'", [])
            .expect("delete f2");
        let hits = |conn: &Connection, sql: &str, term: &str| -> i64 {
            conn.query_row(sql, [term], |r| r.get(0)).expect("match")
        };
        let mail = "SELECT COUNT(*) FROM emails_fts WHERE emails_fts MATCH ?1";
        let facts = "SELECT COUNT(*) FROM memory_facts_fts WHERE memory_facts_fts MATCH ?1";
        assert_eq!(hits(&conn, mail, "alpha_token"), 0, "a deleted email leaves the index");
        assert_eq!(hits(&conn, mail, "beta_token"), 1, "the other emails stay searchable");
        assert_eq!(hits(&conn, mail, "gamma_token"), 1, "the other emails stay searchable");
        assert_eq!(hits(&conn, facts, "delta_token"), 0, "a deleted fact leaves the index");
        assert_eq!(
            hits(&conn, facts, "epsilon_token"),
            1,
            "the other fact stays searchable"
        );
    }

    #[test]
    fn fts_delete_triggers_use_synced_rowid_and_clean_up_rows() {
        let db = Database::new_for_testing().expect("create test db");
        db.seed_test_account("acc1");

        // Verify trigger SQL keys on rowid instead of UNINDEXED email_id / fact_id.
        let emails_trig: String = db
            .reader()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'emails_fts_delete'",
                [],
                |r| r.get(0),
            )
            .expect("emails_fts_delete trigger");
        assert!(
            emails_trig.contains("rowid = old.rowid"),
            "emails_fts_delete must delete by rowid, got: {emails_trig}"
        );

        let facts_trig: String = db
            .reader()
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'memory_facts_fts_delete'",
                [],
                |r| r.get(0),
            )
            .expect("memory_facts_fts_delete trigger");
        assert!(
            facts_trig.contains("rowid = old.rowid"),
            "memory_facts_fts_delete must delete by rowid, got: {facts_trig}"
        );

        // Insert via batch ingest and confirm rowids match and DELETE clears FTS.
        let email = crate::models::Email {
            id: "e-fts-1".into(),
            account_id: "acc1".into(),
            thread_id: "t-1".into(),
            message_id: Some("<m-fts-1@example.test>".into()),
            subject: "Quarterly invoice".into(),
            sender: "Alice".into(),
            sender_email: "alice@example.test".into(),
            recipients: vec!["me@example.test".into()],
            cc: vec![],
            body: "<p>unique_fts_token_123</p>".into(),
            snippet: "unique_fts_token_123".into(),
            timestamp: 1_700_000_000,
            is_read: false,
            triage_status: Some("inbox".into()),
            category: "primary".into(),
            mailbox: "inbox".into(),
            is_sent: false,
            references: None,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        };
        db.insert_emails_batch(&[email]).expect("insert email");

        let (email_rid, fts_rid): (i64, i64) = db
            .reader()
            .query_row(
                "SELECT e.rowid, f.rowid FROM emails e JOIN emails_fts f ON f.email_id = e.id WHERE e.id = 'e-fts-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("aligned rowids");
        assert_eq!(email_rid, fts_rid);

        db.connection()
            .execute("DELETE FROM emails WHERE id = 'e-fts-1'", [])
            .expect("delete email");
        let remaining: i64 = db
            .reader()
            .query_row(
                "SELECT COUNT(*) FROM emails_fts WHERE emails_fts MATCH 'unique_fts_token_123'",
                [],
                |r| r.get(0),
            )
            .expect("count fts");
        assert_eq!(
            remaining, 0,
            "deleting email must remove its emails_fts row via rowid trigger"
        );
    }

    #[test]
    fn read_pool_wakes_on_any_returned_connection_without_head_of_line_blocking() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = std::sync::Arc::new(Database::new(dir.path().to_path_buf()).expect("disk db"));

        // Exhaust all READ_POOL_SIZE reader slots.
        let r0 = db.reader();
        let r1 = db.reader();
        let r2 = db.reader();
        let r3 = db.reader();

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let db_bg = db.clone();
        let handle = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let guard = db_bg.reader();
            let ok: i64 = guard.query_row("SELECT 1", [], |r| r.get(0)).expect("select 1");
            done_tx.send(ok).unwrap();
        });

        started_rx.recv().unwrap();
        // Give the background thread a brief moment to block on the pool condvar.
        std::thread::sleep(std::time::Duration::from_millis(25));
        // Release r3 while keeping r0 held: a pool that fell back to blocking on
        // read_conns[0] would remain stuck forever here.
        drop(r3);

        let val = done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("waiting reader must wake immediately when r3 is returned even while r0 stays held");
        assert_eq!(val, 1);

        drop((r0, r1, r2));
        handle.join().unwrap();
    }

    #[test]
    fn escape_like_prevents_wildcard_matching_in_sqlite_query() {
        assert_eq!(escape_like(r"100%_a\b"), r"100\%\_a\\b");

        let db = Database::new_for_testing().expect("test db");
        let conn = db.reader();
        let pat = format!("%{}%", escape_like("100%_ok"));
        let matches_literal: bool = conn
            .query_row("SELECT 'prefix 100%_ok suffix' LIKE ?1 ESCAPE '\\'", [&pat], |r| {
                r.get(0)
            })
            .unwrap();
        let matches_wildcard: bool = conn
            .query_row("SELECT 'prefix 1000Xok suffix' LIKE ?1 ESCAPE '\\'", [&pat], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(matches_literal);
        assert!(!matches_wildcard);
    }

    #[test]
    fn delete_attachment_rule_enforces_account_ownership() {
        let db = Database::new_for_testing().expect("test db");
        db.seed_test_account_with_provider("acc-a", "gmail");
        db.seed_test_account_with_provider("acc-b", "gmail");

        let rule = crate::models::AttachmentRule {
            id: "rule-1".into(),
            account_id: "acc-a".into(),
            name: "Invoices".into(),
            sender_email_pattern: Some("billing@example.com".into()),
            subject_pattern: None,
            filename_pattern: None,
            tags: vec![],
            enabled: true,
            created_at: 1,
            updated_at: 1,
            keep_latest_per_thread: false,
        };
        db.insert_attachment_rule(&rule).unwrap();
        let wrong_paths = db.delete_attachment_rule_with_attachments("rule-1", "acc-b").unwrap();
        assert!(wrong_paths.is_empty());
        assert!(db.get_attachment_rule("rule-1").unwrap().is_some());
    }

    #[test]
    fn thread_sizes_scopes_counts_by_account() {
        let db = Database::new_for_testing().expect("test db");
        db.seed_test_account_with_provider("acc-a", "gmail");
        db.seed_test_account_with_provider("acc-b", "gmail");

        let make_email = |id: &str, acc: &str| crate::models::Email {
            id: id.into(),
            account_id: acc.into(),
            thread_id: "shared-thread".into(),
            message_id: Some(format!("<{id}@example.test>")),
            subject: "100% literal".into(),
            sender: "Alice".into(),
            sender_email: "alice@example.test".into(),
            recipients: vec!["me@example.test".into()],
            cc: vec![],
            body: "<p>hi</p>".into(),
            snippet: "hi".into(),
            timestamp: 1_700_000_000,
            is_read: false,
            triage_status: Some("inbox".into()),
            category: "primary".into(),
            mailbox: "inbox".into(),
            is_sent: false,
            references: None,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        };
        db.insert_emails_batch(&[make_email("e-a1", "acc-a"), make_email("e-b1", "acc-b")])
            .unwrap();
        let sizes = db.thread_sizes(&[("acc-a", "shared-thread")]).unwrap();
        assert_eq!(sizes.get(&("acc-a".into(), "shared-thread".into())), Some(&1));
    }
}

#[cfg(test)]
mod schema_version_tests {
    use super::*;

    /// Highest `V<N>__*.sql` in `src-tauri/migrations/`, read from disk: an
    /// oracle independent of refinery's embedding.
    fn highest_migration_file() -> i64 {
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations"))
            .expect("read migrations dir")
            .filter_map(|e| {
                let name = e.expect("dir entry").file_name().into_string().expect("utf-8 name");
                name.strip_prefix('V')?.split("__").next()?.parse::<i64>().ok()
            })
            .max()
            .expect("at least one migration")
    }

    #[test]
    fn latest_migration_version_is_the_highest_migration_file() {
        assert_eq!(latest_migration_version(), highest_migration_file());
    }

    #[test]
    fn a_fully_migrated_db_reports_the_latest_migration_as_applied() {
        let db = Database::new_for_testing().expect("test db");

        assert_eq!(
            db.applied_schema_version().expect("read"),
            Some(latest_migration_version())
        );
    }

    #[test]
    fn an_empty_migration_history_reports_no_applied_version() {
        let db = Database::new_for_testing().expect("test db");
        db.connection()
            .execute("DELETE FROM refinery_schema_history", [])
            .expect("clear history");

        assert_eq!(db.applied_schema_version().expect("read"), None);
    }
}
