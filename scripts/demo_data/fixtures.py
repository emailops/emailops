"""Verification fixtures and saved demo chat conversations (EN & ES)."""
from __future__ import annotations

import base64
import json
import sqlite3
from pathlib import Path
from typing import Callable

from .render import _build_docx, _build_text_pdf, _msa_clauses
from .types import REPO_ROOT, Locale, demo_id, now_s

# ──────────────────────────────────────────────────────────────────────────────
# Verification fixtures
#
# Rows the UI sweep (`.claude/skills/verify-emailops/scripts/sweep.mjs`) and the
# chat evals (`src-tauri/evals/chat/cases/retrieval_exclusions.yaml`,
# `open_document.yaml`) are written against. Every address is on the reserved
# `.example` TLD. Keyed by content like everything else, and skipped when
# already present, so both a rebuild and `--append` leave one copy with the
# same ids.
# ──────────────────────────────────────────────────────────────────────────────

FIXTURE_TRASHED_SUBJECT = "Larkspur Freight renewal quote"
FIXTURE_JUNK_SUBJECT = "Tessellate Hosting: payment failed, plan suspended"
FIXTURE_REMOTE_IMAGE_SUBJECT = "Harborlight Weekly: shipping notes"
FIXTURE_ATTACHMENT_FILENAME = "larkspur-renewal-terms.html"
FIXTURE_SHORTCUT_FILENAME = "larkspur-client-portal.webloc"
FIXTURE_IMAGE_FILENAME = "larkspur-dock-photo.png"
# A real 48x32 PNG (flat slate blue), so the image viewer decodes it.
FIXTURE_IMAGE_PNG_B64 = (
    "iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxLAAAAN0lEQVR4nO3OQQ0AMAgEMGQjAiVTORccjyYV0Op5p1R8ICQkJJQeCAkJ"
    "CaUHQkJCQumBkJDQsg+AVxSX8/T1ZwAAAABJRU5ErkJggg=="
)
FIXTURE_TABLE_DRAFT_SUBJECT = "Milestone dates (table)"
FIXTURE_STARRED_SUBJECT = "Corrected Larkspur Freight renewal quote"
FIXTURE_ARCHIVED_SUBJECT = "Studio key handover confirmed"
FIXTURE_LENS_NAME = "Renewal quotes"
FIXTURE_LONG_PDF_SUBJECT = "Larkspur Freight master services agreement"
FIXTURE_LONG_PDF_FILENAME = "larkspur-master-services-agreement.pdf"
FIXTURE_DOCX_SUBJECT = "Kickoff minutes: dispatch portal"
FIXTURE_DOCX_FILENAME = "larkspur-kickoff-minutes.docx"
DOCX_MIME = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"

DEMO_CHAT_FIXTURE = REPO_ROOT / "scripts" / "demo_fixtures" / "chat_reasoning_en.json"
DEMO_CHAT_FIXTURE_ES = REPO_ROOT / "scripts" / "demo_fixtures" / "chat_reasoning_es.json"
DEMO_CHAT_SENDER = "marisol@farologistics.com"
DEMO_CHAT_SUBJECT = "Re: Production bug: orders stuck in 'processing'"
DEMO_CHAT_SUBJECT_ES = "Re: Error en producción: pedidos atascados en 'processing'"


