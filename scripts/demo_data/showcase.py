"""Tier 2 v0.7 flagship showcase data (Lenses + charts, folders, snoozes,
signatures, junk/sender controls, rule suggestions, AI usage, calendar extras,
AI draft, completed tasks, candidate memory, scheduled outbox).

Every function here is idempotent, draws zero values from `RNG`, and avoids
breaking any public chat eval or `verify-emailops` invariant.
"""
from __future__ import annotations

import datetime as _dt
import json
import sqlite3
from typing import Callable

from .render import (
    INVOICE_MONTHS_EN,
    INVOICE_MONTHS_ES,
    _month_label_from_filename,
    invoice_amount_and_currency,
    invoice_number_for,
)
from .types import Locale, calendar_account, demo_id, now_s

# ──────────────────────────────────────────────────────────────────────────────
# 1. Lenses + V050 bar charts (`Invoices received` & `Contact form leads`)
# ──────────────────────────────────────────────────────────────────────────────

def _invoices_lens_schema(es: bool) -> dict:
    return {
        "columns": [
            {"key": "vendor", "label": "Proveedor" if es else "Vendor", "type": "string",
             "description": "Company or person issuing the invoice.", "required": True},
            {"key": "amount", "label": "Importe" if es else "Amount", "type": "currency",
             "description": "Total amount due, including currency.", "required": True},
            {"key": "invoice_number", "label": "Factura nº" if es else "Invoice #", "type": "string",
             "description": "Vendor's invoice number / reference.", "required": False, "isUniqueKey": True},
            {"key": "due_date", "label": "Vencimiento" if es else "Due", "type": "date",
             "description": "Date by which the invoice must be paid. ISO 8601.", "required": False},
            {"key": "status", "label": "Estado" if es else "Status", "type": "enum",
             "description": "Best guess from the email content.", "required": True,
             "enumValues": ["unpaid", "paid", "overdue", "unknown"]},
        ]
    }


def _contact_form_lens_schema(es: bool) -> dict:
    return {
        "columns": [
            {"key": "contact_email", "label": "Correo" if es else "Email", "type": "email",
             "description": "Email address of the person who filled in the form.", "required": True,
             "isUniqueKey": True},
            {"key": "contact_name", "label": "Nombre" if es else "Name", "type": "string",
             "description": "Name of the person who filled in the form.", "required": False},
            {"key": "company", "label": "Empresa" if es else "Company", "type": "string",
             "description": "Company stated or implied by the email domain.", "required": False},
            {"key": "phone", "label": "Teléfono" if es else "Phone", "type": "string",
             "description": "Phone number if given.", "required": False},
            {"key": "request_type", "label": "Tipo" if es else "Type", "type": "enum",
             "description": "quote_request, question, sales_pitch or other.", "required": True,
             "enumValues": ["quote_request", "question", "sales_pitch", "other"]},
            {"key": "summary", "label": "Resumen" if es else "Summary", "type": "text",
             "description": "One sentence on what they want.", "required": True},
        ]
    }


