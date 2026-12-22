---
title: 'Funciones estándar'
description: 'El cliente de correo en sí: cuentas, bandeja unificada, archivo, posponer, envío programado, firmas, calendario, adjuntos, búsqueda, filtrado de correo basura, notificaciones y atajos de teclado.'
weight: 30
nav:
  unified-inbox: view/inbox
  calendar: view/calendar
  attachments-view: view/attachments
  junk-and-bulk-mail: settings/junk
  privacy-and-security-controls: settings/privacy
  interface: settings/appearance
  undo-send-and-scheduled-send: settings/appearance
  unsubscribe-and-block-sender: settings/junk
  keyboard-shortcuts: settings/appearance
---

<!-- claim:feat-intro-1 -->
Todo lo de esta página funciona con la IA desactivada. La capa de IA se trata aparte en
[Funciones de IA](../ai-features/).

## Cuentas y sincronización

<!-- claim:feat-accounts-sync-1 -->
Conecta tantos buzones como quieras — Gmail, Outlook / Microsoft 365 (API Graph) y cualquier
servidor IMAP/SMTP (iCloud, Yahoo, Fastmail, ProtonMail Bridge, autoalojado). El correo se
sincroniza en una base de datos SQLite local, así que leer y buscar es rápido y funciona sin
conexión.

<!-- claim:feat-accounts-sync-2 -->
El nombre de cada cuenta es el remitente que ven los destinatarios en el correo que envías
desde ella. Cámbialo en el campo **Nombre del remitente** de los ajustes de la cuenta, o déjalo
vacío para enviar solo con la dirección. Las cuentas de Gmail empiezan con el nombre de su
configuración «Enviar como» de Gmail, y las IMAP con el nombre visible que indicaste al
conectarlas. El correo enviado por Outlook lleva el nombre que Microsoft tiene para el buzón.

<!-- claim:feat-accounts-smtp-security -->
Una cuenta IMAP también elige cómo envía el correo. **Seguridad SMTP**, en el formulario que
añade la cuenta y en los ajustes de la cuenta, puede ser **Automática (según el puerto)** (el
puerto 465 usa SSL/TLS y cualquier otro debe pasar a STARTTLS), **SSL/TLS**, **STARTTLS** o
**Ninguna (sin cifrar)**. Todos los modos cifrados comprueban el certificado del servidor y
que se emitió para ese servidor. Desactiva **El servidor SMTP pide usuario y contraseña** para
un relay que acepta correo sin iniciar sesión. EmailOps nunca envía usuario y contraseña por
una conexión sin cifrar: al elegir **Ninguna (sin cifrar)** el inicio de sesión se desactiva.

<!-- claim:feat-accounts-default-sender -->
**Ajustes → Apariencia → Enviar mensajes nuevos desde** elige la cuenta con la que empieza un
mensaje nuevo, sea cual sea la cuenta que muestra la barra lateral; con **Cuenta de la vista
seleccionada**, un mensaje nuevo empieza desde la cuenta que estás viendo. Las respuestas y los
reenvíos mantienen la cuenta de su mensaje, y los borradores la cuenta con la que se guardaron.
Cada lista **De** pone primero la cuenta desde la que más correo envías, contado en tu equipo.

## Bandeja unificada {#unified-inbox}

<!-- claim:feat-unified-inbox-1 -->
La vista **Todas las cuentas** fusiona cada buzón activo en una sola lista, junto a las vistas
por cuenta. Las carpetas IMAP personalizadas también se sincronizan, y puedes crearlas,
renombrarlas, borrarlas y arrastrar mensajes entre ellas desde la propia app.

## Responder

<!-- claim:reading-pane-reply -->
**Responder** contesta al remitente, o a la dirección que el mensaje indica en su cabecera
*Reply-To*, como hacen las listas de correo o la dirección *no-reply* de una tienda.
**Responder a todos** añade al resto de la conversación. El asunto de una respuesta o de un
reenvío se puede editar antes de enviarlo, y la respuesta sigue en su conversación. Todos los
compositores tienen **Cc** y **Cco**: las copias ocultas llegan sin que el resto de
destinatarios las vea, y un mensaje puede ir solo en Cc o en Cco.
Cada mensaje desplegado de una conversación tiene su propio botón **Responder** y un menú ⋮ con
**Responder**, **Responder a todos**, **Reenviar** y **Eliminar**, así que se puede contestar a
cualquier mensaje, no solo al último. **Responder a todos** en un mensaje conserva el Para y el
Cc de ese mensaje; **Responder a todos** de la barra escribe a todos los de la conversación.
Una línea sobre la respuesta indica a qué mensaje contesta.

<!-- claim:compose-drafts-keep-files -->
Lo que escribes se guarda como borrador mientras escribes, con los archivos adjuntos, así que
cerrar el compositor o la aplicación lo conserva; un reenvío también se guarda. Un mensaje
admite hasta 32 archivos de 25 MB como máximo cada uno.

<!-- claim:compose-drafts-imap-folder -->
En una cuenta IMAP, los borradores que otro programa de correo guardó en la carpeta de
borradores de la cuenta también aparecen en **Borradores**, con sus destinatarios, asunto,
texto o formato, archivos adjuntos y la conversación a la que responden, y siguen los cambios
que se les hagan allí. EmailOps solo lee esa carpeta: un borrador que editas aquí guarda tus
cambios en este ordenador, y uno que eliminas o envías aquí sigue en la carpeta para tus otros
programas de correo.

## Reenviar