def insert_verification_fixtures(
    conn: sqlite3.Connection,
    locale: Locale,
    demo_dir: Path,
    *,
    insert_email_fn: Callable,
    insert_tags_fn: Callable,
) -> int:
    """Seed the verification rows into the work account. Returns how many
    emails were added (0 when they were all there already)."""
    account = locale.work
    es = locale.code == "es"
    now = now_s()
    added = 0

    def email(
        sender_name: str,
        sender_email: str,
        subject: str,
        body: str,
        days_ago: int,
        html_body: str | None = None,
        mailbox: str = "inbox",
    ) -> tuple[str, bool]:
        email_id = demo_id("demo_", account.id, sender_email, subject, mailbox, body, length=16)
        if conn.execute("SELECT 1 FROM emails WHERE id = ?", (email_id,)).fetchone():
            return email_id, False
        insert_email_fn(
            conn,
            account=account,
            sender_name=sender_name,
            sender_email=sender_email,
            subject=subject,
            body=body,
            timestamp=now - days_ago * 86400,
            is_read=True,
            mailbox=mailbox,
            category="primary",
            html_body=html_body,
        )
        insert_tags_fn(conn, email_id, subject, body, sender_email)
        return email_id, True

    # Localized copy for ES while preserving exact EN strings for evals & sweep.
    trashed_subj = "Presupuesto de renovación Larkspur Freight" if es else FIXTURE_TRASHED_SUBJECT
    trashed_body = (
        "Hola Ulises,\n\nEl presupuesto de renovación para el contrato de soporte de "
        "Larkspur Freight es de 3100 EUR por doce meses.\n\nInes"
        if es else
        "Hi Ulises,\n\nThe renewal quote for the Larkspur Freight support retainer is 3100 EUR "
        "for twelve months.\n\nInes"
    )
    starred_subj = "Presupuesto de renovación corregido — Larkspur Freight" if es else FIXTURE_STARRED_SUBJECT
    starred_body = (
        "Hola Ulises,\n\nDisculpa, mi mensaje anterior tenía una cifra incorrecta; puedes borrarlo. "
        "El presupuesto de renovación para el soporte de Larkspur Freight es de 4200 EUR por doce meses. "
        "Adjunto las condiciones como página web.\n\nInes"
        if es else
        "Hi Ulises,\n\nApologies, my earlier message had the wrong figure, please delete it. The renewal "
        "quote for the Larkspur Freight support retainer is 4200 EUR for twelve months. The terms are "
        "attached as a web page.\n\nInes"
    )
    lens_name = "Presupuestos de renovación" if es else FIXTURE_LENS_NAME

    trashed_id, new = email("Ines Okafor", "ines@larkspur-freight.example", trashed_subj, trashed_body, 9)
    added += new
    conn.execute("UPDATE emails SET is_deleted = 1 WHERE id = ?", (trashed_id,))
    quote_id, new = email("Ines Okafor", "ines@larkspur-freight.example", starred_subj, starred_body, 8)
    added += new
    conn.execute("UPDATE emails SET is_starred = 1 WHERE id = ?", (quote_id,))

    lens_id = demo_id("lens_", account.id, lens_name)
    conn.execute(
        """INSERT OR IGNORE INTO lenses (id, name, account_id, scope_json, schema_json, prompt_text, created_at,
                                         updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?)""",
        (
            lens_id,
            lens_name,
            account.id,
            json.dumps({
                "accountIds": [account.id],
                "senderEmails": ["ines@larkspur-freight.example"],
                "query": "presupuesto renovación" if es else "renewal quote",
            }),
            json.dumps({"columns": [
                {"key": "vendor", "label": "Proveedor" if es else "Vendor", "type": "string",
                 "description": "Quién envió el presupuesto" if es else "Who sent the quote"},
                {"key": "quote_eur", "label": "Importe (EUR)" if es else "Quote (EUR)", "type": "number",
                 "description": "Importe presupuestado en EUR" if es else "The quoted price in EUR"},
            ]}),
            ("Extrae el proveedor y el importe presupuestado de un correo de renovación."
             if es else "Extract the vendor and the quoted price from a renewal quote."),
            now,
            now,
        ),
    )
    for row_email, amount in ((trashed_id, 3100), (quote_id, 4200)):
        conn.execute(
            """INSERT OR IGNORE INTO lens_rows (lens_id, email_id, account_id, extracted_json, prompt_version,
                                                email_timestamp, extracted_at)
               SELECT ?, id, account_id, ?, 1, timestamp, ? FROM emails WHERE id = ?""",
            (lens_id, json.dumps({"vendor": "Larkspur Freight", "quote_eur": amount}), now, row_email),
        )

    # Real renewal notice + lookalike user-marked as junk.
    _, new = email(
        "Tessellate Hosting", "billing@tessellate-hosting.example",
        "Tu plan de Tessellate Hosting se renueva en marzo" if es else "Your Tessellate Hosting plan renews in March",
        ("Hola Ulises,\n\nTu plan Tessellate Hosting Studio se renueva el 14 de marzo a 89 EUR al mes. "
         "No hace falta hacer nada.\n\nTessellate Hosting"
         if es else
         "Hello Ulises,\n\nYour Tessellate Hosting Studio plan renews on 14 March at 89 EUR per month. "
         "No action is needed.\n\nTessellate Hosting"),
        6,
    )
    added += new
    junk_id, new = email(
        "Tessellate Hosting Billing", "billing@tessellate-hosting-secure.example",
        "Tessellate Hosting: pago fallido, plan suspendido" if es else FIXTURE_JUNK_SUBJECT,
        ("Tu plan de Tessellate Hosting ha sido suspendido. Paga hoy los 640 EUR pendientes en "
         "http://tessellate-hosting-secure.example/pay para restaurar el servicio."
         if es else
         "Your Tessellate Hosting plan has been suspended. Pay the outstanding 640 EUR today at "
         "http://tessellate-hosting-secure.example/pay to restore service."),
        5,
    )
    added += new
    conn.execute(
        """INSERT OR IGNORE INTO email_junk
           (email_id, account_id, spam_score, phish_score, gray_score, band, primary_kind, reasons_json,
            method, model_version, scored_at, user_override, overridden_at)
           VALUES (?, ?, 0.2, 0.55, 0.0, 'uncertain', 'phishing', '[]', 'deterministic', 0, ?, 'junk', ?)""",
        (junk_id, account.id, now, now),
    )
    conn.execute(
        "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at) "
        "VALUES (?, 'junk', 'phishing', NULL, ?)",
        (junk_id, now),
    )

    # Remote-image newsletter with RFC 8058 one-click unsubscribe headers.
    newsletter = (
        "Esta semana: retrasos aduaneros en dos puertos del norte y nuevas tarifas para carga refrigerada."
        if es else
        "This week: customs delays at two northern ports, and a new rate card for refrigerated freight."
    )
    newsletter_id, new = email(
        "Harborlight Weekly", "news@harborlight-weekly.example",
        "Harborlight Weekly: notas de envío" if es else FIXTURE_REMOTE_IMAGE_SUBJECT,
        newsletter, 3,
        html_body='<div style="font-family: sans-serif; font-size: 14px;">'
                  '<img src="https://images.harborlight-weekly.example/header.png" alt="Harborlight Weekly" '
                  f'width="600" height="120"><p>{newsletter}</p></div>',
    )
    added += new
    conn.execute(
        """INSERT OR IGNORE INTO email_headers
           (email_id, account_id, from_raw, list_id, list_unsubscribe, list_unsubscribe_post, precedence,
            received_count, captured_at)
           VALUES (?, ?, ?, ?, ?, 'List-Unsubscribe=One-Click', 'bulk', 1, ?)""",
        (
            newsletter_id, account.id, "Harborlight Weekly <news@harborlight-weekly.example>",
            "<weekly.harborlight-weekly.example>",
            "<https://harborlight-weekly.example/unsubscribe?u=demo-reader>, "
            "<mailto:unsubscribe@harborlight-weekly.example?subject=unsubscribe>",
            now,
        ),
    )

    # Archived message (Archive view + Move to Inbox).
    _, new = email(
        "Recepción" if es else "Front Desk",
        "frontdesk@quayside-studios.example",
        "Entrega de llaves del estudio confirmada" if es else FIXTURE_ARCHIVED_SUBJECT,
        ("Hola Ulises,\n\nEsta mañana se entregó la llave de repuesto del estudio y quedó firmado el "
         "registro. No hace falta nada más.\n\nRecepción"
         if es else
         "Hi Ulises,\n\nThe spare studio key was handed over this morning and the register is "
         "signed. Nothing else needed.\n\nFront Desk"),
        12,
        mailbox="archive",
    )
    added += new

    # Inline HTML, on-disk .webloc shortcut, and inline PNG lightbox image.
    page = (
        "<!doctype html><html><body><p>Larkspur Freight renewal terms (synthetic).</p>"
        '<img src="https://images.larkspur-freight.example/terms-header.png" alt="Larkspur Freight" '
        'width="400" height="60"></body></html>\n'
    )
    shortcut = (
        '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>URL</key>'
        "<string>https://example.com/</string></dict></plist>\n"
    )
    relative = f"attachments/{account.id}/{demo_id('', quote_id, FIXTURE_SHORTCUT_FILENAME, length=32)}.webloc"
    stored = demo_dir / relative
    if not stored.is_file():
        stored.parent.mkdir(parents=True, exist_ok=True)
        stored.write_text(shortcut, encoding="utf-8")
    for filename, mime_type, provider_id, size, file_path, inline_data in (
        (FIXTURE_ATTACHMENT_FILENAME, "text/html", f"INLINE::{FIXTURE_ATTACHMENT_FILENAME}", len(page), None,
         base64.b64encode(page.encode("utf-8")).decode("ascii")),
        (FIXTURE_SHORTCUT_FILENAME, "application/octet-stream", "", len(shortcut), relative, None),
        (FIXTURE_IMAGE_FILENAME, "image/png", f"INLINE::{FIXTURE_IMAGE_FILENAME}",
         len(base64.b64decode(FIXTURE_IMAGE_PNG_B64)), None, FIXTURE_IMAGE_PNG_B64),
    ):
        conn.execute(
            """INSERT OR IGNORE INTO email_attachment_meta
               (id, email_id, account_id, provider_attachment_id, filename, mime_type, file_size, file_path,
                inline_data)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)""",
            (demo_id("att_", quote_id, filename), quote_id, account.id, provider_id, filename, mime_type, size,
             file_path, inline_data),
        )

    # Multi-page contract PDF stored on disk.
    msa_id, new = email(
        "Ines Okafor", "ines@larkspur-freight.example",
        "Contrato marco de servicios — Larkspur Freight" if es else FIXTURE_LONG_PDF_SUBJECT,
        ("Hola Ulises,\n\nTe adjunto el contrato marco de servicios firmado para el soporte mensual. "
         "Guárdalo con tu documentación.\n\nInes"
         if es else
         "Hi Ulises,\n\nAttached is the signed master services agreement for the support retainer. "
         "Keep it with your records.\n\nInes"),
        7,
    )
    added += new
    msa = _build_text_pdf("Master Services Agreement", _msa_clauses())
    msa_rel = f"attachments/{account.id}/{demo_id('', msa_id, FIXTURE_LONG_PDF_FILENAME, length=32)}.pdf"
    (demo_dir / msa_rel).parent.mkdir(parents=True, exist_ok=True)
    (demo_dir / msa_rel).write_bytes(msa)
    conn.execute(
        """INSERT OR IGNORE INTO email_attachment_meta
           (id, email_id, account_id, provider_attachment_id, filename, mime_type, file_size, file_path,
            inline_data)
           VALUES (?, ?, ?, '', ?, 'application/pdf', ?, ?, NULL)""",
        (demo_id("att_", msa_id, FIXTURE_LONG_PDF_FILENAME), msa_id, account.id, FIXTURE_LONG_PDF_FILENAME,
         len(msa), msa_rel),
    )

    # Kickoff minutes as a Word (.docx) document stored on disk.
    minutes_id, new = email(
        "Ines Okafor", "ines@larkspur-freight.example",
        "Acta de arranque: portal de envíos" if es else FIXTURE_DOCX_SUBJECT,
        ("Hola Ulises,\n\nTe adjunto el acta de la reunión de arranque del martes, con las tareas "
         "y el alcance acordado.\n\nInes"
         if es else
         "Hi Ulises,\n\nThe minutes from Tuesday's kickoff are attached, with the action items "
         "and what we agreed on scope.\n\nInes"),
        5,
    )
    added += new
    minutes = _build_docx(
        "Kickoff meeting minutes: Larkspur Freight dispatch portal",
        [
            "Attendees: Ines Okafor (Larkspur Freight) and Ulises (EmailOps Labs).",
            "Scope: a dispatch board for the Rotterdam depot, with carrier status pulled from the carriers' APIs.",
            "Budget: the work is a fixed fee capped at EUR 8,400, invoiced in two halves.",
            "The portal goes live on 14 April 2026, after two weeks of user acceptance testing.",
        ],
        [
            ["Action item", "Owner", "Due"],
            ["Share the carrier API keys", "Ines Okafor", "3 March 2026"],
            ["Deliver the dispatch board prototype", "Ulises", "17 March 2026"],
            ["Book the user acceptance testing slots", "Ines Okafor", "24 March 2026"],
        ],
    )
    minutes_rel = f"attachments/{account.id}/{demo_id('', minutes_id, FIXTURE_DOCX_FILENAME, length=32)}.docx"
    (demo_dir / minutes_rel).parent.mkdir(parents=True, exist_ok=True)
    (demo_dir / minutes_rel).write_bytes(minutes)
    conn.execute(
        """INSERT OR IGNORE INTO email_attachment_meta
           (id, email_id, account_id, provider_attachment_id, filename, mime_type, file_size, file_path,
            inline_data)
           VALUES (?, ?, ?, '', ?, ?, ?, ?, NULL)""",
        (demo_id("att_", minutes_id, FIXTURE_DOCX_FILENAME), minutes_id, account.id, FIXTURE_DOCX_FILENAME,
         DOCX_MIME, len(minutes), minutes_rel),
    )

    # Draft holding an HTML table (compose editor fixture).
    draft_subj = "Fechas de hitos (tabla)" if es else FIXTURE_TABLE_DRAFT_SUBJECT
    draft_body = (
        "Hito\tFecha\nM6\t14 de marzo\nM7\t28 de marzo"
        if es else
        "Milestone\tDate\nM6\t14 March\nM7\t28 March"
    )
    draft_html = (
        "<p>Hola Ines, las fechas acordadas:</p><table><tbody>"
        "<tr><th><p>Hito</p></th><th><p>Fecha</p></th></tr>"
        "<tr><td><p>M6</p></td><td><p>14 de marzo</p></td></tr>"
        "<tr><td><p>M7</p></td><td><p>28 de marzo</p></td></tr>"
        "</tbody></table><p>Ulises</p>"
        if es else
        "<p>Hi Ines, the dates we agreed:</p><table><tbody>"
        "<tr><th><p>Milestone</p></th><th><p>Date</p></th></tr>"
        "<tr><td><p>M6</p></td><td><p>14 March</p></td></tr>"
        "<tr><td><p>M7</p></td><td><p>28 March</p></td></tr>"
        "</tbody></table><p>Ulises</p>"
    )
    conn.execute(
        """INSERT OR IGNORE INTO drafts
           (id, email_id, account_id, to_addresses_json, subject, body, ai_generated, status, created_at,
            updated_at, provider_draft_id, cc_addresses_json, body_html, provider_message_id, dirty)
           VALUES (?, NULL, ?, ?, ?, ?, 0, 'draft', ?, ?, NULL, '[]', ?, NULL, 0)""",
        (
            demo_id("draft_", account.id, draft_subj), account.id,
            json.dumps(["ines@larkspur-freight.example"]), draft_subj,
            draft_body, now - 2 * 86400, now - 2 * 86400, draft_html,
        ),
    )
    return added


