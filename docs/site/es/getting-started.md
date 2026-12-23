---
title: 'Primeros pasos'
description: 'El asistente inicial: conecta tu primer buzón, elige la disposición y activa la IA — su modelo se descarga mientras lees el correo.'
weight: 20
nav:
  ai-on-or-off: settings/ai
  ai-backend-and-model: settings/ai
  inbox-layout: settings/appearance
---

<!-- claim:start-intro-1 -->
La primera vez que abres EmailOps se ejecuta un asistente de cuatro pasos: primero tu buzón,
luego el diseño de la bandeja y por último la IA. Si eliges un cliente de correo simple,
termina en el tercer paso. El modelo de IA local se descarga en segundo plano al acabar el
asistente, mientras lees tu correo.

<!-- claim:start-intro-2 -->
La IA queda desactivada hasta que la activas en el asistente. Si cierras la app antes de
terminarlo, el asistente vuelve a abrirse en el siguiente arranque — en el paso del diseño de
la bandeja si ya conectaste una cuenta.

## Conectar una cuenta {#connect-an-account}

<!-- claim:start-connect-1 -->
El primer paso añade tu primer buzón; **Omitir por ahora** sigue sin ninguno. EmailOps
admite:

- **Gmail** — inicia sesión en el navegador y concede el acceso. Los tokens van directos al
  llavero del sistema. <!-- claim:start-connect-2 -->
- **Outlook / Microsoft 365** — el mismo flujo por navegador, vía la API Microsoft Graph. <!-- claim:start-connect-3 -->
- **IMAP / SMTP** — iCloud, Yahoo, Fastmail, ProtonMail Bridge o cualquier servidor
  personalizado. Introduce los datos del servidor y las credenciales directamente. <!-- claim:start-connect-4 -->

<!-- claim:start-connect-5 -->
Añade más cuentas cuando quieras con el botón **+** junto a **Cuentas** en la barra lateral. Con
varias conectadas obtienes una bandeja unificada "Todas las cuentas" además de las vistas por cuenta.
La aplicación se abre en ella.

## Diseño de la bandeja {#inbox-layout}

<!-- claim:start-inbox-layout-1 -->
Elige cómo se distribuye el buzón — **dividido** (lista a la izquierda, mensaje a la derecha)
o **ancho completo** (un panel cada vez). El mismo paso ofrece el tema: claro, oscuro o el que
use el sistema. Puedes cambiar ambos cuando quieras en **Ajustes → Apariencia**, junto con el
idioma de la interfaz (español, inglés, francés, alemán, chino simplificado).

## IA sí o no {#ai-on-or-off}

<!-- claim:start-ai-choice-1 -->
EmailOps analiza tu hardware y recomienda si activar la IA local. Elige:

- **Usar IA** — chat, borradores, clasificación y búsqueda semántica se ejecutan en esta
  máquina. <!-- claim:start-ai-choice-2 -->
- **Cliente de correo simple** — no se descarga ningún modelo ni se hace ninguna llamada de
  IA. Puedes activar la IA más tarde en **Ajustes → IA: backend y modelos**, y desactivarla
  con la misma facilidad. <!-- claim:start-ai-choice-3 -->

## Motor y modelo de IA {#ai-backend-and-model}

<!-- claim:start-ai-engine-1 -->
Si activaste la IA, elige dónde se ejecuta la inferencia:

| Backend | Qué significa |
|---|---|
| **En la app** | El predeterminado. Un runtime llama.cpp integrado en EmailOps. Sin demonio, sin configuración, sin red. |
| **Mi propio servidor** | Un servidor compatible con OpenAI que ya tienes en marcha, como Ollama o LM Studio. |
| **OpenRouter** | Envía los prompts a una API de pago en la nube. Opcional, por función, y desactivado por defecto. |

<!-- claim:start-ai-engine-2 -->
Con el backend integrado, elige un modelo de chat del catálogo. EmailOps preselecciona el
modelo más grande que tu máquina puede mover con holgura, así que la recomendación depende de
la memoria que encuentre: en una máquina de 16 GB es **Qwen 3.5 4B**, unos 3 GB de descarga y
menos de 4 GB de memoria mientras responde; una máquina más amplia recibe un modelo mayor
del mismo catálogo. Todos los modelos recomendados admiten las llamadas a herramientas de las
que depende el chat.

