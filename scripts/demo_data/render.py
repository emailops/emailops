"""HTML email renderers, synthetic PDF/DOCX builders, and invoice payloads."""
from __future__ import annotations

import html as _html
import io
import textwrap
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape as _xml_escape

from .types import RNG, demo_id

# ──────────────────────────────────────────────────────────────────────────────
# Rich HTML email builders
#
# All builders take the canonical plain-text `body` and wrap it in realistic
# email HTML (zero remote images, pure inline CSS) so opening any email in a
# demo or screen recording looks authentic while leaving plain-text `body` —
# and therefore every `demo_id()` hash and `emails_fts` row — untouched.
# ──────────────────────────────────────────────────────────────────────────────

_FONT = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif"
_MONO = "ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, monospace"

_NEWSLETTER_SENDERS = (
    "this-week-in-rust",
    "console.dev",
    "hackernewsletter",
    "indieinfraweekly",
)
_NOTIFICATION_SENDERS = (
    "codeberg.org",
    "fly.io",
    "glitchtip.com",
    "plane.so",
    "opencollective.com",
    "metrics@emailopslabs",
    "calendar-notification@google.com",
)
_INVOICE_SENDERS = (
    "billing@hetzner.com",
    "billing@fastmail.com",
    "billing@fly.io",
    "billing@plausible.io",
    "billing@borgbase.com",
    "support@porkbun.com",
)


def _esc(s: str) -> str:
    return _html.escape(s, quote=True)


def _paragraphs_html(plain_body: str) -> str:
    """Convert double-newline blocks into clean <p> / <ul> / <pre> blocks."""
    blocks = [b.strip() for b in plain_body.strip().split("\n\n") if b.strip()]
    parts: list[str] = []
    for block in blocks:
        lines = block.splitlines()
        if all(l.lstrip().startswith(("•", "- ")) for l in lines):
            items = "".join(
                f'<li style="margin: 4px 0;">{_esc(l.lstrip("•- ").strip())}</li>'
                for l in lines
            )
            parts.append(f'<ul style="margin: 8px 0 12px 18px; padding: 0;">{items}</ul>')
        elif any(tok in block for tok in ("NullReferenceException", "TypeError:", "at OrderService", "+412", "+318")):
            parts.append(
                f'<pre style="margin: 10px 0; padding: 12px 14px; background: #f6f8fa; '
                f'border: 1px solid #d0d7de; border-radius: 6px; font-family: {_MONO}; '
                f'font-size: 12.5px; line-height: 1.5; color: #24292f; overflow-x: auto;">'
                f'{_esc(block)}</pre>'
            )
        else:
            joined = "<br>".join(_esc(l) for l in lines)
            parts.append(f'<p style="margin: 0 0 12px 0;">{joined}</p>')
    return "\n".join(parts)


def make_email_html(plain_body: str, sender_name: str = "") -> str:
    """Standard human email HTML with clean typography."""
    return (
        f'<div style="font-family: {_FONT}; font-size: 14px; line-height: 1.6; color: #1f2328;">'
        f"{_paragraphs_html(plain_body)}"
        "</div>"
    )


def make_reply_html(
    plain_body: str,
    prev_sender: str,
    prev_body: str,
    is_owner: bool = False,
    locale_code: str = "en",
) -> str:
    """Reply email HTML with a realistic quoted previous message block."""
    wrote = "escribió:" if locale_code == "es" else "wrote:"
    snippet_lines = prev_body.strip().splitlines()[:6]
    quoted = "<br>".join(_esc(l) for l in snippet_lines)
    sig = ""
    if is_owner:
        role = (
            "Consultor Rust & TypeScript · Mantenedor de EmailOps"
            if locale_code == "es"
            else "Independent Rust & TypeScript Consultant · EmailOps Maintainer"
        )
        sig = (
            '<div style="margin-top: 14px; padding-top: 10px; border-top: 1px solid #e5e7eb; '
            'font-size: 12.5px; color: #57606a;">'
            f'<strong style="color: #1f2328;">Ulises</strong> · EmailOps Labs<br>{_esc(role)}'
            "</div>"
        )
    return (
        f'<div style="font-family: {_FONT}; font-size: 14px; line-height: 1.6; color: #1f2328;">'
        f"{_paragraphs_html(plain_body)}"
        f"{sig}"
        f'<div class="gmail_quote" style="margin-top: 16px; font-size: 12.5px; color: #57606a;">'
        f'<div class="gmail_attr">On earlier message, {_esc(prev_sender)} {wrote}</div>'
        f'<blockquote class="gmail_quote" style="margin: 6px 0 0 0; padding: 6px 0 6px 12px; '
        f'border-left: 3px solid #d0d7de; color: #57606a;">{quoted}</blockquote>'
        "</div></div>"
    )