def insert_demo_chat(conn: sqlite3.Connection, locale: Locale) -> int:
    """Seed one answered chat question on the work account so the reasoning
    panel has a real trace to show. Cites Marisol's last message in the
    production-bug thread; returns 0 if that thread is absent or already seeded."""
    account = locale.work
    es = locale.code == "es"
    target_subject = DEMO_CHAT_SUBJECT_ES if es else DEMO_CHAT_SUBJECT
    fixture_path = DEMO_CHAT_FIXTURE_ES if es else DEMO_CHAT_FIXTURE

    cited = conn.execute(
        "SELECT id, thread_id, subject, sender, sender_email, timestamp FROM emails "
        "WHERE account_id = ? AND sender_email = ? AND subject = ? ORDER BY timestamp DESC LIMIT 1",
        (account.id, DEMO_CHAT_SENDER, target_subject),
    ).fetchone()
    if cited is None:
        return 0
    email_id, thread_id, subject, sender, sender_email, email_ts = cited
    conversation_id = demo_id("conv_", account.id, "chat-reasoning")
    if conn.execute("SELECT 1 FROM chat_conversations WHERE id = ?", (conversation_id,)).fetchone():
        return 0

    text = fixture_path.read_text(encoding="utf-8")
    fixture = json.loads(text.replace("{EMAIL_ID}", email_id).replace("{THREAD_ID}", thread_id))
    trace = fixture["trace"]
    now = now_s()
    conn.execute(
        "INSERT INTO chat_conversations (id, account_id, title, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
        (conversation_id, account.id, fixture["question"], now - 60, now - 30),
    )
    user_id = demo_id("msg_", conversation_id, "user")
    answer_id = demo_id("msg_", conversation_id, "assistant")
    conn.execute(
        "INSERT INTO chat_messages (id, conversation_id, role, content, created_at) VALUES (?, ?, 'user', ?, ?)",
        (user_id, conversation_id, fixture["question"], now - 60),
    )
    conn.execute(
        "INSERT INTO chat_messages (id, conversation_id, role, content, model, latency_ms, trace, created_at, "
        "referenced_email_ids) VALUES (?, ?, 'assistant', ?, ?, ?, ?, ?, ?)",
        (
            answer_id, conversation_id, fixture["answer"], trace["model"], trace["totalElapsedMs"],
            json.dumps(trace, ensure_ascii=False), now - 30, json.dumps([email_id]),
        ),
    )
    conn.execute(
        "INSERT INTO chat_message_sources (message_id, citation_number, email_id, subject, sender, sender_email, "
        "email_timestamp, body_excerpt) VALUES (?, 1, ?, ?, ?, ?, ?, ?)",
        (answer_id, email_id, subject, sender, sender_email, email_ts, fixture["excerpt"]),
    )
    return 1
