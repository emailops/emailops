---
title: 'Privacidad y seguridad'
description: 'Dónde se guarda tu correo, qué sale de tu máquina y los controles que te protegen del propio correo.'
weight: 45
nav:
  where-your-data-is-stored: settings/data
  protection-from-the-mail-itself: settings/privacy
  locking-the-app: settings/privacy
---

<!-- claim:priv-intro-1 -->
EmailOps se construye sobre una regla: tu correo se queda en tu máquina. Esta página describe
qué significa eso en concreto — dónde se escriben los datos, qué llamadas de red existen y qué
funciones de seguridad puedes activar.

## Dónde se guardan tus datos {#where-your-data-is-stored}

<!-- claim:priv-where-data-1 -->
Todo reside en el directorio de datos de aplicación de tu sistema:

| Plataforma | Ubicación |
|---|---|
| macOS | `~/Library/Application Support/com.emailops.app` |
| Windows | `%APPDATA%\com.emailops.app` |
| Linux | `~/.local/share/com.emailops.app` |

<!-- claim:priv-where-data-2 -->
Dentro:

- **Una base de datos SQLite** — mensajes, hilos, contactos, eventos de calendario, etiquetas
  de clasificación, embeddings de búsqueda y la memoria de la IA. <!-- claim:priv-where-data-3 -->
- **Una carpeta `models/`** — los modelos de IA que hayas descargado. <!-- claim:priv-where-data-4 -->
- **Una carpeta `backups/`** — copias completas de la base de datos que EmailOps hace mientras está
  abierta: por defecto una al día a las 03:00, conservando solo la más reciente. Time Machine se
  salta esta carpeta. Desactívalas, hazlas semanales, conserva hasta tres o bórralas en **Ajustes →
  Datos y copias de seguridad → Copias de seguridad**. <!-- claim:priv-where-data-8 -->
- **Una carpeta `local-backups/`** — copias pequeñas de lo que solo existe en este ordenador:
  ajustes, cuentas sin sus contraseñas, reglas, memoria, tareas, lentes y chats. El correo no va en
  ellas. Por defecto una al día, conservando las siete más recientes; restaura una desde la misma
  sección. <!-- claim:priv-where-data-9 -->

<!-- claim:priv-where-data-5 -->
Para guardarlo en otro sitio — un disco externo o un volumen cifrado — usa **Ajustes →
Datos y copias de seguridad → Ubicación de los datos**, o el enlace al pie del primer paso de la bienvenida.
EmailOps copia todo allí, se reinicia y deja la carpeta anterior para que la borres tú. Si ese
disco no está conectado al arrancar, EmailOps lo avisa y se cierra en lugar de abrir un buzón
vacío. Un modelo que añadiste con **Usar archivo existente…** no se copia: la carpeta nueva
apunta al mismo archivo. EmailOps no cifra los datos, así que elige un disco cifrado; la
carpeta que crea allí solo la puede leer tu usuario. Definir `EMAILOPS_DATA_DIR` antes de arrancar (para un segundo perfil) tiene prioridad
sobre esa elección.

<!-- claim:priv-where-data-6 -->
**Las credenciales no están ahí.** Los tokens OAuth y las contraseñas IMAP van al almacén de
credenciales del sistema: el Llavero en macOS, el Administrador de credenciales en Windows o un
llavero Secret Service en Linux. Nunca se escriben en un archivo de configuración y sobreviven
a la desinstalación de la app.

<!-- claim:priv-where-data-7 -->
Al eliminar una cuenta de Gmail también se revoca el acceso de EmailOps en Google; si falla,
el registro indica dónde quitarlo a mano. Microsoft no permite que una app revoque su propio
acceso, así que al eliminar una cuenta de Outlook se te indican las páginas de Microsoft donde
quitar EmailOps tú mismo.

## No hay ningún servidor de EmailOps