def make_newsletter_html(sender_name: str, subject: str, plain_body: str, locale_code: str = "en") -> str:
    """Newsletter card layout with top accent bar, readable body, and footer."""
    unsub_note = (
        "Recibes este boletín porque te suscribiste con tu correo de trabajo."
        if locale_code == "es"
        else "You are receiving this digest because you subscribed with your work address."
    )
    return (
        f'<div style="font-family: {_FONT}; max-width: 620px; margin: 0 auto; '
        'background: #ffffff; border: 1px solid #e5e7eb; border-radius: 10px; overflow: hidden;">'
        '<div style="background: #0f172a; color: #f8fafc; padding: 16px 22px;">'
        f'<div style="font-size: 11px; letter-spacing: 0.08em; text-transform: uppercase; color: #94a3b8;">'
        f"{_esc(sender_name)}</div>"
        f'<div style="font-size: 17px; font-weight: 600; margin-top: 4px;">{_esc(subject)}</div>'
        "</div>"
        '<div style="padding: 20px 22px; font-size: 14px; line-height: 1.65; color: #1f2328;">'
        f"{_paragraphs_html(plain_body)}"
        "</div>"
        '<div style="padding: 12px 22px; background: #f8fafc; border-top: 1px solid #e5e7eb; '
        f'font-size: 12px; color: #64748b;">{_esc(unsub_note)}</div>'
        "</div>"
    )


def make_notification_html(
    sender_name: str, sender_email: str, subject: str, plain_body: str, locale_code: str = "en"
) -> str:
    """Dev-tooling / metrics notification card with brand-colored badge."""
    s = sender_email.lower()
    accent = "#2563eb"
    badge = "Notification" if locale_code == "en" else "Notificación"
    if "glitchtip" in s:
        accent = "#dc2626"
        badge = "Alert" if locale_code == "en" else "Alerta"
    elif "codeberg" in s:
        accent = "#16a34a"
        badge = "Pull Request"
    elif "fly.io" in s:
        accent = "#7c3aed"
        badge = "Deployment" if locale_code == "en" else "Despliegue"
    elif "opencollective" in s:
        accent = "#0ea5e9"
        badge = "Sponsorship" if locale_code == "en" else "Patrocinio"
    elif "metrics@" in s:
        accent = "#0f766e"
        badge = "Weekly Metrics" if locale_code == "en" else "Métricas semanales"
    elif "plane.so" in s:
        accent = "#4f46e5"
        badge = "Work Item" if locale_code == "en" else "Tarea"
    elif "calendar" in s:
        accent = "#1f6f8b"
        badge = "Calendar" if locale_code == "en" else "Calendario"

    return (
        f'<div style="font-family: {_FONT}; max-width: 600px; border: 1px solid #e5e7eb; '
        f'border-top: 3px solid {accent}; border-radius: 8px; background: #ffffff; padding: 18px 20px;">'
        '<div style="margin-bottom: 10px;">'
        f'<span style="display: inline-block; padding: 2px 8px; border-radius: 999px; '
        f'background: {accent}18; color: {accent}; font-size: 11px; font-weight: 600; '
        f'letter-spacing: 0.03em; text-transform: uppercase;">{_esc(badge)}</span>'
        f'<span style="margin-left: 8px; font-size: 13px; font-weight: 600; color: #374151;">'
        f"{_esc(sender_name)}</span>"
        "</div>"
        f'<div style="font-size: 15px; font-weight: 600; color: #111827; margin-bottom: 12px;">'
        f"{_esc(subject)}</div>"
        f'<div style="font-size: 13.5px; line-height: 1.6; color: #1f2328;">{_paragraphs_html(plain_body)}</div>'
        "</div>"
    )


