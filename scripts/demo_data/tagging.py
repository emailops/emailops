"""Email classification tag inference (intent, topic, priority, company)."""
from __future__ import annotations

INTENT_BY_KEYWORD: list[tuple[str, str]] = [
    # Prospect / lead language -> "request" (listed first so a proposal inquiry
    # that also mentions pricing or asks a question still tags as a request).
    ("proposal", "request"),
    ("project inquiry", "request"),
    ("looking for", "request"),
    ("freelance", "request"),
    ("availability", "request"),
    ("estimate", "request"),
    ("quote", "request"),
    ("scope of work", "request"),
    ("engagement", "request"),
    ("propuesta", "request"),
    ("presupuesto", "request"),
    ("disponibilidad", "request"),
    ("consulta de proyecto", "request"),
    ("colaboración", "request"),
    # English
    ("invoice", "billing"),
    ("bill", "billing"),
    ("renewal", "billing"),
    ("pricing", "billing"),
    ("bug", "complaint"),
    ("issue", "complaint"),
    ("error", "complaint"),
    ("question", "question"),
    ("?", "question"),
    ("congrats", "feedback"),
    ("thanks", "feedback"),
    ("intro", "introduction"),
    ("introduce", "introduction"),
    ("call", "scheduling"),
    ("meeting", "scheduling"),
    ("scheduled", "scheduling"),
    ("shipped", "delivery"),
    ("deployment", "delivery"),
    ("delivered", "delivery"),
    ("approve", "approval"),
    ("sign", "approval"),
    # Spanish — canonical tag values stay English; only keywords match Spanish.
    ("factura", "billing"),
    ("facturación", "billing"),
    ("recibo", "billing"),
    ("renovación", "billing"),
    ("precios", "billing"),
    ("incidencia", "complaint"),
    ("fallo", "complaint"),
    ("reporte", "complaint"),
    ("pregunta", "question"),
    ("¿", "question"),
    ("enhorabuena", "feedback"),
    ("gracias", "feedback"),
    ("introducción", "introduction"),
    ("presentar", "introduction"),
    ("llamada", "scheduling"),
    ("reunión", "scheduling"),
    ("agendado", "scheduling"),
    ("enviado", "delivery"),
    ("despliegue", "delivery"),
    ("entregado", "delivery"),
    ("aprobar", "approval"),
    ("firmar", "approval"),
]

TOPIC_BY_SENDER_SUBSTR: list[tuple[str, str]] = [
    # EU indie / privacy-first stack (EmailOps Labs persona)
    ("hetzner", "operations"),
    ("fly.io", "operations"),
    ("scaleway", "operations"),
    ("borgbase", "operations"),
    ("fastmail", "operations"),
    ("porkbun", "operations"),
    ("plausible", "marketing"),
    ("codeberg", "project"),
    ("forgejo", "project"),
    ("glitchtip", "operations"),
    ("plane", "project"),
    ("opencollective", "finance"),
    ("liberapay", "finance"),
    ("emailopslabs.dev", "project"),
    ("emailopslabs.es", "project"),
    ("this-week-in-rust", "marketing"),
    ("console.dev", "marketing"),
    ("hackernewsletter", "marketing"),
    ("indieinfraweekly", "operations"),
    ("harborlight-weekly", "marketing"),
    ("bookshop", "personal"),
    ("bandcamp", "personal"),
    ("casamarina", "travel"),
    ("andeanair", "travel"),
    ("onepatient", "personal"),
    ("nordmart", "personal"),
    ("kelvo", "support"),
    ("parcelhub", "personal"),
    ("calendar-notification", "operations"),
    ("calendar.google.com", "operations"),
    # Legacy / general SaaS patterns
    ("stripe", "billing"),
    ("aws", "billing"),
    ("vercel", "operations"),
    ("github", "project"),
    ("linear", "project"),
    ("notion", "project"),
    ("figma", "project"),
    ("sentry", "operations"),
    ("slack", "operations"),
    ("calendly", "operations"),
    ("calendar", "operations"),
    ("greenhouse", "hiring"),
    ("recruit", "hiring"),
    ("vc", "finance"),
    ("substack", "marketing"),
    ("newsletter", "marketing"),
    ("ycombinator", "education"),
    ("airbnb", "travel"),
    ("spotify", "personal"),
    ("strava", "personal"),
    ("amazon", "personal"),
    ("rei", "personal"),
]