<!-- claim:priv-there-no-1 -->
No hay cuenta que crear, ni registro, ni backend operado por nosotros — así que no hay ningún
sitio al que se suba tu correo, ni nada que puedan vulnerar. La app habla solo con
estos destinos, todos identificables:

| Destino | Cuándo | ¿Contiene tu correo? |
|---|---|---|
| Tu proveedor de correo (Gmail, Microsoft Graph, tu servidor IMAP/SMTP) | En cada sincronización y envío | Sí — es tu buzón |
| Tu proveedor de calendario (Google, Outlook) | Sincronización de calendario, si está activada | Solo datos de calendario |
| El servidor de un enlace de calendario al que te hayas suscrito | Cada pocos minutos, mientras el feed siga ahí | No |
| 1.1.1.1 (Cloudflare) | Cada 15 segundos con la app abierta, una petición vacía para saber si hay conexión a internet | No |
| Los servidores del remitente | Solo cuando cargas las imágenes remotas de un mensaje o confirmas **Cancelar suscripción** | No, pero el remitente puede llegar a saber que has sido tú |
| Hugging Face | Solo mientras descargas un modelo de IA que hayas elegido | No |
| getemailops.com | Una vez al día, para leer cuál es la última versión | No |
| Tu servidor compatible con OpenAI | Solo si cambias el proveedor de IA a él | **Sí — los prompts incluyen contenido de correo** |
| OpenRouter | Solo si cambias el proveedor de IA a él | **Sí — los prompts incluyen contenido de correo** |
| Un servidor de herramientas externas (MCP) que hayas añadido | Solo cuando actualizas sus herramientas o en una llamada que has permitido | **Puede — los argumentos de una llamada pueden incluir texto de tu correo** |