def make_invoice_html(
    vendor: str,
    subject: str,
    plain_body: str,
    filename: str,
    total_value: str,
    locale_code: str = "en",
) -> str:
    """Billing email with a compact summary table and PDF-attached callout."""
    lbl_vendor = "Proveedor" if locale_code == "es" else "Vendor"
    lbl_total = "Importe" if locale_code == "es" else "Total"
    lbl_file = "Adjunto" if locale_code == "es" else "Attachment"
    return (
        f'<div style="font-family: {_FONT}; max-width: 580px; border: 1px solid #e5e7eb; '
        'border-radius: 8px; background: #ffffff; overflow: hidden;">'
        '<div style="padding: 14px 20px; background: #f8fafc; border-bottom: 1px solid #e5e7eb; '
        'display: flex; justify-content: space-between; align-items: center;">'
        f'<strong style="font-size: 15px; color: #0f172a;">{_esc(vendor)}</strong>'
        f'<span style="font-size: 13px; font-weight: 600; color: #0f766e;">{_esc(total_value)}</span>'
        "</div>"
        f'<div style="padding: 18px 20px; font-size: 14px; line-height: 1.6; color: #1f2328;">'
        f"{_paragraphs_html(plain_body)}"
        '<table style="width: 100%; border-collapse: collapse; margin-top: 12px; font-size: 13px;">'
        f'<tr><td style="padding: 6px 0; color: #64748b; border-top: 1px solid #f1f5f9;">{lbl_vendor}</td>'
        f'<td style="padding: 6px 0; text-align: right; font-weight: 500; border-top: 1px solid #f1f5f9;">{_esc(vendor)}</td></tr>'
        f'<tr><td style="padding: 6px 0; color: #64748b; border-top: 1px solid #f1f5f9;">{lbl_total}</td>'
        f'<td style="padding: 6px 0; text-align: right; font-weight: 600; border-top: 1px solid #f1f5f9;">{_esc(total_value)}</td></tr>'
        f'<tr><td style="padding: 6px 0; color: #64748b; border-top: 1px solid #f1f5f9;">{lbl_file}</td>'
        f'<td style="padding: 6px 0; text-align: right; font-family: {_MONO}; font-size: 12px; '
        f'color: #334155; border-top: 1px solid #f1f5f9;">{_esc(filename)}</td></tr>'
        "</table></div></div>"
    )


def render_styled_html(
    *,
    sender_name: str,
    sender_email: str,
    subject: str,
    body: str,
    style: str = "auto",
    locale_code: str = "en",
) -> str:
    """Pick the right HTML template automatically (or by explicit style)."""
    s = sender_email.lower()
    chosen = style
    if chosen == "auto":
        if any(tok in s for tok in _NEWSLETTER_SENDERS):
            chosen = "newsletter"
        elif any(tok in s for tok in _NOTIFICATION_SENDERS):
            chosen = "notification"
        else:
            chosen = "plain"

    if chosen == "newsletter":
        return make_newsletter_html(sender_name, subject, body, locale_code=locale_code)
    if chosen == "notification":
        return make_notification_html(sender_name, sender_email, subject, body, locale_code=locale_code)
    return make_email_html(body, sender_name)


# ──────────────────────────────────────────────────────────────────────────────
# Pure-Python PDF & DOCX builders
# ──────────────────────────────────────────────────────────────────────────────

