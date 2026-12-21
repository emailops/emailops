"""Spanish demo content — Ulises / EmailOps Labs (full parity with EN)."""
from __future__ import annotations

from .types import Account, Locale, SentInvoice, SentInvoices, Thread, now_plus_days

# ──────────────────────────────────────────────────────────────────────────────
# Spanish accounts — same privacy-aligned Ulises / EmailOps Labs persona with
# distinct account IDs so EN and ES demos never collide.
# ──────────────────────────────────────────────────────────────────────────────

ACCOUNT_WORK_ES = Account(
    id="demo-acct-work-es",
    provider="imap",
    email="ulises@emailopslabs.dev",
    name="Ulises · EmailOps Labs",
)
ACCOUNT_PERSONAL_ES = Account(
    id="demo-acct-personal-es",
    provider="imap",
    email="ulises@fastmail.com",
    name="Ulises",
)
ACCOUNT_CALENDAR_ES = Account(
    id="demo-acct-calendar-es",
    provider="gmail",
    email="ulises.emailopslabs@gmail.com",
    name="Ulises · Google Calendar",
)

# ──────────────────────────────────────────────────────────────────────────────
# Curated Spanish work threads (native copy, matching EN structure)
# ──────────────────────────────────────────────────────────────────────────────

WORK_THREADS_ES: list[Thread] = [
    # ── Consultoría: Faro Logistics ────────────────────────────────────────
    Thread("Marisol Vega", "marisol@farologistics.com",
           "Resumen de la demo del sprint 5 y próximo hito", "primary",
           [("them",
             "Hola Ulises,\n\nGracias por la demo del sprint 5 hoy — la vista "
             "de seguimiento de pedidos en tiempo real ha quedado genial. ¿Me "
             "puedes mandar un resumen corto con lo previsto para el siguiente "
             "hito?\n\nMarisol"),
            ("me",
             "Hola Marisol,\n\nResumen: hemos entregado la vista de seguimiento "
             "de pedidos, la exportación a CSV y la cola de reintentos de webhooks. "
             "Próximo hito (M6): API de tarifas de transportistas y registro de "
             "auditoría — objetivo en dos semanas.\n\nUn saludo,\nUlises")],
           days_ago=4, cc=["ops@farologistics.com"]),
    Thread("Marisol Vega", "marisol@farologistics.com",
           "Error en producción: pedidos atascados en 'processing'", "primary",
           [("them",
             "Ulises — desde esta mañana hay varios pedidos atascados en "
             "'processing' que no pasan a 'shipped'. Ya nos están escribiendo "
             "clientes. ¿Puedes mirarlo cuanto antes?\n\nMarisol"),
            ("me",
             "Lo estoy mirando ahora mismo — el webhook del transportista está "
             "haciendo timeout en los reintentos. Revierto el cambio de la cola "
             "y amplío el timeout. Te confirmo en unos minutos.\n\nUlises"),
            ("them",
             "Gracias — ya vuelven a avanzar. Mil gracias por la rapidez.")],
           days_ago=2, read=False, cc=["ops@farologistics.com"]),
    # ── Consultoría: Lumen Health ──────────────────────────────────────────
    Thread("Tomás Iglesias", "tomas@lumenhealth.eu",
           "Propuesta aceptada — arrancamos la API en Rust", "primary",
           [("them",
             "Hola Ulises,\n\nBuenas noticias: el equipo ha aprobado tu propuesta "
             "para reescribir en Rust la API de historiales clínicos. Te adjunto "
             "el SOW firmado. ¿Podemos arrancar el lunes?\n\nTomás\nCTO, Lumen Health")],
           days_ago=9, cc=["security@lumenhealth.eu"]),
    Thread("Tomás Iglesias", "tomas@lumenhealth.eu",
           "Latencia en el endpoint /search", "primary",
           [("them",
             "Hola Ulises — la latencia p95 de /search subió a ~1,8 s tras el "
             "último despliegue. El perfilado apunta a la consulta del índice de "
             "pacientes. ¿Lo puedes revisar esta semana?\n\nTomás"),
            ("me",
             "Me pongo con ello — falta un índice compuesto en (org_id, "
             "updated_at). Preparo la migración y el ajuste de consulta, y paso "
             "benchmark antes de desplegar.\n\nUlises")],
           days_ago=5, cc=["security@lumenhealth.eu"]),
    # ── Consultoría: Bahía Studio ──────────────────────────────────────────
    Thread("Carla Méndez", "carla@bahiastudio.co",
           "Factura #2026-014 — Hito de mayo", "primary",
           [("me",
             "Hola Carla,\n\nTe adjunto la factura #2026-014 del hito de mayo "
             "(rediseño móvil y optimización de rendimiento): 2.400 €, a 15 días. "
             "¡Gracias por un sprint tan fluido!\n\nUlises")],
           mailbox="sent", days_ago=6),
    Thread("Carla Méndez", "carla@bahiastudio.co",
           "El menú móvil se solapa con el pie de página", "primary",
           [("them",
             "Ulises — en Safari de iOS la navegación inferior tapa el pie de "
             "página en precios. Es un detalle pequeño, pero se nota roto.\n\n"
             "Carla"),
            ("me",
             "Arreglado — era un tema de safe-area-inset. Ya está en staging; "
             "¿me confirmas en tu móvil?\n\nUlises")],
           days_ago=3),
    # ── Herramientas de desarrollo (stack indie europeo) ───────────────────
    Thread("Codeberg", "notifications@codeberg.org",
           "[faro-logistics/dashboard] PR #58: API de tarifas de transportistas", "updates",
           [("them",
             "Marisol Vega ha aprobado tu pull request:\n\nfeat(rates): integrar "
             "API de tarifas con caché\n\n+412 −96 en 9 archivos. Listo para "
             "fusionar.")],
           days_ago=1),
    Thread("Fly.io", "noreply@fly.io",
           "Despliegue completado: lumen-api (producción)", "updates",
           [("them",
             "Tu despliegue de lumen-api en producción ha terminado "
             "correctamente.\n\nRegión: fra (Frankfurt)\nImagen: lumen-api:2026.06\n"
             "Duración: 38 s")],
           days_ago=1),
    Thread("GlitchTip", "alerts@glitchtip.com",
           "[Faro] Nuevo error: NullReferenceException en OrderService", "updates",
           [("them",
             "Se ha detectado un error nuevo 6 veces en la última hora.\n\n"
             "NullReferenceException: order.carrier is null\n"
             "at OrderService.markShipped (services/order.ts:88)")],
           days_ago=2),
    Thread("Plane", "no-reply@plane.so",
           "Carla te asignó 'Pulir estados vacíos' en el tablero de Bahía",
           "updates",
           [("them",
             "Carla Méndez te ha asignado una tarea:\n\nPulir estados vacíos "
             "(precios + panel)\nVencimiento: fin de semana\nProyecto: Web de "
             "Bahía Studio")],
           days_ago=2),
    # ── Mantenimiento OSS de EmailOps ──────────────────────────────────────
    Thread("Codeberg", "notifications@codeberg.org",
           "[emailops/emailops] PR #131: Soporte IMAP para Proton Bridge",
           "updates",
           [("them",
             "Un colaborador nuevo ha abierto un pull request:\n\nfeat(imap): "
             "soporte para Proton Bridge IMAP local\n\n+318 −12 en 7 archivos. "
             "Autor: lena-vasquez. Incluye pruebas.")],
           days_ago=2),
    Thread("Open Collective", "no-reply@opencollective.com",
           "EmailOps tiene un nuevo patrocinador mensual", "updates",
           [("them",
             "¡Buenas noticias! EmailOps tiene un nuevo patrocinador mensual.\n\n"
             "Patrocinador: anónimo\nImporte: 25 $/mes\nNota: 'Me encanta que la "
             "IA corra en local. ¡Seguid así!'")],
           days_ago=4),
    Thread("Diego Salas", "diego@proton.me",
           "EmailOps está en portada de Lobsters 🎉", "primary",
           [("them",
             "He visto EmailOps en portada de Lobsters esta mañana — ¡enhorabuena! "
             "El enfoque de correo local-first con IA en el dispositivo está "
             "gustando muchísimo en los comentarios. Merece un post en el blog "
             "aprovechando el tirón.\n\nDiego")],
           days_ago=6),
    # ── Boletines técnicos ─────────────────────────────────────────────────
    Thread("This Week in Rust", "noreply@this-week-in-rust.org",
           "This Week in Rust #599", "promotions",
           [("them",
             "Esta semana:\n\n• Async drop, revisitado\n• A fondo con la caché "
             "de consultas de rustc\n• Crate de la semana: bindings de sqlite-vec")],
           days_ago=3),
    Thread("Console.dev", "hi@console.dev",
           "Console #210 — herramientas para desarrolladores", "promotions",
           [("them",
             "Selección de esta semana:\n\n• Un motor de sincronización local-first "
             "para apps de escritorio\n• Un tracker de errores open-source "
             "autohospedable\n• Analítica sin cookies respetuosa con la privacidad")],
           days_ago=5),
    Thread("Hacker Newsletter", "kale@hackernewsletter.com",
           "Hacker Newsletter #648", "promotions",
           [("them",
             "Destacados:\n\n• Show HN: cliente de correo local-first con IA "
             "en el dispositivo\n• SQLite como formato de archivo de aplicación, "
             "diez años después\n• Por qué evitar la telemetría por usuario")],
           days_ago=6),
    # ── Correo frío / spam ─────────────────────────────────────────────────
    Thread("Brad Whitfield", "brad@talentrocket.io",
           "Puesto senior Rust — 200k $, 100% remoto", "promotions",
           [("them",
             "Hola Ulises,\n\nHe visto tu perfil — buscamos ingenieros Rust "
             "senior para una startup bien financiada. 180–220k $ + equity, "
             "remoto. ¿Te va una charla rápida?\n\nBrad")],
           mailbox="spam", days_ago=4),
    Thread("Megan Cole", "megan@b2bleads.co",
           "Re: Re: seguimiento", "promotions",
           [("them",
             "Ulises — refloto este correo por si quedó enterrado. Sigo "
             "encantada de enviarte el caso de estudio sobre scoring de leads "
             "con IA.\n\nMegan")],
           mailbox="spam", days_ago=7),
    # ── Hilo largo con beta tester + presupuesto de ilustraciones ──────────
    Thread("Rafael Ortega", "rafael.ortega@posteo.net",
           "Nueva versión de EmailOps", "primary",
           [("me",
             "Hola Rafael,\n\nAquí tienes la nueva versión. Esta ya va firmada "
             "y trae Lentes, que permiten analizar un conjunto de correos con la "
             "IA y sacar la información a una tabla.\n\n"
             "https://github.com/emailops/emailops/releases/tag/v0.5.0\n\n"
             "Cuéntame qué te parece.\n\nUlises"),
            ("them",
             "Hola Ulises,\n\nPerdona el silencio, llevo unas semanas a tope. "
             "Acabo de instalar la v0.6 del repo. Estos días saco un rato para "
             "probarla a fondo y cuadramos una llamada.\n\nQué alegría ver que "
             "sigues empujando el proyecto.\n\nRafael"),
            ("me",
             "Hola Rafael,\n\nSin problema, me imaginaba que ibas liado. Si te "
             "encaja, podemos vernos el miércoles a las 16:00 y lo revisamos.\n\n"
             "Ulises"),
            ("them",
             "Buenos días Ulises,\n\nMe gustaría usar el cliente unos días más "
             "con correo real de trabajo antes de la llamada. Volvemos a escribirnos "
             "la semana que viene, ¿vale?\n\nRafael"),
            ("me",
             "Claro, genial que lo pruebes con trabajo real, es la mejor forma "
             "de ver dónde aporta valor. Lo agendamos más adelante.\n\n¡Gracias!\nUlises"),
            ("me",
             "Hola Rafael,\n\nImagino que ya volviste de vacaciones; yo llegué "
             "el martes. Te escribo para ver si sigues usando la app. He seguido "
             "sacando versiones, ayer salió la 0.6.7 y el tráfico y descargas "
             "van creciendo poco a poco. Varios usuarios han reportado bugs, así "
             "que se nota uso real.\n\nAvísame y ponemos fecha a esa llamada.\n\nUlises")],
           msg_days_ago=[107, 81, 80, 76, 76, 4]),
    Thread("Juan Ramírez", "juan@ramirezdesign.example",
           "Presupuesto para las ilustraciones de la web de EmailOps", "primary",
           [("them",
             "Hola Ulises,\n\nSegún lo hablado, aquí tienes mi presupuesto para "
             "las tres ilustraciones principales de la landing de EmailOps: "
             "900 EUR en total, dos rondas de revisión incluidas, entrega en dos "
             "semanas desde la aprobación.\n\nJuan Ramírez\nRamírez Design")],
           days_ago=6, read=False),
    # ── Presupuestos enviados y recibidos ──────────────────────────────────
    Thread("Janos Kovacs", "janos@privacyhub.eu",
           "Propuesta y presupuesto: migración de analítica de PrivacyHub", "primary",
           [("me",
             "Hola Janos,\n\nSegún lo prometido, aquí tienes mi propuesta para "
             "migrar la analítica de PrivacyHub a una infraestructura autohospedada: "
             "descubrimiento, migración del esquema de eventos, paneles y dos "
             "semanas en paralelo. Presupuesto: 8.400 EUR + IVA, seis semanas, "
             "50% a la firma.\n\nUlises"),
            ("them",
             "Gracias Ulises, queda clarísimo. Lo reviso con el equipo y te "
             "digo algo la semana que viene.\n\nJanos")],
           days_ago=21),
    Thread("Carla Méndez", "carla@bahiastudio.co",
           "Presupuesto: rediseño del sitio de marketing de Bahía Studio", "primary",
           [("me",
             "Hola Carla,\n\nTras tu solicitud, te paso el presupuesto para "
             "reconstruir el sitio de marketing: 5.200 EUR + IVA por el sistema "
             "de diseño, seis páginas y migración del CMS, cuatro semanas desde "
             "el arranque.\n\nUn saludo,\nUlises")],
           mailbox="sent", days_ago=17),
    Thread("Lena Fischer", "lena@wortwerk.example",
           "Solicitud de presupuesto: traducción al alemán de la documentación", "primary",
           [("me",
             "Hola Lena,\n\n¿Podrías enviarme presupuesto para traducir la "
             "documentación de usuario de EmailOps (unas 12.000 palabras) al "
             "alemán?\n\nGracias,\nUlises"),
            ("them",
             "Hola Ulises,\n\nEncantada de ayudar. Nuestro presupuesto: 0,09 EUR "
             "por palabra, 1.080 EUR en total, entrega en diez días laborables.\n\n"
             "Lena Fischer\nWortwerk Translations")],
           days_ago=14),
]

