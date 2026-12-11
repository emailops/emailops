**¿Te gusta EmailOps?** Apoya el proyecto con una [estrella en GitHub](https://github.com/emailops/emailops): ayuda a que más gente lo encuentre.

### Novedades

- **Chino simplificado.** Elígelo como idioma de la interfaz en **Ajustes → Apariencia**; la IA también responde en chino. La búsqueda y las guías de ayuda funcionan mejor en inglés, español, francés y alemán.
- **Herramientas externas (MCP).** El chat puede usar herramientas que otras aplicaciones publican mediante un servidor MCP. Añade un servidor en **Ajustes → Herramientas externas** y activa las herramientas que el asistente puede usar; cada llamada espera tu aprobación y muestra exactamente qué se enviaría.
- **Tu propio servidor de IA en el asistente de inicio.** Conecta Ollama, LM Studio u otro servidor compatible con OpenAI durante la configuración, en **Mi propio servidor**.
- **Copiar un hilo a Markdown** desde el menú ⋮ del correo, con o sin nombres.
- **Donar**, junto a Star en GitHub, apoya EmailOps mediante GitHub Sponsors o un pago único.

### Mejoras

- **El asistente de inicio empieza por tu buzón** y ya no espera al modelo de IA: se descarga en segundo plano mientras se llena tu bandeja, con **Reanudar** o **Reintentar** si se detiene.
- La agenda del calendario se abre a la derecha solo cuando la abres tú.

### Privacidad y seguridad

- Mientras EmailOps está bloqueado con la contraseña principal, la aplicación rechaza cualquier acción salvo desbloquear.
- Los ajustes solo pueden acceder a las preferencias que gestiona la interfaz.
- Refuerzos de la auditoría de seguridad de v0.7.0 y una actualización de seguridad de la biblioteca que envía el correo.

### Correcciones

- Cambiar la cuenta De de un borrador ya no impide enviarlo, y un borrador de Gmail con una dirección a medio escribir ya llega a Gmail.
- Los servidores compatibles con OpenAI funcionan con una dirección sin ruta y muestran sus modelos; Mistral, Scaleway y Anthropic funcionan con el chat.
- El historial del chat aparece nada más arrancar, y borrar correo en buzones grandes es más rápido.