def _pdf_escape(s: str) -> bytes:
    """Escape `( ) \\` for PDF string literals and encode to WinAnsi (cp1252)."""
    out: list[bytes] = []
    for ch in s:
        if ch == "(":
            out.append(b"\\(")
        elif ch == ")":
            out.append(b"\\)")
        elif ch == "\\":
            out.append(b"\\\\")
        else:
            try:
                out.append(ch.encode("cp1252"))
            except UnicodeEncodeError:
                out.append(b"?")
    return b"".join(out)


def _build_invoice_pdf(
    vendor: str,
    header_lines: list[str],
    items: list[tuple[str, str]],
    total_label: str,
    total_value: str,
) -> bytes:
    """Build a one-page invoice PDF that any viewer renders cleanly."""
    content: list[bytes] = [b"BT"]
    content += [b"/F1 24 Tf", b"72 740 Td", b"(" + _pdf_escape(vendor) + b") Tj"]
    content += [b"/F1 11 Tf", b"0 -28 Td"]
    for line in header_lines:
        content += [b"(" + _pdf_escape(line) + b") Tj", b"0 -14 Td"]
    content += [b"0 -16 Td"]
    for desc, amount in items:
        content += [
            b"(" + _pdf_escape(desc) + b") Tj",
            b"360 0 Td",
            b"(" + _pdf_escape(amount) + b") Tj",
            b"-360 -16 Td",
        ]
    content += [
        b"/F1 14 Tf",
        b"0 -16 Td",
        b"(" + _pdf_escape(total_label) + b") Tj",
        b"360 0 Td",
        b"(" + _pdf_escape(total_value) + b") Tj",
    ]
    content += [b"ET"]
    stream = b"\n".join(content)

    objs: list[bytes] = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
        b"<< /Length " + str(len(stream)).encode("ascii") + b" >>\nstream\n" + stream + b"\nendstream",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]

    out = bytearray()
    out += b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n"
    offsets: list[int] = []
    for i, body in enumerate(objs, start=1):
        offsets.append(len(out))
        out += f"{i} 0 obj\n".encode("ascii") + body + b"\nendobj\n"
    xref_off = len(out)
    out += f"xref\n0 {len(objs) + 1}\n".encode("ascii")
    out += b"0000000000 65535 f \n"
    for off in offsets:
        out += f"{off:010d} 00000 n \n".encode("ascii")
    out += b"trailer\n"
    out += f"<< /Size {len(objs) + 1} /Root 1 0 R >>\n".encode("ascii")
    out += f"startxref\n{xref_off}\n%%EOF\n".encode("ascii")
    return bytes(out)


def _build_docx(title: str, paragraphs: list[str], table: list[list[str]]) -> bytes:
    """A minimal Word (.docx) file: `title`, then a table of `table` rows, then
    `paragraphs`. Only the parts Word and the app's viewer need."""
    def para(text: str, bold: bool = False) -> str:
        run_props = "<w:rPr><w:b/></w:rPr>" if bold else ""
        return f'<w:p><w:r>{run_props}<w:t xml:space="preserve">{_xml_escape(text)}</w:t></w:r></w:p>'

    rows = "".join(
        "<w:tr>" + "".join(f"<w:tc>{para(cell, bold=i == 0)}</w:tc>" for cell in row) + "</w:tr>"
        for i, row in enumerate(table)
    )
    body = (
        para(title, bold=True)
        + '<w:tbl><w:tblPr><w:tblBorders><w:insideH w:val="single" w:sz="4"/></w:tblBorders></w:tblPr>'
        + rows + "</w:tbl>"
        + "".join(para(p) for p in paragraphs)
    )
    document = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        f"<w:body>{body}</w:body></w:document>"
    )
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" '
        'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        "</Types>"
    )
    rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" '
        'Target="word/document.xml"/></Relationships>'
    )
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as docx:
        for name, data in (
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", rels),
            ("word/document.xml", document),
        ):
            docx.writestr(zipfile.ZipInfo(name, date_time=(2026, 3, 1, 0, 0, 0)), data, zipfile.ZIP_DEFLATED)
    return out.getvalue()