def insert_showcase_lenses(
    conn: sqlite3.Connection,
    locale: Locale,
    *,
    insert_email_fn: Callable,
    insert_tags_fn: Callable,
) -> int:
    """Seed two template-backed Lenses with V050 bar charts (`chart_json`) and
    pre-populated rows:
      1. Invoices received (sum of currency `amount` by month over vendor PDFs)
      2. Contact form leads (count by month over 3 synthetic website form emails)
    """
    account = locale.work
    es = locale.code == "es"
    now = now_s()
    added_lenses = 0

    # ── Lens 1: Invoices received + monthly spend chart ─────────────────────
    inv_name = "Facturas recibidas" if es else "Invoices received"
    inv_lens_id = demo_id("lens_", account.id, "invoices_received")
    inv_scope = {
        "accountIds": [account.id],
        "direction": "inbound",
        "dateRange": {"lastDays": 365},
        "query": "factura OR recibo OR invoice OR receipt" if es else 'invoice OR receipt OR "amount due"',
    }
    inv_chart = {"aggregate": "sum", "valueKey": "amount", "period": "month", "filter": None}
    cur = conn.execute(
        """INSERT OR IGNORE INTO lenses
           (id, name, icon, template_key, account_id, scope_json, schema_json, prompt_text,
            prompt_version, model_provider, model_name, is_enabled, sort_order, created_at, updated_at, chart_json)
           VALUES (?, ?, '🧾', 'invoices_received', ?, ?, ?, ?, 1, 'llamacpp', 'qwen3.5-4b-q4_k_m', 1, 0, ?, ?, ?)""",
        (
            inv_lens_id,
            inv_name,
            account.id,
            json.dumps(inv_scope),
            json.dumps(_invoices_lens_schema(es)),
            "Extract vendor, total amount with ISO 4217 currency, invoice number, due date, and payment status.",
            now - 3600,
            now - 300,
            json.dumps(inv_chart),
        ),
    )
    if cur.rowcount:
        added_lenses += 1

    # Populate extracted rows for every vendor invoice email already in the DB.
    vendor_rows = conn.execute(
        """SELECT e.id, e.sender, e.timestamp, m.filename
           FROM emails e
           JOIN email_attachment_meta m ON m.email_id = e.id
           WHERE e.account_id = ? AND e.is_deleted = 0 AND e.mailbox = 'inbox'
             AND e.sender IN ('Hetzner', 'Fastmail', 'Fly.io', 'Plausible', 'BorgBase', 'Porkbun')""",
        (account.id,),
    ).fetchall()
    months = INVOICE_MONTHS_ES if es else INVOICE_MONTHS_EN
    for email_id, vendor, ts, filename in vendor_rows:
        month_label = _month_label_from_filename(filename, locale.code)
        month_num = (months.index(month_label) + 1) if month_label in months else 1
        amount, currency = invoice_amount_and_currency(vendor)
        inv_no = invoice_number_for(vendor, month_label, locale.code)
        extracted = {
            "vendor": vendor,
            "amount": {"amount": amount, "currency": currency},
            "invoice_number": inv_no,
            "due_date": f"2026-{month_num:02d}-20",
            "status": "paid",
        }
        conn.execute(
            """INSERT OR IGNORE INTO lens_rows
               (lens_id, email_id, account_id, extracted_json, prompt_version, email_timestamp, extracted_at, status)
               VALUES (?, ?, ?, ?, 1, ?, ?, 'ok')""",
            (inv_lens_id, email_id, account.id, json.dumps(extracted), ts, now - 300),
        )
    if vendor_rows:
        conn.execute(
            """INSERT OR IGNORE INTO lens_runs
               (id, lens_id, kind, started_at, finished_at, status, processed, total, succeeded, failed)
               VALUES (?, ?, 'backfill', ?, ?, 'complete', ?, ?, ?, 0)""",
            (demo_id("lrun_", inv_lens_id, "init"), inv_lens_id, now - 360, now - 300,
             len(vendor_rows), len(vendor_rows), len(vendor_rows)),
        )

    # ── Lens 2: Contact form leads + 3 realistic website form emails ────────
    # Stored in `updates` (read) so they never alter primary-inbox or 2025-lead evals.
    form_emails = (
        [
            ("EmailOps Labs Web", "wordpress@emailopslabs.example",
             "Nuevo mensaje desde la web: auditoría de privacidad",
             "Nombre: Marta Gil\nCorreo electrónico: marta.gil@construcciones-norte.example\n"
             "Teléfono: +34 600 123 456\nEmpresa: Construcciones Norte\n\nMensaje:\n"
             "Hola Ulises, queremos auditar nuestra app interna y migrarla a una arquitectura "
             "local-first en Rust. ¿Nos puedes enviar un presupuesto orientativo?\n\n--\n"
             "Este mensaje se ha enviado desde un formulario de contacto en EmailOps Labs (https://emailopslabs.example)",
             14,
             {"contact_email": "marta.gil@construcciones-norte.example", "contact_name": "Marta Gil",
              "company": "Construcciones Norte", "phone": "+34 600 123 456",
              "request_type": "quote_request",
              "summary": "Pide presupuesto para auditar su app interna y migrarla a Rust local-first."}),
            ("EmailOps Labs Web", "wordpress@emailopslabs.example",
             "Nuevo mensaje desde la web: consulta sobre EmailOps para equipos",
             "Nombre: Clara Vidal\nCorreo electrónico: clara@estudio-brisa.example\n"
             "Empresa: Estudio Brisa\n\nMensaje:\n"
             "Hola, somos un estudio de 6 personas y estamos probando EmailOps con Fastmail. "
             "¿Tenéis previsto soporte compartido de EO Docs para carpetas de equipo?\n\n--\n"
             "Este mensaje se ha enviado desde un formulario de contacto en EmailOps Labs (https://emailopslabs.example)",
             22,
             {"contact_email": "clara@estudio-brisa.example", "contact_name": "Clara Vidal",
              "company": "Estudio Brisa", "phone": None,
              "request_type": "question",
              "summary": "Pregunta si EO Docs tendrá soporte compartido para carpetas de equipo."}),
            ("EmailOps Labs Web", "wordpress@emailopslabs.example",
             "Nuevo mensaje desde la web: propuesta de artículos patrocinados",
             "De: Laura Pérez laura.perez@prensa-digital.example\n\nCuerpo del mensaje:\n"
             "Hola, podemos publicar cada mes artículos patrocinados sobre EmailOps en medios "
             "tecnológicos para mejorar vuestro posicionamiento SEO. ¿Hablamos?\n\n--\n"
             "Este mensaje se ha enviado desde un formulario de contacto en EmailOps Labs (https://emailopslabs.example)",
             34,
             {"contact_email": "laura.perez@prensa-digital.example", "contact_name": "Laura Pérez",
              "company": "Prensa Digital", "phone": None,
              "request_type": "sales_pitch",
              "summary": "Ofrece artículos patrocinados mensuales para posicionamiento SEO."}),
        ]
        if es else
        [
            ("EmailOps Labs Web", "wordpress@emailopslabs.example",
             "Website contact form: Rust local-first architecture review",
             "Name: Marta Gil\nEmail: marta.gil@northbuild.example\n"
             "Phone: +34 600 123 456\nCompany: NorthBuild\n\nMessage:\n"
             "Hi Ulises, we want to audit our internal field app and move it to a local-first "
             "Rust sync engine. Could you send a rough quote for a 3-week architecture review?\n\n--\n"
             "This e-mail was sent from a contact form on EmailOps Labs (https://emailopslabs.example)",
             14,
             {"contact_email": "marta.gil@northbuild.example", "contact_name": "Marta Gil",
              "company": "NorthBuild", "phone": "+34 600 123 456",
              "request_type": "quote_request",
              "summary": "Requests a quote for a 3-week local-first Rust sync architecture review."}),
            ("EmailOps Labs Web", "wordpress@emailopslabs.example",
             "Website contact form: question about EO Docs for small teams",
             "Name: Sam Lee\nEmail: sam.lee@brisa-studio.example\n"
             "Company: Brisa Studio\n\nMessage:\n"
             "Hi, our six-person studio is testing EmailOps with Fastmail. Are shared EO Docs "
             "team folders on the roadmap?\n\n--\n"
             "This e-mail was sent from a contact form on EmailOps Labs (https://emailopslabs.example)",
             22,
             {"contact_email": "sam.lee@brisa-studio.example", "contact_name": "Sam Lee",
              "company": "Brisa Studio", "phone": None,
              "request_type": "question",
              "summary": "Asks whether shared EO Docs team folders are planned for small studios."}),
            ("EmailOps Labs Web", "wordpress@emailopslabs.example",
             "Website contact form: SEO guest-post partnership",
             "From: Laura Perez <laura.perez@digitalpress.example>\n\nMessage Body:\n"
             "Hello, we publish monthly SEO placements on tech blogs to boost organic rankings. "
             "Would you like to see our rate card for EmailOps?\n\n--\n"
             "This e-mail was sent from a contact form on EmailOps Labs (https://emailopslabs.example)",
             34,
             {"contact_email": "laura.perez@digitalpress.example", "contact_name": "Laura Perez",
              "company": "DigitalPress", "phone": None,
              "request_type": "sales_pitch",
              "summary": "Pitches paid monthly SEO guest posts and a rate card."}),
        ]
    )

    cf_name = "Leads de formulario web" if es else "Contact form leads"
    cf_lens_id = demo_id("lens_", account.id, "contact_form_leads")
    cf_scope = {
        "accountIds": [account.id],
        "direction": "inbound",
        "dateRange": {"lastDays": 365},
        "query": "contact form OR formulario de contacto",
        "querySearchBody": True,
    }
    cf_chart = {"aggregate": "count", "valueKey": None, "period": "month", "filter": None}
    cur = conn.execute(
        """INSERT OR IGNORE INTO lenses
           (id, name, icon, template_key, account_id, scope_json, schema_json, prompt_text,
            prompt_version, model_provider, model_name, is_enabled, sort_order, created_at, updated_at, chart_json)
           VALUES (?, ?, '📨', 'contact_form_leads', ?, ?, ?, ?, 1, 'llamacpp', 'qwen3.5-4b-q4_k_m', 1, 1, ?, ?, ?)""",
        (
            cf_lens_id,
            cf_name,
            account.id,
            json.dumps(cf_scope),
            json.dumps(_contact_form_lens_schema(es)),
            "Extract the contact form submitter's email, name, company, phone, request_type, and a one-sentence summary from the email body.",
            now - 3500,
            now - 240,
            json.dumps(cf_chart),
        ),
    )
    if cur.rowcount:
        added_lenses += 1

    for s_name, s_email, subj, body, days_ago, extracted in form_emails:
        email_id = demo_id("demo_", account.id, s_email, subj, "inbox", body, length=16)
        ts = now - days_ago * 86400
        if not conn.execute("SELECT 1 FROM emails WHERE id = ?", (email_id,)).fetchone():
            insert_email_fn(
                conn,
                account=account,
                sender_name=s_name,
                sender_email=s_email,
                subject=subj,
                body=body,
                timestamp=ts,
                is_read=True,
                mailbox="inbox",
                category="updates",
            )
            insert_tags_fn(conn, email_id, subj, body, s_email, intent="notification")
        conn.execute(
            """INSERT OR IGNORE INTO lens_rows
               (lens_id, email_id, account_id, extracted_json, prompt_version, email_timestamp, extracted_at, status)
               VALUES (?, ?, ?, ?, 1, ?, ?, 'ok')""",
            (cf_lens_id, email_id, account.id, json.dumps(extracted), ts, now - 240),
        )
    conn.execute(
        """INSERT OR IGNORE INTO lens_runs
           (id, lens_id, kind, started_at, finished_at, status, processed, total, succeeded, failed)
           VALUES (?, ?, 'backfill', ?, ?, 'complete', 3, 3, 3, 0)""",
        (demo_id("lrun_", cf_lens_id, "init"), cf_lens_id, now - 280, now - 240),
    )
    return added_lenses


