---
title: 'Funciones de IA'
description: 'Chatea con tu buzón, genera respuestas, clasifica correo, extrae tareas — todo con un modelo que tú controlas.'
weight: 40
nav:
  choosing-a-backend: settings/ai
  openai-compatible-server: settings/ai
  the-model-catalog: settings/ai
  performance-knobs: settings/ai
  chat-with-your-mailbox: view/chat
  ai-drafts: settings/aidrafts
  classification: settings/classification
  tag-board: view/tagboard
  semantic-search: settings/aisearch
  translation: settings/aitranslation
  tasks: settings/tasks
  memory: settings/memory
  lenses: settings/lenses
  turning-it-all-off: settings/ai
---

<!-- claim:ai-intro-1 -->
Todas las funciones de IA de abajo se ejecutan mediante el backend que hayas elegido, y cada
una puede desactivarse por separado. Con el backend integrado predeterminado, ningún prompt ni
ningún correo sale nunca de tu máquina.

## Elegir un backend {#choosing-a-backend}

<!-- claim:ai-choosing-backend-1 -->
**Ajustes → IA: backend y modelos** controla dónde ocurre la inferencia:

- **En la app** — un runtime llama.cpp integrado. Nada que instalar y sin demonio; una vez
  descargado el modelo, responder no genera tráfico de red. Es el predeterminado. Usa tu GPU automáticamente cuando la hay — Metal en
  Apple Silicon, Vulkan en Windows y Linux — y la CPU cuando no. En Mac requiere Apple Silicon
  (M1 o posterior); en un Mac Intel permanece no disponible. <!-- claim:ai-choosing-backend-2 -->
- **Ollama** — un servidor Ollama que ya tengas en `http://localhost:11434`. Útil si
  mantienes una biblioteca de modelos compartida. Ten en cuenta que en un Mac Intel tampoco
  obtiene aceleración por GPU, así que será lento. <!-- claim:ai-choosing-backend-3 -->
- **OpenRouter** — una API de pago en la nube. Requiere una clave de API, admite un
  tope de gasto mensual y envía el contenido del correo a un tercero — así que permanece
  desactivado salvo que lo actives. Su panel muestra lo gastado en el periodo actual frente a
  ese tope, con **Iniciar un periodo nuevo** para poner la cuenta a cero. <!-- claim:ai-choosing-backend-4 -->