<!-- claim:reading-pane-forward -->
**Reenviar** está junto a **Responder** y **Responder a todos** en el panel de lectura. El
borrador se abre sin destinatarios y lleva la conversación entera, del mensaje más antiguo al
más reciente: cada mensaje bajo su propia cabecera *Mensaje reenviado* con su remitente, fecha
y destinatarios, sin el historial que ya muestra un mensaje anterior, junto con los adjuntos
originales (hasta 20 MB en total). **Reenviar** en el menú ⋮ de un mensaje lleva solo ese
mensaje y sus adjuntos. Sale como un mensaje nuevo, así que no se une a las conversaciones que el
destinatario ya tiene.

<!-- claim:feat-copy-markdown -->
**Copiar a Markdown**, en el menú **Más acciones** (⋮) de cada conversación, en la lista y en el
panel de lectura, copia la conversación entera al portapapeles en Markdown para pegarla en otra
aplicación: el asunto y el número de mensajes, y después un bloque por mensaje con su remitente, la
fecha, el texto que aporta a la conversación y los nombres de sus adjuntos. **Copiar a Markdown sin
nombres** sustituye a cada remitente y destinatario por sus iniciales, en los encabezados, el asunto
y el texto.

## Organizar conversaciones {#organizing-conversations}

<!-- claim:feat-organize-1 -->
**Archivar** saca una conversación de la bandeja de entrada sin borrarla, y **Mover a Recibidos**
la devuelve. Ambas, junto con **Marcar como no leído** y **Destacar**, están en el panel de lectura
y en el menú **Más acciones** (⋮) de cada conversación; la estrella aparece además en cada fila de
la lista. El cambio se hace también en tu proveedor de correo, así que Gmail u Outlook muestran lo
mismo.

<!-- claim:feat-organize-2 -->
**Destacados**, en la barra lateral, lista tus conversaciones destacadas. **Archivo** lista el
correo archivado de las cuentas de Gmail y Outlook y en **Todas las cuentas**; una cuenta IMAP
archiva en su propia carpeta de archivo, que aparece junto a sus demás carpetas. El correo
archivado solo sale de la bandeja de entrada: la búsqueda, los filtros inteligentes y las
funciones de IA lo siguen alcanzando.

<!-- claim:feat-list-sent-rows -->
En todas las listas, la fila de un correo que enviaste nombra a quién iba dirigido («Para: Ana,
Luis +1») en lugar de tu nombre, y su tooltip lista todos los destinatarios. El nombre de cada
destinatario sale del propio correo o de cómo firma esa persona cuando te escribe; si no hay
ninguno, la fila muestra la dirección.

<!-- claim:feat-organize-3 -->
Marca la casilla al principio de una fila para seleccionarla. Con una o más seleccionadas, una
barra sobre la lista actúa sobre todas a la vez — archivar, posponer, eliminar, marcar como leídas
o no leídas, destacar — y **Borrar selección** la termina. Las cuentas con carpetas propias
tienen además **Mover a carpeta**.

<!-- claim:feat-organize-4 -->
Archivar o eliminar quita las conversaciones de la lista al momento y muestra un aviso con
**Deshacer** durante 6 segundos. Tu proveedor de correo solo se entera cuando pasan esos segundos
(o antes, si archivas o eliminas otra cosa o abres otra vista), así que Deshacer simplemente las
devuelve. **Eliminar** en el menú ⋮ de un mensaje funciona igual para ese mensaje solo; eliminar
el único mensaje de una conversación elimina la conversación.

<!-- claim:feat-organize-undo-window -->
**Ajustes → Apariencia → Deshacer al archivar o eliminar** fija esa espera: desactivado, 6, 10, 20
o 30 segundos, 6 por defecto. Desactivado, archivar y eliminar llegan a tu proveedor de correo al
momento, sin Deshacer. El Deshacer que aparece tras posponer dura lo mismo. **Deshacer envío** es
un ajuste aparte.

<!-- claim:feat-organize-delete-forever -->
En **Papelera** y **Spam**, **Eliminar definitivamente** en la barra de la selección borra los
mensajes seleccionados, y **Vaciar la papelera** o **Vaciar spam** encima de la lista los borra
todos. Primero ves cuántos mensajes se irán y lo confirmas; una barra muestra el avance,
**Cancelar** se detiene tras el lote en curso, y al final se indica cuántos se borraron y por qué
no se pudo con alguno. Solo se toca esa carpeta. Funciona en cuentas IMAP y Outlook. Gmail borra
por su cuenta lo que lleva 30 días en la papelera o el spam; borrarlo antes desde EmailOps
requeriría acceso completo a la cuenta de Gmail, que EmailOps no pide.

<!-- claim:feat-organize-5 -->
Cuando la conversación que estás leyendo sale de la lista — archivada, eliminada, pospuesta o
movida a Spam —, se abre la siguiente. **Ajustes → Apariencia → Después de archivar o eliminar**
elige entre la conversación siguiente, la anterior o volver a la lista. Marcar una conversación
como no leída siempre vuelve a la lista.

<!-- claim:feat-organize-6 -->
**Todos** y **No leídos**, encima de la lista, eligen qué muestra. **No leídos** deja solo las
conversaciones con algún mensaje sin leer — en las vistas que listan mensajes sueltos, como el
correo enviado y las carpetas, solo los mensajes sin leer — en todas las vistas, con un filtro
inteligente y mientras buscas. Una conversación que abres sigue en la lista
hasta que esta se recarga, y la elección dura hasta que cierras EmailOps.

<!-- claim:feat-organize-virtual-categories -->
**Categorías virtuales** añade pestañas personalizadas junto a la barra de categorías de la
bandeja de entrada; cada una agrupa conversaciones en las que algún mensaje tenga al menos una
etiqueta de su grupo (`priority`, `intent`, `topic` o `company`, con autocompletado de empresas).
**Newsletters** viene incluida por defecto y **Ocultar hilos coincidentes de Principal** saca
las conversaciones coincidentes de **Principal** mientras **Todos** sigue mostrando todo; las
cuentas IMAP obtienen una pestaña **Principal** cuando hay alguna categoría virtual activa. Cada
categoría virtual puede aplicarse a **Todas las cuentas** o a **Cuentas seleccionadas**, y
**Mostrar también en Todas las cuentas** (activada por defecto) la mantiene visible en la vista
unificada filtrando solo esas cuentas y mostrando una banda superior que las indica. Cada
pestaña de categoría y categoría virtual muestra su contador de conversaciones sin leer, con
tope en `99+`.