# ──────────────────────────────────────────────────────────────────────────────
# 2. Custom IMAP folders (`folders` + `emails.mailbox = 'folder:<server_path>'`)
# ──────────────────────────────────────────────────────────────────────────────

def insert_custom_folders(
    conn: sqlite3.Connection,
    locale: Locale,
    *,
    insert_email_fn: Callable,
    insert_tags_fn: Callable,
) -> int:
    account = locale.work
    es = locale.code == "es"
    now = now_s()
    specs = (
        [
            ("Infra/Copias", "Infra/Copias",
             "Operaciones de Copias", "backups@borg-ops.example",
             "Informe mensual de prueba de restauración — nodo EU",
             "Hola Ulises,\n\nLa prueba de restauración mensual del repositorio borg-eu-01 terminó "
             "en 4m 18s con 0 errores de integridad.\n\nOperaciones de Copias", 28),
            ("OSS/Lanzamientos", "OSS/Lanzamientos",
             "EmailOps Releases", "releases@emailopslabs.example",
             "Lista de comprobación — EmailOps v0.7.1",
             "Comprobaciones completadas:\n\n• Firma macOS notarizada\n• Firma Windows Authenticode\n"
             "• Notas de versión en CHANGELOG.md\n• Binarios publicados en Codeberg", 18),
            ("Impuestos/2026", "Impuestos/2026",
             "Gestoría Albor", "fiscal@gestoria-albor.example",
             "Confirmación modelo 303 — T1 2026",
             "Hola Ulises,\n\nConfirmamos la presentación del modelo 303 correspondiente al primer "
             "trimestre de 2026 con las facturas de proveedores intracomunitarios.", 45),
        ]
        if es else
        [
            ("Infra/Backups", "Infra/Backups",
             "Backup Ops", "backups@borg-ops.example",
             "Monthly restore drill log — EU node",
             "Hi Ulises,\n\nThe monthly full restore drill for repository borg-eu-01 finished in "
             "4m 18s with 0 integrity errors.\n\nBackup Ops", 28),
            ("OSS/Releases", "OSS/Releases",
             "EmailOps Releases", "releases@emailopslabs.example",
             "Release checklist — EmailOps v0.7.1",
             "Release checks completed:\n\n• macOS notarization passed\n• Windows Authenticode signed\n"
             "• CHANGELOG.md updated\n• Tarballs mirrored on Codeberg", 18),
            ("Tax/2026", "Tax/2026",
             "Albor Tax Advisors", "tax@albor-advisors.example",
             "Q1 2026 EU reverse-charge filing confirmed",
             "Hi Ulises,\n\nYour Q1 2026 VAT return (including EU reverse-charge invoices from "
             "Hetzner and Plausible) has been filed and archived for your records.", 45),
        ]
    )
    added = 0
    for server_path, display_name, s_name, s_email, subj, body, days_ago in specs:
        folder_id = f"{account.id}:{server_path}"
        conn.execute(
            """INSERT OR IGNORE INTO folders
               (id, account_id, server_path, display_name, role, delimiter, last_seen_at, created_at)
               VALUES (?, ?, ?, ?, 'custom', '/', ?, ?)""",
            (folder_id, account.id, server_path, display_name, now - 1800, now - 60 * 86400),
        )
        mailbox = f"folder:{server_path}"
        email_id = demo_id("demo_", account.id, s_email, subj, mailbox, body, length=16)
        if not conn.execute("SELECT 1 FROM emails WHERE id = ?", (email_id,)).fetchone():
            insert_email_fn(
                conn,
                account=account,
                sender_name=s_name,
                sender_email=s_email,
                subject=subj,
                body=body,
                timestamp=now - days_ago * 86400,
                is_read=True,
                mailbox=mailbox,
                category="updates",
            )
            insert_tags_fn(conn, email_id, subj, body, s_email)
            added += 1
    return added


