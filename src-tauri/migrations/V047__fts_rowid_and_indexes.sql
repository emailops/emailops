-- Align FTS5 rowids with parent table rowids so AFTER DELETE triggers run in
-- O(log N) instead of O(N) full scans per deleted row (O(N^2) on bulk deletes),
-- and add missing indexes for message_id and case-insensitive category lookups.

DROP TRIGGER IF EXISTS emails_fts_delete;
DROP TRIGGER IF EXISTS memory_facts_fts_delete;

-- Re-align existing emails_fts rows to emails.rowid in a single O(N log N) pass
-- when any row's rowid diverges (no-op on fresh or already-aligned databases).
CREATE TEMP TABLE _v047_emails_fts (
    rid INTEGER PRIMARY KEY,
    email_id TEXT NOT NULL,
    subject TEXT,
    sender TEXT,
    body TEXT
);

INSERT OR REPLACE INTO _v047_emails_fts (rid, email_id, subject, sender, body)
SELECT e.rowid, f.email_id, f.subject, f.sender, f.body
FROM emails_fts f
JOIN emails e ON e.id = f.email_id
WHERE EXISTS (
    SELECT 1 FROM emails_fts f2
    LEFT JOIN emails e2 ON e2.rowid = f2.rowid AND e2.id = f2.email_id
    WHERE e2.rowid IS NULL
    LIMIT 1
);

DELETE FROM emails_fts
WHERE EXISTS (
    SELECT 1 FROM emails_fts f2
    LEFT JOIN emails e2 ON e2.rowid = f2.rowid AND e2.id = f2.email_id
    WHERE e2.rowid IS NULL
    LIMIT 1
);

INSERT INTO emails_fts(rowid, email_id, subject, sender, body)
SELECT rid, email_id, subject, sender, body FROM _v047_emails_fts;

DROP TABLE _v047_emails_fts;

-- Same O(N log N) re-alignment for memory_facts_fts.
CREATE TEMP TABLE _v047_memory_facts_fts (
    rid INTEGER PRIMARY KEY,
    fact_id TEXT NOT NULL,
    fact TEXT,
    subject_key TEXT
);

INSERT OR REPLACE INTO _v047_memory_facts_fts (rid, fact_id, fact, subject_key)
SELECT m.rowid, f.fact_id, f.fact, f.subject_key
FROM memory_facts_fts f
JOIN memory_facts m ON m.id = f.fact_id
WHERE EXISTS (
    SELECT 1 FROM memory_facts_fts f2
    LEFT JOIN memory_facts m2 ON m2.rowid = f2.rowid AND m2.id = f2.fact_id
    WHERE m2.rowid IS NULL
    LIMIT 1
);

DELETE FROM memory_facts_fts
WHERE EXISTS (
    SELECT 1 FROM memory_facts_fts f2
    LEFT JOIN memory_facts m2 ON m2.rowid = f2.rowid AND m2.id = f2.fact_id
    WHERE m2.rowid IS NULL
    LIMIT 1
);

INSERT INTO memory_facts_fts(rowid, fact_id, fact, subject_key)
SELECT rid, fact_id, fact, subject_key FROM _v047_memory_facts_fts;

DROP TABLE _v047_memory_facts_fts;

-- O(log N) FTS5 delete triggers keyed on rowid instead of UNINDEXED id columns.
CREATE TRIGGER IF NOT EXISTS emails_fts_delete AFTER DELETE ON emails BEGIN
    DELETE FROM emails_fts WHERE rowid = old.rowid;
END;

CREATE TRIGGER IF NOT EXISTS memory_facts_fts_delete AFTER DELETE ON memory_facts BEGIN
    DELETE FROM memory_facts_fts WHERE rowid = old.rowid;
END;

-- Partial index for Message-ID lookups performed under the write lock during
-- draft linking and cross-folder move deduplication.
CREATE INDEX IF NOT EXISTS idx_emails_account_message_id
    ON emails(account_id, message_id)
    WHERE message_id IS NOT NULL;

-- Case-insensitive category index for Lens scope evaluation.
CREATE INDEX IF NOT EXISTS idx_emails_account_category_nocase
    ON emails(account_id, category COLLATE NOCASE);