def _build_text_pdf(
    title: str,
    paragraphs: list[str],
    line_chars: int = 95,
    lines_per_page: int = 48,
) -> bytes:
    """A plain multi-page text PDF: `title` on the first page, then the
    paragraphs wrapped at `line_chars`, `lines_per_page` lines a page."""
    lines: list[str] = [title, ""]
    for paragraph in paragraphs:
        lines += textwrap.wrap(paragraph, line_chars) + [""]
    pages = [lines[i:i + lines_per_page] for i in range(0, len(lines), lines_per_page)]

    kids = " ".join(f"{4 + 2 * i} 0 R" for i in range(len(pages)))
    objs: list[bytes] = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Kids [{kids}] /Count {len(pages)} >>".encode("ascii"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    ]
    for i, page in enumerate(pages):
        content: list[bytes] = [b"BT", b"/F1 10 Tf", b"14 TL", b"56 750 Td"]
        for line in page:
            content += [b"(" + _pdf_escape(line) + b") Tj", b"T*"]
        content += [b"ET"]
        stream = b"\n".join(content)
        objs.append(
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {5 + 2 * i} 0 R "
            "/Resources << /Font << /F1 3 0 R >> >> >>".encode("ascii")
        )
        objs.append(b"<< /Length " + str(len(stream)).encode("ascii") + b" >>\nstream\n" + stream + b"\nendstream")

    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets: list[int] = []
    for i, body in enumerate(objs, start=1):
        offsets.append(len(out))
        out += f"{i} 0 obj\n".encode("ascii") + body + b"\nendobj\n"
    xref_off = len(out)
    out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode("ascii")
    for off in offsets:
        out += f"{off:010d} 00000 n \n".encode("ascii")
    out += f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n".encode("ascii")
    return bytes(out)


# The facts the open-document eval asks about; every other clause is filler.
_MSA_FACTS = {
    1: "Parties. This Agreement is made between Larkspur Freight Ltd (the Customer) and EmailOps Labs "
       "(the Provider), each a Party.",
    3: "Term. The Agreement starts on 1 March 2026 and runs for twenty-four (24) months, unless ended "
       "earlier under clause 37.",
    7: "Fees. The Customer pays the Provider a support retainer of EUR 350 per month, invoiced monthly in "
       "advance and payable within thirty (30) days of the invoice date.",
    37: "Early termination. Either Party may end this Agreement on sixty (60) days' written notice. If the "
        "Customer ends it before the end of the Term for any reason other than the Provider's material "
        "breach, the Customer pays the Provider an early termination fee of EUR 1,750 within thirty (30) "
        "days of the termination date.",
}
_MSA_TOPICS = [
    "Service levels", "Support hours", "Change requests", "Personnel", "Subcontractors", "Reporting",
    "Acceptance", "Warranties", "Confidentiality", "Data protection", "Security measures", "Audits",
    "Intellectual property", "Licences", "Third-party software", "Insurance", "Liability", "Indemnities",
    "Force majeure", "Assignment", "Notices", "Records", "Non-solicitation", "Publicity", "Compliance",
    "Anti-bribery", "Export control", "Disputes", "Escalation", "Mediation", "Severability", "Waiver",
    "Entire agreement", "Amendments", "Counterparts", "Survival", "Governing law", "Interpretation",
]