# ──────────────────────────────────────────────────────────────────────────────
# 3. Snoozed threads & Scheduled outbox (re-anchored in ensure_demo_db.sh)
# ──────────────────────────────────────────────────────────────────────────────

def _snooze_specs(es: bool) -> list[tuple[str, str, str, str, int, int]]:
    # (sender_name, sender_email, subject, body, days_ago, wake_in_days)
    if es:
        return [
            ("RustConf EU", "cfp@rustconf-eu.example",
             "Recordatorio: cierre de propuestas para RustConf EU",
             "Hola Ulises,\n\nQuedan diez días para el cierre del CFP de RustConf EU. Si quieres "
             "presentar una charla sobre inferencia local con llama.cpp en apps de escritorio, "
             "envía tu resumen antes del viernes.",
             10, 3),
            ("Framework Computer", "orders@framework-hw.example",
             "Tu presupuesto de renovación de portátil expira pronto",
             "Hola Ulises,\n\nTu configuración guardada de Framework 13 (64 GB RAM) sigue reservada "
             "durante siete días más antes de liberarse.",
             16, 5),
        ]
    return [
        ("RustConf EU", "cfp@rustconf-eu.example",
         "Reminder: RustConf EU call for proposals closes soon",
         "Hi Ulises,\n\nTen days left to submit a talk for RustConf EU. If you want to pitch "
         "a session on on-device llama.cpp inference in local-first desktop apps, send your "
         "abstract before Friday.",
         10, 3),
        ("Framework Computer", "orders@framework-hw.example",
         "Saved workstation quote — expires next week",
         "Hi Ulises,\n\nYour saved Framework 13 configuration (64 GB RAM) stays locked for seven "
         "more days before returning to standard lead times.",
         16, 5),
    ]


def insert_snoozed_threads(
    conn: sqlite3.Connection,
    locale: Locale,
    *,
    insert_email_fn: Callable,
    insert_tags_fn: Callable,
) -> int:
    account = locale.work
    es = locale.code == "es"
    now = now_s()
    added = 0
    for s_name, s_email, subj, body, days_ago, wake_in_days in _snooze_specs(es):
        email_id = demo_id("demo_", account.id, s_email, subj, "inbox", body, length=16)
        row = conn.execute("SELECT thread_id FROM emails WHERE id = ?", (email_id,)).fetchone()
        if row is None:
            insert_email_fn(
                conn,
                account=account,
                sender_name=s_name,
                sender_email=s_email,
                subject=subj,
                body=body,
                timestamp=now - days_ago * 86400,
                is_read=True,
                mailbox="inbox",
                category="updates",
            )
            insert_tags_fn(conn, email_id, subj, body, s_email, intent="notification")
            row = conn.execute("SELECT thread_id FROM emails WHERE id = ?", (email_id,)).fetchone()
            added += 1
        thread_id = row[0]
        conn.execute(
            """INSERT OR REPLACE INTO thread_snoozes
               (account_id, thread_id, snoozed_until, created_at, woke_at)
               VALUES (?, ?, ?, ?, NULL)""",
            (account.id, thread_id, now + wake_in_days * 86400, now - 3600),
        )
    return added


def insert_scheduled_outbox(conn: sqlite3.Connection, locale: Locale) -> None:
    """Seed one scheduled outgoing email far enough in the future (re-anchored
    by `refresh_snoozed_and_outbox`) so the Scheduled sidebar view is populated
    and the outbox dispatcher never fires it during a demo."""
    account = locale.work
    es = locale.code == "es"
    now = now_s()
    send_at = now + 5 * 86400
    to_addr = "carlos.ruiz@solaris-dev.example"
    subject = (
        "Seguimiento: disponibilidad para auditoría Rust en Q2"
        if es else
        "Follow-up: Rust architecture review availability"
    )
    body = (
        "Hola Carlos,\n\nTal como acordamos, te escribo para confirmar que tengo hueco la semana "
        "que viene para revisar el servicio de sincronización.\n\nUn saludo,\nUlises"
        if es else
        "Hi Carlos,\n\nAs promised, checking back in — I have availability next week to review "
        "your sync service architecture.\n\nBest,\nUlises"
    )
    payload = {
        "accountId": account.id,
        "replyToEmailId": None,
        "to": [to_addr],
        "cc": [],
        "bcc": [],
        "subject": subject,
        "body": body,
        "bodyHtml": f"<p>{body.replace(chr(10), '<br>')}</p>",
        "inlineImages": [],
        "attachments": [],
    }
    outbox_id = demo_id("outbox_", account.id, "scheduled-followup")
    conn.execute(
        """INSERT OR REPLACE INTO outbox
           (id, account_id, kind, reply_to_email_id, origin, to_addresses, cc_addresses,
            subject, attachment_count, payload, send_at, status, attempts, last_error,
            failure_kind, created_at, updated_at)
           VALUES (?, ?, 'new', NULL, 'scheduled', ?, '[]', ?, 0, ?, ?, 'scheduled', 0, NULL, NULL, ?, ?)""",
        (outbox_id, account.id, json.dumps([to_addr]), subject, json.dumps(payload), send_at, now - 1800, now - 1800),
    )


