# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""
Generate a self-contained EmailOps demo database for screen recordings, CLI demos,
public evals, and UI verification.

The demo DB lives at:
    ~/Library/Application Support/com.emailops.app-demo/emailops.db

Launch the app against it with `make demo` (sets EMAILOPS_DATA_DIR).

Modular package layout under `scripts/demo_data/`:
  - types.py      — Account/Thread/Locale dataclasses, demo_id(), RNG, time helpers
  - tagging.py    — intent/topic/priority/company tag inference
  - render.py     — rich HTML email templates, PDF & DOCX builders, invoice payloads
  - content_en.py — English eval-pinned persona (Ulises / EmailOps Labs)
  - content_es.py — Spanish full-parity persona (Ulises / EmailOps Labs)
  - fixtures.py   — verify-emailops fixtures & saved demo chat conversations
  - showcase.py   — v0.7 flagship features (Lenses + charts, folders, snoozes,
                    signatures, junk/sender controls, rule suggestions, AI usage,
                    secondary calendar + ICS feed, scheduled outbox)

Run:
    uv run scripts/generate_demo_db.py
    uv run scripts/generate_demo_db.py --lang es
"""

from __future__ import annotations

import argparse
import datetime as _dt
import json
import re
import shutil
import sqlite3
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

# Ensure `scripts/demo_data` is importable whether invoked as `uv run scripts/generate_demo_db.py`
# or `cd scripts && python3 -m unittest test_generate_demo_db`.
_SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if _SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, _SCRIPTS_DIR)

from demo_data.content_en import (  # noqa: E402
    ACCOUNT_CALENDAR,
    ACCOUNT_PERSONAL,
    ACCOUNT_WORK,
    ATTACHMENT_RULES_EN,
    INVOICE_TEMPLATES_EN,
    LOCALE_EN,
    PERSONAL_THREADS_EN,
    PROSPECTS_EN,
    SENT_INVOICES_EN,
    STATS_EN,
    SUPPORT_EN,
    UNCLASSIFIED_LEADS_EN,
    WORK_THREADS_EN,
)
from demo_data.content_es import (  # noqa: E402
    ACCOUNT_CALENDAR_ES,
    ACCOUNT_PERSONAL_ES,
    ACCOUNT_WORK_ES,
    ATTACHMENT_RULES_ES,
    INVOICE_TEMPLATES_ES,
    LOCALE_ES,
    PERSONAL_THREADS_ES,
    PROSPECTS_ES,
    SENT_INVOICES_ES,
    STATS_ES,
    SUPPORT_ES,
    UNCLASSIFIED_LEADS_ES,
    WORK_THREADS_ES,
)
from demo_data.fixtures import (  # noqa: E402
    DEMO_CHAT_FIXTURE,
    DEMO_CHAT_FIXTURE_ES,
    DEMO_CHAT_SENDER,
    DEMO_CHAT_SUBJECT,
    DEMO_CHAT_SUBJECT_ES,
    DOCX_MIME,
    FIXTURE_ARCHIVED_SUBJECT,
    FIXTURE_ATTACHMENT_FILENAME,
    FIXTURE_DOCX_FILENAME,
    FIXTURE_DOCX_SUBJECT,
    FIXTURE_IMAGE_FILENAME,
    FIXTURE_IMAGE_PNG_B64,
    FIXTURE_JUNK_SUBJECT,
    FIXTURE_LENS_NAME,
    FIXTURE_LONG_PDF_FILENAME,
    FIXTURE_LONG_PDF_SUBJECT,
    FIXTURE_REMOTE_IMAGE_SUBJECT,
    FIXTURE_SHORTCUT_FILENAME,
    FIXTURE_STARRED_SUBJECT,
    FIXTURE_TABLE_DRAFT_SUBJECT,
    FIXTURE_TRASHED_SUBJECT,
    insert_demo_chat,
    insert_verification_fixtures as _insert_verification_fixtures,
)
from demo_data.render import (  # noqa: E402
    INVOICE_AMOUNTS,
    INVOICE_AMOUNTS_ES,
    INVOICE_MONTHS_EN,
    INVOICE_MONTHS_ES,
    UNREAD_INVOICES_EN,
    UNREAD_INVOICES_ES,
    _build_docx,
    _build_invoice_pdf,
    _build_text_pdf,
    _invoice_payload,
    _month_label_from_filename,
    _msa_clauses,
    _pdf_escape,
    _write_invoice_pdf,
    _write_project_brief_pdf,
    expand_invoices,
    invoice_is_read,
    make_email_html,
    make_invoice_html,
    make_reply_html,
    render_styled_html,
)
from demo_data.showcase import (  # noqa: E402
    insert_attachment_rule_suggestions,
    insert_calendar_showcase,
    insert_custom_folders,
    insert_junk_and_sender_controls,
    insert_productivity_showcase,
    insert_scheduled_outbox,
    insert_showcase_lenses,
    insert_signatures,
    insert_snoozed_threads,
    refresh_snoozed_and_outbox,
)
from demo_data.tagging import (  # noqa: E402
    INTENT_BY_KEYWORD,
    PERSONAL_EMAIL_DOMAINS,
    TOPIC_BY_SENDER_SUBSTR,
    URGENT_SUBJECT_SUBSTR,
    company_label_for,
    infer_intent,
    infer_priority,
    infer_topic,
)
from demo_data.types import (  # noqa: E402
    ACCOUNT_COLORS,
    DEFAULT_DEMO_DB,
    DEFAULT_DEMO_DB_ES,
    DEFAULT_DEMO_DIR,
    DEFAULT_DEMO_DIR_ES,
    DEMO_HEADER_BYTES,
    HOME,
    MIGRATIONS_DIR,
    REPO_ROOT,
    RNG,
    Account,
    Locale,
    SentInvoice,
    SentInvoices,
    Thread,
    calendar_account,
    demo_accounts,
    demo_id,
    epoch_for,
    now_plus_days,
    now_s,
)

SENT_INVOICES: dict[str, SentInvoices] = {
    "en": SENT_INVOICES_EN,
    "es": SENT_INVOICES_ES,
}


def get_locale(lang: str) -> Locale:
    if lang == "en":
        return LOCALE_EN
    if lang == "es":
        return LOCALE_ES
    raise SystemExit(f"unknown --lang '{lang}' (expected 'en' or 'es')")


# ──────────────────────────────────────────────────────────────────────────────
# Schema bootstrap
# ──────────────────────────────────────────────────────────────────────────────

VIRTUAL_TABLE_PREFIXES = ("emails_fts", "memory_facts_fts", "vec_emails", "vec_memory_facts")


def _is_shadow_table(name: str, virtual_tables: set[str]) -> bool:
    if name in virtual_tables:
        return False
    return any(name.startswith(vt + "_") for vt in virtual_tables)


_MIGRATION_FILE = re.compile(r"^V(\d+)__.+\.sql$")


def latest_migration_version(migrations_dir: Path = MIGRATIONS_DIR) -> int:
    versions = [int(m.group(1)) for f in migrations_dir.iterdir() if (m := _MIGRATION_FILE.match(f.name))]
    if not versions:
        raise SystemExit(f"no migrations found in {migrations_dir}")
    return max(versions)


def _reset_demo_db(demo_db: Path) -> None:
    demo_db.parent.mkdir(parents=True, exist_ok=True)
    for path in (demo_db, demo_db.with_suffix(".db-shm"), demo_db.with_suffix(".db-wal")):
        if path.exists():
            path.unlink()


def init_db_command(data_dir: Path) -> list[str]:
    return [
        "cargo", "run", "--quiet", "--no-default-features",
        "--manifest-path", str(REPO_ROOT / "src-tauri" / "Cargo.toml"),
        "--example", "init_db", "--", str(data_dir),
    ]


def migrate_schema(demo_db: Path, run=subprocess.run) -> int:
    import tempfile

    expected = latest_migration_version()
    with tempfile.TemporaryDirectory(prefix="emailops-demo-schema-") as tmp:
        scratch = Path(tmp) / "data"
        cmd = init_db_command(scratch)
        print(f"[demo-db] migrating a fresh DB: {' '.join(cmd)}")
        run(cmd, check=True, cwd=str(REPO_ROOT), stdout=subprocess.PIPE, text=True)
        src = sqlite3.connect(str(scratch / "emailops.db"))
        try:
            version = src.execute("SELECT MAX(version) FROM refinery_schema_history").fetchone()[0]
            if version != expected:
                raise SystemExit(
                    f"init_db migrated to V{version}, but {MIGRATIONS_DIR} goes up to V{expected:03d}"
                )
            _reset_demo_db(demo_db)
            dst = sqlite3.connect(str(demo_db))
            try:
                src.backup(dst)
            finally:
                dst.close()
        finally:
            src.close()
    return expected


def copy_schema(prod_db: Path, demo_db: Path) -> None:
    if not prod_db.exists():
        raise SystemExit(f"schema source DB not found at {prod_db}")
    _reset_demo_db(demo_db)

    src = sqlite3.connect(str(prod_db))
    try:
        rows = src.execute(
            """SELECT type, name, sql FROM sqlite_master
               WHERE sql IS NOT NULL
               ORDER BY CASE type
                   WHEN 'table' THEN 0
                   WHEN 'index' THEN 1
                   WHEN 'view' THEN 2
                   WHEN 'trigger' THEN 3
                   ELSE 4 END"""
        ).fetchall()
    finally:
        src.close()

    virtual_tables = {
        name for _t, name, sql in rows
        if sql and sql.lstrip().upper().startswith("CREATE VIRTUAL TABLE")
    }
    skip_virtual = {n for n in virtual_tables if n.startswith("vec_")}

    statements: list[str] = []
    for type_, name, sql in rows:
        if name.startswith("sqlite_"):
            continue
        if name in skip_virtual:
            continue
        if type_ == "table" and _is_shadow_table(name, virtual_tables):
            continue
        statements.append(sql.rstrip(";") + ";")

    src_history = sqlite3.connect(str(prod_db))
    try:
        history_rows = src_history.execute(
            "SELECT version, name, applied_on, checksum FROM refinery_schema_history ORDER BY version"
        ).fetchall()
    except sqlite3.OperationalError:
        history_rows = []
    finally:
        src_history.close()

    conn = sqlite3.connect(str(demo_db))
    try:
        conn.executescript("\n".join(statements))
        if history_rows:
            conn.executemany(
                "INSERT OR REPLACE INTO refinery_schema_history(version, name, applied_on, checksum) VALUES (?, ?, ?, ?)",
                history_rows,
            )
        conn.commit()
    finally:
        conn.close()


# ──────────────────────────────────────────────────────────────────────────────
# Accounts, config, preferences
# ──────────────────────────────────────────────────────────────────────────────

def insert_accounts(conn: sqlite3.Connection, locale: Locale) -> None:
    now = now_s()
    for i, acct in enumerate(demo_accounts(locale)):
        conn.execute(
            """INSERT INTO accounts
               (id, provider, email, name, created_at, sort_order, enabled, sync_from_timestamp, color)
               VALUES (?, ?, ?, ?, ?, ?, 1, NULL, ?)""",
            (acct.id, acct.provider, acct.email, acct.name, now - 90 * 86400, i, ACCOUNT_COLORS[i % len(ACCOUNT_COLORS)]),
        )
        conn.execute(
            """INSERT INTO sync_state
               (account_id, last_sync_at, history_id, next_page_token, status, error)
               VALUES (?, ?, NULL, NULL, 'idle', NULL)""",
            (acct.id, now - 3600),
        )
        conn.execute(
            "INSERT OR REPLACE INTO user_preferences (key, value) VALUES (?, ?)",
            (f"embeddings_categories:{acct.id}", json.dumps([])),
        )


def insert_ai_config(conn: sqlite3.Connection) -> None:
    conn.execute(
        """INSERT OR REPLACE INTO ai_config
           (id, provider, model, api_key_id, monthly_budget_usd, period_start, is_active)
           VALUES (1, 'llamacpp', 'qwen3.5-4b-q4_k_m', NULL, 0.0, ?, 1)""",
        (now_s(),),
    )


PREFS: dict[str, str] = {
    "ai_max_email_age_days": "0",
    "onboarding_completed": "true",
    "ai_enabled": "true",
    "ai_provider": "llamacpp",
    "ai_model": "qwen3.5-4b-q4_k_m",
    "ai_embedding_model": "nomic-embed-text-v1.5-q4_k_m",
    "ai_thinking_enabled": "false",
    "ai_monthly_budget": "0",
    "ai_output_language": "English",
    "classify_enabled": "true",
    "classify_provider": "llamacpp",
    "classify_model": "qwen3.5-4b-q4_k_m",
    "classify_intents": json.dumps([
        "request", "approval", "scheduling", "delivery", "question",
        "introduction", "feedback", "notification", "complaint",
        "promotion", "conversation",
    ]),
    "classify_topics": json.dumps([
        "billing", "contract", "project", "hiring", "support", "legal",
        "sales", "operations", "networking", "education", "finance",
        "travel", "personal", "marketing", "security",
    ]),
    "classify_categories": json.dumps(["primary"]),
    "inbox_categories": json.dumps(["primary"]),
    "inbox_layout": "full-width",
    "chat.routing_mode": "auto",
    "chat.default_categories": "primary,updates",
    "experimental.tasks_enabled": "true",
    "experimental.memories_enabled": "true",
    "task_enabled": "true",
    "memory_enabled": "true",
}


def insert_preferences(conn: sqlite3.Connection, locale: Locale) -> None:
    prefs = dict(PREFS)
    prefs["ai_output_language"] = locale.ai_output_language
    prefs["cli_default_account"] = locale.work.id
    for k, v in prefs.items():
        conn.execute(
            "INSERT OR REPLACE INTO user_preferences (key, value) VALUES (?, ?)",
            (k, v),
        )


# ──────────────────────────────────────────────────────────────────────────────
# Core email / tag / thread / calendar / invoice / task / memory inserters
# ──────────────────────────────────────────────────────────────────────────────

def insert_email(
    conn: sqlite3.Connection,
    *,
    account: Account,
    sender_name: str,
    sender_email: str,
    subject: str,
    body: str,
    timestamp: int,
    is_read: bool,
    mailbox: str,
    category: str,
    thread_id: str | None = None,
    recipient_email: str | None = None,
    cc: list[str] | None = None,
    html_body: str | None = None,
    locale_code: str = "en",
) -> str:
    # Deliberately NOT keyed on `timestamp`, `cc`, or `html_body`: demo mail is
    # anchored to "now", and richer HTML/CC formatting must never shift pinned
    # eval IDs.
    email_id = demo_id("demo_", account.id, sender_email, subject, mailbox, body, length=16)
    thread_id = thread_id or demo_id("thread_", account.id, sender_email, subject, body)
    sender_domain = sender_email.split("@")[-1].lower()

    snippet = body.replace("\n", " ").strip()[:180]
    recipients_json = json.dumps([recipient_email or account.email])
    cc_json = json.dumps(cc or [])
    now = now_s()
    html_body = html_body or render_styled_html(
        sender_name=sender_name,
        sender_email=sender_email,
        subject=subject,
        body=body,
        locale_code=locale_code,
    )

    cur = conn.execute(
        """INSERT INTO emails
           (id, account_id, thread_id, message_id, subject, sender, sender_email,
            sender_domain, recipients_json, cc_json, snippet, timestamp, is_read, is_deleted,
            triage_status, category, mailbox, raw_json, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, NULL, ?, ?, NULL, ?)""",
        (
            email_id, account.id, thread_id,
            f"<{email_id}@demo>", subject, sender_name, sender_email,
            sender_domain, recipients_json, cc_json, snippet,
            timestamp, 1 if is_read else 0,
            category, mailbox,
            now,
        ),
    )
    email_rowid = cur.lastrowid

    conn.execute(
        "INSERT INTO email_bodies (email_id, body) VALUES (?, ?)",
        (email_id, html_body),
    )

    # Align FTS5 rowid with `emails.rowid` (V047 delete trigger uses `rowid = old.rowid`).
    conn.execute(
        "INSERT INTO emails_fts (rowid, email_id, subject, sender, body) VALUES (?, ?, ?, ?, ?)",
        (email_rowid, email_id, subject, f"{sender_name} <{sender_email}>", body),
    )

    return email_id


def insert_tags(
    conn: sqlite3.Connection,
    email_id: str,
    subject: str,
    body: str,
    sender_email: str,
    intent: str | None = None,
) -> None:
    now = now_s()
    intent = intent or infer_intent(subject, body)
    topic = infer_topic(sender_email)
    company = company_label_for(sender_email)
    priority = infer_priority(subject, intent, topic)
    rows: list[tuple[str, str]] = [("intent", intent), ("topic", topic), ("priority", priority)]
    if company:
        rows.append(("company", company))
    for tag_type, tag_value in rows:
        conn.execute(
            """INSERT OR IGNORE INTO email_tags
               (email_id, tag_type, tag_value, confidence, created_at)
               VALUES (?, ?, ?, ?, ?)""",
            (email_id, tag_type, tag_value, 0.85, now),
        )


def _insert_thread(
    conn: sqlite3.Connection,
    account: Account,
    thread: Thread,
    locale_code: str = "en",
) -> None:
    thread_id = demo_id("thread_", account.id, thread.subject, thread.days_ago)
    ts = now_s() - thread.days_ago * 86400
    prev_sender: str | None = None
    prev_body: str | None = None
    for i, (who, body) in enumerate(thread.msgs):
        if who == "me":
            s_name, s_email = account.name, account.email
        else:
            s_name, s_email = thread.sender_name, thread.sender_email
        if i == 0 or thread.subject.lower().startswith("re:"):
            subject = thread.subject
        else:
            subject = f"Re: {thread.subject}"
        if thread.msg_days_ago is not None:
            ts = now_s() - thread.msg_days_ago[i] * 86400 + i
        elif i > 0:
            ts += 3600 * RNG.randint(3, 30)
        read = thread.read if i == 0 else True

        html_body: str | None = None
        # Leave Marisol's production-bug thread unquoted so `sweep.mjs` can test
        # appending a Gmail-style quote to its final message and `Copy to
        # Markdown without names` sees only the original message bodies.
        skip_quote = "production bug" in thread.subject.lower()
        if i > 0 and prev_sender is not None and prev_body is not None and not skip_quote:
            html_body = make_reply_html(
                body, prev_sender, prev_body, is_owner=(who == "me"), locale_code=locale_code
            )
        elif thread.html_style != "auto":
            html_body = render_styled_html(
                sender_name=s_name, sender_email=s_email, subject=subject, body=body,
                style=thread.html_style, locale_code=locale_code,
            )

        kwargs = dict(
            account=account,
            sender_name=s_name,
            sender_email=s_email,
            subject=subject,
            body=body,
            timestamp=ts,
            is_read=read,
            mailbox=thread.mailbox,
            category=thread.category,
            thread_id=thread_id,
            recipient_email=thread.sender_email if who == "me" else None,
        )
        if thread.cc:
            kwargs["cc"] = thread.cc
        if html_body is not None:
            kwargs["html_body"] = html_body
        if locale_code != "en":
            kwargs["locale_code"] = locale_code

        email_id = insert_email(conn, **kwargs)
        insert_tags(conn, email_id, subject, body, s_email)
        prev_sender, prev_body = s_name, body


def populate_conversations(conn: sqlite3.Connection, locale: Locale) -> None:
    groups: list[tuple[Account, list[Thread]]] = [
        (locale.work, locale.work_threads),
        (locale.personal, locale.personal_threads),
    ]
    if locale.calendar and locale.calendar_threads:
        groups.append((locale.calendar, locale.calendar_threads))
    for account, threads in groups:
        for thread in threads:
            _insert_thread(conn, account, thread, locale_code=locale.code)


def populate_prospect_requests(conn: sqlite3.Connection, locale: Locale) -> None:
    for name, email, subject, body, (year, month, day) in locale.prospects:
        email_id = insert_email(
            conn,
            account=locale.work,
            sender_name=name,
            sender_email=email,
            subject=subject,
            body=body,
            timestamp=epoch_for(year, month, day),
            is_read=True,
            mailbox="inbox",
            category="primary",
            locale_code=locale.code,
        )
        insert_tags(conn, email_id, subject, body, email, intent="introduction")


def populate_unclassified_leads(conn: sqlite3.Connection, locale: Locale) -> None:
    for name, email, subject, body, (year, month, day) in locale.unclassified_leads:
        insert_email(
            conn,
            account=locale.work,
            sender_name=name,
            sender_email=email,
            subject=subject,
            body=body,
            timestamp=epoch_for(year, month, day),
            is_read=True,
            mailbox="inbox",
            category="primary",
            locale_code=locale.code,
        )


def populate_support_emails(conn: sqlite3.Connection, locale: Locale) -> None:
    for name, email, subject, body, days_ago, read in locale.support:
        email_id = insert_email(
            conn,
            account=locale.work,
            sender_name=name,
            sender_email=email,
            subject=subject,
            body=body,
            timestamp=now_s() - days_ago * 86400,
            is_read=read,
            mailbox="inbox",
            category="primary",
            locale_code=locale.code,
        )
        insert_tags(conn, email_id, subject, body, email)


def populate_stats_digests(conn: sqlite3.Connection, locale: Locale) -> None:
    cfg = locale.stats
    if not cfg:
        return
    es = locale.code == "es"
    weeks = cfg["weeks"]
    weekly_dl = [180 + i * 38 + (i % 3) * 12 for i in range(weeks)]
    cumulative, running = [], 3850
    for v in weekly_dl:
        running += v
        cumulative.append(running)
    stars = [286 + i * 11 for i in range(weeks)]
    active = [1420 + i * 64 for i in range(weeks)]
    visitors = [840 + i * 47 for i in range(weeks)]
    for w in range(weeks):
        idx = weeks - 1 - w
        ts = now_s() - (3 + w * 7) * 86400
        date_label = datetime.fromtimestamp(ts, tz=timezone.utc).strftime("%Y-%m-%d")
        if es:
            subject = f"Estadísticas semanales de descargas y uso de EmailOps — semana del {date_label}"
            body = (
                f"Aquí tienes el informe semanal de crecimiento y descargas de EmailOps (semana del {date_label}).\n\n"
                f"Esta semana la app EmailOps se descargó {weekly_dl[idx]} veces (Codeberg + emailops.app), "
                f"alcanzando {cumulative[idx]} descargas acumuladas. Instalaciones activas estimadas: {active[idx]}. "
                f"Estrellas en Codeberg: {stars[idx]}. Visitas web (Plausible): {visitors[idx]}.\n\n"
                "En general, las descargas y los usuarios activos siguen creciendo semana a semana sin "
                "telemetría por usuario."
            )
        else:
            subject = f"EmailOps weekly download & usage stats — week of {date_label}"
            body = (
                f"Here's the weekly EmailOps growth and download report (week of "
                f"{date_label}).\n\n"
                f"This week the EmailOps app was downloaded {weekly_dl[idx]} times "
                f"(Codeberg releases + emailops.app), bringing total downloads to "
                f"{cumulative[idx]}. Estimated active installs: {active[idx]}. "
                f"Codeberg stars: {stars[idx]}. Website visitors (Plausible): "
                f"{visitors[idx]}.\n\n"
                "Overall, downloads, active users, and other stats continue to grow "
                "steadily week over week. These figures come from download counts "
                "and privacy-preserving Plausible analytics — no per-user tracking."
            )
        email_id = insert_email(
            conn,
            account=locale.work,
            sender_name=cfg["sender_name"],
            sender_email=cfg["sender_email"],
            subject=subject,
            body=body,
            timestamp=ts,
            is_read=True,
            mailbox="inbox",
            category="primary",
            locale_code=locale.code,
        )
        insert_tags(conn, email_id, subject, body, cfg["sender_email"])


def insert_calendar_events(conn: sqlite3.Connection, locale: Locale) -> None:
    """Seed the work calendar anchored to "now" (tomorrow 10:00 is always the
    next meeting). Attendee emails match the client contacts in WORK_THREADS."""
    owner = calendar_account(locale)
    me = owner.email
    now = now_s()
    conn.execute("DELETE FROM calendar_events WHERE account_id = ? AND calendar_id = 'demo-cal-work'", (owner.id,))
    conn.execute("DELETE FROM calendars WHERE account_id = ? AND id = 'demo-cal-work'", (owner.id,))
    conn.execute(
        """INSERT INTO calendars (id, account_id, provider_calendar_id, name, color, is_primary, access_role,
                                  is_visible, sort_order, created_at, updated_at)
           VALUES ('demo-cal-work', ?, 'primary', ?, '#1F6F8B', 1, 'owner', 1, 0, ?, ?)""",
        (owner.id, "Trabajo" if locale.code == "es" else "Work", now, now),
    )

    def local_at(days: int, hour: int, minute: int = 0) -> int:
        d = _dt.datetime.now().replace(hour=hour, minute=minute, second=0, microsecond=0)
        return int((d + _dt.timedelta(days=days)).timestamp())

    es = locale.code == "es"
    events = [
        (1, 10, 0, 60,
         "Planificación del sprint 6 — Faro Logistics" if es else "Sprint 6 planning — Faro Logistics",
         "Google Meet", ["marisol@farologistics.com", me]),
        (1, 16, 30, 30,
         "Revisión del PR #131 (Proton Bridge)" if es else "Proton Bridge PR #131 review",
         "", [me]),
        (2, 9, 30, 45,
         "Migración de analítica PrivacyHub — repaso de la propuesta" if es else "PrivacyHub analytics migration — proposal walkthrough",
         "Zoom", ["janos@privacyhub.eu", me]),
        (4, 12, 0, 60,
         "Bahía Studio — cierre de la factura de mayo" if es else "Bahía Studio — May milestone invoice sign-off",
         "", ["carla@bahiastudio.co", me]),
        (-1, 11, 0, 30,
         "Sincronización semanal de operaciones" if es else "Weekly ops sync",
         "Google Meet", [me]),
        (-3, 15, 0, 60,
         "Demo del sprint 5" if es else "Sprint 5 demo",
         "Google Meet", ["marisol@farologistics.com", me]),
    ]
    for i, (days, hour, minute, dur, title, location, attendees) in enumerate(events):
        start = local_at(days, hour, minute)
        conn.execute(
            """INSERT INTO calendar_events
               (id, account_id, provider_event_id, calendar_id, title, description, location, start_time, end_time,
                is_all_day, timezone, organizer, attendees_json, meeting_link, meeting_platform, status, html_link,
                notified_at, created_at, updated_at, recurring_event_id)
               VALUES (?, ?, ?, 'demo-cal-work', ?, ?, ?, ?, ?, 0, 'Europe/Madrid', ?, ?, ?, ?, 'confirmed', NULL,
                       NULL, ?, ?, NULL)""",
            (
                f"demo-evt-{i:02d}", owner.id, f"demo-evt-{i:02d}", title,
                "Demo event generated by scripts/generate_demo_db.py", location, start, start + dur * 60,
                me, json.dumps(attendees),
                "https://meet.example/demo" if location else None,
                "google_meet" if location == "Google Meet" else ("zoom" if location == "Zoom" else None),
                now, now,
            ),
        )


def insert_attachment_rules(conn: sqlite3.Connection, locale: Locale) -> dict[str, str]:
    now = now_s()
    by_sender: dict[str, str] = {}
    for name, sender_pat, subject_pat, filename_pat, tags in locale.attachment_rules:
        rule_id = demo_id("rule_", locale.work.id, name, sender_pat)
        conn.execute(
            """INSERT INTO attachment_rules
               (id, account_id, name, sender_email_pattern, subject_pattern,
                filename_pattern, tags_json, enabled, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?, ?)""",
            (rule_id, locale.work.id, name, sender_pat, subject_pat, filename_pat, json.dumps(tags), now, now),
        )
        if sender_pat:
            by_sender[sender_pat] = rule_id
    return by_sender


def populate_invoice_emails(
    conn: sqlite3.Connection,
    locale: Locale,
    rule_ids_by_sender: dict[str, str],
    demo_dir: Path,
) -> list[str]:
    inserted: list[str] = []
    items = expand_invoices(locale.invoice_templates, locale.code)
    account = locale.work
    now = now_s()
    months = INVOICE_MONTHS_ES if locale.code == "es" else INVOICE_MONTHS_EN

    for sender_name, sender_email, subject, body, category, filename, _hinted_size in items:
        month_label = _month_label_from_filename(filename, locale.code)
        month_num = months.index(month_label) + 1
        timestamp = epoch_for(2026, month_num, RNG.randint(2, 6))
        is_read = invoice_is_read(subject, locale.code, RNG.random())

        rel_path, real_size, total_val = _write_invoice_pdf(
            demo_dir, account.id, sender_name, month_label, locale.code
        )
        html_body = make_invoice_html(
            sender_name, subject, body, filename, total_val, locale_code=locale.code
        )

        email_id = insert_email(
            conn,
            account=account,
            sender_name=sender_name,
            sender_email=sender_email,
            subject=subject,
            body=body,
            timestamp=timestamp,
            is_read=is_read,
            mailbox="inbox",
            category=category,
            html_body=html_body,
            locale_code=locale.code,
        )
        insert_tags(conn, email_id, subject, body, sender_email)
        inserted.append(email_id)

        att_meta_id = demo_id("att_", email_id, filename)
        conn.execute(
            """INSERT INTO email_attachment_meta
               (id, email_id, account_id, provider_attachment_id, filename, mime_type,
                file_size, file_path, inline_data)
               VALUES (?, ?, ?, '', ?, 'application/pdf', ?, ?, NULL)""",
            (att_meta_id, email_id, account.id, filename, real_size, rel_path),
        )

        rule_id = rule_ids_by_sender.get(sender_email)
        if rule_id is not None:
            att_id = demo_id("att_", "view", email_id, filename)
            tags_row = conn.execute(
                "SELECT tags_json FROM attachment_rules WHERE id = ?",
                (rule_id,),
            ).fetchone()
            tags_json = tags_row[0] if tags_row else "[]"
            conn.execute(
                """INSERT INTO attachments
                   (id, account_id, email_id, rule_id, gmail_attachment_id, filename,
                    mime_type, file_size, file_path, tags_json, sender_email, subject,
                    email_timestamp, created_at)
                   VALUES (?, ?, ?, ?, '', ?, 'application/pdf', ?, ?, ?, ?, ?, ?, ?)""",
                (
                    att_id, account.id, email_id, rule_id, filename,
                    real_size, rel_path, tags_json, sender_email, subject, timestamp, now,
                ),
            )
    return inserted


def insert_sent_invoices(conn: sqlite3.Connection, locale: Locale, demo_dir: Path) -> None:
    spec = SENT_INVOICES[locale.code]
    account = locale.personal
    now = now_s()
    tags_json = json.dumps([spec.tag])
    rule_id = demo_id("rule_", account.id, spec.rule_name, account.email)
    conn.execute(
        """INSERT INTO attachment_rules
           (id, account_id, name, sender_email_pattern, subject_pattern,
            filename_pattern, tags_json, enabled, created_at, updated_at)
           VALUES (?, ?, ?, ?, NULL, ?, ?, 1, ?, ?)""",
        (rule_id, account.id, spec.rule_name, account.email, spec.filename_pattern, tags_json, now, now),
    )
    for invoice in spec.invoices:
        subject = spec.subject.format(number=invoice.number, period=invoice.period)
        body = spec.body.format(number=invoice.number, period=invoice.period, owner=account.name)
        timestamp = epoch_for(*invoice.date)
        filename = spec.filename.format(number=invoice.number)
        html_body = make_invoice_html(
            account.name, subject, body, filename, invoice.amount, locale_code=locale.code
        )
        email_id = insert_email(
            conn,
            account=account,
            sender_name=account.name,
            sender_email=account.email,
            subject=subject,
            body=body,
            timestamp=timestamp,
            is_read=True,
            mailbox="sent",
            category="primary",
            recipient_email=invoice.client_email,
            html_body=html_body,
            locale_code=locale.code,
        )
        insert_tags(conn, email_id, subject, body, account.email)

        year, month, day = invoice.date
        pdf = _build_invoice_pdf(
            account.name,
            [
                f"{spec.invoice_label}: {invoice.number}",
                f"{spec.issue_label}: {year:04d}-{month:02d}-{day:02d}",
                f"{spec.bill_to_label}: {invoice.client_name} — {invoice.client_email}",
            ],
            [(spec.line_item.format(period=invoice.period), invoice.amount)],
            spec.total_label,
            invoice.amount,
        )
        rel_path = f"attachments/{account.id}/{demo_id('', account.id, invoice.number, length=32)}.pdf"
        abs_path = demo_dir / rel_path
        abs_path.parent.mkdir(parents=True, exist_ok=True)
        abs_path.write_bytes(pdf)

        conn.execute(
            """INSERT INTO email_attachment_meta
               (id, email_id, account_id, provider_attachment_id, filename, mime_type,
                file_size, file_path, inline_data)
               VALUES (?, ?, ?, '', ?, 'application/pdf', ?, ?, NULL)""",
            (demo_id("att_", email_id, filename), email_id, account.id, filename, len(pdf), rel_path),
        )
        conn.execute(
            """INSERT INTO attachments
               (id, account_id, email_id, rule_id, gmail_attachment_id, filename,
                mime_type, file_size, file_path, tags_json, sender_email, subject,
                email_timestamp, created_at)
               VALUES (?, ?, ?, ?, '', ?, 'application/pdf', ?, ?, ?, ?, ?, ?, ?)""",
            (
                demo_id("att_", "view", email_id, filename),
                account.id, email_id, rule_id, filename,
                len(pdf), rel_path, tags_json, account.email, subject, timestamp, now,
            ),
        )


def insert_attachments_meta(conn: sqlite3.Connection, locale: Locale, demo_dir: Path | None = None) -> None:
    """Attach a real generated PDF on disk for non-invoice attachments (such as
    Carla's `project-brief.pdf`) so clicking them in a live demo opens cleanly."""
    for subject_like, filename, size in locale.attachments:
        rows = conn.execute(
            """SELECT id, account_id FROM emails
               WHERE subject LIKE ? LIMIT 6""",
            (subject_like,),
        ).fetchall()
        for email_id, account_id in rows:
            att_id = demo_id("att_", email_id, filename)
            rel_path: str | None = None
            real_size = size
            if demo_dir is not None and filename == "project-brief.pdf":
                rel_path, real_size = _write_project_brief_pdf(demo_dir, account_id, email_id, locale.code)
            conn.execute(
                """INSERT INTO email_attachment_meta
                   (id, email_id, account_id, provider_attachment_id, filename, mime_type,
                    file_size, file_path, inline_data)
                   VALUES (?, ?, ?, '', ?, 'application/pdf', ?, ?, NULL)""",
                (att_id, email_id, account_id, filename, real_size, rel_path),
            )


def fill_message_sizes(conn: sqlite3.Connection) -> None:
    conn.execute(
        """UPDATE emails SET size_bytes =
             COALESCE((SELECT LENGTH(CAST(b.body AS BLOB)) FROM email_bodies b WHERE b.email_id = emails.id), 0)
             + ?
             + COALESCE((SELECT SUM(m.file_size) * 4 / 3 FROM email_attachment_meta m
                         WHERE m.email_id = emails.id), 0)""",
        (DEMO_HEADER_BYTES,),
    )


def insert_pending_tasks(conn: sqlite3.Connection, locale: Locale) -> None:
    now = now_s()
    work = locale.work.id
    candidate_rows = conn.execute(
        """SELECT id, thread_id FROM emails
           WHERE account_id = ? AND mailbox = 'inbox'
           ORDER BY timestamp DESC LIMIT 30""",
        (work,),
    ).fetchall()

    for i, (title, detail, priority, company, due_at) in enumerate(locale.tasks):
        src_email_id, src_thread_id = (candidate_rows[i] if i < len(candidate_rows) else (None, None))
        conn.execute(
            """INSERT INTO pending_tasks
               (id, account_id, title, detail, source, source_email_id, source_thread_id,
                assignee, status, priority, due_at, completed_at, created_at, updated_at, company)
               VALUES (?, ?, ?, ?, 'extracted', ?, ?, 'me', 'open', ?, ?, NULL, ?, ?, ?)""",
            (
                demo_id("task_", work, title),
                work, title, detail, src_email_id, src_thread_id,
                priority, due_at, now, now, company,
            ),
        )


def insert_thread_states(conn: sqlite3.Connection, locale: Locale) -> int:
    now = now_s()
    rows = []
    for account in (locale.work, locale.personal):
        rows += conn.execute(
            """SELECT e.account_id, e.thread_id,
                      MAX(CASE WHEN e.sender_email != ?2 THEN e.timestamp END) AS last_in,
                      MAX(CASE WHEN e.sender_email = ?2 THEN e.timestamp END) AS last_out,
                      MAX(e.timestamp) AS last_touched,
                      MIN(e.subject) AS subject,
                      GROUP_CONCAT(DISTINCT e.sender_email) AS participants
               FROM emails e
               WHERE e.is_deleted = 0 AND e.category = 'primary' AND e.mailbox = 'inbox'
                 AND e.account_id = ?1
               GROUP BY e.account_id, e.thread_id""",
            (account.id, account.email),
        ).fetchall()
    own = {locale.work.email, locale.personal.email}
    n = 0
    for account_id, thread_id, last_in, last_out, last_touched, subject, participants in rows:
        people = [p for p in (participants or "").split(",") if p and p not in own and not p.startswith("metrics@")]
        if not people:
            continue
        awaiting = "user" if (last_out or 0) < (last_in or 0) else "them"
        conn.execute(
            """INSERT OR REPLACE INTO thread_states
               (account_id, thread_id, awaiting, last_inbound_at, last_outbound_at, last_touched_at,
                summary, commitment, deadline_at, participants_json, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, NULL, NULL, ?, ?)""",
            (account_id, thread_id, awaiting, last_in, last_out, last_touched, subject, json.dumps(people), now),
        )
        n += 1
    return n


def insert_verification_fixtures(conn: sqlite3.Connection, locale: Locale, demo_dir: Path) -> int:
    return _insert_verification_fixtures(
        conn, locale, demo_dir, insert_email_fn=insert_email, insert_tags_fn=insert_tags
    )


def _insert_memory_fact(
    conn: sqlite3.Connection,
    locale: Locale,
    subject_kind: str,
    subject_key: str,
    fact: str,
    company: str,
    last_used_at: int,
    *,
    status: str = "promoted",
    confidence: float = 0.9,
    score: float = 1.0,
) -> None:
    """One memory fact plus its rowid-aligned `memory_facts_fts` row (V047)."""
    now = now_s()
    fact_id = demo_id("fact_", locale.work.id, subject_kind, subject_key, fact)
    cur = conn.execute(
        """INSERT INTO memory_facts
           (id, account_id, subject_kind, subject_key, fact, source, source_email_id,
            confidence, score, status, last_used_at, created_at, updated_at,
            domain, vigency, company)
           VALUES (?, ?, ?, ?, ?, 'extraction', NULL, ?, ?, ?,
                   ?, ?, ?, NULL, NULL, ?)""",
        (fact_id, locale.work.id, subject_kind, subject_key, fact, confidence, score, status,
         last_used_at, now, now, company),
    )
    fact_rowid = cur.lastrowid
    conn.execute(
        "INSERT INTO memory_facts_fts (rowid, fact_id, fact, subject_key) VALUES (?, ?, ?, ?)",
        (fact_rowid, fact_id, fact, subject_key),
    )


def append_memory_facts(conn: sqlite3.Connection, locale: Locale) -> int:
    added = 0
    for subject_kind, subject_key, fact, company in locale.memory_facts:
        if conn.execute("SELECT 1 FROM memory_facts WHERE fact = ? LIMIT 1", (fact,)).fetchone():
            continue
        _insert_memory_fact(conn, locale, subject_kind, subject_key, fact, company, now_s())
        added += 1
    return added


def insert_memory_facts(conn: sqlite3.Connection, locale: Locale) -> None:
    for subject_kind, subject_key, fact, company in locale.memory_facts:
        _insert_memory_fact(conn, locale, subject_kind, subject_key, fact, company, now_s() - 86400)


def insert_showcase(conn: sqlite3.Connection, locale: Locale) -> None:
    """Seed all Tier 2 v0.7 showcase features (idempotent, zero RNG draws)."""
    insert_showcase_lenses(conn, locale, insert_email_fn=insert_email, insert_tags_fn=insert_tags)
    insert_custom_folders(conn, locale, insert_email_fn=insert_email, insert_tags_fn=insert_tags)
    insert_snoozed_threads(conn, locale, insert_email_fn=insert_email, insert_tags_fn=insert_tags)
    insert_scheduled_outbox(conn, locale)
    insert_signatures(conn, locale)
    insert_junk_and_sender_controls(conn, locale, insert_email_fn=insert_email, insert_tags_fn=insert_tags)
    insert_attachment_rule_suggestions(conn, locale)
    insert_productivity_showcase(conn, locale, insert_memory_fact_fn=_insert_memory_fact)
    insert_calendar_showcase(conn, locale)


def append_missing(conn: sqlite3.Connection, locale: Locale, demo_dir: Path) -> dict[str, int]:
    added = {"threads": 0, "facts": 0}
    for account, threads in ((locale.work, locale.work_threads), (locale.personal, locale.personal_threads)):
        for thread in threads:
            exists = conn.execute(
                "SELECT 1 FROM emails WHERE account_id = ? AND sender_email = ? AND subject = ? LIMIT 1",
                (account.id, thread.sender_email if thread.msgs[0][0] == "them" else account.email, thread.subject),
            ).fetchone()
            if exists:
                continue
            _insert_thread(conn, account, thread, locale_code=locale.code)
            added["threads"] += 1
    added["facts"] = append_memory_facts(conn, locale)
    added["threads"] += insert_verification_fixtures(conn, locale, demo_dir)
    added["chats"] = insert_demo_chat(conn, locale)
    added["thread_states"] = insert_thread_states(conn, locale)
    insert_showcase(conn, locale)
    return added


# ──────────────────────────────────────────────────────────────────────────────
# Entry point
# ──────────────────────────────────────────────────────────────────────────────

def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prod-db", type=Path, default=None,
                        help="Copy the schema from this existing DB instead of running this "
                             "checkout's migrations (default: run the migrations)")
    parser.add_argument("--demo-db", type=Path, default=None,
                        help=f"Demo DB output path (default depends on --lang: "
                             f"{DEFAULT_DEMO_DB} for en, {DEFAULT_DEMO_DB_ES} for es)")
    parser.add_argument("--lang", choices=["en", "es"], default="en",
                        help="Locale to generate (default: en)")
    parser.add_argument("--append", action="store_true",
                        help="Add to an existing demo DB the threads and memory facts it lacks (matched by "
                             "sender + subject / fact text); leaves everything else, including ids, alone")
    parser.add_argument("--refresh-calendar", action="store_true",
                        help="Re-anchor demo calendar events, snoozed threads and scheduled outbox sends "
                             "to now in an existing demo DB; everything else is left alone")
    return parser