<!-- claim:feat-organize-tag-chips -->
Una barra plegable de etiquetas debajo de las pestañas permite marcar chips para acotar la
pestaña activa sobre la marcha — coincidiendo con cualquiera de las etiquetas marcadas del mismo
tipo y combinando los distintos tipos entre sí —, y **Guardar como pestaña** convierte los chips
marcados en una categoría virtual permanente.

## Posponer {#snooze}

<!-- claim:feat-snooze-1 -->
**Posponer** oculta una conversación de la bandeja de entrada hasta el momento que elijas: más
tarde hoy, mañana, este fin de semana, la próxima semana, o la fecha y hora que indiques. Se
ofrece en el panel de lectura, en el menú ⋮ de la fila y en la barra de selección.

<!-- claim:feat-snooze-2 -->
Las conversaciones pospuestas aparecen en **Pospuestos**, en la barra lateral, de la más próxima
a la más lejana; **Dejar de posponer** devuelve una antes de tiempo. Llegado el momento, la
conversación vuelve arriba del todo en la bandeja de entrada, marcada como no leída. Un mensaje
nuevo en una conversación pospuesta la devuelve en el acto.

<!-- claim:feat-snooze-3 -->
Posponer se guarda solo en este ordenador: las demás aplicaciones de correo siguen mostrando la
conversación en la bandeja de entrada. Las conversaciones vuelven mientras EmailOps está en
marcha; una cuya hora pasó con la app cerrada vuelve la próxima vez que la abras.

## Deshacer envío y envío programado {#undo-send-and-scheduled-send}

<!-- claim:feat-send-1 -->
Al pulsar **Enviar**, el mensaje espera unos segundos con un aviso de **Deshacer**; Deshacer lo
retira y lo vuelve a abrir para editarlo. La espera se ajusta en **Ajustes → Apariencia →
Deshacer envío**: desactivado, 5, 10, 20 o 30 segundos, 10 por defecto. EmailOps tiene que seguir
en marcha hasta que el mensaje haya salido.

<!-- claim:feat-send-2 -->
La flecha junto a **Enviar** abre **Programar envío**: mañana por la mañana, mañana por la tarde,
lunes por la mañana, o la fecha y hora que indiques.

<!-- claim:feat-send-3 -->
Los mensajes pendientes de salir aparecen en **Programados**, en la barra lateral, donde puedes
**Enviar ahora**, **Editar** o **Eliminar** cada uno. Un mensaje programado solo sale mientras
EmailOps está en marcha; uno cuya hora pasó con la app cerrada se envía la próxima vez que la
abras. Un mensaje que no se pudo enviar se queda ahí marcado como **No enviado**, con
**Reintentar**: EmailOps nunca lo reenvía por su cuenta.
## Firmas {#signatures}

<!-- claim:feat-signatures-1 -->
Cada cuenta tiene su propia firma, que se configura en **Ajustes → Firmas**. Dos interruptores
deciden dónde va: **Insertar en mensajes nuevos** e **Insertar en respuestas y reenvíos**. En un
mensaje nuevo o una respuesta va debajo de tu texto; en un reenvío, encima del mensaje reenviado.
Forma parte del cuerpo del mensaje, así que puedes cambiarla o borrarla en cualquier mensaje antes
de enviarlo.

<!-- claim:feat-signatures-2 -->
**Añadir imagen** inserta en ella un logotipo o una imagen de tu firma manuscrita. Se aceptan PNG,
JPEG, GIF y WebP; SVG y otros archivos se rechazan indicando el motivo. Una imagen ancha se reduce
a 600 px, cada imagen puede ocupar 200 KB como máximo y la firma entera 512 KB. Las cuentas de
Gmail ofrecen además **Importar de Gmail**, que copia en el editor la firma que Gmail tiene para
esa dirección.

<!-- claim:feat-signatures-3 -->
En la versión de texto plano de un mensaje, una firma que lo cierra va precedida de la línea
estándar `-- `, para que otras aplicaciones de correo la reconozcan. Cuando la cuenta tiene firma
para ese tipo de mensaje, los borradores de la IA no incluyen tu nombre ni tus datos de contacto y
dejan que firme la firma.

<!-- claim:feat-signatures-4 -->
Debajo de la firma, **Añadir «Enviado con EmailOps» al final de los mensajes que envío** decide
si los mensajes que envías terminan con esa línea. Viene activado y se aplica a todas las
cuentas; los mensajes ya enviados conservan su pie.

<!-- claim:feat-signatures-5 -->
Puedes alternar entre las vistas **Visual** y **HTML** para pegar o editar código de firma
directamente, con una **Vista previa** en vivo del resultado limpio y avisos previos por
etiquetas, estilos, URLs inseguras o imágenes `cid:` sin adjuntar. Las imágenes conservan sus
propios enlaces, dimensiones y disposición en tabla; las imágenes remotas quedan bloqueadas en la
vista previa hasta que pulsas **Cargar imágenes remotas en la vista previa**.

## Filtros inteligentes