def refresh_snoozed_and_outbox(conn: sqlite3.Connection, locale: Locale) -> None:
    """Keep snoozed threads and scheduled outbox sends anchored in the future
    so they never expire/wake/dispatch on an older demo DB."""
    account = locale.work
    now = now_s()
    conn.execute(
        "UPDATE thread_snoozes SET snoozed_until = ?, woke_at = NULL WHERE account_id = ?",
        (now + 4 * 86400, account.id),
    )
    conn.execute(
        "UPDATE outbox SET send_at = ?, status = 'scheduled', updated_at = ? "
        "WHERE account_id = ? AND id = ?",
        (now + 5 * 86400, now, account.id, demo_id("outbox_", account.id, "scheduled-followup")),
    )


# ──────────────────────────────────────────────────────────────────────────────
# 4. Account signatures (`V033`)
# ──────────────────────────────────────────────────────────────────────────────

def insert_signatures(conn: sqlite3.Connection, locale: Locale) -> None:
    now = now_s()
    es = locale.code == "es"
    work_html = (
        "<p><strong>Ulises</strong> · EmailOps Labs<br>"
        "Consultor independiente Rust &amp; TypeScript · Mantenedor de EmailOps</p>"
        if es else
        "<p><strong>Ulises</strong> · EmailOps Labs<br>"
        "Independent Rust &amp; TypeScript Consultant · EmailOps Maintainer</p>"
    )
    personal_html = "<p>— Ulises</p>"
    conn.execute(
        """INSERT OR IGNORE INTO account_signatures
           (account_id, html, use_for_new, use_for_replies, updated_at)
           VALUES (?, ?, 1, 1, ?)""",
        (locale.work.id, work_html, now),
    )
    conn.execute(
        """INSERT OR IGNORE INTO account_signatures
           (account_id, html, use_for_new, use_for_replies, updated_at)
           VALUES (?, ?, 1, 0, ?)""",
        (locale.personal.id, personal_html, now),
    )


# ──────────────────────────────────────────────────────────────────────────────
# 5. Junk detector verdicts, newsletter headers, blocked & unsubscribed senders
# ──────────────────────────────────────────────────────────────────────────────