# ──────────────────────────────────────────────────────────────────────────────
# Personal threads (Spanish)
# ──────────────────────────────────────────────────────────────────────────────

PERSONAL_THREADS_ES: list[Thread] = [
    Thread("Andean Air e-ticket", "eticket@andeanair.example",
           "ULISES, 29OCT/1610/BOGOTA", "primary",
           [("them",
             "Estimado cliente,\n\nAquí tienes tu billete electrónico con los "
             "detalles de tu vuelo. Te deseamos un feliz viaje.\n\n"
             "Localizador: QX7K2M\nBillete electrónico: 134-2201983476\n\n"
             "Vuelo AN 214 · Andean Air\n"
             "Salida: Madrid (MAD), Terminal 1 · 29 octubre 2026 · 16:10\n"
             "Llegada: Bogotá (BOG), El Dorado · 29 octubre 2026 · 19:45 (hora local)\n"
             "Pasajero: ULISES · Asiento 14C · Equipaje: 1 x 23 kg\n\n"
             "Regreso\nVuelo AN 215 · Bogotá (BOG) · 12 noviembre 2026 · 21:30 → "
             "Madrid (MAD) · 13 noviembre 2026 · 14:05\n\nAndean Air")],
           days_ago=12),
    Thread("Andean Air", "info@andeanair.example",
           "QX7K2M | Ya está abierto el check-in online para tu vuelo a Bogotá", "primary",
           [("them",
             "Hola Ulises,\n\nYa puedes hacer el check-in online para el vuelo "
             "AN 214 a Bogotá del 29 de octubre a las 16:10. Localizador QX7K2M.\n\n"
             "Andean Air")],
           days_ago=11),
    Thread("Juan Pérez", "juan.perez@mailbox.org",
           "Llaves para el fin de semana", "primary",
           [("them",
             "Hola Ulises,\n\n¿Puedes dejar las llaves de repuesto en conserjería "
             "el viernes? Llego tarde el sábado. ¡Mil gracias!\n\nJuan")],
           days_ago=5, read=False),
    Thread("Mamá", "elena@proton.me",
           "Cumpleaños de la tía Carmen el finde que viene", "primary",
           [("them",
             "Hola hijo,\n\nNo te olvides — la tía Carmen cumple 70 el sábado. "
             "Cenamos en su casa a las 21:00. ¿Puedes traer tú el vino? Uno "
             "bueno.\n\nUn beso,\nMamá"),
            ("me",
             "¡Claro! El viernes paso a por dos botellas de Ribera del Duero y "
             "llevo también algo de postre.\n\nNos vemos el sábado.\nUlises"),
            ("them",
             "Genial, le va a encantar. No llegues tarde, que todos vienen sobre las 20:45.")],
           days_ago=3, read=False),
    Thread("Sara", "sara@proton.me",
           "¿Café el sábado?", "primary",
           [("them",
             "¡Hola! Por fin vuelvo a estar en la ciudad este finde. ¿Libre el "
             "sábado por la mañana? Han abierto una cafetería con bollería de "
             "horno de leña. Invito yo.\n\nSara"),
            ("me",
             "¡Me apunto! ¿Quedamos a las 10:30 antes de que se llene?\n\nUlises")],
           days_ago=2),
    Thread("Bookshop.org", "orders@bookshop.org",
           "Tu pedido ha sido enviado", "updates",
           [("them",
             "Tu pedido de 'Working in Public' ha salido de tu librería "
             "independiente local y llegará el viernes.")],
           days_ago=4),
    Thread("Bandcamp", "noreply@bandcamp.com",
           "Nuevo lanzamiento de un artista que sigues", "promotions",
           [("them",
             "Un artista al que sigues acaba de publicar disco nuevo. Escúchalo "
             "en streaming o llévate el vinilo para apoyarlo directamente.")],
           days_ago=5),
    Thread("Casa Marina", "reservas@casamarina.pt",
           "Tu estancia en Lisboa está confirmada", "updates",
           [("them",
             "Tu reserva está confirmada.\n\nEntrada: viernes\nSalida: lunes\n"
             "Total: 420 € (pagado directamente al anfitrión)")],
           days_ago=6),
    Thread("OnePatient", "noreply@onepatient.health",
           "Recordatorio de revisión anual", "updates",
           [("them",
             "Hola Ulises, te toca tu revisión médica anual. Puedes reservar "
             "cita desde el portal de pacientes.")],
           days_ago=8),
]