# Priority, the classifier's third tag (`PRIORITY_LEVELS`: urgent / normal /
# low). Only the client-facing incident is urgent, so "urgent mail this week"
# has a short, known answer and older windows have none; notifications and
# marketing are low, everything else normal.
URGENT_SUBJECT_SUBSTR: tuple[str, ...] = (
    "production bug",
    "new error:",
    "error en producción",
    "nuevo error:",
)

# Mirror of `PERSONAL_EMAIL_DOMAINS` in src-tauri/src/util/email_addr.rs — kept
# in sync so the demo's company labels behave identically to the prod app's
# `company_label_for`.
PERSONAL_EMAIL_DOMAINS: frozenset[str] = frozenset({
    "gmail.com", "googlemail.com",
    "outlook.com", "hotmail.com", "live.com", "msn.com",
    "outlook.es", "outlook.fr", "outlook.de", "outlook.it",
    "outlook.com.br", "outlook.com.ar", "outlook.com.mx", "outlook.co.uk",
    "hotmail.es", "hotmail.fr", "hotmail.de", "hotmail.it",
    "hotmail.com.br", "hotmail.com.ar", "hotmail.com.mx", "hotmail.co.uk", "hotmail.co",
    "live.es", "live.fr", "live.de", "live.it",
    "live.com.mx", "live.com.ar", "live.co.uk",
    "yahoo.com", "yahoo.co.uk", "yahoo.es", "yahoo.fr", "yahoo.de", "yahoo.it",
    "yahoo.com.br", "yahoo.com.ar", "yahoo.com.mx", "yahoo.ca", "yahoo.com.au",
    "ymail.com", "rocketmail.com",
    "icloud.com", "me.com", "mac.com",
    "proton.me", "protonmail.com", "pm.me",
    "aol.com",
    "gmx.com", "gmx.de", "gmx.net", "gmx.es", "gmx.fr", "gmx.at", "gmx.ch", "gmx.co.uk",
    "mail.com", "fastmail.com", "fastmail.fm", "zoho.com",
    "tutanota.com", "tutamail.com", "tuta.io",
    "telefonica.net", "movistar.es", "terra.es", "ya.com",
})


def infer_intent(subject: str, body: str) -> str:
    haystack = (subject + " " + body).lower()
    for kw, intent in INTENT_BY_KEYWORD:
        if kw in haystack:
            return intent
    return "notification"


def infer_topic(sender_email: str) -> str:
    s = sender_email.lower()
    for substr, topic in TOPIC_BY_SENDER_SUBSTR:
        if substr in s:
            return topic
    return "operations"


def infer_priority(subject: str, intent: str, topic: str) -> str:
    s = subject.lower()
    if any(substr in s for substr in URGENT_SUBJECT_SUBSTR):
        return "urgent"
    if intent == "notification" or topic == "marketing":
        return "low"
    return "normal"


def company_label_for(sender_email: str) -> str:
    """Port of `src-tauri/src/util/email_addr.rs::company_label_for`.
    Personal-domain -> full lowercased address. Corporate -> strip rightmost
    TLD label."""
    addr = sender_email.strip().lower()
    if "@" not in addr:
        return addr
    _, domain = addr.rsplit("@", 1)
    domain = domain.strip(".").strip()
    if domain in PERSONAL_EMAIL_DOMAINS:
        return addr
    stem, _, _ = domain.rpartition(".")
    return stem if stem else domain