<!-- claim:start-ai-engine-3 -->
La memoria que cuenta depende de la máquina: **memoria unificada** en un Mac con Apple
Silicon, la **VRAM de tu GPU** en un equipo Windows o Linux con tarjeta dedicada, y la RAM del
sistema si no hay GPU. El [catálogo de modelos](../ai-features/#the-model-catalog) indica la
cifra de cada modelo.

<!-- claim:start-ai-engine-4 -->
El modelo de embeddings que impulsa la búsqueda semántica (**Nomic Embed Text v1.5**, ~80 MB)
viene incluido dentro de la app en macOS, así que no hay nada que descargar para la búsqueda.

<!-- claim:start-model-download-1 -->
El botón al pie del paso indica cuánto descarga. Al pulsarlo termina el asistente, y el modelo
se descarga en segundo plano mientras se llena tu bandeja. Si el modelo ya está en disco, el
botón dice **Empezar**; **Usar archivo existente…** usa en su lugar un archivo de modelo que
ya tengas.

<!-- claim:start-ai-engine-5 -->
**Mi propio servidor** pide la dirección del servidor — Ollama y LM Studio están a un clic — y
una clave opcional, y después lista los modelos que ofrece el servidor. Se guarda como el
servidor compatible con OpenAI de **Ajustes → IA: backend y modelos**, y un servidor en otra
máquina pide tu confirmación antes de enviarle ningún correo. Si este ordenador puede ejecutar
el motor de la app, los embeddings de la búsqueda se siguen calculando en la app; tu servidor
responde al chat, los borradores y la clasificación.

### Mientras se descarga el modelo {#while-the-model-downloads}

<!-- claim:start-model-download-2 -->
Mientras el modelo de chat no está en disco, el chat explica por qué aún no puede responder y
mantiene su campo de texto desactivado, y la barra al pie de la ventana muestra el progreso de
la descarga. Si la descarga se detiene — se cerró la app o se cayó la conexión —, esa barra
ofrece **Reanudar**, o **Reintentar** tras un error, y la descarga sigue donde se quedó.

<!-- claim:start-model-download-3 -->
Mientras tanto, la clasificación aplica tus reglas. El resto del correo espera, sin errores, y
se clasifica en cuanto termina la descarga.

## Después del asistente

### La primera sincronización tarda

<!-- claim:start-after-wizard-first-sync-1 -->
EmailOps descarga tu correo a una base de datos local, y la primera pasada tiene que traerlo
todo desde cero. Cuánto tarda depende del tamaño del buzón — unos minutos en una cuenta
pequeña, bastante más en una con años de historial y adjuntos pesados. Se ejecuta en segundo
plano y los primeros mensajes aparecen en segundos — el correo se descarga por tramos a
medida que se recorre el buzón, no al terminar de recorrerlo entero — así que puedes leer y
buscar lo que ya ha llegado mientras el resto se pone al día.

<!-- claim:start-after-wizard-first-sync-2 -->
Es un coste único. Cada sincronización posterior es **incremental**: solo pide a tu proveedor
lo que ha cambiado desde la última vez, así que termina en segundos y se ejecuta discretamente
según su programación. Si la IA está activada, la clasificación y los embeddings también
procesan el atraso en la primera ejecución y después solo tocan el correo nuevo. Los embeddings
empiezan por el correo más reciente de todas tus cuentas, así que el correo reciente está listo
para la Búsqueda con IA antes que el antiguo.

<!-- claim:start-after-wizard-first-sync-3 -->
Cuando termine la primera sincronización:

1. La **clasificación** empieza a etiquetar el correo nuevo por prioridad, intención y tema —
   consulta [Funciones de IA](../ai-features/#classification). <!-- claim:start-after-wizard-first-sync-4 -->
2. Los **embeddings** se generan en segundo plano para que la búsqueda semántica tenga algo
   sobre lo que buscar. Puedes ver el progreso y reconstruir el índice en
   **Ajustes → Búsqueda con IA**. <!-- claim:start-after-wizard-first-sync-5 -->
3. Plantéate poner una **contraseña principal** en **Ajustes → Privacidad y seguridad** si
   quieres que la app se bloquee al arrancar — consulta
   [Privacidad y seguridad](../privacy-security/). <!-- claim:start-after-wizard-first-sync-6 -->

<!-- claim:start-after-wizard-first-sync-7 -->
Tanto la clasificación como los embeddings respetan **Limitar el procesado de IA**
(**Ajustes → IA: backend y modelos**), así que un archivo de hace una década no se procesa a
menos que lo pidas.