CALENDAR_THREADS_ES: list[Thread] = [
    Thread("Google Calendar", "calendar-notification@google.com",
           "Invitación: Planificación del sprint 6 — Faro Logistics", "updates",
           [("them",
             "Marisol Vega ha aceptado tu invitación.\n\n"
             "Evento: Planificación del sprint 6 — Faro Logistics\n"
             "Cuándo: Mañana, 10:00 – 11:00 (Europe/Madrid)\n"
             "Dónde: Google Meet\n"
             "Invitados: marisol@farologistics.com, ulises.emailopslabs@gmail.com")],
           days_ago=1),
    Thread("Google Calendar", "calendar-notification@google.com",
           "Aceptada: Migración de analítica PrivacyHub — repaso de la propuesta", "updates",
           [("them",
             "Janos Kovacs ha aceptado esta invitación.\n\n"
             "Evento: Migración de analítica PrivacyHub — repaso de la propuesta\n"
             "Dónde: Zoom\n"
             "Invitados: janos@privacyhub.eu, ulises.emailopslabs@gmail.com")],
           days_ago=2),
    Thread("Google Calendar", "calendar-notification@google.com",
           "Agenda semanal de ulises.emailopslabs@gmail.com", "updates",
           [("them",
             "Tu agenda próxima incluye 4 reuniones de trabajo y 2 hitos de "
             "lanzamiento entre los calendarios Trabajo y Lanzamientos EmailOps.")],
           days_ago=3),
]