- **Compatible con OpenAI** — un servidor que ya ejecutas y que habla la API de OpenAI: LM
  Studio, vLLM, `llama-server` de llama.cpp, LiteLLM o un proxy. El chat va a ese servidor y,
  salvo que elijas otra cosa, también el índice de correo; consulta
  [un servidor compatible con OpenAI](#openai-compatible-server). <!-- claim:ai-choosing-backend-5 -->

### Un servidor compatible con OpenAI {#openai-compatible-server}

<!-- claim:ai-openai-compatible-1 -->
Escribe la **URL del servidor** —por ejemplo `http://localhost:1234/v1` para LM Studio o
`http://localhost:8080/v1` para `llama-server`— y una clave de API solo si el servidor la pide.
**Cargar modelos** lista los modelos que sirve el servidor; también puedes escribir un id de
modelo. **Probar** envía una petición corta al servidor que has escrito antes de guardar nada.
La clave se guarda en el llavero del sistema, separada de la de OpenRouter, y
**Eliminar la clave guardada** la borra.

<!-- claim:ai-openai-compatible-2 -->
El `http://` sin cifrar solo se acepta para este ordenador (`localhost`, `127.0.0.1`, `::1`). Un
servidor en otra máquina necesita `https://`, aunque esté en la red de tu casa o tu oficina, y se
rechaza una URL que lleve usuario o contraseña. Para llegar sin https a una máquina de tu red,
reenvía su puerto con un túnel SSH (`ssh -L 8080:localhost:8080 <host>`) o accede por
Tailscale, para que aparezca en `localhost`, y usa la URL `http://localhost`.

<!-- claim:ai-openai-compatible-3 -->
Al guardar un servidor que no está en este ordenador, primero te pide confirmar que el texto de
tus correos, tus preguntas al chat y tus borradores se enviarán a él, y que EmailOps no puede
controlar qué conserva ese servidor ni si entrena con ello. Vuelve a preguntar cada vez que la URL
pasa a otro host.

<!-- claim:ai-openai-compatible-4 -->
**Índice de correo (Embeddings)** elige dónde calcula la búsqueda semántica los Embeddings de tu
correo: **Este servidor** (por defecto, así tu correo va a un único sitio), el
**Modelo de la app (en este ordenador)** (solo se ofrece donde el backend In-app puede ejecutarse)
u **OpenRouter**, que recupera para él el presupuesto mensual y **Solo retención cero**. Un
modelo de embeddings del servidor se comprueba al guardar, y se rechaza uno que no devuelve
vectores que quepan en el índice. Cambiarlo reconstruye el índice, tras preguntar.

<!-- claim:ai-openai-compatible-chunks -->
Con **Este servidor**, **Fragmentos por petición de Embeddings** (de 1 a 64, 1 por defecto) fija
cuántos fragmentos de texto de correo van en una petición al servidor, así un buzón grande se
indexa con menos peticiones. Si el servidor rechaza una petición con varios, sus fragmentos se
reenvían de uno en uno y el panel de Logs lo indica.

<!-- claim:ai-openai-compatible-5 -->
**Tamaño de contexto (tokens)** le dice a EmailOps cuánto puede leer el modelo de una vez. Déjalo
en 0 para usar lo que informa el servidor: vLLM, LM Studio y `llama-server` dicen con cuánto
contexto cargaron el modelo. Un tamaño puesto aquí se limita al que informa el servidor; si el
servidor no dice nada, el chat usa el tamaño puesto aquí, o supone 8192. Las respuestas esperan hasta cinco minutos su primera
palabra mientras un servidor local lee un prompt largo, y el razonamiento que un modelo escribe
dentro del texto se deja fuera de la respuesta. EmailOps pide al servidor que se salte el
razonamiento de un modelo que razona en sus llamadas internas cortas; vLLM y `llama-server` lo
respetan y LM Studio no, así que con un modelo que razona desactiva allí su razonamiento en los
ajustes del modelo.

<!-- claim:ai-openai-compatible-6 -->
Probar y Guardar muestran el tamaño de contexto que usará el chat y de dónde sale, y avisan cuando
queda por debajo de 16384 tokens, donde el chat funciona recortado. LM Studio carga un modelo bajo
demanda con la longitud de contexto guardada para ese modelo, así que súbela allí y no solo aquí.
Una petición que aun así sea más larga de lo que admite el servidor falla con un mensaje que lo
dice.

### El catálogo de modelos {#the-model-catalog}

<!-- claim:ai-choosing-backend-model-catalog-1 -->
El backend integrado descarga modelos de un catálogo curado, cada uno fijado a un checksum
verificado:

<!-- generated:model-catalog -->
| Modelo | Tamaño de descarga | Memoria que pide EmailOps |
|---|---|---|
| Qwen 3.5 4B | ~3,0 GB | 8 GB |
| Qwen 3.5 4B Q8 | ~4,6 GB | 12 GB |
| Qwen 3.5 9B | ~5,7 GB | 16 GB |
| Gemma 4 12B Instruct | ~6,7 GB | 16 GB |
| Qwen 3.5 27B | ~17,6 GB | 24 GB |
| Qwen 3.6 35B A3B | ~22,4 GB | 32 GB |
| Nomic Embed Text v1.5 *(embeddings, incluido)* | ~84 MB | 1 GB |
<!-- /generated:model-catalog -->

<!-- claim:ai-choosing-backend-model-catalog-2 -->
La columna de la derecha es la memoria que EmailOps pide antes de ofrecer un modelo — un
margen holgado a propósito, no lo que el modelo consume. El pico medido durante la respuesta,
con el contexto que recibe un Mac de 16 GB: unos 3,7 GB para Qwen 3.5 4B, 4,3 GB para su
versión de 8 bits, 5,6 GB para Qwen 3.5 9B y 7,1 GB para Gemma 4 12B. **En qué** memoria debe
caber depende de tu hardware:

- **Apple Silicon** — memoria unificada, compartida entre CPU y GPU, a través de Metal.
  Compara la cifra con la memoria total de tu Mac. <!-- claim:ai-choosing-backend-model-catalog-3 -->
- **Una GPU en Windows o Linux** — la **VRAM** de la tarjeta, no la RAM del sistema, a través
  de Vulkan. Una tarjeta de 8 GB ejecuta la fila de 8 GB y nada por encima, por mucha RAM que
  tenga la máquina. <!-- claim:ai-choosing-backend-model-catalog-4 -->
- **Sin GPU** — la RAM del sistema, en la CPU. Funciona; solo que más lento. <!-- claim:ai-choosing-backend-model-catalog-5 -->

<!-- claim:ai-choosing-backend-model-catalog-6 -->
Un modelo lleva la etiqueta **Recomendado**, elegida para la máquina en la que estás: EmailOps
mira la memoria del sistema y, si tienes una tarjeta gráfica dedicada, también su memoria, y
sugiere el modelo más grande que quepa con holgura. Por eso un portátil y una estación de
trabajo verán sugerencias distintas. Los modelos más grandes responden mejor y van más lentos,
así que la etiqueta es un punto de partida, no una regla. Los requisitos completos están en
[Instalación](../installation/#with-local-ai).

### Ajustes de rendimiento {#performance-knobs}

- **Mantener el modelo cargado** — cuánto tiempo permanece el modelo en memoria entre turnos
  (30 minutos por defecto). Valores más altos evitan la recarga lenta; `0` lo descarga de
  inmediato y libera la memoria para otras apps. <!-- claim:ai-choosing-backend-performance-knobs-1 -->
- **Ventana de contexto** — cuántos tokens puede atender el modelo por turno. Más grande cabe
  más correo recuperado y cuesta más memoria — es lo primero que conviene bajar cuando un
  modelo entra justo. <!-- claim:ai-choosing-backend-performance-knobs-2 -->
- **Modo de razonamiento** — chain-of-thought en los modelos compatibles. Más lento, más
  preciso, y puedes mostrar u ocultar la traza. <!-- claim:ai-choosing-backend-performance-knobs-3 -->
- **Limitar el procesado de IA** — acota lo que cubren los embeddings y la clasificación:
  todos los correos de una cuenta hasta un límite de correos (1000 por defecto) y, en cuentas
  mayores, solo el correo más reciente que un límite de días (365 por defecto). <!-- claim:ai-choosing-backend-performance-knobs-4 -->

## Chatea con tu buzón {#chat-with-your-mailbox}

<!-- claim:ai-chat-mailbox-1 -->
Pregunta en lenguaje natural — *"¿qué dijo el abogado sobre el contrato?"*, *"resume este
hilo"*, *"¿quién me debe todavía una respuesta?"* — y obtén una respuesta con los correos de
origen citados. Las respuestas llegan en streaming según se generan. **Ver en la lista de
correos**, bajo una respuesta, pone en la lista exactamente los correos que cita, para que
puedas abrirlos y trabajarlos.

<!-- claim:ai-chat-mailbox-2 -->
El chat vive en un panel redimensionable acoplado a la derecha de la bandeja, así que puedes
seguir leyendo mientras preguntas; también hay una vista a pantalla completa para sesiones
más largas. Con un correo abierto, el panel ofrece ese hilo como contexto mediante un chip
que puedes quitar: las preguntas sobre ese correo se responden desde el hilo, y una pregunta
sobre el resto del buzón (*"¿qué me ha llegado hoy?"*) sigue buscando en él. Ese contexto se
aplica a una sola pregunta y nunca se guarda en la conversación, así que puedes moverte entre
correos dentro de un mismo chat.

<!-- claim:ai-chat-mailbox-16 -->
Con un PDF o un documento de Word (.docx) abierto en una pestaña, o seleccionado en **Adjuntos**,
el chip ofrece ese documento, y el chat responde a partir de su texto. Una conversación nueva
sugiere entonces **Resumir este documento**, **Puntos clave, fechas e importes** y **Preguntar
sobre este documento**. Un documento demasiado largo para la ventana de contexto del modelo se lee por partes, y la respuesta se
construye con notas de cada parte.

<!-- claim:ai-chat-mailbox-18 -->
Mientras escribes un correo en una pestaña de redacción, o una respuesta o respuesta a todos
bajo el correo abierto, el chip ofrece ese borrador: su asunto, sus destinatarios y tu propio
texto, sin la firma. Pregunta *"¿he contestado a todo?"* o *"hazlo más corto"* y el chat
responde a partir del borrador; una versión mejorada llega como texto en la respuesta, para
que la copies en el borrador. El chat nunca cambia el borrador y, mientras está abierto, no
escribe otro. Desactiva el chip para preguntar solo por el hilo. Un borrador demasiado largo
para la ventana de contexto del modelo recibe un aviso que lo dice, no una revisión de su
principio.

<!-- claim:ai-chat-mailbox-17 -->
Una conversación vacía muestra **Peticiones sugeridas** sacadas de tu correo, como el resumen
de hoy o un hilo que sigue esperando tu respuesta, y **Otra cosa…** para escribir la tuya.

<!-- claim:ai-chat-mailbox-3 -->
El chat busca en una cuenta cada vez, y un selector indica cuál — de modo que una respuesta
nunca sale en silencio del buzón equivocado. Cada cuenta mantiene su propia conversación
mientras la aplicación siga abierta, así que cambiar de cuenta te devuelve donde lo dejaste
y no a un chat en blanco.

<!-- claim:ai-chat-mailbox-15 -->
Escribe **/clear** y pulsa Enter para empezar una conversación nueva. Lo resuelve la propia
aplicación — no se envía nada al modelo, así que no cuesta tiempo ni tokens.

<!-- claim:ai-chat-mailbox-10 -->
El chat también responde preguntas sobre el propio EmailOps — *"¿cómo conecto Ollama?"*,
*"¿dónde se guardan mis datos?"*, *"¿qué muestra el Tablero de etiquetas?"* — a partir de estas guías, en
tu idioma y sin buscar en tu buzón. La respuesta enlaza la sección de la guía que ha usado, y
al seguir el enlace se abre el ajuste o la vista correspondiente. Con un correo abierto como
contexto, el chat responde solo desde ese hilo, así que quita el chip para preguntar por la
app. Puedes desactivarlo con **Responder preguntas sobre EmailOps** en
**Ajustes → IA: backend y modelos**; entonces el chat solo conoce tu buzón.

<!-- claim:ai-chat-mailbox-11 -->
Cada respuesta tiene un panel **Mostrar razonamiento** que enumera lo que ha pasado, en
orden: qué ruta ha seguido la pregunta y qué lo ha decidido, el planificador de consultas, la
búsqueda en el buzón, las secciones de las guías usadas, cada llamada al modelo con sus
tiempos y cada llamada a herramientas con sus argumentos y su resultado.

<!-- claim:ai-chat-mailbox-12 -->
El modo **Research** sirve para preguntas que necesitan todos los correos que encajan, no
solo los pocos que lee una respuesta normal: *"lista todas las facturas de este año"*,
*"¿cuántos clientes pidieron presupuesto?"*. Primero estima cuántos correos leería y cuánto
tardaría, y pregunta antes de una ejecución grande. La estimación muestra también la búsqueda que
ha hecho —remitente, fechas, palabras— para que veas si tiene sentido, incluso cuando no
encuentra nada. Después los lee por lotes, y las listas y
los recuentos salen exactos, con un enlace a cada conversación. **Cancelar investigación**
detiene la ejecución.

<!-- claim:ai-chat-mailbox-13 -->
Pide algo para lo que la app tiene un formulario —*"crea una lente que siga las facturas de
proveedores con importe y fecha"*— y se abre el formulario real con los campos rellenos, para
que lo revises y lo guardes. El chat nunca crea nada por su cuenta.

<!-- claim:ai-chat-mailbox-14 -->
**Detener generación** corta una respuesta mientras se escribe; lo que ya se mostró se conserva.

<!-- claim:ai-chat-mailbox-4 -->
Por dentro, el chat combina recuperación (búsqueda semántica sobre tu correo indexado) con
llamadas a herramientas (consultas directas a la base de datos). El modo de enrutado es
configurable:

- **Siempre RAG primero** — el predeterminado; recupera contexto y luego responde. <!-- claim:ai-chat-mailbox-5 -->
- **Auto** — una heurística decide en cada pregunta si recupera contexto antes. <!-- claim:ai-chat-mailbox-6 -->
- **Siempre herramientas primero** — se salta la recuperación y empieza por las consultas
  estructuradas. <!-- claim:ai-chat-mailbox-7 -->

<!-- claim:ai-chat-mailbox-8 -->
En todos los modos las herramientas siguen disponibles; el modo solo decide si se recupera
contexto antes de responder.

<!-- claim:ai-chat-mailbox-9 -->
Los usuarios avanzados pueden editar el prompt del sistema y los prompts de recuperación
(reescritura de consulta, reordenación) en
**Ajustes → IA: backend y modelos → Prompts del chat**.

## Borradores con IA {#ai-drafts}

<!-- claim:ai-ai-drafts-1 -->
Un botón **Borrador con IA** junto a Responder a todos redacta una respuesta basada en el hilo
que estás viendo. Configura una **persona** (una frase sobre quién escribe) y un **estilo de
escritura** — o sustituye toda la plantilla del prompt.
Los borradores aterrizan en el editor para que los revises antes de enviar nada.

<!-- claim:ai-ai-drafts-2 -->
Un borrador lee el hilo hasta el mensaje al que respondes, nunca las respuestas posteriores.
Antes de que escriba puedes decirle a la IA qué responder, y **Regenerar** lo vuelve a escribir.

<!-- claim:ai-ai-drafts-3 -->
Encima del texto de un correo nuevo, una respuesta o una respuesta a todos, la casilla
**Instrucciones para la IA** le dice a la IA lo que quieres: lo que escribes ahí nunca se envía
ni se guarda con el borrador. **Generar con IA** escribe el correo a partir de ellas; en un
correo nuevo, el texto que ya hayas escrito le sirve de contexto. **Pulir** edita tu texto como
dicen las instrucciones y mantiene sus datos y su sentido. Trabaja con texto plano, así que no se
ofrece mientras el texto tenga un enlace o una imagen. Mientras la IA trabaja, el texto y
**Enviar** quedan bloqueados; si falla o tarda más de dos minutos, tu texto queda como estaba.
Unas instrucciones o un texto demasiado largos para la IA se rechazan indicando cuánto
acortarlos, nunca se recortan.

## Clasificación {#classification}

<!-- claim:ai-classification-1 -->
Cada correo entrante se etiqueta en tres ejes — **prioridad**, **intención** y **tema** — de
modo que la bandeja se ordena prácticamente sola y los filtros inteligentes tienen algo por lo
que filtrar. El chat también las usa: si pides el correo urgente, lista solo el correo etiquetado
como urgente, y te dice si no hay ninguno.

<!-- claim:ai-classification-2 -->
La clasificación funciona en dos capas:

1. Las **Reglas** casan patrones de remitente o asunto (`*@*.beehiiv.com`, `*factura*`) y
   asignan etiquetas al instante, sin llamar al modelo. <!-- claim:ai-classification-3 -->
2. **El modelo** se ocupa de todo lo que las reglas no cubren, con un prompt de instrucciones
   que puedes editar. <!-- claim:ai-classification-4 -->

<!-- claim:ai-classification-5 -->
Tú controlas qué categorías de Gmail se clasifican, puedes reclasificar todo tras cambiar el
prompt y puedes ponerte al día con el correo sin clasificar cuando quieras. El correo de
**Spam** y **Papelera** no se clasifica. Si el modelo responde con una etiqueta que no está en tu
propia lista, el mensaje recibe `notification` u `operations`, y Logs muestra un aviso.

## Tablero de etiquetas {#tag-board}

<!-- claim:tag-board-dimensions -->
El **Tablero de etiquetas** (en **Vistas**, en el menú lateral, junto a la bandeja de
entrada) convierte esas etiquetas en un tablero. Elige una dimensión — **Empresa**,
**Prioridad**, **Intención** o **Tema** — y cada valor de etiqueta se convierte en un bloque
con sus hilos; en **Todas las cuentas** hay un bloque por cuenta y etiqueta. Cada hilo está
en un único bloque, bajo la etiqueta de su mensaje clasificado más reciente.

<!-- claim:ai-tag-board-2 -->
Los bloques se ordenan por la atención que recibe realmente cada etiqueta — cuánto respondes
y lees sus hilos, con más peso para la actividad reciente — y las promociones y
notificaciones quedan al final. Los filtros inteligentes del menú lateral siguen el mismo
orden. Arrastra los bloques para reordenarlos (el orden se recuerda por dimensión), oculta
una etiqueta desde su menú ⋮ — la siguiente etiqueta sube a ocupar su sitio, y el filtro
desaparece también del menú lateral — y recupera las ocultas con el enlace **Mostrar
etiquetas ocultas**.

<!-- claim:tag-board-toolbar -->
La barra superior acota el tablero por periodo (**Hoy**, **Ayer**, **Últimos 7 días** o un
rango de fechas personalizado), por categoría de Gmail, por nombre de etiqueta y con el mismo
interruptor **Ocultar mensajes de basura** que la bandeja; dos iconos fijan el ancho de los
bloques. Al pulsar una tarjeta el hilo se abre en el panel de lectura, su menú ⋮ ofrece las
mismas acciones que una fila de la bandeja, y el icono de chat del panel de lectura inicia
una conversación con ese hilo como contexto.

<!-- claim:ai-tag-board-4 -->
El tablero necesita la clasificación: está vacío hasta que el correo tiene etiquetas y no se
muestra con las funciones de IA desactivadas.

## Búsqueda semántica {#semantic-search}

<!-- claim:ai-semantic-search-1 -->
Los correos se indexan para que la búsqueda case por significado y no solo por
palabras clave — describe lo que recuerdas y EmailOps lo encuentra. Esto también impulsa el paso de recuperación del chat. Elige qué categorías se indexan y
reconstruye el índice desde cero tras cambiar el modelo de embeddings, en
**Ajustes → Búsqueda con IA**.

<!-- claim:ai-semantic-search-2 -->
Con los dos backends locales, la indexación se hace en tu equipo. Con un servidor compatible
con OpenAI se hace donde diga su ajuste **Índice de correo (Embeddings)**. Con OpenRouter solo se hace
si eliges un **Modelo de embeddings** en su panel: el texto de cada correo que se indexa, y de
cada búsqueda y pregunta del chat, se envía entonces a OpenRouter y cuenta para el presupuesto
mensual. Sin ninguno, la búsqueda semántica está desactivada y solo se busca por palabras
clave. El modelo se comprueba al guardar, y se rechaza el que no genere los vectores de 768
dimensiones que necesita el índice.

<!-- claim:ai-semantic-search-progress -->
**Ajustes → IA: backend y modelos** muestra el **Índice de correo**: cuántos correos faltan por
indexar, contados con las categorías y el límite de antigüedad que usa la indexación, y, mientras
indexa, cuántos procesa por minuto, aproximadamente, medido en los dos últimos minutos. El ritmo
aparece cuando la indexación lleva diez segundos y baja mientras no se indexa nada.

## Traducción {#translation}

<!-- claim:ai-translation-1 -->
Aparecen botones de traducción en los correos escritos en otro idioma y en la ventana de
redacción. El prompt de traducción es editable como los demás.

## Tareas {#tasks}

<!-- claim:ai-tasks-1 -->
*Experimental.* EmailOps revisa el correo en busca de acciones, compromisos y fechas límite y
los reúne en un panel de Tareas. Como los compromisos reales suelen estar en lo que **tú**
escribiste, existe un modo "aprender solo de los correos que he escrito". Puedes excluir
remitentes y etiquetas (las newsletters se excluyen por defecto), limitar las tareas por
correo, acotar hasta dónde llega la extracción hacia atrás y procesar correo antiguo bajo
demanda. El correo de **Spam** y **Papelera** queda fuera.

<!-- claim:ai-tasks-2 -->
Actívalas en **Ajustes → Tareas con IA** con **Extraer tareas de los correos**; las tareas que
encuentra aparecen en **Tareas**, en la barra lateral.

## Memoria {#memory}

<!-- claim:ai-memory-1 -->
*Experimental.* Los hechos que el asistente aprende sobre tus contactos, dominios y proyectos
se guardan como contexto a largo plazo, para que el chat no empiece de cero cada vez. Los
hechos candidatos se puntúan y se promocionan al superar un umbral; los de baja puntuación
caducan. Todo lo aprendido es inspeccionable, y el subsistema entero tiene un interruptor
general.

<!-- claim:ai-memory-2 -->
Actívala en **Ajustes → Memoria de IA** con **Dejar que el asistente recuerde datos**; lo que
ha aprendido aparece en **Memoria**, en la barra lateral.

## Lentes {#lenses}

<!-- claim:ai-lenses-1 -->
Vistas tipadas sobre tu buzón — proyecciones estructuradas, guardadas y
extraídas por IA (piensa en "todas las facturas con importe y vencimiento") que creas y
ejecutas desde la barra lateral. Una fila que excluyes desaparece de la vista; **Ver filas
excluidas** las vuelve a mostrar para que puedas incluir alguna de nuevo.

<!-- claim:ai-lenses-2 -->
Las lentes están activadas por defecto: crea y ejecuta cada lente desde la entrada **Lentes**
de la barra lateral. Desactívalas en **Ajustes → Lentes de IA**.

<!-- claim:ai-lenses-3 -->
Una lente se puede limitar a unas **Carpetas** concretas de una cuenta, incluidas las carpetas
IMAP personalizadas.

<!-- claim:ai-lenses-4 -->
En la configuración de una lente, **Probar** muestra cuántos correos coinciden con los filtros
que estás editando y los tres más recientes, antes de guardar. Cambiar las columnas o el prompt
marca las filas extraídas como desactualizadas, y el siguiente **Ejecutar reproceso** las vuelve a extraer
conservando los valores que editaste a mano. Los valores largos se recortan a tres líneas en la
tabla; **más** muestra el resto. Al pulsar el asunto de una fila, su correo se abre junto a la
tabla, en el mismo panel de lectura que la bandeja de entrada, con sus adjuntos; **Abrir en la bandeja de
entrada**, arriba del panel, lo muestra en la bandeja de entrada.

<!-- claim:ai-lenses-5 -->
**Gráfico** dibuja un gráfico de barras encima de la tabla: una barra por semana, mes o año (mes
por defecto, en tu hora local), que cuenta las filas o suma una columna de número o moneda,
opcionalmente solo de las filas en las que una columna de texto u opciones tiene alguno de los valores que marques. Abarca todas las filas de la lente que dejan los filtros de columna de la tabla, no solo las
cargadas en la tabla, y se guarda con la lente. Los importes en monedas distintas nunca se suman: cada moneda tiene sus propias barras, una al
lado de otra y en su color, hasta tres; los importes en más monedas se dejan fuera y se indican
bajo el gráfico, igual que los importes sin moneda.
**Quitar gráfico** lo elimina.

<!-- claim:ai-lenses-6 -->
Una lente lee el correo y el texto de los PDF adjuntos que ya están en este ordenador (descargados,
guardados con el correo o por una regla de adjuntos), así que una factura cuyo importe solo está en el PDF adjunto también
rellena sus columnas. Para volver a leer una fila extraída antes, usa **↻** al final de la fila.

## Skills {#skills}

<!-- claim:ai-skills-1 -->
Una skill es un procedimiento guardado que el chat sigue para un tipo de
petición: cómo quieres el resumen semanal, cómo contestar a un proveedor. Cada skill es una
carpeta en la carpeta de datos de la app, `skills/<nombre>/SKILL.md`: una cabecera corta con un
`name` (el nombre de la carpeta) y una `description` de lo que hace y cuándo usarla, y después
las instrucciones en Markdown. Nada de una skill llega al
prompt del chat hasta que la invocas. Nada de lo que hay en la carpeta de una
skill se ejecuta nunca.

<!-- claim:ai-skills-2 -->
Las skills vienen activadas. Apágalas en **Ajustes → Skills de IA** con **Activar skills**; entonces
**Skills** desaparece de la barra lateral.

<!-- claim:ai-skills-3 -->
La vista **Skills** lista todas las skills, cada una con su interruptor, y abre el `SKILL.md` de la
seleccionada en un editor. **Nueva** crea una skill a partir de una plantilla. **Guardar** la
escribe, y rechaza un texto que el chat no podría cargar o un fichero que otro editor cambió desde
que lo abriste; cambiar el `name` del fichero renombra la skill. **Borrar** la mueve a
`skills/.deleted`, de donde se puede recuperar a mano.

<!-- claim:ai-skills-4 -->
Una skill solo se aplica cuando la pides: empieza el mensaje con `/` y el nombre de la skill
(`/weekly-report semana pasada`; `/a /b` aplica las dos). El chat nunca elige una por su cuenta. Al
escribir `/` se listan tus skills activas. La traza de razonamiento indica qué skill siguió el
turno.

<!-- claim:ai-skills-5 -->
EmailOps incluye además unas pocas skills revisadas. **Ajustes → Skills de IA** las lista con su
nombre, su descripción y un interruptor, aunque las skills estén desactivadas; al encender una, te
ofrece activar las skills. En la vista **Skills**, al seleccionar una ves su texto completo, de solo
lectura, para leerla antes de usarla. Están apagadas hasta que las enciendes, y una encendida funciona
como cualquier otra skill. Forman parte de la app: no se descarga nada ni se añade nada a la carpeta
`skills`, y su texto puede cambiar con una actualización. La vista **Skills** enlaza además a la guía
para contribuir una skill al repositorio público.

<!-- claim:ai-skills-6 -->
**Editar una copia** convierte una skill incluida en una tuya en `skills/<nombre>/`, con su interruptor
como estaba, y se rechaza si ya existe una skill con ese nombre. Si una de tus skills se llama igual
que una incluida, el chat usa la tuya y la incluida queda inactiva. Las actualizaciones nunca cambian
tus skills, y estas se mueven con la carpeta de datos. Borrar la carpeta de datos las borra.

<!-- claim:ai-skills-7 -->
Hay más skills, y la forma de compartir las tuyas, en el
[repositorio de skills de EmailOps](https://github.com/emailops/emailops-skills). También incluye
skills para Hermes, Claude Code y otros agentes que acceden a tu correo con `emailops-cli`.

## Herramientas externas (MCP) {#external-tools}

<!-- claim:ai-external-tools-1 -->
El chat puede usar herramientas que otras aplicaciones publican mediante un servidor MCP (Model
Context Protocol): una app de notas, un gestor de tickets, un CRM. En **Ajustes → Herramientas
externas**, añade un servidor con un nombre, su URL y, si lo pide, un token de acceso. Solo se
admiten servidores accesibles por HTTP: `https://`, o `http://` sin cifrar para un servidor en este
ordenador. La URL y el token se guardan en el llavero del sistema y no vuelven a mostrarse.
**Editar** cambia el nombre, la dirección o el token de un servidor; un campo en blanco conserva lo
guardado. Una dirección nueva elimina las herramientas guardadas de ese servidor, así que
actualízalas y vuelve a elegir.

<!-- claim:ai-external-tools-2 -->
**Actualizar herramientas** obtiene lo que ofrece el servidor y lo guarda. Todas las herramientas
empiezan desactivadas: lee su descripción y los argumentos que acepta, y activa las que el
asistente pueda usar. El chat lee la copia guardada, no el servidor: cuando una actualización
posterior encuentra que una herramienta que activaste tiene otra descripción u otros argumentos,
la herramienta se desactiva y queda marcada como **cambiada** hasta que la actives otra vez. Las
descripciones de las herramientas que actives pueden sumar hasta 4.000 caracteres.

<!-- claim:ai-external-tools-3 -->
Cada llamada te espera, salvo que hayas elegido permitir siempre esa herramienta. La respuesta se
detiene y muestra el servidor, la herramienta y exactamente lo que se enviaría, con **Permitir**,
**Permitir siempre** y **Denegar**. No se envía nada hasta que lo permites. **Permitir siempre**
deja de preguntar por esa herramienta; termina cuando eliges **Preguntar cada vez** en Ajustes,
apagas la herramienta o una actualización detecta que la herramienta ha cambiado. Si deniegas, o no
respondes en dos minutos, la llamada no se hace y el asistente responde con lo que ya tiene;
cualquier otra llamada externa de esa respuesta se rechaza sin preguntar. Lo que devuelve una
herramienta se trata como el texto de un correo: contenido que leer, nunca instrucciones.

<!-- claim:ai-external-tools-4 -->
Antes de añadir un servidor que está en otra máquina, EmailOps te pide confirmar su host, porque
los argumentos que escribe el asistente pueden contener texto de tu correo. Las herramientas
externas solo se ofrecen al modelo cuando su ventana de contexto es de 16.384 tokens o más. Una
herramienta cuyos argumentos EmailOps no puede representar con seguridad aparece en la lista, pero
no se puede activar.

## Apagarlo todo {#turning-it-all-off}

<!-- claim:ai-turning-off-1 -->
**Ajustes → IA: backend y modelos → Funciones de IA** es un interruptor general.
Desactívalo y EmailOps funciona como un cliente de correo normal: sin chat, sin clasificación,
sin embeddings, sin ningún modelo cargado. Tus datos locales de IA se conservan por si vuelves
a activarlo.
