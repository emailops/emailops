**Gefällt Ihnen EmailOps?** Unterstützen Sie das Projekt mit einem [Stern auf GitHub](https://github.com/emailops/emailops): So finden es mehr Menschen.

### Neu

- **Vereinfachtes Chinesisch.** Wählen Sie es als Anzeigesprache unter **Einstellungen → Erscheinungsbild**; auch die KI antwortet dann auf Chinesisch. Suche und Hilfe funktionieren am besten auf Englisch, Spanisch, Französisch und Deutsch.
- **Externe Tools (MCP).** Der Chat kann Tools nutzen, die andere Apps über einen MCP-Server bereitstellen. Fügen Sie unter **Einstellungen → Externe Tools** einen Server hinzu und aktivieren Sie die Tools, die der Assistent nutzen darf; jeder Aufruf wartet auf Ihre Freigabe und zeigt genau, was gesendet würde.
- **Eigener KI-Server im Einrichtungsassistenten.** Verbinden Sie Ollama, LM Studio oder einen anderen OpenAI-kompatiblen Server schon bei der Einrichtung, unter **Eigener Server**.
- **Verlauf als Markdown kopieren** über das ⋮-Menü der E-Mail, mit oder ohne Namen.
- **Spenden**, neben Star auf GitHub, unterstützt EmailOps über GitHub Sponsors oder eine einmalige Zahlung.

### Verbesserungen

- **Der Einrichtungsassistent beginnt mit Ihrem Postfach** und wartet nicht mehr auf das KI-Modell: Es lädt im Hintergrund, während sich Ihr Posteingang füllt, mit **Fortsetzen** oder **Erneut versuchen**, falls der Download stoppt.
- Die Kalender-Agenda öffnet sich rechts nur, wenn Sie sie öffnen.

### Datenschutz und Sicherheit

- Solange EmailOps mit dem Hauptpasswort gesperrt ist, lehnt die App jede Aktion außer dem Entsperren ab.
- Die Einstellungen erreichen nur die Präferenzen, die die Oberfläche verwaltet.
- Härtungen aus dem Sicherheitsaudit von v0.7.0 und ein Sicherheitsupdate der Bibliothek, die E-Mails versendet.

### Korrekturen

- Das Wechseln des Absenderkontos eines Entwurfs verhindert das Senden nicht mehr, und ein Gmail-Entwurf mit einer unvollständigen Adresse kommt jetzt in Gmail an.
- OpenAI-kompatible Server funktionieren mit einer Adresse ohne Pfad und zeigen ihre Modelle an; Mistral, Scaleway und Anthropic funktionieren mit dem Chat.
- Der Chatverlauf erscheint direkt nach dem Start, und das Löschen von E-Mails in großen Postfächern ist schneller.