<!-- claim:feat-smart-filters-1 -->
Acota la lista por dominio, remitente o cualquier etiqueta de clasificación — útil para
despachar un cliente, un proyecto o una avalancha de newsletters de una vez. Con la IA
activada, esas mismas etiquetas alimentan el [Tablero de etiquetas](../ai-features/#tag-board),
que las muestra como una cuadrícula de bloques.

<!-- claim:feat-smart-filters-2 -->
Al hacer clic en un filtro, se escribe en el cuadro de búsqueda como una consulta que puedes
ver y editar —`tag:priority=urgent`, `from:`, `domain:`, `ext:`— y un segundo clic la quita.
Con el botón derecho, **Añadir a la búsqueda** lo combina con lo que ya hay. Un filtro o una
búsqueda funcionan dentro de la vista en la que estás: Enviados, Spam, Papelera y las carpetas
listan solo su correo, y la bandeja de entrada llega a todo menos a Spam y Papelera. La búsqueda se mantiene al cambiar de cuenta; si no encuentra nada, la lista avisa de que hay
una búsqueda activa y ofrece quitarla. Cada grupo de etiquetas muestra primero sus diez valores
más usados, con un botón debajo para ver el resto.

## Calendario {#calendar}

<!-- claim:feat-calendar-1 -->
Vistas de mes, semana y día para Google Calendar y Outlook, de una cuenta o de **Todas las
cuentas** juntas, donde cada evento lleva el color de su cuenta. Recibes recordatorios
antes de cada evento con un botón **Unirse** de un clic para enlaces de Meet, Teams, Webex y
Zoom. La sincronización de calendario está activada por defecto en las cuentas de Gmail y
Outlook y puede desactivarse por cuenta, junto con la antelación del aviso, en
**Ajustes → Calendario**.

<!-- claim:feat-calendar-2 -->
Se sincronizan todos los calendarios de una cuenta, no solo el principal — así que un
calendario que un compañero haya compartido contigo aparece aquí igual que en Google o en
Outlook. Cada uno se tiñe con el color que le da su proveedor, y la leyenda sobre la
cuadrícula oculta o muestra calendarios individuales; los mismos interruptores están en
**Ajustes → Calendario**. Los avisos de reunión solo salen de tus propios calendarios: un
calendario que alguien ha compartido contigo muestra sus reuniones sin avisarte de ellas. Una
reunión a la que te han invitado te sigue avisando, una sola vez.

<!-- claim:feat-calendar-4 -->
Las cuentas IMAP tienen calendario al suscribirse a un enlace de calendario publicado (ICS), por
ejemplo la URL para compartir por enlace de Proton Calendar, en **Feeds de calendario (cuentas
IMAP)** dentro de **Ajustes → Calendario**. Un feed es de solo lectura, se actualiza cada pocos
minutos y su enlace se guarda en tu llavero, no en la base de datos.

<!-- claim:feat-calendar-5 -->
Junto al buzón, el calendario también se abre como un panel acoplado a la derecha, la
**Agenda**; **Abrir calendario completo** pasa a la vista completa.

<!-- claim:feat-calendar-6 -->
**Importar .ics** en la barra del calendario abre un selector de archivos para un archivo `.ics` y después una vista previa que muestra cada evento como **Se importará**, **Ya está en el calendario** o **No se puede importar**, con el motivo en este último caso (por ejemplo, una regla de repetición que Outlook no puede representar). Elige la cuenta en **Importar en** (Gmail u Outlook) y los eventos van al calendario principal de esa cuenta. Un archivo puede tener hasta 10 MB y 500 eventos, y volver a importar el mismo archivo no duplica eventos. Las cuentas IMAP no se ofrecen, porque sus calendarios son feeds de solo lectura, y no se puede elegir un calendario secundario.

<!-- claim:feat-calendar-7 -->
Una invitación en un correo muestra una tarjeta con **Sí**, **No** y **Quizás**. Si la invitación aún no está en tu calendario, **Sí** o **Quizás** la añade al calendario de la cuenta que recibió el correo y envía tu respuesta al organizador por correo; la tarjeta indica "Tu respuesta se enviará a" el organizador, con un aviso cuando el organizador no es quien te envió el correo. **No** elimina una copia que añadió EmailOps y envía el rechazo; para una sola fecha de una serie solo envía el rechazo. Si el organizador mueve una reunión que añadió EmailOps, responder a la invitación actualizada mueve la copia a la nueva hora; responder a un correo anterior no la devuelve a la hora antigua, y una serie periódica no se mueve. Si la invitación llegó hace menos de diez minutos, la tarjeta te pide que lo intentes de nuevo en un momento. Las entradas y los webinars sin organizador muestran en su lugar un único botón **Añadir al calendario**.

<!-- claim:feat-calendar-8 -->
En el detalle de un evento, los iconos de sobre **Escribir al organizador** y **Escribir a todos los participantes** abren un mensaje nuevo desde la cuenta del evento con el título del evento como asunto. Cuando estás invitado, una fila **Tu respuesta** (**Sí**, **No**, **Quizás**) cambia tu respuesta; en un evento recurrente eliges **Solo este evento** o **Todos los eventos**.

<!-- claim:feat-calendar-3 -->
Las notificaciones del sistema de un recordatorio omiten el título de la reunión salvo que
actives **Mostrar el título de la reunión en las notificaciones** en **Ajustes → Calendario**:
pueden verse en la pantalla de bloqueo y en el centro de notificaciones, fuera del bloqueo de
la app. El aviso dentro de EmailOps siempre muestra la reunión completa.

## Vista de adjuntos {#attachments-view}

<!-- claim:feat-attachments-view-1 -->
Un único sitio con los adjuntos que te importan — facturas, contratos, recibos — con vista
previa y descarga, en lugar de bucear otra vez en los hilos. Ábrela desde **Adjuntos** en la
barra lateral.

<!-- claim:feat-attachments-view-9 -->
Un PDF se abre en su propia pestaña, donde **Acercar** y **Alejar** cambian su tamaño. Un documento
de Word (.docx) también se abre en su propia pestaña, en modo lectura.

<!-- claim:feat-attachments-view-2 -->
La vista recopila adjuntos mediante **reglas**, así que empieza vacía. Pulsa **Gestionar
reglas** (o **Crear una regla** en la vista vacía) y rellena:

- **Nombre de la regla** — cómo aparece en la lista. <!-- claim:feat-attachments-view-3 -->
- **Patrón del remitente** — separados por coma; coincidencia exacta salvo que lleve `*`
  (`*apple.com*` coincide con cualquier remitente que contenga "apple.com"). Déjalo vacío para
  cualquier remitente. <!-- claim:feat-attachments-view-4 -->
- **Patrón del asunto** y **Patrón del nombre de archivo** — `*` es un comodín; solo se
  recopilan los nombres de archivo que coinciden. <!-- claim:feat-attachments-view-5 -->
- **Etiquetas** — elige las que ya usas o escribe para crear una nueva; aparecen como botones de filtro arriba de la vista. <!-- claim:feat-attachments-view-6 -->

<!-- claim:feat-attachments-view-7 -->
Tienen que coincidir todos los patrones que rellenes. Las reglas se aplican al correo nuevo
según se sincroniza; marca **Aplicar a los correos existentes después de crear** para recopilar
también del correo que ya tienes. Las reglas llegan a la bandeja de entrada, Enviados, el
archivo y tus propias carpetas, nunca a Spam ni a la Papelera. Selecciona adjuntos para descargarlos juntos en
tu carpeta de Descargas.

<!-- claim:feat-attachments-view-8 -->
EmailOps también propone reglas por su cuenta. Cuando un mismo remitente te envía documentos una
y otra vez (PDF, archivos de Office o facturas electrónicas) — al menos dos correos en dos meses
distintos, en la bandeja de entrada o en una carpeta donde los archives —, aparece una sección **Reglas sugeridas** en **Gestionar reglas**, y un contador
junto a **Adjuntos** en la barra lateral indica cuántas hay. **Revisar** abre el formulario de la
regla ya relleno (remitente y patrón de nombre de archivo); la regla solo se crea cuando
la guardas. **Descartar** oculta la sugerencia para siempre, aunque el remitente escriba más
adelante desde otra dirección; **Deshacer**, o **Restaurar** en **Sugerencias descartadas**, la
recupera. Nunca se sugiere el correo de tu propia dirección ni el de
compañeros de tu propia empresa.

<!-- claim:feat-attachments-view-10 -->
Con **Todas las cuentas** seleccionado en la barra lateral, la vista reúne en una sola lista los
adjuntos de todas las cuentas habilitadas, y cada fila indica su cuenta. **Seleccionar todo** marca
todos los adjuntos del filtro actual, no solo las filas ya cargadas. Si los archivos que descargas
son de más de una cuenta, cada nombre de archivo empieza por la dirección de su cuenta. Cada regla
es de una cuenta y recoge el correo de esa cuenta. Con **Todas las cuentas** seleccionado,
**Gestionar reglas** muestra las reglas y sugerencias de todas las cuentas habilitadas, cada una con
su cuenta, y una regla nueva va a la cuenta que elijas: la del correo si la abres desde **Crear
regla de adjunto** en el menú de un correo, y si no la primera cuenta habilitada. Las etiquetas son
comunes a todas las cuentas: el campo de etiquetas de una regla ofrece las de todas las cuentas. El
campo de remitente sugiere, mientras escribes, los remitentes de la cuenta de la regla, incluida tu
propia dirección.
**Conservar solo la última versión de cada archivo en un hilo**, activada por defecto, guarda una
sola copia de un documento que va y viene: un archivo con el mismo nombre enviado de nuevo en la
misma conversación sustituye a la copia anterior. Para recoger las facturas que envías, crea la regla en la cuenta que las envía, con tu
propia dirección como remitente y un patrón de nombre de archivo como `*factura*`.

## EO Docs {#eo-docs}

<!-- claim:feat-eo-docs-1 -->
**EO Docs** te permite escribir documentos y hojas de cálculo junto con otros usuarios de
EmailOps, sin nube de por medio: cada cambio viaja como un email normal entre vuestras cuentas
y cada copia fusiona lo que llega sin conflictos. Es experimental y viene activado;
**Ajustes → EO Docs** lo desactiva, y mientras está desactivado no se recibe ni se envía nada.

<!-- claim:feat-eo-docs-2 -->
Abre **EO Docs** en la barra lateral y pulsa **Nuevo** para crear un documento o una hoja. Los
documentos admiten títulos, negrita, cursiva, subrayado, listas, enlaces, tablas e imágenes. Las
hojas crecen en filas y columnas, aceptan un bloque pegado desde Excel, y una columna se
ensancha arrastrando el borde de su cabecera. Deshacer y rehacer solo revierten tus propios cambios.

<!-- claim:feat-eo-docs-3 -->
Una celda que empieza por `=` es una fórmula: `SUMA`, `PROMEDIO`, `MIN`, `MAX` y `CONTAR`
(o `SUM`, `AVERAGE` y `COUNT`) sobre rangos como `=SUMA(B2:B10)`. Al insertar o eliminar filas
los rangos siguen apuntando a las mismas celdas. El botón de filtro de la cabecera de una
columna oculta las filas que desmarcas; los filtros solo cambian tu vista.

<!-- claim:feat-eo-docs-9 -->
Por ahora las hojas son básicas: texto, números y esas fórmulas, todavía sin formato, gráficos
ni otras funciones. Una nota encima de cada hoja lo recuerda hasta que la cierras.

<!-- claim:feat-eo-docs-8 -->
Si dos personas cambian la misma celda antes de ver el cambio de la otra, todas las copias se
quedan con el mismo de los dos valores. La celda queda marcada, un aviso dice qué valor se
perdió y tú eliges: recuperarlo o mantener el que se ve. **Historial** también lista estas
celdas, resueltas o no.

<!-- claim:feat-eo-docs-4 -->
**Compartir** pide las direcciones de email, sugiriendo primero a compañeros de tu empresa, y tu
consentimiento: desde entonces EmailOps les envía tus cambios por su cuenta, unos dos minutos
después de que dejes de escribir, o al momento con **Enviar cambios ahora**. Otros usuarios de
EmailOps reciben una invitación para **Aceptar**; el resto recibe una copia de solo lectura en la
invitación. Los cambios llegan con la siguiente sincronización, se fusionan y sus emails se
marcan como leídos y se archivan.

<!-- claim:feat-eo-docs-5 -->
Un cambio solo se aplica si viene de alguien con quien se comparte el documento. En cuentas de
Gmail y Outlook además se rechaza si el remitente no supera la comprobación de autenticación de
tu proveedor (DMARC, o SPF sin una firma DKIM válida). Los emails no van cifrados de extremo a
extremo: son tan privados como el resto de tu correo.

<!-- claim:feat-eo-docs-6 -->
Tus propias carpetas (nunca se comparten) ordenan los documentos; arrastra un documento sobre una
carpeta, o usa **Mover a**. La búsqueda encuentra documentos por título y contenido, y
**Historial** muestra versiones anteriores. **Exportar PDF** guarda el documento como PDF en tu carpeta
Descargas. **Eliminar** pide confirmación; eliminar un documento compartido
solo borra tu copia, y los demás conservan la suya.

<!-- claim:feat-eo-docs-7 -->
**Importar** convierte un documento de Word (`.docx`) o una hoja de cálculo (`.xlsx`) en
EO Docs, una hoja por pestaña y las fórmulas como sus valores; **Abrir en EO Docs** hace
lo mismo con un adjunto de un email. En el editor de emails, **Desde EO Docs** adjunta un
documento, lo que lo comparte con los destinatarios del email.

## Búsqueda

<!-- claim:feat-search-1 -->
Búsqueda de texto completo en asuntos, cuerpos y remitentes. La lista llega hasta la última
coincidencia del correo descargado, y el correo que marca el detector de spam aparece con su aviso.

<!-- claim:feat-search-2 -->
Las búsquedas se pueden acotar con operadores, solos o junto a texto libre:

| Operador | Busca por |
|---|---|
| `from:ana` | dirección o nombre del remitente |
| `to:ana` | destinatario |
| `cc:ana` | alguien en copia (Cc) |
| `subject:factura` | asunto |
| `before:2026-09-01` / `after:2026-09-01` | fecha de recepción |
| `id:<id del correo>` | un correo concreto |
| `tag:newsletter` / `tag:intent=request` | una etiqueta del clasificador, opcionalmente dentro de una faceta |
| `domain:example.com` | el dominio del remitente |
| `ext:pdf` | un adjunto de ese tipo de archivo |
| `has:attachment` / `-has:attachment` | correo con / sin adjuntos |

<!-- claim:feat-search-3 -->
En el texto libre, una frase entre comillas busca sus palabras en ese orden, `OR` entre dos
palabras busca cualquiera de las dos, un `-` (o `NOT`) delante de una palabra deja fuera el
correo que la tiene, y los paréntesis agrupan: `(factura OR recibo) -borrador`. Las palabras
seguidas tienen que estar todas y se agrupan antes que `OR`: `factura OR recibo marzo` es
factura, o recibo y marzo. Los operadores van en mayúsculas; un «or» en minúsculas es una
palabra más.

<!-- claim:feat-search-4 -->
Cuando buscas con más de una palabra o una frase entre comillas, los resultados se ordenan
primero por calidad de coincidencia — frase exacta en el asunto o remitente, frase exacta en
el cuerpo, todas las palabras en el asunto o remitente, palabras cercanas entre sí y, por
último, palabras dispersas — mostrando primero las conversaciones más recientes dentro de
cada nivel. Los filtros, las búsquedas de una sola palabra y las consultas con `OR` mantienen
el orden por fecha.

<!-- claim:feat-search-5 -->
`⌘K` (`Ctrl+K` en Windows y Linux) también abre sitios. Según escribes, los que nombran tus
palabras aparecen encima de la fila **Buscar «…» en el correo**: las vistas de la barra
lateral, las pestañas de categoría y de categoría virtual de la bandeja de entrada, las cuentas, las carpetas
de la cuenta activa, los filtros inteligentes, las lentes y las pestañas de Ajustes. Enter abre
la fila resaltada y las flechas la mueven; cualquier otra cosa, y cualquier sintaxis de
búsqueda, busca en el correo. Cada palabra debe empezar una palabra del nombre del sitio, en tu
idioma o en inglés, así que una palabra que solo nombra un tipo de sitio («ajustes», «cuenta»)
sigue buscando correo. Las cuentas muestran su color, y cada correo encontrado lleva a la
izquierda el color de su cuenta.

## Correo basura y masivo {#junk-and-bulk-mail}

<!-- claim:feat-junk-bulk-1 -->
EmailOps puntúa localmente cada mensaje entrante en busca de spam y correo masivo no deseado.
No interviene ningún modelo ni ninguna llamada de red, y tus correcciones ("es basura" / "no
es basura") entrenan el filtro con el tiempo. Tú decides qué pasa con el correo marcado:

- **Atenuarlo en la lista** — sigue ahí, solo que la vista lo salta con facilidad. <!-- claim:feat-junk-bulk-2 -->
- **Sacarlo de la bandeja** — se quita de la lista, pero sigue accesible por búsqueda y en las
  carpetas de tu proveedor. <!-- claim:feat-junk-bulk-3 -->

<!-- claim:feat-junk-bulk-4 -->
Ninguna de las dos opciones mueve ni borra nada en el servidor; solo lo hace un **Confirmar
basura**, un **Bloquear remitente** o un **No es basura** explícito sobre un mensaje en
**Spam**; este último devuelve la conversación a la bandeja de entrada. Hay un aviso opcional de suplantación/phishing, desactivado por defecto.

## Cancelar suscripciones y bloquear remitentes {#unsubscribe-and-block-sender}

<!-- claim:feat-unsubscribe-1 -->
Un boletín o un mensaje de una lista de correo que indica cómo darse de baja muestra **Cancelar
suscripción** junto a su remitente. Antes de enviar nada, una confirmación explica exactamente qué
va a pasar: una petición enviada directamente al servidor del remitente (no a través de tu
proveedor de correo), un correo de baja enviado desde tu cuenta, o la propia página del remitente
abierta en tu navegador.

<!-- claim:feat-block-sender-1 -->
**Bloquear remitente**, en el menú ⋮ de una conversación, manda a Spam el correo nuevo de ese
remitente en esta cuenta y lo notifica a tu proveedor de correo como spam. **Mover también sus
mensajes actuales a Spam** archiva lo que ya está ahí, y la conversación indica que el remitente
está bloqueado, con **Desbloquear** a mano.

<!-- claim:feat-block-sender-2 -->
**Ajustes → Basura → Remitentes bloqueados** lista a todos los que has bloqueado, con
**Desbloquear**, que además puede devolver sus mensajes de Spam a la bandeja de entrada.
**Ocultar de los filtros inteligentes**, en el menú ⋮, es otra cosa: solo quita al remitente de
los filtros inteligentes de la barra lateral.

## Notificaciones de correo nuevo {#new-mail-notifications}

<!-- claim:feat-notifications-1 -->
EmailOps muestra una notificación de escritorio cuando llega correo nuevo a tu bandeja de entrada
y cuando vuelve una conversación pospuesta — nunca en la primera sincronización de una cuenta, ni
por correo antiguo, correo que ya leíste, basura o remitentes bloqueados. Más de tres mensajes
nuevos a la vez se agrupan en un único resumen. Al pulsar una notificación, EmailOps pasa a primer
plano; no abre el mensaje.

<!-- claim:feat-notifications-2 -->
**Ajustes → Notificaciones** tiene el interruptor general, uno por cuenta, el **Contenido de la
notificación** (remitente y asunto, u **Ocultar contenido**, que solo muestra la cuenta) y **Solo
cuando EmailOps no está en primer plano**; todo viene activado por defecto, con remitente y asunto
visibles. El texto del mensaje no se muestra nunca, y mientras la app está bloqueada con la
contraseña principal tampoco el remitente ni el asunto.

## Segundo plano, inicio de sesión y enlaces de correo {#background-sign-in-and-email-links}

<!-- claim:feat-system-1 -->
En macOS y Windows, al cerrar la ventana EmailOps sigue en marcha, así que el correo nuevo, las
notificaciones y los envíos programados siguen funcionando; la primera vez, una notificación lo
avisa. Haz clic en el icono del Dock, o en el de la bandeja en Windows, para recuperar la ventana.
Para salir, usa **Salir** en el menú de la app en macOS o **Salir de EmailOps** en el menú del icono
de la bandeja. **Ajustes → Sistema → Seguir abierto al cerrar la ventana** lo desactiva. En Linux,
cerrar la ventana cierra EmailOps.

<!-- claim:feat-system-2 -->
Si tienes una contraseña principal, EmailOps la vuelve a pedir después de cerrar la ventana.
Mientras está bloqueado, los avisos de reuniones esperan.

<!-- claim:feat-system-3 -->
**Abrir EmailOps al iniciar sesión en el ordenador** está desactivado hasta que lo actives.
Entonces EmailOps arranca en segundo plano en macOS y Windows, y con su ventana en Linux.

<!-- claim:feat-system-4 -->
**Usar EmailOps para los enlaces de correo** hace que los enlaces `mailto:` de webs y otras apps
abran un mensaje nuevo en EmailOps, con los destinatarios, el asunto y el texto del enlace. No se
envía nada hasta que pulsas **Enviar**. En Windows, el botón abre la Configuración de Windows, donde
eliges EmailOps para `mailto`. En Linux hace falta el paquete `.deb`.

## Controles de privacidad y seguridad {#privacy-and-security-controls}

<!-- claim:feat-privacy-security-1 -->
Una contraseña principal bloquea la app al arrancar, las imágenes remotas y los píxeles de
seguimiento se bloquean hasta que los permitas, y las credenciales viven en el llavero del
sistema. Todo ello se detalla en [Privacidad y seguridad](../privacy-security/).

## Interfaz {#interface}

<!-- claim:feat-interface-1 -->
Bandeja en vista dividida o a ancho completo, y una interfaz disponible en español, inglés,
francés, alemán y chino simplificado. El idioma de salida de la IA se configura aparte, así que
puedes leer la interfaz en un idioma y que los borradores se redacten en otro. Las guías de ayuda
están en español, inglés, francés y alemán.

<!-- claim:feat-interface-2 -->
EmailOps tiene un tema claro y uno oscuro. **Ajustes → Apariencia → Tema** ofrece **Claro**,
**Oscuro** y **Sistema**, que sigue la apariencia del sistema operativo; la elección se
conserva entre reinicios. Con el tema oscuro, los correos también se muestran oscuros siempre que
es posible: un correo que trae su propio diseño oscuro lo usa, uno sencillo o de diseño claro se
adapta, y uno que ya es oscuro se deja tal cual.

<!-- claim:feat-interface-3 -->
**Ajustes → Acerca de** muestra la versión que estás usando, con enlaces al sitio web, al código
fuente en GitHub y a **Apoya el proyecto ♥**, que abre la página de GitHub Sponsors del proyecto.

<!-- claim:feat-interface-4 -->
La barra de herramientas de redacción tiene un selector de **Fuente**, otro de **Tamaño de fuente**
y otro de **Color del texto**. Los tres siguen al cursor, así que muestran la fuente, el tamaño y el
color del texto en el que estás. El texto pegado desde otra aplicación conserva sus colores solo
donde se leen: un color demasiado tenue sobre su fondo, como el texto blanco de una aplicación en
modo oscuro, se descarta, para que el mensaje no llegue con texto invisible. El botón **Borrar
formato**, a continuación, devuelve el texto seleccionado a texto normal: quita negrita, cursiva,
fuentes, tamaños y colores y convierte un título en un párrafo normal, pero conserva los enlaces,
las listas y las tablas.

<!-- claim:feat-interface-5 -->
**Ajustes → Apariencia → Densidad de la barra lateral** ofrece **Compacta**, la predeterminada,
que hace más bajas las filas de la lista de la barra lateral para que quepan más sin desplazarse, y
**Cómoda**, con más espacio entre ellas. El texto, los iconos y las partes superior e inferior de la
barra son iguales en las dos, y la elección se conserva entre reinicios.

<!-- claim:feat-interface-6 -->
La barra lateral de carpetas y, en la vista dividida, la lista de correos se pueden ensanchar o
estrechar: arrastra la línea de su borde derecho, o llega a ella con Tab y usa las flechas
(Mayúsculas para pasos más grandes), Inicio y Fin. Haz doble clic en la línea para volver al ancho
predeterminado. Una columna deja de crecer antes de que el panel de lectura quede por debajo de
320 px, y los anchos se conservan entre reinicios. Si se abre el panel de la derecha (chat o
calendario) o la ventana se estrecha, una columna ensanchada devuelve ese ancho, primero la lista,
hasta su ancho predeterminado, y lo recupera cuando vuelve a haber sitio.

<!-- claim:feat-interface-7 -->
En la vista a ancho completo, la lista de correos tiene encabezados de columna. Haz clic en
**Remitente**, **Asunto**, **Fecha** o **Tamaño** para ordenar toda la lista por esa columna, con
todas sus páginas, y vuelve a hacer clic para invertir el orden. La lista empieza por lo más reciente
y vuelve a ese orden en la vista dividida; una búsqueda, un filtro inteligente y **Pospuestos**
mantienen su propio orden, y en **Enviados** la primera columna muestra los destinatarios y no
ordena. El botón **Columnas**, al final del encabezado, muestra u oculta **Tamaño** y **Con
adjunto**, y la elección se conserva entre reinicios. El tamaño es el del mensaje completo, con sus
adjuntos, tal como lo indica Gmail o el servidor IMAP al sincronizar el mensaje. Outlook no lo
indica, y el correo sincronizado antes de que existiera la columna tampoco lo tiene: ambos muestran
un guion.

<!-- claim:feat-interface-8 -->
**Ajustes → Apariencia → Vista de conversación** elige cómo se muestra una conversación abierta.
**Abrir el último mensaje y desplegar los demás uno a uno**, la predeterminada, abre el mensaje más
reciente y muestra cerrados los anteriores, que se abren con un clic. **Tu último mensaje primero,
todos los mensajes abiertos** pone arriba el último mensaje que enviaste desde esa cuenta y debajo el
resto de la conversación, del más antiguo al más reciente, con todos los mensajes abiertos y cada uno
una sola vez; una conversación en la que no has escrito lo indica y muestra todos los mensajes del más
antiguo al más reciente. Al abrir otra conversación se empieza desde arriba,
salvo si se abrió en un mensaje concreto desde un enlace, que se muestra como en la vista
predeterminada. La vista solo cambia lo
que se ve: **Responder**, **Responder a todos** y **Reenviar** contestan, citan y adjuntan los mismos
mensajes en las dos, y la elección se conserva entre reinicios.

<!-- claim:feat-interface-9 -->
En conversaciones de varios mensajes, el hilo anterior citado al final de una respuesta aparece
plegado tras un botón `···` por defecto. Haz clic en `···` para mostrarlo u ocultarlo; al buscar
dentro de la conversación, una cita plegada se abre sola cuando la coincidencia activa está dentro.
Los mensajes reenviados, las respuestas intercaladas y los correos sueltos se muestran desplegados.

## Atajos de teclado {#keyboard-shortcuts}

<!-- claim:feat-shortcuts-1 -->
Pulsa `?` en cualquier sitio fuera de un campo de texto para ver todos los atajos. Siguen los de
Gmail:

| Teclas | Acción |
|---|---|
| `j` / `k` | conversación siguiente / anterior |
| `Enter` u `o`, `u` | abrir la conversación, volver a la lista |
| `x` | seleccionar o deseleccionar la conversación |
| `e`, `#`, `s`, `b` | archivar, eliminar, destacar, posponer |
| `Shift+U` / `Shift+I` | marcar como no leído / leído |
| `c`, `r`, `a`, `f` | mensaje nuevo, responder, responder a todos, reenviar |
| `g` y luego `i`, `s`, `b`, `a`, `l` | ir a Bandeja de entrada, Destacados, Pospuestos, Archivo, Programados |
| `/` | buscar |

<!-- claim:feat-shortcuts-2 -->
Los atajos se pausan mientras escribes y mientras hay un diálogo o un menú abierto. Los botones a
los que corresponden indican su tecla en la ayuda emergente, como en «Archivar (E)». **Ajustes →
Apariencia → Atajos de teclado** los desactiva, y **Ver la lista** abre el mismo resumen que `?`.