def _msa_clauses(count: int = 40) -> list[str]:
    """The clauses of the synthetic master services agreement: the facts in
    `_MSA_FACTS` at their numbers, boilerplate (~1 KB each) everywhere else."""
    clauses: list[str] = []
    topics = iter(_MSA_TOPICS)
    for n in range(1, count + 1):
        if n in _MSA_FACTS:
            clauses.append(f"{n}. {_MSA_FACTS[n]}")
            continue
        topic = next(topics)
        clauses.append(
            f"{n}. {topic}. The Provider shall perform its obligations under this clause with reasonable "
            f"skill and care and in line with good industry practice. Each Party shall keep the other "
            f"informed of any matter that may affect {topic.lower()}, and shall act in good faith to "
            f"resolve any question about it promptly. Where the Customer asks for a change that affects "
            f"{topic.lower()}, the Parties shall agree its scope, timing and cost in writing before work "
            f"begins. Nothing in this clause limits any other right or remedy of either Party under this "
            f"Agreement. The obligations in this clause apply for the whole Term and for any period during "
            f"which the Provider continues to provide services after it, and are read together with the "
            f"definitions in clause {count - 2}."
        )
    return clauses


# ──────────────────────────────────────────────────────────────────────────────
# Invoice payloads & expansion
# ──────────────────────────────────────────────────────────────────────────────

INVOICE_MONTHS_EN = ["January", "February", "March", "April", "May", "June"]
INVOICE_MONTHS_ES = ["enero", "febrero", "marzo", "abril", "mayo", "junio"]
INVOICE_AMOUNTS = ["1,847.12", "2,104.55", "1,612.40", "2,318.09", "1,950.27", "2,228.14"]
INVOICE_AMOUNTS_ES = ["1.847,12", "2.104,55", "1.612,40", "2.318,09", "1.950,27", "2.228,14"]

_MONTH_LABELS_EN = {
    "jan": "January", "feb": "February", "mar": "March",
    "apr": "April", "may": "May", "jun": "June",
}
_MONTH_LABELS_ES = {
    "ene": "enero", "feb": "febrero", "mar": "marzo",
    "abr": "abril", "may": "mayo", "jun": "junio",
}

# Structured invoice catalog for both PDF rendering and pre-populated Lens rows.
# Maps vendor -> (numeric_amount, currency_code, en_tuple, es_tuple)
INVOICE_CATALOG: dict[str, tuple[float, str, tuple, tuple]] = {
    "Hetzner": (
        41.77, "EUR",
        ([
            ("Cloud server CPX31 × 2 (Falkenstein)", "€35.78"),
            ("Volume storage 100 GB", "€4.80"),
            ("Floating IPv4", "€1.19"),
        ], "€41.77", "€0.00 (reverse charge)", "€41.77"),
        ([
            ("Servidor cloud CPX31 × 2 (Falkenstein)", "35,78 €"),
            ("Almacenamiento en volumen 100 GB", "4,80 €"),
            ("IPv4 flotante", "1,19 €"),
        ], "41,77 €", "0,00 € (inversión del sujeto pasivo)", "41,77 €"),
    ),
    "Fastmail": (
        5.00, "USD",
        ([("Standard plan × 1 user", "$5.00")], "$5.00", "$0.00", "$5.00"),
        ([("Plan Standard × 1 usuario", "$5.00")], "$5.00", "$0.00", "$5.00"),
    ),
    "Fly.io": (
        28.61, "USD",
        ([
            ("Shared-cpu-1x compute", "$18.40"),
            ("Postgres (256 MB)", "$7.00"),
            ("Outbound bandwidth", "$3.21"),
        ], "$28.61", "$0.00", "$28.61"),
        ([
            ("Cómputo shared-cpu-1x", "$18.40"),
            ("Postgres (256 MB)", "$7.00"),
            ("Ancho de banda saliente", "$3.21"),
        ], "$28.61", "$0.00", "$28.61"),
    ),
    "Plausible": (
        9.00, "EUR",
        ([("Analytics — Growth (10k pageviews/mo)", "€9.00")], "€9.00", "€0.00 (reverse charge)", "€9.00"),
        ([("Analítica — Growth (10k visitas/mes)", "9,00 €")], "9,00 €", "0,00 € (inversión del sujeto pasivo)", "9,00 €"),
    ),
    "BorgBase": (
        6.00, "USD",
        ([("Backup storage 250 GB", "$6.00"), ("3 repositories", "$0.00")], "$6.00", "$0.00", "$6.00"),
        ([("Almacenamiento de copias 250 GB", "$6.00"), ("3 repositorios", "$0.00")], "$6.00", "$0.00", "$6.00"),
    ),
    "Porkbun": (
        11.06, "USD",
        ([("Domain renewal — emailopslabs.dev (1 yr)", "$11.06"), ("WHOIS privacy", "$0.00")], "$11.06", "$0.00", "$11.06"),
        ([("Renovación de dominio — emailopslabs.dev (1 año)", "$11.06"), ("Privacidad WHOIS", "$0.00")], "$11.06", "$0.00", "$11.06"),
    ),
}

