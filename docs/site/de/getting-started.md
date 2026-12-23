---
title: 'Erste Schritte'
description: 'Der Einrichtungsassistent: das erste Postfach verbinden, das Layout wählen und dann die KI einschalten — ihr Modell lädt herunter, während Sie Ihre Mails lesen.'
weight: 20
nav:
  ai-on-or-off: settings/ai
  ai-backend-and-model: settings/ai
  inbox-layout: settings/appearance
---

<!-- claim:start-intro-1 -->
Beim ersten Start von EmailOps läuft ein Assistent mit vier Schritten: zuerst Ihr Postfach,
dann das Layout des Posteingangs, dann die KI. Wenn Sie einen einfachen E-Mail-Client wählen,
endet er beim dritten Schritt. Das lokale KI-Modell lädt nach dem Assistenten im Hintergrund
herunter, während Sie Ihre Mails lesen.

<!-- claim:start-intro-2 -->
Die KI bleibt aus, bis Sie sie im Assistenten einschalten. Schließen Sie die App vor dem Ende,
öffnet sich der Assistent beim nächsten Start erneut — beim Layout-Schritt, sobald ein Konto
verbunden ist.

## Ein Konto verbinden {#connect-an-account}

<!-- claim:start-connect-1 -->
Der erste Schritt fügt Ihr erstes Postfach hinzu; **Vorerst überspringen** geht ohne weiter.
EmailOps unterstützt:

- **Gmail** — melden Sie sich im Browser an und erteilen Sie den Zugriff. Die Tokens gehen
  direkt in den Schlüsselbund des Systems. <!-- claim:start-connect-2 -->
- **Outlook / Microsoft 365** — derselbe Browser-Ablauf, über die Microsoft-Graph-API. <!-- claim:start-connect-3 -->
- **IMAP / SMTP** — iCloud, Yahoo, Fastmail, ProtonMail Bridge oder ein beliebiger eigener
  Server. Serverdaten und Zugangsdaten direkt eingeben. <!-- claim:start-connect-4 -->

<!-- claim:start-connect-5 -->
Weitere Konten fügen Sie jederzeit über die Schaltfläche **+** neben **Konten** in der Seitenleiste
hinzu. Mit mehreren verbundenen Konten erhalten Sie zusätzlich zu den Einzelansichten einen vereinten Posteingang
„Alle Konten“. Die App öffnet sich damit.

## Layout des Posteingangs {#inbox-layout}

<!-- claim:start-inbox-layout-1 -->
Wählen Sie die Aufteilung — **geteilt** (Liste links, Nachricht rechts) oder **volle Breite**
(ein Bereich nach dem anderen). Derselbe Schritt bietet das Farbschema an: hell, dunkel oder
wie das System. Beides ist jederzeit änderbar unter **Einstellungen → Erscheinungsbild**,
zusammen mit der Sprache der Oberfläche (Deutsch, Englisch, Spanisch, Französisch, vereinfachtes Chinesisch).

## KI an oder aus {#ai-on-or-off}

<!-- claim:start-ai-choice-1 -->
EmailOps prüft Ihre Hardware und empfiehlt, ob lokale KI aktiviert werden soll. Wählen Sie:

- **KI nutzen** — Chat, Entwürfe, Klassifizierung und semantische Suche laufen alle auf
  dieser Maschine. <!-- claim:start-ai-choice-2 -->
- **Einfacher E-Mail-Client** — es wird kein Modell heruntergeladen und nie ein KI-Aufruf
  gemacht. Sie können die KI später unter **Einstellungen → KI: Backend & Modelle** einschalten
  und ebenso leicht wieder aus. <!-- claim:start-ai-choice-3 -->

## KI-Engine und Modell {#ai-backend-and-model}

<!-- claim:start-ai-engine-1 -->
Wenn Sie die KI aktiviert haben, wählen Sie, wo die Inferenz stattfindet:

| Backend | Was es bedeutet |
|---|---|
| **In der App** | Der Standard. Eine in EmailOps eingebettete llama.cpp-Laufzeit. Kein Daemon, keine Einrichtung, kein Netzwerk. |
| **Eigener Server** | Ein OpenAI-kompatibler Server, den Sie bereits betreiben, etwa Ollama oder LM Studio. |
| **OpenRouter** | Sendet Prompts an eine kostenpflichtige Cloud-API. Optional, pro Funktion, standardmäßig aus. |

<!-- claim:start-ai-engine-2 -->
Wählen Sie beim eingebauten Backend ein Chat-Modell aus dem Katalog. EmailOps wählt das größte
Modell vor, das Ihre Maschine bequem ausführen kann — die Empfehlung hängt also vom gefundenen
Arbeitsspeicher ab: auf einer 16-GB-Maschine ist das **Qwen 3.5 4B**, rund 3 GB Download und
unter 4 GB Arbeitsspeicher während der Antwort; eine größere Maschine bekommt ein größeres Modell aus
demselben Katalog angeboten. Alle empfohlenen Modelle unterstützen die Tool-Aufrufe, auf die
der Chat angewiesen ist.