def main() -> int:
    args = build_parser().parse_args()

    locale = get_locale(args.lang)
    demo_db = args.demo_db or (DEFAULT_DEMO_DB if args.lang == "en" else DEFAULT_DEMO_DB_ES)
    demo_dir = demo_db.parent

    if args.append:
        if not demo_db.exists():
            print(f"[demo-db] no demo DB at {demo_db}; run without --append first", file=sys.stderr)
            return 1
        conn = sqlite3.connect(str(demo_db))
        conn.execute("PRAGMA foreign_keys = ON")
        try:
            with conn:
                added = append_missing(conn, locale, demo_dir)
                fill_message_sizes(conn)
        finally:
            conn.close()
        print(
            f"[demo-db] appended {added['threads']} threads, {added['facts']} memory facts, "
            f"{added.get('chats', 0)} chats; {added['thread_states']} thread states refreshed in {demo_db}"
        )
        return 0

    if args.refresh_calendar:
        if not demo_db.exists():
            print(f"[demo-db] no demo DB at {demo_db}; run without --refresh-calendar first", file=sys.stderr)
            return 1
        conn = sqlite3.connect(str(demo_db))
        conn.execute("PRAGMA foreign_keys = ON")
        try:
            with conn:
                insert_calendar_events(conn, locale)
                insert_calendar_showcase(conn, locale)
                refresh_snoozed_and_outbox(conn, locale)
        finally:
            conn.close()
        print(f"[demo-db] calendar, snoozes & scheduled outbox re-anchored to now in {demo_db}")
        return 0

    print(f"[demo-db] lang:          {args.lang}")
    print(f"[demo-db] schema source: {args.prod_db or 'migrations of this checkout'}")
    print(f"[demo-db] writing to:    {demo_db}")

    if args.prod_db is not None:
        copy_schema(args.prod_db, demo_db)
    else:
        version = migrate_schema(demo_db)
        print(f"[demo-db] schema at migration V{version:03d}")

    att_root = demo_dir / "attachments"
    if att_root.exists():
        shutil.rmtree(att_root)

    conn = sqlite3.connect(str(demo_db))
    conn.execute("PRAGMA foreign_keys = ON")
    try:
        with conn:
            insert_accounts(conn, locale)
            insert_ai_config(conn)
            insert_preferences(conn, locale)
            rule_ids = insert_attachment_rules(conn, locale)
            populate_conversations(conn, locale)
            populate_prospect_requests(conn, locale)
            populate_unclassified_leads(conn, locale)
            populate_support_emails(conn, locale)
            populate_stats_digests(conn, locale)
            populate_invoice_emails(conn, locale, rule_ids, demo_dir)
            insert_attachments_meta(conn, locale, demo_dir)
            insert_verification_fixtures(conn, locale, demo_dir)
            insert_demo_chat(conn, locale)
            insert_pending_tasks(conn, locale)
            insert_memory_facts(conn, locale)
            insert_thread_states(conn, locale)
            insert_calendar_events(conn, locale)
            # Last before showcase/sizes, so no upstream RNG draw moves: see SENT_INVOICES.
            insert_sent_invoices(conn, locale, demo_dir)
            insert_showcase(conn, locale)
            fill_message_sizes(conn)
        n = conn.execute("SELECT COUNT(*) FROM emails").fetchone()[0]
        threads = conn.execute("SELECT COUNT(DISTINCT thread_id) FROM emails").fetchone()[0]
        print(f"[demo-db] inserted {n} emails across {threads} threads")
        print(f"[demo-db] accounts: {[a.email for a in demo_accounts(locale)]}")
    finally:
        conn.close()

    print("\n[demo-db] done. Launch with:")
    print("  make demo" if args.lang == "en" else "  make demo-es")
    return 0


if __name__ == "__main__":
    sys.exit(main())