# English invoices the chat evals ask about as unread ("oldest unread email",
# "unread mail from BorgBase"); every other English invoice is read.
UNREAD_INVOICES_EN = {
    "BorgBase invoice for January 2026",
    "Your Hetzner Cloud invoice for February 2026",
    "BorgBase invoice for April 2026",
}

UNREAD_INVOICES_ES = {
    "Factura de BorgBase de enero de 2026",
    "Tu factura de Hetzner Cloud de febrero de 2026",
    "Factura de BorgBase de abril de 2026",
}


def invoice_is_read(subject: str, locale_code: str, roll: float) -> bool:
    if locale_code == "en":
        return subject not in UNREAD_INVOICES_EN
    if locale_code == "es":
        return subject not in UNREAD_INVOICES_ES
    return roll < 0.85


def invoice_number_for(vendor: str, month_label: str, locale_code: str) -> str:
    return f"INV-2026-{demo_id('', vendor, month_label, locale_code, length=6).upper()}"


def invoice_amount_and_currency(vendor: str) -> tuple[float, str]:
    entry = INVOICE_CATALOG.get(vendor)
    if entry is None:
        return 100.0, "EUR"
    return entry[0], entry[1]


def _invoice_payload(
    vendor: str,
    month_label: str,
    locale_code: str,
) -> tuple[str, list[str], list[tuple[str, str]], str, str]:
    """Return (display_vendor, header_lines, items, total_label, total_value)."""
    es = locale_code == "es"
    invoice_no = invoice_number_for(vendor, month_label, locale_code)
    period_lbl = "Período de facturación" if es else "Billing period"
    invoice_lbl = "Factura nº" if es else "Invoice #"
    issue_lbl = "Fecha de emisión" if es else "Issue date"
    bill_to_lbl = "Facturar a" if es else "Bill to"
    bill_to_val = "EmailOps Labs — ulises@emailopslabs.dev"
    subtotal_lbl = "Subtotal"
    tax_lbl = "IVA / Impuestos" if es else "Tax / VAT"
    total_lbl = "Total"

    # Keep EN issue date at 2026-05-14 so `open_document.yaml` goldens stay exact.
    if es:
        month_num = (INVOICE_MONTHS_ES.index(month_label) + 1) if month_label in INVOICE_MONTHS_ES else 5
        issue_date = f"2026-{month_num:02d}-05"
    else:
        issue_date = "2026-05-14"

    header = [
        f"{invoice_lbl}: {invoice_no}",
        f"{issue_lbl}: {issue_date}",
        f"{period_lbl}: {month_label} 2026",
        f"{bill_to_lbl}: {bill_to_val}",
    ]

    entry = INVOICE_CATALOG.get(vendor)
    if entry is None:
        return vendor, header, [("Service charge", "€100.00")], total_lbl, "€100.00"

    items, subtotal_val, tax_val, total_val = entry[3] if es else entry[2]
    items_with_summary = list(items) + [(subtotal_lbl, subtotal_val), (tax_lbl, tax_val)]
    return vendor, header, items_with_summary, total_lbl, total_val