UNCLASSIFIED_LEADS_ES: list[tuple[str, str, str, str, tuple[int, int, int]]] = [
    ("Robin Achterberg", "robin@kaaidesign.nl",
     "Trabajo freelance en Rust para un motor de reservas",
     "Hola Ulises,\n\nDesarrollamos motores de reserva para hoteles pequeños y "
     "buscamos a alguien para migrar nuestro servicio de sincronización desde "
     "PHP. ¿Aceptas contratos de dos o tres meses?\n\nRobin Achterberg, Kaai Design",
     (2023, 11, 6)),
    ("Sofia Marchetti", "sofia@borgotools.it",
     "Presentación — app de inventario offline-first",
     "Hola,\n\nUn compañero me recomendó tus artículos sobre software local-first. "
     "Vamos a empezar una app de inventario offline-first y nos gustaría hacer "
     "una revisión de arquitectura antes de elegir stack.\n\nSofia Marchetti, Borgo Tools",
     (2024, 2, 19)),
    ("Kofi Mensah", "kofi@adinkralabs.dev",
     "Pregunta rápida sobre tus tarifas de consultoría",
     "Buenos días,\n\nSomos un equipo de cuatro personas creando herramientas "
     "de pagos y buscamos un CTO fraccional un día por semana. ¿Nos compartes "
     "tarifas y disponibilidad?\n\nKofi Mensah, Adinkra Labs",
     (2024, 8, 27)),
]

