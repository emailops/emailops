"""Shared data structures, deterministic IDs, and time helpers for demo data."""
from __future__ import annotations

import hashlib
import random
import time
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path

HOME = Path.home()
REPO_ROOT = Path(__file__).resolve().parent.parent.parent
MIGRATIONS_DIR = REPO_ROOT / "src-tauri" / "migrations"
DEFAULT_DEMO_DIR = HOME / "Library/Application Support/com.emailops.app-demo"
DEFAULT_DEMO_DB = DEFAULT_DEMO_DIR / "emailops.db"
# Spanish demo lives in its own data dir so it never clobbers the English one
# and can be launched independently from `make demo-es`.
DEFAULT_DEMO_DIR_ES = HOME / "Library/Application Support/com.emailops.app-demo-es"
DEFAULT_DEMO_DB_ES = DEFAULT_DEMO_DIR_ES / "emailops.db"

RNG = random.Random(42)  # deterministic demo data

# Palette order of `accounts.color` (V040): one colour per demo account.
ACCOUNT_COLORS = ("blue", "emerald", "amber", "purple", "rose", "cyan", "indigo", "orange")

# Rough size of a message's headers, added to the body for the demo's sizes.
DEMO_HEADER_BYTES = 2000


def demo_id(prefix: str, *key_parts: object, length: int = 12) -> str:
    """A content-addressed row id: the same row always gets the same id.

    Every id here used to come from `uuid.uuid4()`, which reads `os.urandom`
    and ignores the seed above — so each `make demo-db` re-keyed the whole
    mailbox and any id an eval case had pinned silently stopped matching.

    Hashing the row's own natural key means adding, removing or reordering
    other rows leaves this one's id untouched. Keys must be unique per table —
    a collision surfaces immediately as a PRIMARY KEY violation rather than as
    a silently merged row.
    """
    raw = "\x1f".join(str(p) for p in key_parts)
    digest = hashlib.blake2b(raw.encode("utf-8"), digest_size=16).hexdigest()
    return f"{prefix}{digest[:length]}"


def now_s() -> int:
    """Current Unix epoch in seconds (matching provider sync scale)."""
    return int(time.time())


def now_plus_days(days: int) -> int:
    """Unix epoch in seconds, offset by `days` (negative = past)."""
    return int(time.time()) + days * 86400


def epoch_for(year: int, month: int, day: int) -> int:
    """Unix epoch seconds for a fixed calendar date (UTC midday). Used for the
    date-anchored demo content (2025 prospect leads, Q1 invoices) so
    date-filtered queries are answerable regardless of when the DB is built."""
    return int(datetime(year, month, day, 12, 0, tzinfo=timezone.utc).timestamp())


@dataclass
class Account:
    id: str
    provider: str
    email: str
    name: str


@dataclass
class Thread:
    sender_name: str
    sender_email: str
    subject: str
    category: str
    msgs: list[tuple[str, str]]   # (who, body); who in {"them", "me"}
    mailbox: str = "inbox"
    days_ago: int = 7
    read: bool = True
    # Per-message age in days, one per msg, for exchanges that span months
    # (the default spaces replies a few hours apart from `days_ago`).
    msg_days_ago: list[int] | None = None
    # Optional CC addresses shared across messages in this thread (e.g. group threads).
    cc: list[str] = field(default_factory=list)
    # Optional HTML style hint: "plain" | "newsletter" | "notification" | "invoice".
    # Only affects `email_bodies.body` (HTML); plain `body` stays untouched so
    # content-addressed `demo_id()` hashes and FTS never change.
    html_style: str = "auto"


@dataclass
class SentInvoice:
    client_name: str
    client_email: str
    number: str
    period: str
    date: tuple[int, int, int]
    amount: str


@dataclass
class SentInvoices:
    rule_name: str
    filename_pattern: str
    tag: str
    filename: str
    subject: str
    body: str
    line_item: str
    invoice_label: str
    issue_label: str
    bill_to_label: str
    total_label: str
    invoices: list[SentInvoice]


@dataclass
class Locale:
    code: str                      # "en" | "es"
    work: Account
    personal: Account
    invoice_templates: list[tuple[str, str, str, str, str, int, str, int]]
    user_first_name: str
    sent_subject_prefix: str
    tasks: list[tuple[str, str | None, str, str | None, int | None]]
    memory_facts: list[tuple[str, str, str, str]]
    # `(subject_like, filename, file_size)` — non-invoice attachments derived from subjects.
    attachments: list[tuple[str, str, int]]
    # `(name, sender_email_pattern, subject_pattern, filename_pattern, tags)`
    attachment_rules: list[tuple[str, str | None, str | None, str | None, list[str]]]
    ai_output_language: str        # "English" | "Spanish"
    work_threads: list[Thread] = field(default_factory=list)
    personal_threads: list[Thread] = field(default_factory=list)
    calendar_threads: list[Thread] = field(default_factory=list)
    prospects: list = field(default_factory=list)
    unclassified_leads: list = field(default_factory=list)
    support: list = field(default_factory=list)
    stats: dict | None = None
    # Extra Gmail account that owns the demo calendar when `work` is IMAP (which
    # cannot have a calendar). None when `work` already supports calendars.
    calendar: Account | None = None


def demo_accounts(locale: Locale) -> list[Account]:
    return [locale.work, locale.personal] + ([locale.calendar] if locale.calendar else [])


def calendar_account(locale: Locale) -> Account:
    return locale.calendar or locale.work