def _write_invoice_pdf(
    demo_dir: Path,
    account_id: str,
    vendor: str,
    month_label: str,
    locale_code: str,
) -> tuple[str, int, str]:
    """Write a mock invoice PDF under `{demo_dir}/attachments/{account_id}/`.
    Returns `(relative_path, byte_size, total_value)`."""
    display_vendor, header, items, total_lbl, total_val = _invoice_payload(
        vendor, month_label, locale_code
    )
    pdf = _build_invoice_pdf(display_vendor, header, items, total_lbl, total_val)
    file_id = demo_id("", account_id, vendor, month_label, locale_code, length=32)
    rel = f"attachments/{account_id}/{file_id}.pdf"
    abs_path = demo_dir / rel
    abs_path.parent.mkdir(parents=True, exist_ok=True)
    abs_path.write_bytes(pdf)
    return rel, len(pdf), total_val


def _write_project_brief_pdf(demo_dir: Path, account_id: str, email_id: str, locale_code: str) -> tuple[str, int]:
    """Write a real PDF on disk for Carla's marketing-site project brief."""
    es = locale_code == "es"
    title = (
        "Bahía Studio — Brief de rediseño del sitio de marketing"
        if es
        else "Bahía Studio — Marketing Site Rebuild Brief"
    )
    paragraphs = (
        [
            "Cliente: Bahía Studio (Carla Méndez, carla@bahiastudio.co)",
            "Objetivo: reconstruir el sitio público priorizando rendimiento (Core Web Vitals > 95), accesibilidad WCAG 2.1 AA y edición sencilla desde CMS.",
            "Alcance: sistema de diseño compacto, seis páginas principales (inicio, servicios, casos de éxito, precios, blog y contacto) y migración de contenido.",
            "Plazo orientativo: cuatro semanas desde la firma, con revisión de prototipo en la semana 2 y despliegue en staging en la semana 3.",
        ]
        if es
        else [
            "Client: Bahía Studio (Carla Méndez, carla@bahiastudio.co)",
            "Goal: rebuild the public marketing site with a focus on performance (Core Web Vitals > 95), WCAG 2.1 AA accessibility, and clean CMS authoring.",
            "Scope: compact design system, six core pages (home, services, case studies, pricing, blog, contact), and content migration from the existing static site.",
            "Target timeline: four weeks from kick-off, with design prototype sign-off in week 2 and staging review in week 3.",
        ]
    )
    pdf = _build_text_pdf(title, paragraphs)
    file_id = demo_id("", account_id, email_id, "project-brief.pdf", length=32)
    rel = f"attachments/{account_id}/{file_id}.pdf"
    abs_path = demo_dir / rel
    abs_path.parent.mkdir(parents=True, exist_ok=True)
    abs_path.write_bytes(pdf)
    return rel, len(pdf)


def _month_label_from_filename(filename: str, locale_code: str) -> str:
    table = _MONTH_LABELS_ES if locale_code == "es" else _MONTH_LABELS_EN
    stem = filename.rsplit(".", 1)[0].lower()
    for token, label in table.items():
        if stem.endswith(f"-{token}") or stem.endswith(f"_{token}") or token in stem.split("-"):
            return label
    return next(iter(table.values()))


def expand_invoices(
    templates: list[tuple[str, str, str, str, str, int, str, int]],
    locale_code: str,
) -> list[tuple[str, str, str, str, str, str, int]]:
    months = INVOICE_MONTHS_ES if locale_code == "es" else INVOICE_MONTHS_EN
    amounts = INVOICE_AMOUNTS_ES if locale_code == "es" else INVOICE_AMOUNTS
    out: list[tuple[str, str, str, str, str, str, int]] = []
    for sender_name, sender_email, subject, body, category, weight, filename, size in templates:
        for i in range(weight):
            month = months[i % len(months)]
            month_short = month[:3].lower()
            amount = amounts[i % len(amounts)]
            ctx = {"month": month, "month_short": month_short, "amount": amount}
            s = subject.format(**ctx)
            b = body.format(**ctx)
            fn = filename.format(**ctx)
            out.append((sender_name, sender_email, s, b, category, fn, size))
    RNG.shuffle(out)
    return out