PROSPECTS_ES: list[tuple[str, str, str, str, tuple[int, int, int]]] = [
    ("Marisol Vega", "marisol@farologistics.com",
     "Consulta de proyecto: panel logístico en tiempo real",
     "Hola Ulises,\n\nSomos una startup de logística y necesitamos construir un "
     "panel de seguimiento de pedidos en tiempo real (React + backend Rust). "
     "Vimos tu trabajo en EmailOps y nos gustaría pedir propuesta para una "
     "colaboración de 2–3 meses a partir del Q2.\n\nMarisol Vega, Faro Logistics",
     (2025, 3, 12)),
    ("Tomás Iglesias", "tomas@lumenhealth.eu",
     "Buscamos desarrollador Rust — API de historiales clínicos",
     "Hola,\n\nEstamos evaluando reescribir en Rust nuestro servicio de "
     "historiales clínicos. Me gustaría pedir disponibilidad y un presupuesto "
     "orientativo. Privacidad y cumplimiento son clave para nosotros.\n\n"
     "Tomás Iglesias, CTO, Lumen Health",
     (2025, 5, 20)),
    ("Carla Méndez", "carla@bahiastudio.co",
     "Solicitud de propuesta: rediseño del sitio de marketing",
     "Hola Ulises,\n\nNos gustaría pedirte propuesta para rehacer nuestro sitio "
     "de marketing cuidando rendimiento y accesibilidad. ¿Cuál sería el alcance "
     "y presupuesto?\n\nCarla, Bahía Studio",
     (2025, 7, 8)),
    ("Priya Nair", "priya@nimbus-notes.app",
     "Ayuda freelance con una función de IA en el dispositivo",
     "Hola Ulises,\n\nNos encantó cómo EmailOps ejecuta los modelos en local. "
     "Queremos añadir resúmenes locales en nuestra app de notas y nos gustaría "
     "una colaboración corta (~6 semanas) y presupuesto.\n\nPriya, Nimbus Notes",
     (2025, 9, 15)),
    ("Janos Kovacs", "janos@privacyhub.eu",
     "Consulta de proyecto: migrar analítica a autohospedado",
     "Hola Ulises,\n\nQueremos salir de un SaaS de analítica de terceros hacia "
     "una solución autohospedada. Te pido propuesta y presupuesto para arrancar "
     "en el Q1 de 2026.\n\nJanos, PrivacyHub",
     (2025, 11, 3)),
    ("Aiko Tanaka", "aiko@deltaforge.io",
     "Pregunta rápida sobre disponibilidad para contrato Rust",
     "Hola Ulises,\n\nTenemos un contrato de 3 meses en Rust (backend orientado "
     "a eventos) para principios de 2026. ¿Estarías disponible para enviarnos "
     "propuesta?\n\nAiko, DeltaForge",
     (2025, 12, 9)),
    ("Marco Bianchi", "marco@offlinefirst.app",
     "Consulta de proyecto: motor de sincronización local-first",
     "Hola Ulises,\n\nConstruimos una app offline-first y buscamos ayuda con el "
     "motor de sincronización. ¿Nos pasas propuesta y disponibilidad?\n\nMarco",
     (2026, 2, 18)),
    ("Helena Roth", "helena@graystack.io",
     "Buscamos consultor Rust",
     "Hola,\n\nBuscamos un consultor Rust para un proyecto de dos meses. "
     "¿Cuál es tu disponibilidad y tarifa?\n\nHelena",
     (2026, 4, 22)),
]

