"""Tests for the demo-data generator's id scheme.

    cd scripts && python3 -m unittest test_generate_demo_db

Run automatically by `make verify` (static layer). The point of these is one
regression: every id used to come from `uuid.uuid4()`, which reads `os.urandom`
and ignores the module's seed, so each `make demo-db` re-keyed the whole
mailbox. Six chat eval cases pinned to thread ids and four to email ids all
stopped matching, and they did it quietly — the cases still "ran" and reported
a generic answer failure.
"""
import ast
import fnmatch
import json
import pathlib
import sqlite3
import unittest

import generate_demo_db as gen


class DemoIdIsAFunctionOfItsKey(unittest.TestCase):
    def test_same_key_always_gives_the_same_id(self):
        first = gen.demo_id("demo_", "acct", "a@b.com", "Subject", length=16)
        second = gen.demo_id("demo_", "acct", "a@b.com", "Subject", length=16)
        self.assertEqual(first, second)

    def test_a_different_key_gives_a_different_id(self):
        a = gen.demo_id("demo_", "acct", "a@b.com", "Subject")
        b = gen.demo_id("demo_", "acct", "a@b.com", "Other subject")
        self.assertNotEqual(a, b)

    def test_key_parts_cannot_run_together(self):
        # Without a separator ("ab", "c") and ("a", "bc") would hash the same,
        # so two different rows could collide into one id.
        self.assertNotEqual(gen.demo_id("x_", "ab", "c"), gen.demo_id("x_", "a", "bc"))

    def test_the_prefix_is_kept_and_the_length_is_exact(self):
        got = gen.demo_id("thread_", "k", length=12)
        self.assertTrue(got.startswith("thread_"))
        self.assertEqual(len(got), len("thread_") + 12)

    def test_an_id_does_not_depend_on_draw_order(self):
        # A seeded counter would fix regeneration but not this: inserting a row
        # would shift every id after it. Content addressing means an id depends
        # on nothing but its own key.
        gen.RNG.random()
        after_unrelated_draws = gen.demo_id("demo_", "acct", "a@b.com", "Subject", length=16)
        self.assertEqual(
            after_unrelated_draws,
            gen.demo_id("demo_", "acct", "a@b.com", "Subject", length=16),
        )


class NoUnseededRandomnessLeaksBackIn(unittest.TestCase):
    def test_the_generator_never_calls_uuid4(self):
        # Parsed, not grepped: scans both the entrypoint and every module under
        # `scripts/demo_data/` so unseeded randomness can never sneak back in.
        root = pathlib.Path(gen.__file__).resolve().parent
        files = [pathlib.Path(gen.__file__).resolve(), *sorted((root / "demo_data").glob("*.py"))]
        calls = []
        for path in files:
            tree = ast.parse(path.read_text(encoding="utf-8"))
            for node in ast.walk(tree):
                if (
                    isinstance(node, ast.Call)
                    and isinstance(node.func, ast.Attribute)
                    and node.func.attr == "uuid4"
                ):
                    calls.append(f"{path.name}:{node.lineno}")
        self.assertEqual(
            calls,
            [],
            "uuid.uuid4() ignores the module seed — use demo_id() so eval cases "
            "can pin an id and have it survive the next `make demo-db`",
        )


class MemoryFactsAreSearchable(unittest.TestCase):
    """The app keeps `memory_facts_fts` in step from Rust (the migration has a
    delete trigger only), so rows written straight into `memory_facts` are
    invisible to the chat's `<memory>` header. The demo facts sat there
    unindexed and `mem_borgbase_customer_number` failed on every run."""

    def _db(self):
        import sqlite3

        conn = sqlite3.connect(":memory:")
        conn.execute(
            """CREATE TABLE memory_facts (
                 id TEXT PRIMARY KEY, account_id TEXT, subject_kind TEXT, subject_key TEXT,
                 fact TEXT, source TEXT, source_email_id TEXT, confidence REAL, score REAL,
                 status TEXT, last_used_at INTEGER, created_at INTEGER, updated_at INTEGER,
                 domain TEXT, vigency TEXT, company TEXT)"""
        )
        conn.execute(
            "CREATE VIRTUAL TABLE memory_facts_fts USING fts5("
            "fact_id UNINDEXED, fact, subject_key, tokenize='porter unicode61')"
        )
        return conn

    def _indexed(self, conn, term):
        return [
            row[0]
            for row in conn.execute(
                "SELECT f.fact FROM memory_facts f JOIN memory_facts_fts fts ON fts.fact_id = f.id "
                "WHERE memory_facts_fts MATCH ?",
                (f'"{term}"',),
            )
        ]

    def test_every_seeded_fact_is_indexed(self):
        conn = self._db()
        gen.insert_memory_facts(conn, gen.LOCALE_EN)
        facts = conn.execute("SELECT COUNT(*) FROM memory_facts").fetchone()[0]
        indexed = conn.execute("SELECT COUNT(*) FROM memory_facts_fts").fetchone()[0]
        self.assertGreater(facts, 0)
        self.assertEqual(indexed, facts)
        self.assertTrue(any("BB-48213" in f for f in self._indexed(conn, "BorgBase")))

    def test_facts_appended_to_an_existing_db_are_indexed(self):
        conn = self._db()
        gen.append_memory_facts(conn, gen.LOCALE_EN)
        facts = conn.execute("SELECT COUNT(*) FROM memory_facts").fetchone()[0]
        indexed = conn.execute("SELECT COUNT(*) FROM memory_facts_fts").fetchone()[0]
        self.assertGreater(facts, 0)
        self.assertEqual(indexed, facts)


class EveryDemoMessageHasASize(unittest.TestCase):
    """The full-width list's Size column and sort need sizes; real sync stores
    the provider's, the demo makes one up from what the message holds."""

    def _db(self):
        conn = sqlite3.connect(":memory:")
        conn.execute("CREATE TABLE emails (id TEXT PRIMARY KEY, size_bytes INTEGER)")
        conn.execute("CREATE TABLE email_bodies (email_id TEXT PRIMARY KEY, body TEXT)")
        conn.execute("CREATE TABLE email_attachment_meta (email_id TEXT, file_size INTEGER)")
        for email_id, body in (("plain", "x" * 1000), ("attached", "x" * 1000)):
            conn.execute("INSERT INTO emails (id) VALUES (?)", (email_id,))
            conn.execute("INSERT INTO email_bodies VALUES (?, ?)", (email_id, body))
        conn.execute("INSERT INTO email_attachment_meta VALUES ('attached', 300000)")
        return conn

    def test_a_message_is_its_body_and_headers_and_its_attachments_encoded(self):
        conn = self._db()
        gen.fill_message_sizes(conn)
        sizes = dict(conn.execute("SELECT id, size_bytes FROM emails"))
        self.assertEqual(sizes["plain"], 1000 + gen.DEMO_HEADER_BYTES)
        self.assertEqual(sizes["attached"], 1000 + gen.DEMO_HEADER_BYTES + 400000)