def insert_junk_and_sender_controls(
    conn: sqlite3.Connection,
    locale: Locale,
    *,
    insert_email_fn: Callable,
    insert_tags_fn: Callable,
) -> None:
    account = locale.work
    es = locale.code == "es"
    now = now_s()

    # Score existing spam-mailbox threads with explainable `Reason` entries.
    for sender_email, spam_s, phish_s, gray_s, kind, reasons in (
        (
            "brad@talentrocket.io", 0.84, 0.08, 0.25, "spam",
            [
                {"code": "first_contact", "axis": "spam", "weight": 0.32},
                {"code": "urgency_lexicon", "axis": "spam", "weight": 0.28},
                {"code": "server_spam_flag", "axis": "spam", "weight": 0.24},
            ],
        ),
        (
            "megan@b2bleads.co", 0.38, 0.05, 0.81, "graymail",
            [
                {"code": "first_contact", "axis": "graymail", "weight": 0.35},
                {"code": "no_engagement", "axis": "graymail", "weight": 0.46},
            ],
        ),
    ):
        row = conn.execute(
            "SELECT id FROM emails WHERE account_id = ? AND sender_email = ? LIMIT 1",
            (account.id, sender_email),
        ).fetchone()
        if row:
            eid = row[0]
            conn.execute(
                """INSERT OR IGNORE INTO email_junk
                   (email_id, account_id, spam_score, phish_score, gray_score, band, primary_kind,
                    reasons_json, method, model_version, scored_at, user_override, overridden_at)
                   VALUES (?, ?, ?, ?, ?, 'junk', ?, ?, 'deterministic', 1, ?, NULL, NULL)""",
                (eid, account.id, spam_s, phish_s, gray_s, kind, json.dumps(reasons), now - 3600),
            )
            conn.execute(
                "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at) "
                "VALUES (?, 'junk', ?, 0.9, ?)",
                (eid, kind, now - 3600),
            )

    # One auto-scored phishing email in Spam so all three axes show up cleanly.
    phish_subj = (
        "Acción urgente: verifica tu cuenta de facturación hoy"
        if es else
        "Urgent action: verify your billing credentials today"
    )
    phish_body = (
        "Tu dominio emailopslabs.dev se suspenderá en 2 horas. Inicia sesión inmediatamente en "
        "http://pay-verify-billing.example/login para evitar la pérdida de servicio."
        if es else
        "Your domain emailopslabs.dev will be suspended in 2 hours. Sign in immediately at "
        "http://pay-verify-billing.example/login to prevent service interruption."
    )
    phish_sender = "security-alert@pay-verify-billing.example"
    phish_id = demo_id("demo_", account.id, phish_sender, phish_subj, "spam", phish_body, length=16)
    if not conn.execute("SELECT 1 FROM emails WHERE id = ?", (phish_id,)).fetchone():
        insert_email_fn(
            conn,
            account=account,
            sender_name="Domain Billing Security",
            sender_email=phish_sender,
            subject=phish_subj,
            body=phish_body,
            timestamp=now - 3 * 86400,
            is_read=True,
            mailbox="spam",
            category="promotions",
        )
        insert_tags_fn(conn, phish_id, phish_subj, phish_body, phish_sender)
    phish_reasons = [
        {"code": "lookalike_domain", "axis": "phishing", "weight": 0.45},
        {"code": "spf_fail", "axis": "phishing", "weight": 0.30, "detail": "spf=fail"},
        {"code": "urgency_lexicon", "axis": "phishing", "weight": 0.22},
    ]
    conn.execute(
        """INSERT OR IGNORE INTO email_junk
           (email_id, account_id, spam_score, phish_score, gray_score, band, primary_kind,
            reasons_json, method, model_version, scored_at, user_override, overridden_at)
           VALUES (?, ?, 0.25, 0.94, 0.0, 'junk', 'phishing', ?, 'deterministic', 1, ?, NULL, NULL)""",
        (phish_id, account.id, json.dumps(phish_reasons), now - 3600),
    )
    conn.execute(
        "INSERT OR REPLACE INTO email_tags (email_id, tag_type, tag_value, confidence, created_at) "
        "VALUES (?, 'junk', 'phishing', 0.94, ?)",
        (phish_id, now - 3600),
    )

    # RFC 8058 bulk headers on the real dev newsletters (all `.example` unsub URLs).
    for sender_email, list_id, unsub_host in (
        ("noreply@this-week-in-rust.org", "<weekly.this-week-in-rust.example>", "this-week-in-rust.example"),
        ("hi@console.dev", "<digest.console-dev.example>", "console-dev.example"),
        ("kale@hackernewsletter.com", "<issues.hackernewsletter.example>", "hackernewsletter.example"),
    ):
        row = conn.execute(
            "SELECT id, sender FROM emails WHERE account_id = ? AND sender_email = ? LIMIT 1",
            (account.id, sender_email),
        ).fetchone()
        if row:
            eid, s_name = row
            conn.execute(
                """INSERT OR IGNORE INTO email_headers
                   (email_id, account_id, from_raw, list_id, list_unsubscribe, list_unsubscribe_post,
                    precedence, received_count, captured_at)
                   VALUES (?, ?, ?, ?, ?, 'List-Unsubscribe=One-Click', 'bulk', 2, ?)""",
                (
                    eid, account.id, f"{s_name} <{sender_email}>", list_id,
                    f"<https://{unsub_host}/unsubscribe?u=demo>, <mailto:unsub@{unsub_host}>",
                    now - 3600,
                ),
            )

    # One pre-blocked sender (never Harborlight Weekly; `sender_unsubscribes`
    # stays empty so `sweep.mjs`'s Unsubscribe Cancel step asserts 0 rows).
    conn.execute(
        "INSERT OR IGNORE INTO blocked_senders (account_id, address, created_at) VALUES (?, ?, ?)",
        (account.id, "offers@cold-funnel-blast.example", now - 10 * 86400),
    )


# ──────────────────────────────────────────────────────────────────────────────
# 6. Attachment rule suggestions (`V025`)
# ──────────────────────────────────────────────────────────────────────────────

def insert_attachment_rule_suggestions(conn: sqlite3.Connection, locale: Locale) -> None:
    account = locale.work
    es = locale.code == "es"
    now = now_s()
    suggestion_id = demo_id("asug_", account.id, "ines@larkspur-freight.example", "*.pdf")
    conn.execute(
        """INSERT OR IGNORE INTO attachment_rule_suggestions
           (id, account_id, suggestion_key, name, sender_email_pattern, filename_pattern,
            tags_json, email_count, first_seen, last_seen, sample_filenames_json, status,
            created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, '*.pdf', ?, 2, ?, ?, ?, 'pending', ?, ?)""",
        (
            suggestion_id,
            account.id,
            "ines@larkspur-freight.example::*.pdf",
            "Contratos de Larkspur Freight" if es else "Larkspur Freight contracts",
            "ines@larkspur-freight.example",
            json.dumps(["contrato", "larkspur"] if es else ["contract", "larkspur"]),
            now - 8 * 86400,
            now - 5 * 86400,
            json.dumps(["larkspur-master-services-agreement.pdf", "larkspur-kickoff-minutes.docx"]),
            now - 1800,
            now - 1800,
        ),
    )


# ──────────────────────────────────────────────────────────────────────────────
# 7. Productivity showcase: AI draft, completed tasks, candidate memory,
#    thread commitments, and Dashboard `ai_usage`
# ──────────────────────────────────────────────────────────────────────────────