<!-- claim:priv-there-no-2 -->
Aparte de tus propios proveedores, tu correo solo puede llegar a un tercero por las tres últimas
filas, y ninguna viene configurada al instalar EmailOps. OpenRouter está desactivado por defecto y
requiere un cambio deliberado en **Ajustes → IA: backend y modelos** más tu propia clave de API.
Una herramienta externa solo se ejecuta después de que añadas su servidor, actives la herramienta y
permitas la llamada; consulta [Herramientas externas](../ai-features/#external-tools).

<!-- claim:priv-there-no-5 -->
Un servidor compatible con OpenAI en este ordenador mantiene tu correo en él. Uno en otra máquina
debe usar https, y al guardarlo te pide confirmar, para su host, que tu correo se enviará allí y que
EmailOps no puede controlar qué conserva; consulta
[un servidor compatible con OpenAI](../ai-features/#openai-compatible-server).

<!-- claim:priv-there-no-3 -->
Si activas OpenRouter, cada petición le indica que use solo proveedores que no guarden lo que
reciben ni entrenen con ello; un modelo que ningún proveedor así sirva se rechaza con un error,
nunca se envía igualmente. **Solo retención cero**, en el mismo panel, lo restringe a
proveedores que no conservan nada tras responder.

<!-- claim:priv-there-no-4 -->
Lo mismo vale para la búsqueda. OpenRouter solo indexa tu correo si has elegido un modelo de
embeddings en ese panel: el texto de cada correo indexado, y de cada búsqueda y pregunta del
chat, sale entonces con las mismas reglas de proveedor. Sin ninguno, no se envía nada para
indexar y solo se busca por palabras clave.

## Qué cambia EmailOps en tu buzón

<!-- claim:priv-what-emailops-1 -->
Casi todo lo que hace EmailOps es de solo lectura: descarga tu correo y guarda una copia
local. Unas pocas acciones llegan deliberadamente hasta la cuenta, para que lo que haces aquí sea lo
que ves en todas partes:

| Acción | Efecto en la cuenta |
|---|---|
| Marcar un mensaje como leído o no leído | El mismo mensaje se marca como leído en la cuenta |
| Eliminar un mensaje | El mensaje se mueve a la **Papelera** de la cuenta (Elementos eliminados en Outlook), donde se puede recuperar hasta que el proveedor la vacíe: 30 días en Gmail |
| **Eliminar definitivamente**, **Vaciar la papelera** o **Vaciar spam**, en una cuenta IMAP u Outlook | Los mensajes se borran para siempre de la papelera o el spam de la cuenta; no se toca ninguna otra carpeta |
| Mover un mensaje a otra carpeta, o **Confirmar basura** | El mensaje también se mueve en la cuenta — Confirmar basura lo archiva en la carpeta de correo no deseado del proveedor |
| **No es spam — mover a Recibidos**, o **No es basura** en un mensaje de **Spam** | El mensaje vuelve a la bandeja de entrada de la cuenta |
| Crear, renombrar o eliminar una carpeta | La carpeta también cambia en la cuenta |
| Guardar un borrador | El borrador se guarda en los Borradores de la cuenta en Gmail y Outlook; en una cuenta IMAP se queda en este ordenador |

<!-- claim:priv-what-emailops-2 -->
Eliminar un mensaje lo manda a la papelera, donde aún se puede recuperar; **Eliminar definitivamente**
y **Vaciar la papelera** / **Vaciar spam** borran mensajes para siempre, y solo después de que lo confirmes. La lectura se aplica primero en local para que la app
funcione sin conexión, y la cuenta se pone al día en segundo plano. Todo lo demás — etiquetas,
filtros, carpetas que no has tocado — se queda exactamente como está.

<!-- claim:priv-what-emailops-3 -->
Salvo que lo desactives, cada mensaje que envías desde EmailOps termina con una breve línea
«Enviado con EmailOps» que enlaza a getemailops.com; desmarca **Añadir «Enviado con EmailOps» al
final de los mensajes que envío** en **Ajustes → Firmas** para enviar sin ella. El enlace lleva
`utm_source=email_footer`, que solo indica a la analítica de la web que la visita llegó desde el
pie de un correo; no contiene nada que os identifique ni a ti ni al destinatario.

## Sin telemetría

<!-- claim:priv-no-telemetry-1 -->
La app no recopila analíticas de uso ni envía informes de fallos. La única petición que hace
al proyecto es la comprobación diaria de actualizaciones: descarga de getemailops.com un
fichero pequeño que indica cuál es la última versión. El fichero y su dirección son los mismos
para todo el mundo, y la petición no lleva nada sobre tu correo ni tu copia de la app: ni
identificador, ni versión de la app, ni sistema operativo. La web está alojada en AWS Amplify,
que registra cada petición, con la dirección IP de la que viene, en unos registros de acceso
que conserva mientras la web esté alojada allí; Amplify no permite desactivarlos ni acortar ese
plazo. El proyecto solo lee el número de peticiones por día, el único dato que tiene sobre
cuántas copias están en uso.
**Comprobar si hay versiones nuevas**, en **Ajustes → Privacidad y seguridad**, desactiva la
comprobación: la app deja de contactar con getemailops.com y ya no te avisa de versiones nuevas.
(El código fuente contiene una función opcional de trazas con OpenTelemetry para
desarrollo local; queda fuera de todas las compilaciones de publicación.)

## IA local por defecto

<!-- claim:priv-local-ai-1 -->
El backend predeterminado ejecuta los modelos dentro del propio proceso mediante un runtime
llama.cpp integrado. Sin demonio, sin servidor local, sin socket de red — el modelo lee tu
correo desde el mismo proceso que ya lo tiene. Clasificación, borradores, embeddings, chat y
extracción de tareas y memoria se ejecutan ahí.

<!-- claim:priv-local-ai-2 -->
Cambiar a Ollama también mantiene la inferencia local, solo que en otro proceso de tu máquina.
Solo OpenRouter, y un servidor compatible con OpenAI en otra máquina, envían contenido fuera del
dispositivo. Consulta
[elegir un backend](../ai-features/#choosing-a-backend).

## Protección frente al propio correo {#protection-from-the-mail-itself}

<!-- claim:priv-protection-from-1 -->
El correo es una superficie de ataque. Las defensas del lado del cliente:

- **Bloqueo de contenido remoto** — las imágenes externas, los píxeles de seguimiento y otros
  recursos remotos se bloquean hasta que los permitas. Un aviso por correo te deja cargarlos
  una vez, o puedes confiar en un remitente concreto de forma permanente. Esto es lo que
  impide que el remitente sepa cuándo y cuántas veces abriste un mensaje. **Ajustes → Privacidad y
  seguridad** lista los remitentes en los que confiaste, por cuenta, con un control
  **Revocar** que vuelve a bloquear sus imágenes. <!-- claim:priv-protection-from-2 -->
- **Puntuación de basura y correo masivo** — cada mensaje se puntúa localmente para detectar
  spam y correo masivo no deseado. Tus correcciones ("es basura" / "no es basura") lo
  entrenan. El correo marcado se atenúa u oculta, nunca se borra ni se mueve en el servidor
  salvo que lo confirmes explícitamente. <!-- claim:priv-protection-from-3 -->
- **Avisos de suplantación** — una comprobación opcional que señala mensajes que aparentan
  venir de quien no vienen. Desactivada por defecto, porque es la única comprobación que acusa
  a un remitente de fraude y es la que menos evidencias tiene. <!-- claim:priv-protection-from-4 -->
- **Renderizado saneado** — al HTML de los mensajes se le quitan scripts, manejadores de
  eventos y objetos incrustados antes de mostrarlo, en ambos lados de la app. Los adjuntos
  nunca se abren por su cuenta. <!-- claim:priv-protection-from-5 -->
- **Protección de adjuntos** — cada adjunto que EmailOps guarda en disco queda marcado como
  recibido del exterior (la marca de cuarentena en macOS, la Mark-of-the-Web en Windows), de
  modo que las comprobaciones del propio sistema se aplican la primera vez que se abre. Abrir
  un adjunto que puede ejecutar código — un programa, un script, un instalador, un acceso
  directo o una página web local — pide antes tu confirmación, indicando el archivo. <!-- claim:priv-protection-from-6 -->

## Bloquear la app {#locking-the-app}

<!-- claim:priv-locking-app-1 -->
Define una **contraseña principal** en **Ajustes → Privacidad y seguridad** y EmailOps
permanecerá bloqueado al arrancar hasta que la introduzcas. No hay forma de recuperarla — si
la olvidas, reinstalas contra un directorio de datos nuevo y vuelves a sincronizar desde tu
proveedor.

<!-- claim:priv-locking-app-2 -->
Conviene ser claro sobre lo que hace: bloquea la aplicación, **no** cifra la base de datos.
Cualquiera con acceso a tu sesión de usuario desbloqueada y al directorio de datos puede leer
el archivo SQLite directamente. Si eso entra en tu modelo de amenazas, usa cifrado de disco
completo — FileVault en macOS, BitLocker en Windows, LUKS en Linux — que es la herramienta
adecuada para ello.

<!-- claim:priv-locking-app-3 -->
Los intentos fallidos se frenan: tras cinco contraseñas incorrectas, la pantalla de bloqueo
espera 30 segundos antes de aceptar otra, el doble cada vez hasta 15 minutos, y reiniciar la
app no pone la cuenta a cero.

## Cómo auditar todo esto

<!-- claim:priv-auditing-any-1 -->
EmailOps es Apache-2.0 y se desarrolla en abierto. Las afirmaciones de esta página son
verificables contra el código en
[github.com/emailops/emailops](https://github.com/emailops/emailops), y también lo es el
comportamiento de red — ejecútalo tras un proxy o con `tcpdump` y compáralo con la tabla de
arriba. Si algo no cuadra,
[abre una incidencia](https://github.com/emailops/emailops/issues).
