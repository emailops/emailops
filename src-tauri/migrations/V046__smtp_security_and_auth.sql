-- How an IMAP account's SMTP connection is secured, and whether it logs in
-- (issue #351: an ISP relay on port 25 offers neither TLS nor AUTH). These
-- columns mirror the keychain credentials, like the rest of the row.
-- 'auto' is the rule every account followed before: 465 is SMTPS, any other
-- port must upgrade with STARTTLS. Existing accounts keep it, and keep logging in.
ALTER TABLE imap_account_settings ADD COLUMN smtp_security TEXT NOT NULL DEFAULT 'auto'
    CHECK (smtp_security IN ('auto', 'tls', 'starttls', 'unencrypted'));
ALTER TABLE imap_account_settings ADD COLUMN smtp_auth INTEGER NOT NULL DEFAULT 1
    CHECK (smtp_auth IN (0, 1));