def insert_productivity_showcase(
    conn: sqlite3.Connection,
    locale: Locale,
    *,
    insert_memory_fact_fn: Callable,
) -> None:
    account = locale.work
    es = locale.code == "es"
    now = now_s()

    # 1. AI-generated reply draft on Kwame's Ollama question (leaves Nadia clean for sweep.mjs).
    kwame = conn.execute(
        "SELECT id, subject, sender_email FROM emails WHERE account_id = ? AND sender = 'Kwame Boateng' LIMIT 1",
        (account.id,),
    ).fetchone()
    if kwame:
        kwame_id, kwame_subj, kwame_email = kwame
        draft_subj = f"Re: {kwame_subj}"
        draft_body = (
            "Hola Kwame,\n\n¡Sí! Puedes conectar EmailOps directamente a tu propia instancia de "
            "Ollama desde Ajustes → Backend de IA y Modelos → Ollama. Detecta automáticamente los "
            "modelos que ya tengas descargados y todo sigue corriendo 100% en local.\n\nUn saludo,\nUlises"
            if es else
            "Hi Kwame,\n\nYes! You can point EmailOps directly at your own Ollama instance under "
            "Settings → AI Backend & Models → Ollama. It picks up any models you already have "
            "pulled locally while keeping everything 100% on-device.\n\nBest,\nUlises"
        )
        draft_html = f"<p>{draft_body.replace(chr(10) + chr(10), '</p><p>').replace(chr(10), '<br>')}</p>"
        conn.execute(
            """INSERT OR IGNORE INTO drafts
               (id, email_id, account_id, to_addresses_json, subject, body, ai_generated, status,
                created_at, updated_at, provider_draft_id, cc_addresses_json, body_html,
                provider_message_id, dirty)
               VALUES (?, ?, ?, ?, ?, ?, 1, 'draft', ?, ?, NULL, '[]', ?, NULL, 0)""",
            (
                demo_id("draft_", account.id, "ai-reply-kwame"),
                kwame_id, account.id, json.dumps([kwame_email]), draft_subj, draft_body,
                now - 3600, now - 1800, draft_html,
            ),
        )

    # 2. Two completed tasks so Tasks → Completed isn't empty (open count stays at 6!).
    completed_tasks = (
        [
            ("Corregir solapamiento del menú móvil en Bahía Studio",
             "Ajuste safe-area-inset en Safari iOS desplegado en staging",
             "normal", "Bahía Studio"),
            ("Publicar EmailOps v0.6.7 en Codeberg",
             "Binarios firmados y notas de versión publicadas",
             "low", "EmailOps Labs"),
        ]
        if es else
        [
            ("Fix mobile nav safe-area overlap on Bahía Studio",
             "Pushed safe-area-inset fix to staging for iOS Safari",
             "normal", "Bahía Studio"),
            ("Ship EmailOps v0.6.7 release on Codeberg",
             "Signed builds and release notes published",
             "low", "EmailOps Labs"),
        ]
    )
    for idx, (title, detail, prio, company) in enumerate(completed_tasks):
        done_at = now - (idx + 2) * 86400
        conn.execute(
            """INSERT OR IGNORE INTO pending_tasks
               (id, account_id, title, detail, source, source_email_id, source_thread_id,
                assignee, status, priority, due_at, completed_at, created_at, updated_at, company)
               VALUES (?, ?, ?, ?, 'extracted', NULL, NULL, 'me', 'completed', ?, ?, ?, ?, ?, ?)""",
            (
                demo_id("task_", account.id, "done", title),
                account.id, title, detail, prio, done_at, done_at, done_at - 86400, done_at, company,
            ),
        )

    # 3. Two candidate (unpromoted) memory facts for the Memory review UI.
    # Only `promoted` facts enter the chat `<memory>` header, so chat evals are unaffected.
    candidates = (
        [
            ("contact", "rafael.ortega@posteo.net",
             "Rafael Ortega prueba las versiones recientes de EmailOps con su correo de trabajo y prefiere llamadas los miércoles por la tarde.",
             "EmailOps Labs"),
            ("project", "faro-m6",
             "El hito M6 de Faro Logistics incluye la API de tarifas de transportistas y el registro de auditoría de administración.",
             "Faro Logistics"),
        ]
        if es else
        [
            ("contact", "rafael.ortega@posteo.net",
             "Rafael Ortega beta-tests new EmailOps releases on his work mail and prefers Wednesday afternoon calls.",
             "EmailOps Labs"),
            ("project", "faro-m6",
             "Faro Logistics milestone M6 covers the carrier rate API and the admin audit log.",
             "Faro Logistics"),
        ]
    )
    for kind, key, fact, company in candidates:
        if not conn.execute("SELECT 1 FROM memory_facts WHERE fact = ? LIMIT 1", (fact,)).fetchone():
            insert_memory_fact_fn(
                conn, locale, kind, key, fact, company, now - 7200, status="candidate", confidence=0.72, score=0.45
            )

    # 4. Populate `commitment` & `deadline_at` on two thread_states rows.
    commitments = [
        ("marisol@farologistics.com", "%Sprint 5%" if not es else "%sprint 5%",
         "Entregar API de tarifas y log de auditoría (M6)" if es else "Deliver carrier rate API & admin audit log (M6)",
         now + 10 * 86400),
        ("janos@privacyhub.eu", "%PrivacyHub%",
         "Repasar la propuesta de migración en llamada" if es else "Walk through the self-hosted analytics proposal",
         now + 2 * 86400),
    ]
    for participant, subj_like, commitment, deadline in commitments:
        conn.execute(
            """UPDATE thread_states
               SET commitment = ?, deadline_at = ?
               WHERE account_id = ? AND participants_json LIKE ? AND summary LIKE ?""",
            (commitment, deadline, account.id, f"%{participant}%", subj_like),
        )

    # 5. Dashboard AI usage activity across the past 14 days (idempotent check).
    existing_usage = conn.execute("SELECT COUNT(*) FROM ai_usage").fetchone()[0]
    if existing_usage == 0:
        usage_rows = []
        ops = [
            ("classify", "qwen3.5-4b-q4_k_m", 420, 68),
            ("embed", "nomic-embed-text-v1.5-q4_k_m", 310, 0),
            ("chat", "qwen3.5-4b-q4_k_m", 2480, 315),
            ("lens", "qwen3.5-4b-q4_k_m", 1180, 142),
        ]
        for day in range(1, 15):
            ts_base = now - day * 86400
            for j, (op, model, pt, ct) in enumerate(ops):
                if (day + j) % 2 == 0 or op in ("classify", "chat"):
                    usage_rows.append(("llamacpp", model, op, pt + day * 17, ct + (day * 5 if ct else 0), 0.0, ts_base + j * 1800))
        conn.executemany(
            """INSERT INTO ai_usage
               (provider, model, operation, prompt_tokens, completion_tokens, cost_usd, timestamp)
               VALUES (?, ?, ?, ?, ?, ?, ?)""",
            usage_rows,
        )


# ──────────────────────────────────────────────────────────────────────────────
# 8. Secondary calendar (all-day + recurring) & IMAP read-only ICS feed (`V039`)
# ──────────────────────────────────────────────────────────────────────────────