<!-- claim:start-ai-engine-3 -->
Welcher Speicher zählt, hängt von der Maschine ab: **Unified Memory** auf einem Apple-Silicon-
Mac, der **VRAM Ihrer GPU** auf einem Windows- oder Linux-Rechner mit dedizierter Karte, und
der System-RAM, wenn keine GPU vorhanden ist. Der
[Modellkatalog](../ai-features/#the-model-catalog) nennt den Wert für jedes Modell.

<!-- claim:start-ai-engine-4 -->
Das Embedding-Modell hinter der semantischen Suche (**Nomic Embed Text v1.5**, ~80 MB) ist
unter macOS in der App enthalten — für die Suche gibt es also nichts herunterzuladen.

<!-- claim:start-model-download-1 -->
Die Schaltfläche unten im Schritt nennt, wie viel sie herunterlädt. Ein Klick darauf beendet
den Assistenten, und das Modell lädt im Hintergrund herunter, während sich Ihr Posteingang
füllt. Liegt das Modell schon auf der Festplatte, heißt die Schaltfläche **Loslegen**;
**Vorhandene Datei verwenden…** nutzt stattdessen eine Modelldatei, die Sie bereits haben.

<!-- claim:start-ai-engine-5 -->
**Eigener Server** fragt nach der Adresse des Servers — Ollama und LM Studio sind einen Klick
entfernt — und einem optionalen Schlüssel und listet dann die Modelle auf, die der Server
anbietet. Er wird als OpenAI-kompatibler Server unter **Einstellungen → KI: Backend & Modelle**
gespeichert, und bei einem Server auf einem anderen Rechner fragt EmailOps nach, bevor
irgendeine Mail an ihn geht. Kann dieser Computer die Engine der App ausführen, werden die
Embeddings für die Suche weiterhin in der App berechnet; Ihr Server beantwortet Chat,
Entwürfe und Klassifizierung.

### Während das Modell herunterlädt {#while-the-model-downloads}

<!-- claim:start-model-download-2 -->
Solange das Chat-Modell nicht auf der Festplatte liegt, erklärt der Chat, warum er noch nicht
antworten kann, und lässt sein Eingabefeld deaktiviert; die Leiste unten im Fenster zeigt den
Fortschritt des Downloads. Bricht der Download ab — die App wurde geschlossen oder die
Verbindung ist abgerissen —, bietet diese Leiste **Fortsetzen** an, nach einem Fehler
**Erneut versuchen**, und der Download macht dort weiter, wo er aufgehört hat.

<!-- claim:start-model-download-3 -->
In der Zwischenzeit wendet die Klassifizierung Ihre Regeln an. Der Rest Ihrer Mails wartet ohne
Fehler und wird klassifiziert, sobald der Download fertig ist.

## Nach dem Assistenten

### Die erste Synchronisierung dauert

<!-- claim:start-after-wizard-first-sync-1 -->
EmailOps lädt Ihre E-Mails in eine lokale Datenbank, und der erste Durchlauf muss alles von
Grund auf holen. Wie lange das dauert, hängt von der Größe des Postfachs ab — ein paar Minuten
bei einem kleinen Konto, deutlich länger bei einem mit jahrelanger Historie und großen
Anhängen. Es läuft im Hintergrund, und die ersten Nachrichten erscheinen innerhalb von Sekunden — die
E-Mails werden abschnittsweise geladen, während das Postfach durchgegangen wird, und nicht
erst danach — sodass Sie bereits Eingetroffenes lesen und durchsuchen können, während der
Rest nachzieht.

<!-- claim:start-after-wizard-first-sync-2 -->
Das sind einmalige Kosten. Jede spätere Synchronisierung ist **inkrementell**: Sie fragt beim
Anbieter nur ab, was sich seither geändert hat, ist daher in Sekunden fertig und läuft
unauffällig nach Zeitplan. Bei aktivierter KI arbeiten auch Klassifizierung und Embeddings
beim ersten Lauf den Rückstand ab und fassen danach nur noch neue E-Mails an. Embeddings
beginnen mit den neuesten E-Mails aus allen Ihren Konten, sodass neue E-Mails vor älteren für
die KI-Suche bereit sind.

<!-- claim:start-after-wizard-first-sync-3 -->
Sobald die erste Synchronisierung abgeschlossen ist:

1. Die **Klassifizierung** beginnt, neue E-Mails nach Priorität, Absicht und Thema zu
   kennzeichnen — siehe [KI-Funktionen](../ai-features/#classification). <!-- claim:start-after-wizard-first-sync-4 -->
2. **Embeddings** werden im Hintergrund erzeugt, damit die semantische Suche eine Grundlage
   hat. Fortschritt und Neuaufbau des Index finden Sie unter
   **Einstellungen → KI-Suche**. <!-- claim:start-after-wizard-first-sync-5 -->
3. Erwägen Sie ein **Hauptpasswort** unter **Einstellungen → Datenschutz & Sicherheit**, wenn
   die App beim Start gesperrt sein soll — siehe
   [Datenschutz und Sicherheit](../privacy-security/). <!-- claim:start-after-wizard-first-sync-6 -->

<!-- claim:start-after-wizard-first-sync-7 -->
Klassifizierung und Embeddings berücksichtigen beide **KI-Verarbeitung begrenzen**
(**Einstellungen → KI: Backend & Modelle**), sodass ein zehn Jahre altes Archiv nur auf
ausdrücklichen Wunsch verarbeitet wird.