SUPPORT_ES: list[tuple[str, str, str, str, int, bool]] = [
    ("Nadia Brunner", "nadia.brunner@proton.me",
     "¿Cómo añado una cuenta de correo nueva en EmailOps?",
     "Hola,\n\nAcabo de instalar EmailOps y me encanta que la IA funcione en "
     "local. Una duda: ¿cómo añado una segunda cuenta de correo? Tengo una "
     "cuenta de Fastmail (IMAP) y el correo del trabajo y me gustaría "
     "gestionarlos juntos.\n\n¡Gracias por crear esto!\nNadia",
     1, False),
    ("Kwame Boateng", "kwame@mailbox.org",
     "¿Puede EmailOps usar mis propios modelos de Ollama?",
     "Hola,\n\nGran aplicación. ¿Puedo conectar EmailOps a mi instancia local "
     "de Ollama o solo usa el modelo embebido de llama.cpp?\n\nKwame",
     2, True),
    ("Hiroshi Tan", "hiro@tutanota.com",
     "La búsqueda no encuentra correos en carpetas archivadas",
     "Hola,\n\nCuando busco, los resultados no parecen incluir correos "
     "archivados. ¿Es el comportamiento esperado o un bug? Puedo compartir logs.\n\nHiroshi",
     3, True),
]