class ThreadMessagesAreAddressedToTheOtherSide(unittest.TestCase):
    """A message the owner sends goes to the counterparty. It used to list the
    owner as its own recipient, so research read "From: YOU, To: YOU" and
    could not tell a quote the user sent from one the user received."""

    def test_the_owners_messages_go_to_the_counterparty(self):
        captured = []
        original_insert, original_tags = gen.insert_email, gen.insert_tags
        gen.insert_email = lambda conn, **kw: captured.append(kw) or f"id{len(captured)}"
        gen.insert_tags = lambda *a, **kw: None
        try:
            thread = gen.Thread("Ana", "ana@client.example", "Quote", "primary",
                                [("me", "Here is my quote."), ("them", "Thanks!")])
            gen._insert_thread(None, gen.LOCALE_EN.work, thread)
        finally:
            gen.insert_email, gen.insert_tags = original_insert, original_tags
        self.assertEqual(captured[0]["recipient_email"], "ana@client.example")
        self.assertIsNone(captured[1].get("recipient_email"), "their message goes to the owner")


if __name__ == "__main__":
    unittest.main()


class PriorityIsTaggedLikeTheClassifierDoes(unittest.TestCase):
    """The chat's priority eval cases (src-tauri/evals/chat/cases/
    priority_filter.yaml) need one known urgent incident and every other email
    at another level."""

    def test_the_production_incident_is_urgent(self):
        for subject in ("Production bug: orders stuck in 'processing'",
                        "Re: Production bug: orders stuck in 'processing'",
                        "[Faro] New error: NullReferenceException in OrderService"):
            self.assertEqual(gen.infer_priority(subject, "request", "operations"), "urgent", subject)

    def test_notifications_and_marketing_are_low(self):
        self.assertEqual(gen.infer_priority("Deploy succeeded", "notification", "operations"), "low")
        self.assertEqual(gen.infer_priority("This Week in Rust", "feedback", "marketing"), "low")

    def test_everything_else_is_normal(self):
        self.assertEqual(gen.infer_priority("API latency on the /search endpoint", "question", "project"), "normal")


class InvoiceReadStateDoesNotDependOnDrawOrder(unittest.TestCase):
    # Chat evals ask for the oldest unread email and for unread BorgBase mail.
    # Read state used to be a random draw, so three demo threads added elsewhere
    # in the generator shifted it and those evals failed on a correct answer.

    def test_the_unread_invoices_stay_unread_whatever_the_draw(self):
        for subject in gen.UNREAD_INVOICES_EN:
            self.assertFalse(gen.invoice_is_read(subject, "en", roll=0.0), subject)

    def test_every_other_english_invoice_is_read_whatever_the_draw(self):
        self.assertTrue(gen.invoice_is_read("Fly.io invoice — March 2026", "en", roll=0.99))

    def test_the_evals_unread_invoices_are_listed(self):
        self.assertEqual(
            gen.UNREAD_INVOICES_EN,
            {
                "BorgBase invoice for January 2026",
                "Your Hetzner Cloud invoice for February 2026",
                "BorgBase invoice for April 2026",
            },
        )