def insert_calendar_showcase(conn: sqlite3.Connection, locale: Locale) -> None:
    """Add a secondary calendar (`demo-cal-oss`) on the Gmail calendar account
    with an all-day event and a recurring weekly series, plus a read-only ICS
    feed on `locale.work` (IMAP). Carefully avoids day +1 so tomorrow 10:00
    stays unambiguously `Sprint 6 planning — Faro Logistics`."""
    owner = calendar_account(locale)
    work = locale.work
    es = locale.code == "es"
    now = now_s()

    def local_at(days: int, hour: int, minute: int = 0) -> int:
        d = _dt.datetime.now().replace(hour=hour, minute=minute, second=0, microsecond=0)
        return int((d + _dt.timedelta(days=days)).timestamp())

    # ── Secondary calendar on Gmail account ────────────────────────────────
    conn.execute("DELETE FROM calendar_events WHERE account_id = ? AND calendar_id = 'demo-cal-oss'", (owner.id,))
    conn.execute("DELETE FROM calendars WHERE account_id = ? AND id = 'demo-cal-oss'", (owner.id,))
    conn.execute(
        """INSERT INTO calendars
           (id, account_id, provider_calendar_id, name, color, is_primary, access_role,
            is_visible, sort_order, created_at, updated_at, owner_email)
           VALUES ('demo-cal-oss', ?, 'emailops-releases@group.calendar.example', ?, '#7C3AED', 0, 'owner',
                   1, 1, ?, ?, ?)""",
        (owner.id, "Lanzamientos EmailOps" if es else "EmailOps Releases", now, now, owner.email),
    )

    all_day_utc = _dt.datetime.now(_dt.timezone.utc).replace(hour=0, minute=0, second=0, microsecond=0)
    all_day_start = int((all_day_utc + _dt.timedelta(days=3)).timestamp())
    oss_events = [
        # All-day event on day +3 (stored as UTC midnight, end exclusive, matching providers)
        ("demo-oss-00", "Congelación de versión EmailOps v0.8" if es else "EmailOps v0.8 release freeze",
         all_day_start, all_day_start + 86400, 1, None),
        # Weekly recurring series on days +5 and +12
        ("demo-oss-01", "Triaje semanal de issues OSS" if es else "Weekly OSS issue triage",
         local_at(5, 17, 0), local_at(5, 17, 45), 0, "demo-rec-triage"),
        ("demo-oss-02", "Triaje semanal de issues OSS" if es else "Weekly OSS issue triage",
         local_at(12, 17, 0), local_at(12, 17, 45), 0, "demo-rec-triage"),
    ]
    for eid, title, start, end, is_all_day, rec_id in oss_events:
        conn.execute(
            """INSERT INTO calendar_events
               (id, account_id, provider_event_id, calendar_id, title, description, location,
                start_time, end_time, is_all_day, timezone, organizer, attendees_json,
                meeting_link, meeting_platform, status, html_link, notified_at,
                created_at, updated_at, recurring_event_id)
               VALUES (?, ?, ?, 'demo-cal-oss', ?, '', '', ?, ?, ?, ?, ?, ?, NULL, NULL,
                       'confirmed', NULL, NULL, ?, ?, ?)""",
            (eid, owner.id, eid, title, start, end, is_all_day, "UTC" if is_all_day else "Europe/Madrid",
             owner.email, json.dumps([owner.email]), now, now, rec_id),
        )

    # ── Read-only ICS feed on IMAP personal account (V039) ─────────────────
    personal = locale.personal
    feed_id = "demo-feed-proton"
    conn.execute("DELETE FROM calendar_events WHERE account_id = ? AND calendar_id = ?", (personal.id, feed_id))
    conn.execute("DELETE FROM calendars WHERE account_id = ? AND id = ?", (personal.id, feed_id))
    conn.execute("DELETE FROM calendar_feeds WHERE account_id = ? AND id = ?", (personal.id, feed_id))
    feed_label = "Personal (feed ICS)" if es else "Personal (ICS feed)"
    conn.execute(
        "INSERT INTO calendar_feeds (id, account_id, label, host, created_at) VALUES (?, ?, ?, 'calendar.proton.me', ?)",
        (feed_id, personal.id, feed_label, now - 14 * 86400),
    )
    conn.execute(
        """INSERT INTO calendars
           (id, account_id, provider_calendar_id, name, color, is_primary, access_role,
            is_visible, sort_order, created_at, updated_at, owner_email)
           VALUES (?, ?, ?, ?, '#059669', 0, 'reader', 1, 0, ?, ?, NULL)""",
        (feed_id, personal.id, feed_id, feed_label, now, now),
    )
    feed_events = [
        ("demo-feed-evt-00", "Cena cumpleaños tía Carmen" if es else "Tía Carmen's 70th birthday dinner",
         local_at(3, 20, 0), local_at(3, 22, 30), "Madrid"),
        ("demo-feed-evt-01", "Café con Sara" if es else "Coffee with Sara",
         local_at(6, 10, 30), local_at(6, 11, 30), "Malasaña" if es else "Local bakery"),
    ]
    for eid, title, start, end, loc in feed_events:
        conn.execute(
            """INSERT INTO calendar_events
               (id, account_id, provider_event_id, calendar_id, title, description, location,
                start_time, end_time, is_all_day, timezone, organizer, attendees_json,
                meeting_link, meeting_platform, status, html_link, notified_at,
                created_at, updated_at, recurring_event_id)
               VALUES (?, ?, ?, ?, ?, '', ?, ?, ?, 0, 'Europe/Madrid', ?, '[]', NULL, NULL,
                       'confirmed', NULL, NULL, ?, ?, NULL)""",
            (eid, personal.id, eid, feed_id, title, loc, start, end, personal.email, now, now),
        )