STATS_ES: dict = {
    "sender_name": "Métricas EmailOps Labs",
    "sender_email": "metrics@emailopslabs.dev",
    "weeks": 13,
}

INVOICE_TEMPLATES_ES: list[tuple[str, str, str, str, str, int, str, int]] = [
    ("Hetzner", "billing@hetzner.com",
     "Tu factura de Hetzner Cloud de {month} de 2026",
     "Hola Ulises,\n\nAdjuntamos tu factura de Hetzner Cloud de {month} de 2026.\n\n"
     "Servidores: 2 × CPX31 (Falkenstein)\nEl desglose completo figura en el PDF.",
     "updates", 5, "hetzner-factura-{month_short}.pdf", 128_004),
    ("Fastmail", "billing@fastmail.com",
     "Tu recibo de Fastmail de {month} de 2026",
     "Hola,\n\nGracias por usar Fastmail. Adjuntamos tu recibo de {month} de 2026.\n\n"
     "Plan: Standard (1 usuario)",
     "updates", 5, "fastmail-recibo-{month_short}.pdf", 54_210),
    ("Fly.io", "billing@fly.io",
     "Factura de Fly.io — {month} 2026",
     "Adjuntamos tu factura de consumo de Fly.io de {month} de 2026.\n\n"
     "Apps: lumen-api, bahia-site",
     "updates", 5, "flyio-factura-{month_short}.pdf", 61_880),
    ("Plausible", "billing@plausible.io",
     "Tu factura de Plausible Analytics — {month} 2026",
     "Hola Ulises,\n\nAdjuntamos tu factura de Plausible Analytics de {month} de 2026.\n\n"
     "Plan: Growth (sin cookies)",
     "updates", 5, "plausible-factura-{month_short}.pdf", 33_140),
    ("BorgBase", "billing@borgbase.com",
     "Factura de BorgBase de {month} de 2026",
     "Adjuntamos tu factura de copias de seguridad de BorgBase de {month} de 2026.\n\n"
     "Repositorios: 3 · 250 GB",
     "updates", 5, "borgbase-factura-{month_short}.pdf", 27_902),
    ("Porkbun", "support@porkbun.com",
     "Recibo de renovación de dominio Porkbun — {month} 2026",
     "Adjuntamos el recibo de renovación de dominio.\n\n"
     "Dominio: emailopslabs.dev (1 año)",
     "updates", 1, "porkbun-recibo-{month_short}.pdf", 24_500),
]

ATTACHMENT_RULES_ES: list[tuple[str, str | None, str | None, str | None, list[str]]] = [
    ("Facturas Hetzner",   "billing@hetzner.com",  "*factura de Hetzner*",      "*.pdf", ["factura", "hetzner"]),
    ("Recibos Fastmail",   "billing@fastmail.com", "*recibo de Fastmail*",      "*.pdf", ["factura", "fastmail"]),
    ("Facturas Fly.io",    "billing@fly.io",       "*Factura de Fly.io*",       "*.pdf", ["factura", "fly"]),
    ("Facturas Plausible", "billing@plausible.io", "*factura de Plausible*",    "*.pdf", ["factura", "plausible"]),
    ("Facturas BorgBase",  "billing@borgbase.com", "*Factura de BorgBase*",     "*.pdf", ["factura", "borgbase"]),
    ("Recibos Porkbun",    "support@porkbun.com",  "*renovación de dominio*",   "*.pdf", ["factura", "porkbun"]),
]