class VerificationFixturesAreSeeded(unittest.TestCase):
    """Rows the verification sweep and the chat evals drive: a trashed email and
    a junk-marked one that retrieval must leave out, an email with a remote
    image, a stored attachment of a type that can run code, and a draft with a
    table. They must survive a rebuild with the same ids and be addable to an
    existing demo DB without duplicating anything."""

    def _db(self):
        import sqlite3

        conn = sqlite3.connect(":memory:")
        conn.executescript(
            """
            CREATE TABLE emails (id TEXT PRIMARY KEY, account_id TEXT, thread_id TEXT, message_id TEXT,
                subject TEXT, sender TEXT, sender_email TEXT, sender_domain TEXT, recipients_json TEXT,
                cc_json TEXT, snippet TEXT, timestamp INTEGER, is_read INTEGER, is_deleted INTEGER,
                triage_status TEXT, category TEXT, mailbox TEXT, raw_json TEXT, created_at INTEGER,
                is_starred INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE email_bodies (email_id TEXT PRIMARY KEY, body TEXT);
            CREATE VIRTUAL TABLE emails_fts USING fts5(email_id UNINDEXED, subject, sender, body);
            CREATE TABLE email_tags (email_id TEXT, tag_type TEXT, tag_value TEXT, confidence REAL,
                created_at INTEGER, PRIMARY KEY (email_id, tag_type));
            CREATE TABLE email_headers (email_id TEXT PRIMARY KEY, account_id TEXT NOT NULL,
                from_raw TEXT, list_id TEXT, list_unsubscribe TEXT, list_unsubscribe_post TEXT,
                precedence TEXT, received_count INTEGER NOT NULL DEFAULT 0, captured_at INTEGER NOT NULL);
            CREATE TABLE email_junk (email_id TEXT PRIMARY KEY, account_id TEXT, spam_score REAL,
                phish_score REAL, gray_score REAL, band TEXT, primary_kind TEXT, reasons_json TEXT,
                method TEXT, model_version INTEGER, scored_at INTEGER, user_override TEXT, overridden_at INTEGER);
            CREATE TABLE email_attachment_meta (id TEXT PRIMARY KEY, email_id TEXT, account_id TEXT,
                provider_attachment_id TEXT, filename TEXT, mime_type TEXT, file_size INTEGER,
                file_path TEXT, inline_data TEXT);
            CREATE TABLE drafts (id TEXT PRIMARY KEY, email_id TEXT, account_id TEXT, to_addresses_json TEXT,
                subject TEXT, body TEXT, ai_generated INTEGER, status TEXT, created_at INTEGER,
                updated_at INTEGER, provider_draft_id TEXT, cc_addresses_json TEXT, body_html TEXT,
                provider_message_id TEXT, dirty INTEGER);
            CREATE TABLE lenses (id TEXT PRIMARY KEY, name TEXT, account_id TEXT, scope_json TEXT, schema_json TEXT,
                prompt_text TEXT, created_at INTEGER, updated_at INTEGER);
            CREATE TABLE lens_rows (lens_id TEXT, email_id TEXT, account_id TEXT, extracted_json TEXT,
                prompt_version INTEGER, email_timestamp INTEGER, extracted_at INTEGER,
                PRIMARY KEY (lens_id, email_id));
            """
        )
        return conn

    def _seeded(self):
        import tempfile

        conn = self._db()
        demo_dir = pathlib.Path(tempfile.mkdtemp())
        gen.insert_verification_fixtures(conn, gen.LOCALE_EN, demo_dir)
        return conn, demo_dir

    def _one(self, conn, sql, *params):
        return conn.execute(sql, params).fetchone()

    def test_the_quote_lens_keeps_a_row_of_the_trashed_quote_and_of_its_correction(self):
        conn, _ = self._seeded()

        rows = conn.execute(
            "SELECT e.is_deleted, r.extracted_json FROM lens_rows r JOIN emails e ON e.id = r.email_id "
            "ORDER BY e.is_deleted"
        ).fetchall()

        self.assertEqual([deleted for deleted, _ in rows], [0, 1])
        self.assertIn("4200", rows[0][1])
        self.assertIn("3100", rows[1][1])

    def test_the_trashed_quote_is_deleted_but_still_indexed(self):
        conn, _ = self._seeded()
        deleted = conn.execute("SELECT id, subject FROM emails WHERE is_deleted = 1").fetchall()
        self.assertEqual([subject for _, subject in deleted], ["Larkspur Freight renewal quote"])
        # Still in the keyword index, as after a delete in the app: retrieval has
        # to filter it out, the index does not do it for free.
        self.assertIsNotNone(self._one(conn, "SELECT 1 FROM emails_fts WHERE email_id = ?", deleted[0][0]))
        self.assertIn("3100 EUR", self._one(conn, "SELECT body FROM emails_fts WHERE email_id = ?", deleted[0][0])[0])
        live = self._one(conn, "SELECT b.body FROM emails e JOIN email_bodies b ON b.email_id = e.id "
                               "WHERE e.is_deleted = 0 AND e.subject = 'Corrected Larkspur Freight renewal quote'")
        self.assertIn("4200 EUR", live[0])

    def test_the_lookalike_billing_notice_is_marked_as_junk_by_the_user(self):
        conn, _ = self._seeded()
        row = self._one(conn, "SELECT j.band, j.primary_kind, j.user_override, e.mailbox, e.is_deleted "
                              "FROM email_junk j JOIN emails e ON e.id = j.email_id")
        # Scored below the junk band: only the user's own mark hides it, which is
        # the branch of the exclusion rule a scored-junk row would not exercise.
        self.assertEqual(row, ("uncertain", "phishing", "junk", "inbox", 0))
        chip = self._one(conn, "SELECT t.tag_value FROM email_tags t JOIN email_junk j ON j.email_id = t.email_id "
                               "WHERE t.tag_type = 'junk'")
        self.assertEqual(chip, ("phishing",))

    def test_one_email_carries_a_remote_image(self):
        conn, _ = self._seeded()
        bodies = [b for (b,) in conn.execute("SELECT body FROM email_bodies") if '<img src="https://' in b]
        self.assertEqual(len(bodies), 1)

    def test_the_attachments_that_can_run_code_are_stored_the_way_sync_stores_them(self):
        # A web page, kept inline as IMAP sync keeps small parts (the app previews
        # it itself, in a sandbox), and a shortcut stored on disk, which only the
        # OS can open: the one that asks for confirmation.
        import base64

        conn, demo_dir = self._seeded()
        rows = conn.execute(
            "SELECT filename, mime_type, provider_attachment_id, file_path, inline_data "
            "FROM email_attachment_meta WHERE mime_type NOT LIKE 'image/%' AND mime_type != 'application/pdf' "
            "AND filename NOT LIKE '%.docx' ORDER BY filename").fetchall()
        shortcut, page = rows
        self.assertEqual(shortcut[:3], ("larkspur-client-portal.webloc", "application/octet-stream", ""))
        self.assertFalse(pathlib.PurePosixPath(shortcut[3]).is_absolute(), "stored paths are relative to the data dir")
        self.assertIn("https://example.com/", (demo_dir / shortcut[3]).read_text(encoding="utf-8"))
        self.assertEqual(page[:4], ("larkspur-renewal-terms.html", "text/html", "INLINE::larkspur-renewal-terms.html", None))
        self.assertIn("renewal terms", base64.b64decode(page[4]).decode("utf-8"))

    def test_a_long_contract_pdf_is_stored_on_disk_with_its_key_clause_near_the_end(self):
        # The chat must read it in parts: a cut-to-fit read keeps only its start.
        conn, demo_dir = self._seeded()
        (path,) = conn.execute(
            "SELECT file_path FROM email_attachment_meta WHERE filename = ?",
            ("larkspur-master-services-agreement.pdf",)).fetchone()
        pdf = (demo_dir / path).read_bytes()
        self.assertTrue(pdf.startswith(b"%PDF-1.4"))
        self.assertGreaterEqual(pdf.count(b"/Type /Page "), 8)
        fee = pdf.index(b"early termination fee of EUR 1,750")
        self.assertGreater(fee, len(pdf) * 3 // 4)

    def test_a_word_minutes_document_is_stored_on_disk_with_its_facts_only_inside_it(self):
        # The chat reads it like the PDFs: the due date sits in a table cell and
        # the budget in a paragraph, and neither is in the email body.
        import xml.etree.ElementTree as ET
        import zipfile

        conn, demo_dir = self._seeded()
        email_id, mime, path = conn.execute(
            "SELECT email_id, mime_type, file_path FROM email_attachment_meta WHERE filename = ?",
            ("larkspur-kickoff-minutes.docx",)).fetchone()
        self.assertEqual(mime, "application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        with zipfile.ZipFile(demo_dir / path) as docx:
            names = set(docx.namelist())
            self.assertTrue({"[Content_Types].xml", "_rels/.rels", "word/document.xml"} <= names)
            root = ET.fromstring(docx.read("word/document.xml"))
        w = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
        cells = ["".join(t.text or "" for t in tc.iter(f"{w}t")) for tc in root.iter(f"{w}tc")]
        self.assertIn("17 March 2026", cells)
        text = "".join(t.text or "" for t in root.iter(f"{w}t"))
        self.assertIn("EUR 8,400", text)
        (body,) = conn.execute("SELECT body FROM email_bodies WHERE email_id = ?", (email_id,)).fetchone()
        self.assertNotIn("8,400", body)
        self.assertNotIn("17 March", body)

    def test_one_image_attachment_opens_in_the_lightbox(self):
        # The sweep opens it to prove no conversation shortcut acts behind the
        # image viewer. Kept inline, like a small IMAP part, and a real PNG.
        import base64

        conn, _ = self._seeded()
        rows = conn.execute(
            "SELECT filename, provider_attachment_id, inline_data FROM email_attachment_meta "
            "WHERE mime_type = 'image/png'").fetchall()
        self.assertEqual(len(rows), 1)
        filename, provider_id, data = rows[0]
        self.assertEqual(provider_id, f"INLINE::{filename}")
        self.assertTrue(base64.b64decode(data).startswith(b"\x89PNG\r\n\x1a\n"))

    def test_one_draft_holds_a_table(self):
        conn, _ = self._seeded()
        subject, html, status, dirty = self._one(conn, "SELECT subject, body_html, status, dirty FROM drafts")
        self.assertEqual((subject, status, dirty), ("Milestone dates (table)", "draft", 0))
        self.assertEqual(html.count("<tr>"), 3)

    def test_the_newsletter_offers_one_click_unsubscribe_to_a_reserved_host(self):
        # The Unsubscribe dialog and its oracle need RFC 8058 headers; the URL
        # is on `.example` (RFC 2606), so even a stray POST can reach no one.
        conn, _ = self._seeded()
        rows = conn.execute(
            "SELECT e.subject, h.list_unsubscribe, h.list_unsubscribe_post FROM email_headers h "
            "JOIN emails e ON e.id = h.email_id WHERE h.list_unsubscribe IS NOT NULL").fetchall()
        self.assertEqual(len(rows), 1)
        subject, header, post = rows[0]
        self.assertEqual(subject, gen.FIXTURE_REMOTE_IMAGE_SUBJECT)
        self.assertIn("<https://harborlight-weekly.example/", header)
        self.assertIn("<mailto:", header)
        self.assertEqual(post, "List-Unsubscribe=One-Click")

    def test_one_thread_is_starred(self):
        conn, _ = self._seeded()
        starred = [s for (s,) in conn.execute("SELECT subject FROM emails WHERE is_starred = 1")]
        self.assertEqual(starred, [gen.FIXTURE_STARRED_SUBJECT])

    def test_one_email_is_archived(self):
        conn, _ = self._seeded()
        archived = conn.execute("SELECT subject, is_read FROM emails WHERE mailbox = 'archive'").fetchall()
        self.assertEqual(archived, [(gen.FIXTURE_ARCHIVED_SUBJECT, 1)])

    def test_seeding_twice_changes_nothing(self):
        conn, demo_dir = self._seeded()
        counts = lambda: [conn.execute(f"SELECT COUNT(*) FROM {t}").fetchone()[0]
                          for t in ("emails", "emails_fts", "email_junk", "email_attachment_meta", "drafts",
                                    "email_headers")]
        ids = lambda: sorted(r[0] for r in conn.execute("SELECT id FROM emails"))
        before, before_ids = counts(), ids()
        gen.insert_verification_fixtures(conn, gen.LOCALE_EN, demo_dir)
        self.assertEqual((counts(), ids()), (before, before_ids))


class TheDemoChatShowsItsReasoning(unittest.TestCase):
    """The docs say every chat answer has a Show reasoning panel, and the docs
    check proves it by opening a saved conversation. The demo mailbox had none:
    the check only passed while a chat saved by hand survived in a local demo
    DB, and failed after the next `make demo-db`. One answered question is now
    seeded, with a real trace (`demo_fixtures/chat_reasoning_en.json`)."""

    MARISOL = "marisol@farologistics.com"

    def _db(self, with_thread=True):
        import sqlite3

        conn = sqlite3.connect(":memory:")
        conn.executescript(
            """
            CREATE TABLE emails (id TEXT PRIMARY KEY, account_id TEXT, thread_id TEXT, subject TEXT,
                sender TEXT, sender_email TEXT, timestamp INTEGER);
            CREATE TABLE chat_conversations (id TEXT PRIMARY KEY, account_id TEXT NOT NULL, title TEXT NOT NULL,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
            CREATE TABLE chat_messages (id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL, role TEXT NOT NULL,
                content TEXT NOT NULL, model TEXT, token_count INTEGER, latency_ms INTEGER, trace TEXT,
                created_at INTEGER NOT NULL, referenced_email_ids TEXT, referenced_draft_ids TEXT,
                prompt_content TEXT);
            CREATE TABLE chat_message_sources (message_id TEXT NOT NULL, citation_number INTEGER NOT NULL,
                email_id TEXT NOT NULL, relevance_score REAL, subject TEXT NOT NULL DEFAULT '',
                sender TEXT NOT NULL DEFAULT '', sender_email TEXT NOT NULL DEFAULT '',
                email_timestamp INTEGER NOT NULL DEFAULT 0, body_excerpt TEXT,
                PRIMARY KEY (message_id, citation_number));
            """
        )
        if with_thread:
            work = gen.LOCALE_EN.work.id
            subject = "Re: Production bug: orders stuck in 'processing'"
            conn.executemany(
                "INSERT INTO emails VALUES (?, ?, 'thread_bug', ?, ?, ?, ?)",
                [("e_first", work, subject[4:], "Marisol Vega", self.MARISOL, 100),
                 ("e_reply", work, subject, "Ulises", gen.LOCALE_EN.work.email, 200),
                 ("e_last", work, subject, "Marisol Vega", self.MARISOL, 300)])
        return conn

    def _assistant(self, conn):
        return conn.execute("SELECT id, content, trace FROM chat_messages WHERE role = 'assistant'").fetchone()

    def test_one_conversation_on_the_work_account_asks_a_question(self):
        conn = self._db()
        self.assertEqual(gen.insert_demo_chat(conn, gen.LOCALE_EN), 1)
        rows = conn.execute("SELECT account_id, title FROM chat_conversations").fetchall()
        self.assertEqual(len(rows), 1)
        account, title = rows[0]
        self.assertEqual(account, gen.LOCALE_EN.work.id)
        # The docs case picks the saved conversation by its title ending in "?".
        self.assertTrue(title.endswith("?"), title)
        roles = [r for (r,) in conn.execute("SELECT role FROM chat_messages ORDER BY created_at")]
        self.assertEqual(roles, ["user", "assistant"])

    def test_the_answer_carries_the_trace_with_the_cited_email(self):
        import json

        conn = self._db()
        gen.insert_demo_chat(conn, gen.LOCALE_EN)
        _, content, trace = self._assistant(conn)
        self.assertNotIn("{EMAIL_ID}", trace)
        self.assertNotIn("{THREAD_ID}", trace)
        self.assertIn("id=e_last thread_id=thread_bug", trace)
        self.assertTrue(json.loads(trace)["steps"], "the reasoning panel walks the trace's steps")
        self.assertIn("(email://e_last)", content)

    def test_the_answer_cites_marisols_last_message(self):
        conn = self._db()
        gen.insert_demo_chat(conn, gen.LOCALE_EN)
        message_id, _, _ = self._assistant(conn)
        source = conn.execute(
            "SELECT message_id, citation_number, email_id, sender_email, email_timestamp "
            "FROM chat_message_sources").fetchall()
        self.assertEqual(source, [(message_id, 1, "e_last", self.MARISOL, 300)])

    def test_seeding_twice_changes_nothing(self):
        conn = self._db()
        gen.insert_demo_chat(conn, gen.LOCALE_EN)
        rows = lambda: [conn.execute(f"SELECT * FROM {t} ORDER BY 1").fetchall()
                        for t in ("chat_conversations", "chat_messages", "chat_message_sources")]
        before = rows()
        self.assertEqual(gen.insert_demo_chat(conn, gen.LOCALE_EN), 0)
        self.assertEqual(rows(), before)

    def test_a_mailbox_without_the_thread_gets_no_chat(self):
        # The Spanish demo has no such thread; a chat citing nothing would
        # render a broken source link.
        conn = self._db(with_thread=False)
        self.assertEqual(gen.insert_demo_chat(conn, gen.LOCALE_EN), 0)
        self.assertEqual(conn.execute("SELECT COUNT(*) FROM chat_messages").fetchone()[0], 0)


class TheSchemaComesFromThisCheckoutsMigrations(unittest.TestCase):
    """The demo DB used to copy its schema from the developer's production DB,
    which lags behind any branch that adds a migration: the app then failed to
    find the branch's new tables in the demo DB. The schema now comes from the
    app's own migrations (the `init_db` example), and the production DB is read
    only when `--prod-db` asks for it."""

    def _fake_init_db(self, version):
        calls = []

        def run(cmd, **kwargs):
            calls.append(cmd)
            data_dir = pathlib.Path(cmd[-1])
            data_dir.mkdir(parents=True, exist_ok=True)
            conn = sqlite3.connect(str(data_dir / "emailops.db"))
            conn.executescript(
                "CREATE TABLE refinery_schema_history (version INTEGER PRIMARY KEY, name TEXT,"
                " applied_on TEXT, checksum TEXT);"
                "CREATE TABLE blocked_senders (address TEXT PRIMARY KEY);"
            )
            conn.execute("INSERT INTO refinery_schema_history VALUES (?, 'x', '', '')", (version,))
            conn.commit()
            conn.close()

            class Done:
                returncode = 0
                stdout = f"{version}\n"

            return Done()

        return run, calls

    def _demo_db(self):
        import tempfile

        return pathlib.Path(tempfile.mkdtemp()) / "out" / "emailops.db"

    def test_the_production_db_is_not_read_unless_asked(self):
        self.assertIsNone(gen.build_parser().parse_args([]).prod_db)

    def test_the_latest_version_is_the_highest_migration_file(self):
        import tempfile

        d = pathlib.Path(tempfile.mkdtemp())
        for name in ("V001__init.sql", "V012__later.sql", "V009__mid.sql", "README.md"):
            (d / name).write_text("", encoding="utf-8")
        self.assertEqual(gen.latest_migration_version(d), 12)

    def test_the_repo_migrations_are_found(self):
        self.assertGreaterEqual(gen.latest_migration_version(), 34)

    def test_the_migrated_db_is_copied_into_place(self):
        latest = gen.latest_migration_version()
        run, calls = self._fake_init_db(latest)
        demo_db = self._demo_db()
        self.assertEqual(gen.migrate_schema(demo_db, run=run), latest)
        self.assertIn("init_db", calls[0])
        conn = sqlite3.connect(str(demo_db))
        tables = {r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        self.assertIn("blocked_senders", tables)
        self.assertEqual(conn.execute("SELECT MAX(version) FROM refinery_schema_history").fetchone()[0], latest)

    def test_an_existing_demo_db_is_replaced(self):
        demo_db = self._demo_db()
        demo_db.parent.mkdir(parents=True)
        old = sqlite3.connect(str(demo_db))
        old.execute("CREATE TABLE stale (x)")
        old.commit()
        old.close()
        run, _ = self._fake_init_db(gen.latest_migration_version())
        gen.migrate_schema(demo_db, run=run)
        conn = sqlite3.connect(str(demo_db))
        tables = {r[0] for r in conn.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        self.assertNotIn("stale", tables)

    def test_a_db_behind_the_migrations_is_refused(self):
        run, _ = self._fake_init_db(gen.latest_migration_version() - 1)
        with self.assertRaises(SystemExit):
            gen.migrate_schema(self._demo_db(), run=run)


class SentInvoicesShareTheWorkInvoiceTag(unittest.TestCase):
    """The personal account sends invoices to clients and a rule there saves
    them under the tag the work account's vendor invoices already carry, so
    "All accounts" in the Attachments view lists both under one chip. Fixed
    dates and no random draws: seeded last, they move nothing else."""

    def _db(self):
        conn = sqlite3.connect(":memory:")
        conn.executescript(
            """
            CREATE TABLE emails (id TEXT PRIMARY KEY, account_id TEXT, thread_id TEXT, message_id TEXT,
                subject TEXT, sender TEXT, sender_email TEXT, sender_domain TEXT, recipients_json TEXT,
                cc_json TEXT, snippet TEXT, timestamp INTEGER, is_read INTEGER, is_deleted INTEGER,
                triage_status TEXT, category TEXT, mailbox TEXT, raw_json TEXT, created_at INTEGER);
            CREATE TABLE email_bodies (email_id TEXT PRIMARY KEY, body TEXT);
            CREATE VIRTUAL TABLE emails_fts USING fts5(email_id UNINDEXED, subject, sender, body);
            CREATE TABLE email_tags (email_id TEXT, tag_type TEXT, tag_value TEXT, confidence REAL,
                created_at INTEGER, PRIMARY KEY (email_id, tag_type));
            CREATE TABLE email_attachment_meta (id TEXT PRIMARY KEY, email_id TEXT, account_id TEXT,
                provider_attachment_id TEXT, filename TEXT, mime_type TEXT, file_size INTEGER,
                file_path TEXT, inline_data TEXT);
            CREATE TABLE attachment_rules (id TEXT PRIMARY KEY, account_id TEXT, name TEXT,
                sender_email_pattern TEXT, subject_pattern TEXT, filename_pattern TEXT, tags_json TEXT,
                enabled INTEGER, created_at INTEGER, updated_at INTEGER);
            CREATE TABLE attachments (id TEXT PRIMARY KEY, account_id TEXT, email_id TEXT, rule_id TEXT,
                gmail_attachment_id TEXT, filename TEXT, mime_type TEXT, file_size INTEGER, file_path TEXT,
                tags_json TEXT, sender_email TEXT, subject TEXT, email_timestamp INTEGER, created_at INTEGER);
            """
        )
        return conn

    def _seeded(self, locale):
        import tempfile

        conn = self._db()
        demo_dir = pathlib.Path(tempfile.mkdtemp())
        gen.insert_sent_invoices(conn, locale, demo_dir)
        return conn, demo_dir

    def _work_invoice_tag(self, locale):
        return locale.attachment_rules[0][4][0]

    def test_the_personal_account_saves_sent_invoices_under_the_work_invoice_tag(self):
        for locale in (gen.LOCALE_EN, gen.LOCALE_ES):
            with self.subTest(locale=locale.code):
                conn, _ = self._seeded(locale)
                tag = self._work_invoice_tag(locale)
                rows = conn.execute(
                    "SELECT a.account_id, a.tags_json, e.mailbox, e.sender_email FROM attachments a "
                    "JOIN emails e ON e.id = a.email_id"
                ).fetchall()
                self.assertEqual(len(rows), 4)
                for account_id, tags_json, mailbox, sender in rows:
                    self.assertEqual(account_id, locale.personal.id)
                    self.assertIn(tag, json.loads(tags_json))
                    self.assertEqual(mailbox, "sent")
                    self.assertEqual(sender, locale.personal.email)

    def test_the_rule_matches_what_it_saved(self):
        for locale in (gen.LOCALE_EN, gen.LOCALE_ES):
            with self.subTest(locale=locale.code):
                conn, _ = self._seeded(locale)
                (account_id, sender_pattern, filename_pattern, tags_json) = conn.execute(
                    "SELECT account_id, sender_email_pattern, filename_pattern, tags_json FROM attachment_rules"
                ).fetchone()
                self.assertEqual(account_id, locale.personal.id)
                self.assertEqual(sender_pattern, locale.personal.email)
                self.assertEqual(json.loads(tags_json), [self._work_invoice_tag(locale)])
                for (filename,) in conn.execute("SELECT filename FROM attachments"):
                    self.assertTrue(fnmatch.fnmatch(filename.lower(), filename_pattern), filename)

    def test_every_saved_invoice_is_a_pdf_on_disk(self):
        conn, demo_dir = self._seeded(gen.LOCALE_EN)
        for (rel_path,) in conn.execute("SELECT file_path FROM attachments"):
            self.assertTrue((demo_dir / rel_path).read_bytes().startswith(b"%PDF"), rel_path)

    def test_the_invoices_go_to_clients_on_reserved_domains(self):
        for locale in (gen.LOCALE_EN, gen.LOCALE_ES):
            with self.subTest(locale=locale.code):
                conn, _ = self._seeded(locale)
                for (recipients,) in conn.execute("SELECT recipients_json FROM emails"):
                    for address in json.loads(recipients):
                        self.assertTrue(address.endswith(".example"), address)

    def test_seeding_draws_nothing_from_the_shared_random_generator(self):
        before = gen.RNG.getstate()
        self._seeded(gen.LOCALE_EN)
        self.assertEqual(gen.RNG.getstate(), before)


class FtsRowidsStayAlignedWithParentTables(unittest.TestCase):
    """V047 switched FTS delete triggers to `WHERE rowid = old.rowid`. Both
    `insert_email` and `_insert_memory_fact` must pass explicit `rowid` so
    inserts after any deletion never drift out of alignment."""

    def test_email_and_memory_fts_rowids_match_after_deletions(self):
        conn = sqlite3.connect(":memory:")
        conn.executescript(
            """
            CREATE TABLE emails (id TEXT PRIMARY KEY, account_id TEXT, thread_id TEXT, message_id TEXT,
                subject TEXT, sender TEXT, sender_email TEXT, sender_domain TEXT, recipients_json TEXT,
                cc_json TEXT, snippet TEXT, timestamp INTEGER, is_read INTEGER, is_deleted INTEGER,
                triage_status TEXT, category TEXT, mailbox TEXT, raw_json TEXT, created_at INTEGER);
            CREATE TABLE email_bodies (email_id TEXT PRIMARY KEY, body TEXT);
            CREATE VIRTUAL TABLE emails_fts USING fts5(email_id UNINDEXED, subject, sender, body);
            CREATE TABLE memory_facts (
                 id TEXT PRIMARY KEY, account_id TEXT, subject_kind TEXT, subject_key TEXT,
                 fact TEXT, source TEXT, source_email_id TEXT, confidence REAL, score REAL,
                 status TEXT, last_used_at INTEGER, created_at INTEGER, updated_at INTEGER,
                 domain TEXT, vigency TEXT, company TEXT);
            CREATE VIRTUAL TABLE memory_facts_fts USING fts5(
                fact_id UNINDEXED, fact, subject_key, tokenize='porter unicode61');
            """
        )
        # Seed a dummy row at rowid 10 so subsequent inserts have non-1 rowids.
        conn.execute(
            "INSERT INTO emails (rowid, id, account_id, thread_id, message_id, subject, sender, sender_email,"
            " sender_domain, recipients_json, cc_json, snippet, timestamp, is_read, is_deleted, category, mailbox,"
            " created_at) VALUES (10, 'old', 'a', 't', 'm', 's', 'n', 'x@y.example', 'y.example', '[]', '[]',"
            " '', 1, 1, 0, 'primary', 'inbox', 1)"
        )
        conn.execute("DELETE FROM emails WHERE id = 'old'")
        eid = gen.insert_email(
            conn, account=gen.LOCALE_EN.work, sender_name="Ana", sender_email="ana@example.com",
            subject="Hello", body="World", timestamp=100, is_read=True, mailbox="inbox", category="primary",
        )
        erow = conn.execute("SELECT rowid FROM emails WHERE id = ?", (eid,)).fetchone()[0]
        frow = conn.execute("SELECT rowid FROM emails_fts WHERE email_id = ?", (eid,)).fetchone()[0]
        self.assertEqual(erow, frow)

        conn.execute(
            "INSERT INTO memory_facts (rowid, id, account_id, subject_kind, subject_key, fact, source,"
            " confidence, score, status, created_at, updated_at) VALUES (20, 'f_old', 'a', 'user', 'self',"
            " 'old', 'extraction', 0.9, 1.0, 'promoted', 1, 1)"
        )
        conn.execute("DELETE FROM memory_facts WHERE id = 'f_old'")
        gen._insert_memory_fact(conn, gen.LOCALE_EN, "company", "acme.example", "Fact text", "Acme", 100)
        mrow = conn.execute("SELECT rowid, id FROM memory_facts").fetchone()
        mfrow = conn.execute("SELECT rowid FROM memory_facts_fts WHERE fact_id = ?", (mrow[1],)).fetchone()[0]
        self.assertEqual(mrow[0], mfrow)


class PinnedEvalEmailIdsRemainStable(unittest.TestCase):
    """Enriching HTML bodies, CC headers, and showcase data must never change
    the content-addressed IDs pinned in `src-tauri/evals/chat/cases/categories.yaml`."""

    def test_categories_yaml_pinned_invoice_ids_are_unchanged(self):
        # Compute directly with `demo_id` using the exact EN invoice inputs.
        expected = {
            ("Hetzner", "billing@hetzner.com", "Your Hetzner Cloud invoice for May 2026",
             "Hi Ulises,\n\nYour Hetzner Cloud invoice for May 2026 is attached.\n\n"
             "Servers: 2 × CPX31 (Falkenstein)\nThe full breakdown is in the PDF."): "demo_ddf50b8bd4ef015b",
            ("BorgBase", "billing@borgbase.com", "BorgBase invoice for January 2026",
             "Your BorgBase backup invoice for January 2026 is attached.\n\n"
             "Repositories: 3 · 250 GB"): "demo_e359da93647fcd4c",
            ("BorgBase", "billing@borgbase.com", "BorgBase invoice for April 2026",
             "Your BorgBase backup invoice for April 2026 is attached.\n\n"
             "Repositories: 3 · 250 GB"): "demo_66b00a9a6a9894d5",
            ("BorgBase", "billing@borgbase.com", "BorgBase invoice for March 2026",
             "Your BorgBase backup invoice for March 2026 is attached.\n\n"
             "Repositories: 3 · 250 GB"): "demo_39c574899d0e4959",
        }
        for (_, sender, subj, body), want in expected.items():
            got = gen.demo_id("demo_", gen.LOCALE_EN.work.id, sender, subj, "inbox", body, length=16)
            self.assertEqual(got, want, subj)


class SpanishLocaleHasFullParityWithEnglish(unittest.TestCase):
    def test_spanish_uses_curated_threads_and_calendar_account(self):
        es = gen.LOCALE_ES
        self.assertGreaterEqual(len(es.work_threads), 20)
        self.assertGreaterEqual(len(es.personal_threads), 8)
        self.assertGreaterEqual(len(es.prospects), 6)
        self.assertEqual(len(es.unclassified_leads), 3)
        self.assertEqual(len(es.support), 3)
        self.assertIsNotNone(es.calendar)
        self.assertEqual(es.work.email, "ulises@emailopslabs.dev")
        self.assertEqual(es.work.id, "demo-acct-work-es")
        self.assertTrue(gen.DEMO_CHAT_FIXTURE_ES.is_file())


class ShowcaseFeaturesPopulateCleanly(unittest.TestCase):
    """Verify Tier 2 showcase seeders populate Lenses + charts, custom IMAP
    folders, snoozes, signatures, junk/sender controls, rule suggestions, AI
    draft, completed tasks, candidate memory, AI usage, secondary calendar,
    ICS feed, and scheduled outbox without breaking existing invariants."""

    def _full_db(self):
        conn = sqlite3.connect(":memory:")
        conn.executescript(
            """
            CREATE TABLE accounts (id TEXT PRIMARY KEY, provider TEXT, email TEXT, name TEXT,
                created_at INTEGER, sort_order INTEGER, enabled INTEGER, sync_from_timestamp INTEGER, color TEXT);
            CREATE TABLE sync_state (account_id TEXT PRIMARY KEY, last_sync_at INTEGER, history_id TEXT,
                next_page_token TEXT, status TEXT, error TEXT);
            CREATE TABLE user_preferences (key TEXT PRIMARY KEY, value TEXT);
            CREATE TABLE emails (id TEXT PRIMARY KEY, account_id TEXT, thread_id TEXT, message_id TEXT,
                subject TEXT, sender TEXT, sender_email TEXT, sender_domain TEXT, recipients_json TEXT,
                cc_json TEXT, snippet TEXT, timestamp INTEGER, is_read INTEGER, is_deleted INTEGER,
                triage_status TEXT, category TEXT, mailbox TEXT, raw_json TEXT, created_at INTEGER,
                is_starred INTEGER NOT NULL DEFAULT 0, size_bytes INTEGER);
            CREATE TABLE email_bodies (email_id TEXT PRIMARY KEY, body TEXT);
            CREATE VIRTUAL TABLE emails_fts USING fts5(email_id UNINDEXED, subject, sender, body);
            CREATE TABLE email_tags (email_id TEXT, tag_type TEXT, tag_value TEXT, confidence REAL,
                created_at INTEGER, PRIMARY KEY (email_id, tag_type));
            CREATE TABLE email_headers (email_id TEXT PRIMARY KEY, account_id TEXT NOT NULL,
                from_raw TEXT, list_id TEXT, list_unsubscribe TEXT, list_unsubscribe_post TEXT,
                precedence TEXT, received_count INTEGER NOT NULL DEFAULT 0, captured_at INTEGER NOT NULL);
            CREATE TABLE email_junk (email_id TEXT PRIMARY KEY, account_id TEXT, spam_score REAL,
                phish_score REAL, gray_score REAL, band TEXT, primary_kind TEXT, reasons_json TEXT,
                method TEXT, model_version INTEGER, scored_at INTEGER, user_override TEXT, overridden_at INTEGER);
            CREATE TABLE blocked_senders (account_id TEXT, address TEXT, created_at INTEGER,
                PRIMARY KEY (account_id, address));
            CREATE TABLE sender_unsubscribes (account_id TEXT, address TEXT, method TEXT, requested_at INTEGER,
                PRIMARY KEY (account_id, address));
            CREATE TABLE email_attachment_meta (id TEXT PRIMARY KEY, email_id TEXT, account_id TEXT,
                provider_attachment_id TEXT, filename TEXT, mime_type TEXT, file_size INTEGER,
                file_path TEXT, inline_data TEXT);
            CREATE TABLE attachment_rules (id TEXT PRIMARY KEY, account_id TEXT, name TEXT,
                sender_email_pattern TEXT, subject_pattern TEXT, filename_pattern TEXT, tags_json TEXT,
                enabled INTEGER, created_at INTEGER, updated_at INTEGER);
            CREATE TABLE attachments (id TEXT PRIMARY KEY, account_id TEXT, email_id TEXT, rule_id TEXT,
                gmail_attachment_id TEXT, filename TEXT, mime_type TEXT, file_size INTEGER, file_path TEXT,
                tags_json TEXT, sender_email TEXT, subject TEXT, email_timestamp INTEGER, created_at INTEGER);
            CREATE TABLE attachment_rule_suggestions (id TEXT PRIMARY KEY, account_id TEXT, suggestion_key TEXT,
                name TEXT, sender_email_pattern TEXT, filename_pattern TEXT, tags_json TEXT, email_count INTEGER,
                first_seen INTEGER, last_seen INTEGER, sample_filenames_json TEXT, status TEXT,
                created_at INTEGER, updated_at INTEGER);
            CREATE TABLE drafts (id TEXT PRIMARY KEY, email_id TEXT, account_id TEXT, to_addresses_json TEXT,
                subject TEXT, body TEXT, ai_generated INTEGER, status TEXT, created_at INTEGER,
                updated_at INTEGER, provider_draft_id TEXT, cc_addresses_json TEXT, body_html TEXT,
                provider_message_id TEXT, dirty INTEGER);
            CREATE TABLE lenses (id TEXT PRIMARY KEY, name TEXT, icon TEXT, template_key TEXT, account_id TEXT,
                scope_json TEXT, schema_json TEXT, prompt_text TEXT, prompt_version INTEGER DEFAULT 1,
                model_provider TEXT, model_name TEXT, is_enabled INTEGER DEFAULT 1, sort_order INTEGER DEFAULT 0,
                created_at INTEGER, updated_at INTEGER, chart_json TEXT);
            CREATE TABLE lens_rows (lens_id TEXT, email_id TEXT, account_id TEXT, extracted_json TEXT,
                overrides_json TEXT, prompt_version INTEGER, email_timestamp INTEGER, extracted_at INTEGER,
                status TEXT DEFAULT 'ok', error_message TEXT, PRIMARY KEY (lens_id, email_id));
            CREATE TABLE lens_runs (id TEXT PRIMARY KEY, lens_id TEXT, kind TEXT, started_at INTEGER,
                finished_at INTEGER, status TEXT, processed INTEGER, total INTEGER, succeeded INTEGER,
                failed INTEGER, error_message TEXT);
            CREATE TABLE folders (id TEXT PRIMARY KEY, account_id TEXT, server_path TEXT, display_name TEXT,
                role TEXT, delimiter TEXT, last_seen_at INTEGER, created_at INTEGER);
            CREATE TABLE thread_snoozes (account_id TEXT, thread_id TEXT, snoozed_until INTEGER,
                created_at INTEGER, woke_at INTEGER, PRIMARY KEY (account_id, thread_id));
            CREATE TABLE account_signatures (account_id TEXT PRIMARY KEY, html TEXT, use_for_new INTEGER,
                use_for_replies INTEGER, updated_at INTEGER);
            CREATE TABLE pending_tasks (id TEXT PRIMARY KEY, account_id TEXT, title TEXT, detail TEXT,
                source TEXT, source_email_id TEXT, source_thread_id TEXT, assignee TEXT, status TEXT,
                priority TEXT, due_at INTEGER, completed_at INTEGER, created_at INTEGER, updated_at INTEGER,
                company TEXT);
            CREATE TABLE memory_facts (id TEXT PRIMARY KEY, account_id TEXT, subject_kind TEXT, subject_key TEXT,
                fact TEXT, source TEXT, source_email_id TEXT, confidence REAL, score REAL, status TEXT,
                last_used_at INTEGER, created_at INTEGER, updated_at INTEGER, domain TEXT, vigency TEXT,
                company TEXT);
            CREATE VIRTUAL TABLE memory_facts_fts USING fts5(
                fact_id UNINDEXED, fact, subject_key, tokenize='porter unicode61');
            CREATE TABLE thread_states (account_id TEXT, thread_id TEXT, awaiting TEXT, last_inbound_at INTEGER,
                last_outbound_at INTEGER, last_touched_at INTEGER, summary TEXT, commitment TEXT,
                deadline_at INTEGER, participants_json TEXT, updated_at INTEGER,
                PRIMARY KEY (account_id, thread_id));
            CREATE TABLE ai_usage (id INTEGER PRIMARY KEY AUTOINCREMENT, provider TEXT, model TEXT,
                operation TEXT, prompt_tokens INTEGER, completion_tokens INTEGER, cost_usd REAL,
                timestamp INTEGER);
            CREATE TABLE calendars (id TEXT PRIMARY KEY, account_id TEXT, provider_calendar_id TEXT, name TEXT,
                color TEXT, is_primary INTEGER, access_role TEXT, is_visible INTEGER, sort_order INTEGER,
                created_at INTEGER, updated_at INTEGER, owner_email TEXT);
            CREATE TABLE calendar_events (id TEXT PRIMARY KEY, account_id TEXT, provider_event_id TEXT,
                calendar_id TEXT, title TEXT, description TEXT, location TEXT, start_time INTEGER,
                end_time INTEGER, is_all_day INTEGER, timezone TEXT, organizer TEXT, attendees_json TEXT,
                meeting_link TEXT, meeting_platform TEXT, status TEXT, html_link TEXT, notified_at INTEGER,
                created_at INTEGER, updated_at INTEGER, recurring_event_id TEXT);
            CREATE TABLE calendar_feeds (id TEXT PRIMARY KEY, account_id TEXT, label TEXT, host TEXT,
                created_at INTEGER);
            CREATE TABLE outbox (id TEXT PRIMARY KEY, account_id TEXT, kind TEXT, reply_to_email_id TEXT,
                origin TEXT, to_addresses TEXT, cc_addresses TEXT, subject TEXT, attachment_count INTEGER,
                payload TEXT, send_at INTEGER, status TEXT, attempts INTEGER, last_error TEXT,
                failure_kind TEXT, created_at INTEGER, updated_at INTEGER);
            CREATE TABLE chat_conversations (id TEXT PRIMARY KEY, account_id TEXT, title TEXT,
                created_at INTEGER, updated_at INTEGER);
            CREATE TABLE chat_messages (id TEXT PRIMARY KEY, conversation_id TEXT, role TEXT, content TEXT,
                model TEXT, token_count INTEGER, latency_ms INTEGER, trace TEXT, created_at INTEGER,
                referenced_email_ids TEXT, referenced_draft_ids TEXT, prompt_content TEXT);
            CREATE TABLE chat_message_sources (message_id TEXT, citation_number INTEGER, email_id TEXT,
                relevance_score REAL, subject TEXT, sender TEXT, sender_email TEXT, email_timestamp INTEGER,
                body_excerpt TEXT, PRIMARY KEY (message_id, citation_number));
            """
        )
        return conn

    def test_en_and_es_full_population_and_invariants(self):
        import tempfile

        for locale in (gen.LOCALE_EN, gen.LOCALE_ES):
            with self.subTest(locale=locale.code):
                conn = self._full_db()
                demo_dir = pathlib.Path(tempfile.mkdtemp())
                gen.insert_accounts(conn, locale)
                rules = gen.insert_attachment_rules(conn, locale)
                gen.populate_conversations(conn, locale)
                gen.populate_prospect_requests(conn, locale)
                gen.populate_unclassified_leads(conn, locale)
                gen.populate_support_emails(conn, locale)
                gen.populate_stats_digests(conn, locale)
                gen.populate_invoice_emails(conn, locale, rules, demo_dir)
                gen.insert_attachments_meta(conn, locale, demo_dir)
                gen.insert_verification_fixtures(conn, locale, demo_dir)
                gen.insert_demo_chat(conn, locale)
                gen.insert_pending_tasks(conn, locale)
                gen.insert_memory_facts(conn, locale)
                gen.insert_thread_states(conn, locale)
                gen.insert_calendar_events(conn, locale)
                gen.insert_sent_invoices(conn, locale, demo_dir)
                gen.insert_showcase(conn, locale)
                gen.fill_message_sizes(conn)

                # Lenses + V050 charts
                charts = conn.execute("SELECT template_key, chart_json FROM lenses WHERE chart_json IS NOT NULL").fetchall()
                self.assertEqual({k for k, _ in charts}, {"invoices_received", "contact_form_leads"})
                for _, cj in charts:
                    parsed = json.loads(cj)
                    self.assertIn(parsed["aggregate"], ("sum", "count"))

                # Custom IMAP folders, snoozes, signatures, outbox, AI usage, suggestions
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM folders").fetchone()[0], 3)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM thread_snoozes WHERE woke_at IS NULL").fetchone()[0], 2)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM account_signatures").fetchone()[0], 2)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM outbox WHERE status = 'scheduled'").fetchone()[0], 1)
                self.assertGreater(conn.execute("SELECT COUNT(*) FROM ai_usage").fetchone()[0], 10)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM attachment_rule_suggestions WHERE status = 'pending'").fetchone()[0], 1)

                # Eval invariants preserved: 6 open tasks + 2 completed, Harborlight unblocked, Nadia draft-free
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM pending_tasks WHERE status = 'open'").fetchone()[0], 6)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM pending_tasks WHERE status = 'completed'").fetchone()[0], 2)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM blocked_senders WHERE address LIKE '%harborlight%'").fetchone()[0], 0)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM sender_unsubscribes WHERE address LIKE '%harborlight%'").fetchone()[0], 0)
                nadia_drafts = conn.execute(
                    "SELECT COUNT(*) FROM drafts d JOIN emails e ON e.id = d.email_id WHERE e.sender = 'Nadia Brunner'"
                ).fetchone()[0]
                self.assertEqual(nadia_drafts, 0)

                # Real project-brief.pdf written on disk
                brief = conn.execute("SELECT file_path FROM email_attachment_meta WHERE filename = 'project-brief.pdf'").fetchone()
                self.assertIsNotNone(brief[0])
                self.assertTrue((demo_dir / brief[0]).read_bytes().startswith(b"%PDF"))

                # Secondary calendar + ICS feed + aligned work calendar attendees
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM calendars").fetchone()[0], 3)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM calendar_feeds").fetchone()[0], 1)
                attendees = conn.execute(
                    "SELECT attendees_json FROM calendar_events WHERE id = 'demo-evt-00'"
                ).fetchone()[0]
                self.assertIn("marisol@farologistics.com", attendees)

                # Calendar account inbox is non-empty, and never carries a
                # Sprint-titled notification that would intercept `cal_sprint_demo_when`
                # before the chat calls `list_calendar_events`.
                cal_emails = conn.execute(
                    "SELECT COUNT(*) FROM emails WHERE account_id = ?", (locale.calendar.id,)
                ).fetchone()[0]
                self.assertGreaterEqual(cal_emails, 3)
                sprint_cal_emails = conn.execute(
                    "SELECT COUNT(*) FROM emails WHERE account_id = ? AND lower(subject) LIKE '%sprint%'",
                    (locale.calendar.id,),
                ).fetchone()[0]
                self.assertEqual(sprint_cal_emails, 0)

                # Personal account primary+updates stays within VEC_CANDIDATES (20)
                # in EN so Kelvo support evals do not drop support addresses or
                # pull unrelated thread-expanded siblings.
                if locale.code == "en":
                    personal_rag = conn.execute(
                        "SELECT COUNT(*) FROM emails "
                        "WHERE account_id = ? AND category IN ('primary', 'updates')",
                        (locale.personal.id,),
                    ).fetchone()[0]
                    self.assertLessEqual(personal_rag, 20)

                # Saved chat seeded in both EN and ES
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM chat_conversations").fetchone()[0], 1)

                # Double-seeding showcase is idempotent
                before_lenses = conn.execute("SELECT COUNT(*) FROM lens_rows").fetchone()[0]
                before_emails = conn.execute("SELECT COUNT(*) FROM emails").fetchone()[0]
                gen.insert_showcase(conn, locale)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM lens_rows").fetchone()[0], before_lenses)
                self.assertEqual(conn.execute("SELECT COUNT(*) FROM emails").fetchone()[0], before_emails)
                conn.close()
