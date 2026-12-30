-- Count consecutive classifications without a usable intent across sync runs.
ALTER TABLE emails ADD COLUMN intent_misses INTEGER NOT NULL DEFAULT 0;