SENT_INVOICES_ES = SentInvoices(
    rule_name="Facturas enviadas",
    filename_pattern="*factura*",
    tag="factura",
    filename="factura-{number}.pdf",
    subject="Factura {number} — mentoría, {period}",
    body="Hola:\n\nTe adjunto la factura {number} de las sesiones de mentoría de {period}.\n\nGracias,\n{owner}",
    line_item="Sesiones de mentoría, {period}",
    invoice_label="Factura nº",
    issue_label="Fecha de emisión",
    bill_to_label="Facturar a",
    total_label="Total",
    invoices=[
        SentInvoice("Estudio Alameda", "administracion@estudio-alameda.example", "FE-2026-01", "enero", (2026, 1, 30), "480,00 €"),
        SentInvoice("Panadería La Encina", "pedidos@laencina.example", "FE-2026-02", "febrero", (2026, 2, 27), "360,00 €"),
        SentInvoice("Estudio Alameda", "administracion@estudio-alameda.example", "FE-2026-03", "marzo", (2026, 3, 31), "480,00 €"),
        SentInvoice("Panadería La Encina", "pedidos@laencina.example", "FE-2026-04", "abril", (2026, 4, 30), "240,00 €"),
    ],
)

LOCALE_ES = Locale(
    code="es",
    work=ACCOUNT_WORK_ES,
    personal=ACCOUNT_PERSONAL_ES,
    calendar=ACCOUNT_CALENDAR_ES,
    invoice_templates=INVOICE_TEMPLATES_ES,
    user_first_name="Ulises",
    sent_subject_prefix="Re: ",
    tasks=[
        ("Responder a Nadia sobre añadir una segunda cuenta de correo",
         "Usuaria de EmailOps preguntando cómo añadir IMAP/Fastmail",
         "high", "EmailOps Labs", now_plus_days(1)),
        ("Resolver error de producción en Faro: pedidos atascados",
         "El webhook del transportista hace timeout en reintentos",
         "high", "Faro Logistics", now_plus_days(1)),
        ("Enviar propuesta a Janos (PrivacyHub) — migración analítica",
         "Migración a analítica autohospedada; inicio Q1",
         "normal", "PrivacyHub", now_plus_days(3)),
        ("Revisar PR #131 del colaborador (Proton Bridge IMAP)",
         None, "normal", "EmailOps Labs", None),
        ("Facturar a Bahía Studio el hito de mayo",
         "2.400 €, vencimiento a 15 días", "normal", "Bahía Studio", now_plus_days(2)),
        ("Pedir cita para la revisión anual", "Recordatorio de OnePatient",
         "low", None, now_plus_days(14)),
    ],
    memory_facts=[
        ("company", "borgbase.com",
         "El número de cliente en BorgBase es BB-48213; las copias se facturan mensualmente a la tarjeta de empresa.",
         "BorgBase"),
        ("company", "quayside-studios.example",
         "La recepción de Quayside Studios cierra a las 18:00.",
         "Quayside Studios"),
        ("user", "self",
         "Ulises es ingeniero de software y consultor freelance (Rust + TypeScript) y mantenedor de EmailOps, un cliente de correo local-first con IA, bajo EmailOps Labs.",
         "EmailOps Labs"),
        ("contact", "marisol@farologistics.com",
         "Marisol Vega dirige Faro Logistics; Ulises desarrolló su panel de seguimiento de pedidos en tiempo real (React + Rust).",
         "Faro Logistics"),
        ("contact", "tomas@lumenhealth.eu",
         "Tomás Iglesias es CTO de Lumen Health; contrató a Ulises para reescribir en Rust la API de historiales clínicos.",
         "Lumen Health"),
        ("contact", "carla@bahiastudio.co",
         "Carla Méndez dirige Bahía Studio; Ulises lleva las mejoras de rendimiento y móvil de su sitio web.",
         "Bahía Studio"),
        ("project", "emailops",
         "EmailOps es un cliente de correo open-source local-first con IA en el dispositivo mediante llama.cpp por defecto.",
         "EmailOps Labs"),
        ("domain", "farologistics.com",
         "Faro Logistics es cliente activo de consultoría (panel logístico).",
         "Faro Logistics"),
    ],
    attachments=[
        ("Solicitud de propuesta%", "project-brief.pdf", 224_118),
    ],
    attachment_rules=ATTACHMENT_RULES_ES,
    ai_output_language="Spanish",
    work_threads=WORK_THREADS_ES,
    personal_threads=PERSONAL_THREADS_ES,
    calendar_threads=CALENDAR_THREADS_ES,
    prospects=PROSPECTS_ES,
    unclassified_leads=UNCLASSIFIED_LEADS_ES,
    support=SUPPORT_ES,
    stats=STATS_ES,
)
