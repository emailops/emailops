---
title: 'Standardfunktionen'
description: 'Der E-Mail-Client selbst: Konten, vereinter Posteingang, Archiv, Zurückstellen, geplantes Senden, Signaturen, Kalender, Anhänge, Suche, Junk-Filterung, Benachrichtigungen und Tastenkombinationen.'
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
Alles auf dieser Seite funktioniert auch mit ausgeschalteter KI. Die KI-Ebene wird separat
unter [KI-Funktionen](../ai-features/) behandelt.

## Konten und Synchronisierung

<!-- claim:feat-accounts-sync-1 -->
Verbinden Sie beliebig viele Postfächer — Gmail, Outlook / Microsoft 365 (Graph API) und jeden
IMAP/SMTP-Server (iCloud, Yahoo, Fastmail, ProtonMail Bridge, selbst gehostet). Die E-Mails
werden in eine lokale SQLite-Datenbank synchronisiert, sodass Lesen und Suchen schnell bleiben
und offline funktionieren.

<!-- claim:feat-accounts-sync-2 -->
Der Name eines Kontos ist der Absendername, den Empfänger bei den von diesem Konto
gesendeten E-Mails sehen. Sie ändern ihn im Feld **Absendername** in den Kontoeinstellungen;
bleibt es leer, wird nur mit der Adresse gesendet. Gmail-Konten übernehmen anfangs den Namen
aus der Gmail-Einstellung „Senden als“, IMAP-Konten den Anzeigenamen, den Sie beim Verbinden
angegeben haben. Über Outlook gesendete E-Mails tragen den Namen, den Microsoft für das
Postfach hinterlegt hat.

<!-- claim:feat-accounts-smtp-security -->
Ein IMAP-Konto legt auch fest, wie es E-Mails sendet. **SMTP-Sicherheit**, im Formular zum
Hinzufügen des Kontos und in den Kontoeinstellungen, ist **Automatisch (nach Port)** (Port 465
nutzt SSL/TLS, jeder andere Port muss auf STARTTLS wechseln), **SSL/TLS**, **STARTTLS** oder
**Keine (unverschlüsselt)**. Jeder verschlüsselte Modus prüft das Zertifikat des Servers und
dass es für diesen Server ausgestellt wurde. Schalten Sie
**Der SMTP-Server verlangt Benutzername und Passwort** aus, wenn ein Relay E-Mails ohne
Anmeldung annimmt. EmailOps sendet nie eine Anmeldung über eine unverschlüsselte Verbindung:
Mit **Keine (unverschlüsselt)** wird die Anmeldung ausgeschaltet.

<!-- claim:feat-accounts-default-sender -->
**Einstellungen → Erscheinungsbild → Neue Nachrichten senden von** legt fest, mit welchem Konto eine
neue Nachricht beginnt, gleich welches Konto die Seitenleiste zeigt; mit **Konto der
ausgewählten Ansicht** beginnt sie mit dem Konto, das Sie gerade ansehen. Antworten und
Weiterleitungen behalten das Konto ihrer Nachricht, Entwürfe das Konto, unter dem sie
gespeichert wurden. Jede **Von**-Liste zeigt zuerst das Konto, von dem Sie am meisten senden,
gezählt auf Ihrem Computer.

## Vereinter Posteingang {#unified-inbox}

<!-- claim:feat-unified-inbox-1 -->
Die Ansicht **Alle Konten** führt jedes aktivierte Postfach in einer Liste zusammen, neben den
Ansichten je Konto. Eigene IMAP-Ordner werden ebenfalls synchronisiert, und Sie können sie
direkt in der App anlegen, umbenennen, löschen und Nachrichten per Drag-and-drop verschieben.

## Antworten

<!-- claim:reading-pane-reply -->
**Antworten** geht an den Absender oder an die Adresse, die die Nachricht in ihrem
*Reply-To*-Header nennt, wie es Mailinglisten oder die *No-Reply*-Adresse eines Shops tun.
**Allen antworten** nimmt alle anderen Beteiligten der Unterhaltung hinzu. Den Betreff einer
Antwort oder Weiterleitung kann man vor dem Senden ändern, und die Antwort bleibt in ihrer
Unterhaltung. Jedes Verfassen-Fenster hat **Cc** und **Bcc**: Blindkopien erreichen ihre
Empfänger, ohne dass die anderen sie sehen, und eine Nachricht kann auch nur an Cc oder Bcc
gehen. Jede aufgeklappte Nachricht einer Unterhaltung hat ihre eigene Schaltfläche
**Antworten** und ein ⋮-Menü mit **Antworten**, **Allen antworten**, **Weiterleiten** und
**Löschen**, sodass man auf jede Nachricht antworten kann, nicht nur auf die letzte. **Allen
antworten** an einer Nachricht behält deren An und Cc; **Allen antworten** in der Symbolleiste
schreibt an alle in der Unterhaltung. Eine Zeile über der Antwort nennt die Nachricht, auf die
sie antwortet.

<!-- claim:compose-drafts-keep-files -->
Was du schreibst, wird beim Tippen als Entwurf gespeichert, Anhänge eingeschlossen: Schließt du
das Verfassen-Fenster oder die App, bleibt es erhalten, auch bei einer Weiterleitung. Eine
Nachricht fasst bis zu 32 Dateien mit je höchstens 25 MB.

<!-- claim:compose-drafts-imap-folder -->
Bei einem IMAP-Konto erscheinen Entwürfe, die ein anderes Mailprogramm im Entwürfe-Ordner des
Kontos gespeichert hat, ebenfalls unter **Entwürfe**, mit Empfängern, Betreff, Text oder
Formatierung, Anhängen und der Unterhaltung, auf die sie antworten, und sie übernehmen die
Änderungen, die dort an ihnen vorgenommen werden. EmailOps liest diesen Ordner nur: Ein
Entwurf, den du hier bearbeitest, behält deine Änderungen auf diesem Computer, und einer, den
du hier löschst oder sendest, bleibt für deine anderen Mailprogramme im Ordner.

## Weiterleiten

<!-- claim:reading-pane-forward -->
**Weiterleiten** steht im Lesebereich neben **Antworten** und **Allen antworten**. Der Entwurf
öffnet sich ohne Empfänger und enthält die ganze Unterhaltung, älteste Nachricht zuerst: jede
Nachricht unter ihrer eigenen Kopfzeile *Weitergeleitete Nachricht* mit Absender, Datum und
Empfängern, ohne den Verlauf, den eine frühere Nachricht schon zeigt, dazu die ursprünglichen
Anhänge (bis zu 20 MB insgesamt). **Weiterleiten** im ⋮-Menü einer Nachricht enthält nur diese
Nachricht und ihre Anhänge. Sie wird als neue Nachricht gesendet und landet daher nicht
in bestehenden Unterhaltungen des Empfängers.

<!-- claim:feat-copy-markdown -->
**Als Markdown kopieren** im Menü **Weitere Aktionen** (⋮) jeder Konversation, in der Liste und in
der Leseansicht, legt die ganze Konversation als Markdown in die Zwischenablage, zum Einfügen in
eine andere App: Betreff und Anzahl der Nachrichten, dann ein Block pro Nachricht mit Absender,
Datum, dem Text, den sie zur Konversation beiträgt, und den Namen ihrer Anhänge. **Als Markdown ohne
Namen kopieren** ersetzt jeden Absender und Empfänger durch seine Initialen, in den Überschriften, im
Betreff und im Text.

## Konversationen organisieren {#organizing-conversations}

<!-- claim:feat-organize-1 -->
**Archivieren** nimmt eine Konversation aus dem Posteingang, ohne sie zu löschen, und **In den
Posteingang verschieben** holt sie zurück. Beides, zusammen mit **Als ungelesen markieren** und
**Mit Stern markieren**, findet sich in der Leseansicht und im Menü **Weitere Aktionen** (⋮) jeder
Konversation; der Stern sitzt außerdem auf jeder Zeile der Liste. Die Änderung wird auch bei
Ihrem E-Mail-Anbieter vorgenommen, sodass Gmail oder Outlook dasselbe zeigen.

<!-- claim:feat-organize-2 -->
**Mit Stern** in der Seitenleiste listet Ihre markierten Konversationen. **Archiv** listet die
archivierte Post von Gmail- und Outlook-Konten sowie in **Alle Konten**; ein IMAP-Konto archiviert
in seinen eigenen Archivordner, der bei seinen übrigen Ordnern erscheint. Archivierte Post ist nur
aus dem Posteingang heraus: Suche, intelligente Filter und die KI-Funktionen erreichen sie
weiterhin.

<!-- claim:feat-list-sent-rows -->
In jeder Liste nennt die Zeile einer Nachricht, die Sie gesendet haben, die Empfänger („An: Ana,
Luis +1“) statt Ihres eigenen Namens, und ihr Tooltip listet alle Empfänger auf. Der Name eines
Empfängers stammt aus der Nachricht selbst oder daraus, wie diese Person unterschreibt, wenn sie
Ihnen schreibt; sonst zeigt die Zeile die Adresse.

<!-- claim:feat-organize-3 -->
Setzen Sie das Häkchen am Anfang einer Zeile, um sie auszuwählen. Sobald eine oder mehrere ausgewählt
sind, wirkt eine Leiste über der Liste auf alle zugleich — archivieren, zurückstellen, löschen,
als gelesen oder ungelesen markieren, mit Stern markieren — und
**Auswahl aufheben** beendet sie. Konten mit eigenen Ordnern bieten außerdem **In Ordner
verschieben**.

<!-- claim:feat-organize-4 -->
Archivieren oder Löschen nimmt die Konversationen sofort aus der Liste und zeigt 6 Sekunden lang
einen Hinweis mit **Rückgängig**. Ihr E-Mail-Anbieter erfährt erst davon, wenn diese Sekunden
vorbei sind (oder früher, wenn Sie etwas anderes archivieren oder löschen oder eine andere
Ansicht öffnen) — Rückgängig legt sie also einfach zurück. **Löschen** im ⋮-Menü einer
Nachricht funktioniert genauso für diese eine Nachricht; wer die einzige Nachricht einer
Unterhaltung löscht, löscht die Unterhaltung.

<!-- claim:feat-organize-undo-window -->
**Einstellungen → Erscheinungsbild → Archivieren und Löschen rückgängig machen** legt diese
Wartezeit fest: aus, 6, 10, 20 oder 30 Sekunden, standardmäßig 6. Ist sie aus, erreichen
Archivieren und Löschen Ihren E-Mail-Anbieter sofort, ohne Rückgängig. Das Rückgängig nach dem
Zurückstellen bleibt genauso lange verfügbar. **Senden rückgängig machen** ist eine eigene
Einstellung.

<!-- claim:feat-organize-delete-forever -->
In **Papierkorb** und **Spam** löscht **Endgültig löschen** in der Auswahlleiste die ausgewählten
Nachrichten, und **Papierkorb leeren** oder **Spam leeren** über der Liste löscht alle. Sie sehen
zuerst, wie viele Nachrichten gehen, und bestätigen; ein Balken zeigt den Fortschritt,
**Abbrechen** hält nach dem laufenden Stapel an, und am Ende steht, wie viele gelöscht wurden und
warum einzelne nicht gelöscht werden konnten. Nur dieser Ordner wird angefasst. Das funktioniert
bei IMAP- und Outlook-Konten. Gmail löscht selbst, was seit 30 Tagen im Papierkorb oder Spam
liegt; früher aus EmailOps zu löschen, bräuchte vollen Zugriff auf das Gmail-Konto, den EmailOps
nicht anfordert.

<!-- claim:feat-organize-5 -->
Wenn die Konversation, die Sie gerade lesen, die Liste verlässt — archiviert, gelöscht,
zurückgestellt oder in den Spam verschoben —, öffnet sich die nächste. **Einstellungen →
Erscheinungsbild → Nach dem Archivieren oder Löschen** wählt zwischen der nächsten Konversation,
der vorherigen oder der Rückkehr zur Liste. Eine Konversation als ungelesen zu markieren führt
immer zurück zur Liste.

<!-- claim:feat-organize-6 -->
**Alle** und **Ungelesen** über der Liste bestimmen, was sie zeigt. **Ungelesen** behält nur
Unterhaltungen mit einer ungelesenen Nachricht — in Ansichten mit einzelnen Nachrichten, etwa
gesendeten E-Mails und Ordnern, nur die ungelesenen Nachrichten — in jeder Ansicht und auch mit
einem intelligenten Filter und während einer Suche. Eine Unterhaltung, die Sie
öffnen, bleibt in der Liste, bis diese neu geladen wird, und die Auswahl gilt, bis Sie EmailOps
beenden.

<!-- claim:feat-organize-virtual-categories -->
**Virtuelle Kategorien** fügen eigene Tabs neben der Kategorieleiste des Posteingangs hinzu, die
jeweils Konversationen anzeigen, in denen mindestens eine Nachricht einen Tag aus der Gruppe
trägt (`priority`, `intent`, `topic` oder `company`, mit Autovervollständigung für Unternehmen).
**Newsletter** ist standardmäßig enthalten, und **Passende Konversationen aus Allgemein
ausblenden** nimmt passende Konversationen aus **Allgemein** heraus, während **Alle** weiterhin
alles zeigt; IMAP-Konten erhalten einen Tab **Allgemein**, sobald eine virtuelle Kategorie aktiv
ist. Jede virtuelle Kategorie kann für **Alle Konten** oder **Ausgewählte Konten** gelten, und
**Auch in Alle Konten anzeigen** (standardmäßig aktiv) zeigt sie auch in der vereinten Ansicht
an — streng auf diese Konten gefiltert und mit einem Banner über der Liste, das sie nennt. Jeder
Kategorie- und virtuelle Kategorie-Tab zeigt die Anzahl ungelesener Konversationen an, begrenzt
auf `99+`.

<!-- claim:feat-organize-tag-chips -->
Eine einklappbare Tag-Filterleiste unter den Posteingangs-Tabs lässt Sie Tag-Chips anklicken, um
den aktiven Tab direkt einzugrenzen — mit ODER innerhalb eines Tag-Typs und UND über mehrere
Tag-Typen hinweg —, und **Als Tab speichern** macht aus den gewählten Chips eine dauerhafte
virtuelle Kategorie.

## Zurückstellen {#snooze}

<!-- claim:feat-snooze-1 -->
**Zurückstellen** blendet eine Konversation bis zu einem Zeitpunkt Ihrer Wahl aus dem Posteingang
aus: später heute, morgen, dieses Wochenende, nächste Woche oder ein selbst gewähltes Datum mit
Uhrzeit. Es steht in der Leseansicht, im ⋮-Menü der Zeile und in der Auswahlleiste zur Verfügung.

<!-- claim:feat-snooze-2 -->
Zurückgestellte Konversationen stehen unter **Zurückgestellt** in der Seitenleiste, die nächste
zuerst; **Nicht mehr zurückstellen** holt eine vorzeitig zurück. Ist der Zeitpunkt erreicht,
erscheint die Konversation wieder ganz oben im Posteingang, als ungelesen markiert. Eine neue
Nachricht in einer zurückgestellten Konversation holt sie sofort zurück.

<!-- claim:feat-snooze-3 -->
Das Zurückstellen wird nur auf diesem Computer gespeichert: andere E-Mail-Programme zeigen die
Konversation weiter im Posteingang. Konversationen kommen zurück, solange EmailOps läuft; eine,
deren Zeitpunkt bei geschlossener App verstrichen ist, kommt beim nächsten Öffnen zurück.

## Senden rückgängig machen und geplantes Senden {#undo-send-and-scheduled-send}

<!-- claim:feat-send-1 -->
Nach einem Klick auf **Senden** wartet die Nachricht ein paar Sekunden mit einem Hinweis
**Rückgängig**; Rückgängig holt sie zurück und öffnet sie wieder zum Bearbeiten. Die Wartezeit
stellen Sie unter **Einstellungen → Erscheinungsbild → Senden rückgängig machen** ein: aus, 5, 10,
20 oder 30 Sekunden, standardmäßig 10. EmailOps muss weiterlaufen, bis die Nachricht
verschickt ist.

<!-- claim:feat-send-2 -->
Der Pfeil neben **Senden** öffnet **Senden planen**: morgen früh, morgen Nachmittag, Montag früh
oder ein selbst gewähltes Datum mit Uhrzeit.

<!-- claim:feat-send-3 -->
Nachrichten, die noch verschickt werden sollen, stehen unter **Geplant** in der Seitenleiste, wo
Sie jede einzelne **Jetzt senden**, **Bearbeiten** oder **Löschen** können. Eine geplante Nachricht
geht nur raus, solange EmailOps läuft; eine, deren Zeitpunkt bei geschlossener App
verstrichen ist, wird beim nächsten Öffnen gesendet. Eine Nachricht, die nicht gesendet werden
konnte, bleibt dort als **Nicht gesendet** markiert, mit **Erneut versuchen**: EmailOps sendet
nie von sich aus erneut.
## Signaturen {#signatures}

<!-- claim:feat-signatures-1 -->
Jedes Konto hat seine eigene Signatur, festgelegt unter **Einstellungen → Signaturen**. Zwei
Schalter bestimmen, wo sie erscheint: **In neue Nachrichten einfügen** und **In Antworten und
Weiterleitungen einfügen**. In einer neuen Nachricht oder einer Antwort steht sie unter Ihrem
Text, in einer Weiterleitung über der weitergeleiteten Nachricht. Sie ist Teil des
Nachrichtentexts, Sie können sie also in jeder Nachricht vor dem Senden ändern oder löschen.

<!-- claim:feat-signatures-2 -->
**Bild hinzufügen** fügt ein Logo oder ein Bild Ihrer handschriftlichen Unterschrift ein. PNG,
JPEG, GIF und WebP werden angenommen; SVG und andere Dateien werden mit Begründung abgelehnt. Ein
breites Bild wird auf 600 px verkleinert, jedes Bild darf höchstens 200 KB groß sein und die ganze
Signatur 512 KB. Gmail-Konten bieten außerdem **Aus Gmail importieren**, das die Signatur, die
Gmail für diese Adresse hat, in den Editor übernimmt.

<!-- claim:feat-signatures-3 -->
In der Nur-Text-Fassung einer Nachricht steht vor einer abschließenden Signatur die übliche Zeile
`-- `, damit andere E-Mail-Programme sie erkennen. Hat das Konto eine Signatur für diese Art von
Nachricht, lassen KI-Entwürfe Ihren Namen und Ihre Kontaktdaten weg und überlassen das
Unterschreiben der Signatur.

<!-- claim:feat-signatures-4 -->
Unter der Signatur legt **„Gesendet mit EmailOps“ am Ende meiner gesendeten Nachrichten
hinzufügen** fest, ob Ihre gesendeten Nachrichten mit dieser Zeile enden. Die Option ist
standardmäßig aktiv und gilt für alle Konten; bereits gesendete Nachrichten behalten ihre
Fußzeile.

<!-- claim:feat-signatures-5 -->
Sie können zwischen den Ansichten **Visuell** und **HTML** wechseln, um Signatur-Code direkt
einzufügen oder zu bearbeiten, mit einer Live-**Vorschau** des bereinigten Ergebnisses und
Hinweisen vor dem Speichern auf nicht unterstützte Tags, Stile, unsichere URLs oder unaufgelöste
`cid:`-Bilder. Bilder behalten ihre eigenen Links, Abmessungen und das Tabellenlayout; externe
Bilder bleiben in der Vorschau blockiert, bis Sie auf **Externe Bilder in der Vorschau laden**
klicken.

## Intelligente Filter

<!-- claim:feat-smart-filters-1 -->
Grenzen Sie die Liste nach Domain, Absender oder einer Klassifizierungs-Kennzeichnung ein —
praktisch, um einen Kunden, ein Projekt oder eine Newsletter-Flut am Stück abzuarbeiten. Mit
aktivierter KI speisen dieselben Kennzeichnungen auch das [Tag-Board](../ai-features/#tag-board),
das sie als Raster aus Blöcken darstellt.

<!-- claim:feat-smart-filters-2 -->
Ein Klick auf einen Filter schreibt ihn als sichtbare, bearbeitbare Abfrage ins Suchfeld —
`tag:priority=urgent`, `from:`, `domain:`, `ext:` — ein zweiter Klick entfernt sie wieder. Mit
Rechtsklick und **Zur Suche hinzufügen** kombinieren Sie ihn mit der aktuellen Suche. Ein Filter
oder eine Suche wirkt in der Ansicht, in der Sie sich befinden: Gesendet, Spam, Papierkorb und
Ordner listen nur ihre eigenen E-Mails, und der Eingang erreicht alles außer Spam und Papierkorb. Die Suche bleibt beim Kontowechsel erhalten; findet sie nichts, zeigt die Liste an,
dass eine Suche aktiv ist, und bietet an, sie zu löschen. Jede Tag-Gruppe zeigt zuerst ihre zehn meistgenutzten Werte,
mit einer Schaltfläche darunter für den Rest.

## Kalender {#calendar}

<!-- claim:feat-calendar-1 -->
Monats-, Wochen- und Tagesansichten für Google Kalender und Outlook, für ein Konto oder für
**Alle Konten** zusammen, wobei jeder Termin die Farbe seines Kontos trägt. Sie erhalten vor
jedem Termin eine Erinnerung mit einem Ein-Klick-Button **Teilnehmen** für Meet-, Teams-, Webex-
und Zoom-Links. Die Kalendersynchronisierung ist für Gmail- und Outlook-Konten standardmäßig
aktiv und lässt sich je Konto abschalten — ebenso die Vorlaufzeit der Benachrichtigung — unter
**Einstellungen → Kalender**.

<!-- claim:feat-calendar-2 -->
Synchronisiert werden alle Kalender eines Kontos, nicht nur der primäre — ein Kalender, den
eine Kollegin mit Ihnen geteilt hat, erscheint hier also genauso wie in Google oder Outlook.
Jeder erhält die Farbe, die sein Anbieter vergibt, und die Legende über dem Raster blendet
einzelne Kalender aus oder ein; dieselben Schalter finden sich unter
**Einstellungen → Kalender**. Erinnerungen an Besprechungen kommen nur aus Ihren eigenen
Kalendern: Ein Kalender, den jemand mit Ihnen geteilt hat, zeigt seine Besprechungen, ohne Sie
daran zu erinnern. Zu einer Besprechung, zu der Sie eingeladen sind, erhalten Sie weiterhin
genau eine Erinnerung.

<!-- claim:feat-calendar-4 -->
IMAP-Konten erhalten einen Kalender, indem sie einen veröffentlichten Kalender-Link (ICS)
abonnieren, zum Beispiel den Freigabe-Link von Proton Calendar, unter **Kalender-Feeds
(IMAP-Konten)** in **Einstellungen → Kalender**. Ein Feed ist schreibgeschützt, wird alle paar
Minuten aktualisiert, und sein Link liegt in Ihrem Schlüsselbund, nicht in der Datenbank.

<!-- claim:feat-calendar-5 -->
Neben dem Posteingang öffnet sich der Kalender auch als rechts angedocktes Feld, die
**Agenda**; **Vollständigen Kalender öffnen** wechselt zur vollen Ansicht.

<!-- claim:feat-calendar-6 -->
**.ics importieren** in der Kalender-Symbolleiste öffnet eine Dateiauswahl für eine `.ics`-Datei und danach eine Vorschau, die jeden Termin als **Wird importiert**, **Bereits im Kalender** oder **Kann nicht importiert werden** auflistet, bei Letzterem mit dem Grund (zum Beispiel eine Wiederholungsregel, die Outlook nicht abbilden kann). Wählen Sie das Konto unter **Importieren in** (Gmail oder Outlook), und die Termine landen im Hauptkalender dieses Kontos. Eine Datei darf bis zu 10 MB und 500 Termine enthalten, und ein erneuter Import derselben Datei erzeugt keine Duplikate. IMAP-Konten werden nicht angeboten, weil ihre Kalender schreibgeschützte Feeds sind, und einen sekundären Kalender können Sie nicht wählen.

<!-- claim:feat-calendar-7 -->
Eine Einladung in einer E-Mail zeigt eine Karte mit **Ja**, **Nein** und **Vielleicht**. Ist die Einladung noch nicht in Ihrem Kalender, fügt **Ja** oder **Vielleicht** sie dem Kalender des Kontos hinzu, das die E-Mail erhalten hat, und sendet Ihre Antwort per E-Mail an den Organisator; die Karte zeigt „Deine Antwort wird an“ den Organisator „gesendet“, mit einem Hinweis, wenn der Organisator nicht der Absender der E-Mail ist. **Nein** entfernt eine von EmailOps hinzugefügte Kopie und sendet die Absage; für einen einzelnen Termin einer Serie sendet es nur die Absage. Verschiebt der Organisator ein von EmailOps hinzugefügtes Meeting, verschiebt eine Antwort auf die aktualisierte Einladung die Kopie auf die neue Zeit; eine Antwort auf eine ältere E-Mail verschiebt sie nicht zurück, und eine Terminserie wird nicht verschoben. Ist die Einladung vor weniger als zehn Minuten eingetroffen, bittet die Karte, es gleich noch einmal zu versuchen. Tickets und Webinare ohne Organisator zeigen stattdessen eine einzige Schaltfläche **Zum Kalender hinzufügen**.

<!-- claim:feat-calendar-8 -->
In den Details eines Termins öffnen die Umschlag-Symbole **An den Organisator schreiben** und **An alle Teilnehmer schreiben** eine neue Nachricht vom Konto des Termins, mit dem Termintitel als Betreff. Sind Sie eingeladen, ändert eine Zeile **Deine Antwort** (**Ja**, **Nein**, **Vielleicht**) Ihre Antwort; bei einem Serientermin wählen Sie **Nur dieser Termin** oder **Alle Termine**.

<!-- claim:feat-calendar-3 -->
Systembenachrichtigungen einer Erinnerung lassen den Meeting-Titel weg, außer Sie aktivieren
**Meeting-Titel in Benachrichtigungen anzeigen** unter **Einstellungen → Kalender**: Sie
können auf dem Sperrbildschirm und in der Mitteilungszentrale erscheinen, außerhalb der
App-Sperre. Die Erinnerung in EmailOps zeigt immer das vollständige Meeting.

## Anhänge-Ansicht {#attachments-view}

<!-- claim:feat-attachments-view-1 -->
Ein Ort für die Anhänge, die Ihnen wichtig sind — Rechnungen, Verträge, Belege — mit Vorschau
und Download, statt sich erneut durch Threads zu graben. Öffnen Sie sie über **Anhänge** in der
Seitenleiste.

<!-- claim:feat-attachments-view-9 -->
Ein PDF öffnet sich in einem eigenen Tab, wo **Vergrößern** und **Verkleinern** seine Größe ändern.
Ein Word-Dokument (.docx) öffnet sich ebenfalls in einem eigenen Tab, schreibgeschützt.

<!-- claim:feat-attachments-view-2 -->
Die Ansicht sammelt Anhänge über **Regeln** und ist daher anfangs leer. Klicken Sie auf **Regeln
verwalten** (oder **Regel erstellen** in der leeren Ansicht) und füllen Sie aus:

- **Regelname** — so erscheint die Regel in der Liste. <!-- claim:feat-attachments-view-3 -->
- **Absender-Muster** — komma-getrennt; exakter Treffer, sofern es kein `*` enthält
  (`*apple.com*` erfasst jeden Absender, der „apple.com“ enthält). Leer lassen für jeden Absender. <!-- claim:feat-attachments-view-4 -->
- **Betreffmuster** und **Dateinamen-Muster** — `*` ist ein Platzhalter; nur passende Dateinamen
  werden gesammelt. <!-- claim:feat-attachments-view-5 -->
- **Tags** — wählen Sie vorhandene Tags oder tippen Sie, um einen neuen anzulegen; sie erscheinen oben in der Ansicht als Filter-Schaltflächen. <!-- claim:feat-attachments-view-6 -->

<!-- claim:feat-attachments-view-7 -->
Alle ausgefüllten Muster müssen zutreffen. Regeln greifen bei neuer Post während der
Synchronisierung; setzen Sie **Nach dem Erstellen auf vorhandene E-Mails anwenden**, um auch aus
der bereits vorhandenen Post zu sammeln. Regeln erfassen den Posteingang, Gesendete Elemente, das
Archiv und Ihre eigenen Ordner, nie Spam oder Papierkorb. Markieren Sie Anhänge, um sie gemeinsam in Ihren
Downloads-Ordner herunterzuladen.

<!-- claim:feat-attachments-view-8 -->
EmailOps schlägt auch selbst Regeln vor. Wenn Ihnen derselbe Absender immer wieder Dokumente
schickt (PDFs, Office-Dateien oder E-Rechnungen) — mindestens zwei E-Mails in zwei
verschiedenen Monaten, im Posteingang oder in einem Ordner, in dem Sie sie ablegen —, erscheint unter **Regeln verwalten** ein Abschnitt **Vorgeschlagene Regeln**, und ein
Zähler neben **Anhänge** in der Seitenleiste zeigt ihre Anzahl. **Prüfen** öffnet das
Regelformular bereits ausgefüllt (Absender und Dateinamenmuster); die Regel wird erst angelegt,
wenn Sie sie speichern. **Verwerfen** blendet den Vorschlag dauerhaft aus, auch wenn der
Absender später von einer anderen Adresse schreibt; **Rückgängig** oder **Wiederherstellen** unter
**Verworfene Vorschläge** holt ihn zurück. E-Mails von Ihrer eigenen Adresse oder von
Kollegen Ihres eigenen Unternehmens werden nie vorgeschlagen.

<!-- claim:feat-attachments-view-10 -->
Ist in der Seitenleiste **Alle Konten** ausgewählt, zeigt die Ansicht die Anhänge aller aktivierten
Konten in einer Liste, und jede Zeile nennt ihr Konto. **Alle auswählen** markiert alle Anhänge des
aktuellen Filters, nicht nur die bereits geladenen Zeilen. Stammen die heruntergeladenen Dateien aus
mehreren Konten, beginnt jeder Dateiname mit der Adresse seines Kontos. Jede Regel gehört zu einem
Konto und sammelt dessen E-Mails. Ist **Alle Konten** ausgewählt, zeigt **Regeln verwalten** die
Regeln und Vorschläge aller aktivierten Konten, jeweils mit ihrem Konto, und eine neue Regel kommt
in das Konto, das Sie wählen: das Konto der E-Mail, wenn Sie sie über **Anhang-Regel erstellen** im
Menü einer E-Mail öffnen, sonst das erste aktivierte Konto. Tags gelten für alle Konten: Das
Tag-Feld einer Regel bietet die Tags aller Konten an. Das Absenderfeld schlägt beim Tippen die
Absender des Kontos der Regel vor, Ihre eigene Adresse eingeschlossen. **Nur die neueste Version jeder Datei eines
Verlaufs behalten** ist standardmäßig aktiviert und behält eine einzige Kopie eines Dokuments, das
hin- und hergeschickt wird: Eine Datei mit demselben Namen, die in derselben Unterhaltung erneut
gesendet wird, ersetzt die frühere Kopie. Um die Rechnungen zu sammeln, die
Sie verschicken, legen Sie die Regel im sendenden Konto an, mit Ihrer eigenen Adresse als Absender
und einem Dateinamenmuster wie `*Rechnung*`.

## EO Docs {#eo-docs}

<!-- claim:feat-eo-docs-1 -->
Mit **EO Docs** schreiben Sie Dokumente und Tabellen gemeinsam mit anderen EmailOps-Nutzern, ohne
Cloud dazwischen: Jede Änderung reist als gewöhnliche E-Mail zwischen Ihren Konten, und jede Kopie
führt Eingehendes ohne Konflikte zusammen. Die Funktion ist experimentell und standardmäßig an;
**Einstellungen → EO Docs** schaltet sie ab, und solange sie aus ist, wird nichts empfangen oder gesendet.

<!-- claim:feat-eo-docs-2 -->
Öffnen Sie **EO Docs** in der Seitenleiste und klicken Sie auf **Neu**, um ein Dokument oder eine
Tabelle anzulegen. Dokumente kennen Überschriften, Fett, Kursiv, Unterstreichen, Listen, Links,
Tabellen und Bilder. Tabellen wachsen um Zeilen und Spalten, übernehmen einen aus Excel eingefügten
Block, und eine Spalte wird breiter, wenn Sie den Rand ihres Kopfes ziehen. Rückgängig und
Wiederholen betreffen nur Ihre eigenen Änderungen.

<!-- claim:feat-eo-docs-3 -->
Eine Zelle, die mit `=` beginnt, ist eine Formel: `SUM`, `AVERAGE`, `MIN`, `MAX` und `COUNT`
(oder `SUMA`, `PROMEDIO` und `CONTAR`) über Bereiche wie `=SUM(B2:B10)`. Beim Einfügen oder Löschen
von Zeilen zeigen die Bereiche weiter auf dieselben Zellen. Die Filterschaltfläche im Spaltenkopf
blendet die Zeilen aus, deren Haken Sie entfernen; Filter ändern nur Ihre eigene Ansicht.

<!-- claim:feat-eo-docs-9 -->
Tabellen sind vorerst einfach gehalten: Text, Zahlen und diese Formeln, noch ohne Formatierung,
Diagramme oder weitere Funktionen. Ein Hinweis über jeder Tabelle sagt das, bis Sie ihn schließen.

<!-- claim:feat-eo-docs-8 -->
Ändern zwei Personen dieselbe Zelle, bevor sie die Änderung der anderen gesehen haben, behalten
alle Kopien denselben der beiden Werte. Die Zelle wird dann markiert, ein Hinweis nennt den
verlorenen Wert, und Sie entscheiden: ihn zurückholen oder den angezeigten behalten. **Verlauf**
listet diese Zellen ebenfalls auf, geklärt oder nicht.

<!-- claim:feat-eo-docs-4 -->
**Teilen** fragt nach den E-Mail-Adressen, schlägt zuerst Kollegen aus Ihrem Unternehmen vor, und
nach Ihrer Zustimmung: Von da an mailt EmailOps Ihre Änderungen von selbst, etwa zwei Minuten nachdem
Sie aufgehört haben zu tippen, oder sofort mit **Änderungen jetzt senden**. Andere EmailOps-Nutzer
erhalten eine Einladung zum **Annehmen**; alle anderen erhalten in der Einladung eine
schreibgeschützte Kopie. Änderungen kommen mit der nächsten Synchronisierung, werden zusammengeführt,
und ihre E-Mails werden als gelesen markiert und archiviert.

<!-- claim:feat-eo-docs-5 -->
Eine Änderung wird nur übernommen, wenn sie von jemandem kommt, mit dem das Dokument geteilt ist. Bei
Gmail- und Outlook-Konten wird sie außerdem abgelehnt, wenn der Absender die
Authentifizierungsprüfung Ihres Anbieters nicht besteht (DMARC, oder SPF ohne gültige
DKIM-Signatur). Die E-Mails sind nicht Ende-zu-Ende-verschlüsselt: Sie sind so privat wie Ihre übrige Post.

<!-- claim:feat-eo-docs-6 -->
Eigene Ordner (nie geteilt) halten die Dokumente in Ordnung; ziehen Sie ein Dokument auf einen
Ordner, oder nutzen Sie **Verschieben nach**. Die Suche findet Dokumente nach Titel und Inhalt, und
**Verlauf** zeigt frühere Versionen. **Als PDF exportieren** speichert das Dokument als PDF in Ihrem
Downloads-Ordner. **Löschen** fragt vorher nach; ein geteiltes Dokument zu löschen entfernt
nur Ihre Kopie, die anderen behalten ihre.

<!-- claim:feat-eo-docs-7 -->
**Importieren** macht aus einem Word-Dokument (`.docx`) oder einer Tabelle (`.xlsx`)
EO Docs, eine Tabelle pro Blatt und Formeln als ihre Werte; **In EO Docs öffnen** tut dasselbe mit
einem E-Mail-Anhang. Im E-Mail-Editor hängt **Aus EO Docs** ein Dokument an und teilt es damit mit
den Empfängern der E-Mail.

## Suche

<!-- claim:feat-search-1 -->
Volltextsuche über Betreff, Inhalt und Absender. Die Liste reicht bis zum letzten Treffer in den
heruntergeladenen E-Mails, und vom Detektor markierte E-Mails erscheinen mit ihrer Warnung.

<!-- claim:feat-search-2 -->
Suchen lassen sich mit Operatoren eingrenzen, allein oder neben freiem Text:

| Operator | Sucht nach |
|---|---|
| `from:ana` | Absenderadresse oder -name |
| `to:ana` | Empfänger |
| `cc:ana` | jemand in Kopie (Cc) |
| `subject:rechnung` | Betreff |
| `before:2026-09-01` / `after:2026-09-01` | Empfangsdatum |
| `id:<E-Mail-ID>` | eine bestimmte E-Mail |
| `tag:newsletter` / `tag:intent=request` | ein Tag der Klassifizierung, optional innerhalb einer Facette |
| `domain:example.com` | die Domain des Absenders |
| `ext:pdf` | ein Anhang dieses Dateityps |
| `has:attachment` / `-has:attachment` | E-Mails mit / ohne Anhang |

<!-- claim:feat-search-3 -->
Im freien Text sucht eine Wortfolge in Anführungszeichen ihre Wörter in dieser Reihenfolge,
`OR` zwischen zwei Wörtern findet eines von beiden, ein `-` (oder `NOT`) vor einem Wort lässt
die E-Mails weg, die es enthalten, und Klammern gruppieren: `(rechnung OR quittung) -entwurf`.
Nebeneinanderstehende Wörter müssen alle vorkommen und werden vor `OR` gruppiert: `rechnung OR
quittung märz` heißt Rechnung, oder Quittung und März. Operatoren werden großgeschrieben; ein
kleingeschriebenes „or“ ist ein normales Wort.

<!-- claim:feat-search-4 -->
Bei Suchen mit mehreren Wörtern oder einer Wortfolge in Anführungszeichen werden Ergebnisse
zuerst nach Trefferqualität sortiert — genaue Wortfolge in Betreff oder Absender, genaue
Wortfolge im Text, alle Wörter in Betreff oder Absender, eng beieinanderstehende Wörter und
schließlich verstreute Treffer — innerhalb jeder Stufe mit den neuesten Unterhaltungen zuerst.
Filter, Einzelwortsuchen und `OR`-Abfragen bleiben nach Datum sortiert.

<!-- claim:feat-search-5 -->
`⌘K` (`Strg+K` unter Windows und Linux) öffnet auch Orte. Während du tippst, erscheinen die
Orte, die deine Wörter nennen, über der Zeile **E-Mails nach „…“ durchsuchen**: Ansichten der
Seitenleiste, Kategorie- und virtuelle Kategorie-Tabs des Posteingangs, Konten, die Ordner des
aktiven Kontos, intelligente Filter, Linsen und die Tabs der Einstellungen. Enter öffnet die markierte
Zeile, die Pfeiltasten bewegen sie; alles andere und jede Suchsyntax durchsucht die E-Mails.
Jedes Wort muss ein Wort des Ortsnamens beginnen, in deiner Sprache oder auf Englisch — ein
Wort, das nur eine Art von Ort nennt („Einstellungen“, „Konto“), durchsucht also weiter die
E-Mails. Konten zeigen ihre Farbe, und jeder Treffer trägt links die Farbe seines Kontos.

## Junk und Massen-E-Mails {#junk-and-bulk-mail}

<!-- claim:feat-junk-bulk-1 -->
EmailOps bewertet jede eingehende Nachricht lokal auf Spam und unerwünschte Massen-E-Mails.
Dabei ist kein Modell und kein Netzwerkaufruf beteiligt, und Ihre Korrekturen („Junk“ / „kein
Junk“) trainieren den Filter mit der Zeit. Sie entscheiden, was mit markierter Post geschieht:

- **In der Liste abschwächen** — sie bleibt vorhanden, ist für das Auge nur leicht zu
  überspringen. <!-- claim:feat-junk-bulk-2 -->
- **Aus dem Posteingang nehmen** — aus der Liste entfernt, aber weiterhin über die Suche
  und die Ordner Ihres Anbieters erreichbar. <!-- claim:feat-junk-bulk-3 -->

<!-- claim:feat-junk-bulk-4 -->
Keine der beiden Optionen verschiebt oder löscht etwas auf dem Server; das tut nur ein
ausdrückliches **Als Spam bestätigen**, **Absender blockieren** oder **Kein Spam** bei einer
Nachricht in **Spam** — Letzteres verschiebt die Unterhaltung zurück in den Posteingang. Eine optionale Warnung vor Identitätsmissbrauch/Phishing
ist verfügbar und standardmäßig aus.

## Abbestellen und Absender blockieren {#unsubscribe-and-block-sender}

<!-- claim:feat-unsubscribe-1 -->
Ein Newsletter oder eine Nachricht einer Mailingliste, die angibt, wie man sich abmeldet, zeigt
**Abbestellen** neben dem Absender. Bevor etwas verschickt wird, erklärt eine Bestätigung genau,
was passiert: eine Anfrage direkt an den Server des Absenders (nicht über Ihren E-Mail-Anbieter),
eine Abmelde-E-Mail von Ihrem Konto oder die Seite des Absenders in Ihrem Browser.

<!-- claim:feat-block-sender-1 -->
**Absender blockieren** im ⋮-Menü einer Konversation schickt neue Post dieses Absenders in diesem
Konto in den Spam und meldet sie Ihrem E-Mail-Anbieter als Spam. **Vorhandene Nachrichten
ebenfalls in den Spam verschieben** räumt auf, was schon da ist, und die Konversation zeigt an,
dass der Absender blockiert ist, mit **Blockierung aufheben** gleich zur Hand.

<!-- claim:feat-block-sender-2 -->
**Einstellungen → Spam → Blockierte Absender** listet alle, die Sie blockiert haben, mit
**Blockierung aufheben**, das ihre Nachrichten auch aus dem Spam zurück in den Posteingang holen
kann. **Aus den intelligenten Filtern ausblenden** im ⋮-Menü ist etwas anderes: Es entfernt den
Absender nur aus den intelligenten Filtern der Seitenleiste.

## Benachrichtigungen für neue E-Mails {#new-mail-notifications}

<!-- claim:feat-notifications-1 -->
EmailOps zeigt eine Desktop-Benachrichtigung, wenn neue Post in Ihrem Posteingang ankommt und
wenn eine zurückgestellte Konversation zurückkehrt — nie bei der ersten Synchronisierung eines
Kontos, für ältere Post, bereits gelesene Post, Spam oder blockierte Absender. Mehr als drei neue
Nachrichten auf einmal werden zu einer einzigen Zusammenfassung. Ein Klick auf eine
Benachrichtigung holt EmailOps in den Vordergrund; die Nachricht öffnet er nicht.

<!-- claim:feat-notifications-2 -->
**Einstellungen → Benachrichtigungen** enthält den Hauptschalter, einen Schalter pro Konto, den
**Inhalt der Benachrichtigung** (Absender und Betreff oder **Inhalt ausblenden**, das nur das Konto
zeigt) und **Nur wenn EmailOps nicht im Vordergrund ist**; alles ist standardmäßig an, mit
sichtbarem Absender und Betreff. Der Nachrichtentext wird nie gezeigt, und solange die App mit dem
Hauptpasswort gesperrt ist, auch Absender und Betreff nicht.

## Hintergrund, Anmeldung und E-Mail-Links {#background-sign-in-and-email-links}

<!-- claim:feat-system-1 -->
Unter macOS und Windows läuft EmailOps nach dem Schließen des Fensters weiter, sodass neue E-Mails,
Benachrichtigungen und geplante Nachrichten weiter funktionieren; beim ersten Mal weist eine
Benachrichtigung darauf hin. Ein Klick auf das Dock-Symbol, unter Windows auf das Symbol im
Infobereich, holt das Fenster zurück. Zum Beenden nutzen Sie **Beenden** im App-Menü (macOS) oder
**EmailOps beenden** im Menü des Symbols im Infobereich. **Einstellungen → System → Beim Schließen
des Fensters weiterlaufen** schaltet das aus. Unter Linux beendet das Schließen des Fensters
EmailOps.

<!-- claim:feat-system-2 -->
Mit Hauptpasswort fragt EmailOps nach dem Schließen des Fensters erneut danach. Solange es gesperrt
ist, warten Besprechungserinnerungen.

<!-- claim:feat-system-3 -->
**EmailOps bei der Anmeldung am Computer öffnen** ist aus, bis Sie es einschalten. EmailOps startet
dann unter macOS und Windows im Hintergrund und unter Linux mit seinem Fenster.

<!-- claim:feat-system-4 -->
**EmailOps für E-Mail-Links verwenden** sorgt dafür, dass `mailto:`-Links auf Websites und in anderen
Apps eine neue Nachricht in EmailOps öffnen, mit den Empfängern, dem Betreff und dem Text des Links.
Nichts wird gesendet, bevor Sie auf **Senden** klicken. Unter Windows öffnet die Schaltfläche die
Windows-Einstellungen, wo Sie EmailOps für `mailto` auswählen. Unter Linux ist das `.deb`-Paket nötig.

## Datenschutz- und Sicherheitseinstellungen {#privacy-and-security-controls}

<!-- claim:feat-privacy-security-1 -->
Ein Hauptpasswort sperrt die App beim Start, entfernte Bilder und Tracking-Pixel werden
blockiert, bis Sie sie erlauben, und Zugangsdaten liegen im Schlüsselbund des Systems. Alles
davon steht unter [Datenschutz und Sicherheit](../privacy-security/).

## Oberfläche {#interface}

<!-- claim:feat-interface-1 -->
Posteingang in geteilter Ansicht oder in voller Breite, und eine Oberfläche auf Deutsch,
Englisch, Spanisch, Französisch und vereinfachtem Chinesisch. Die Ausgabesprache der KI wird
separat eingestellt — Sie können die Oberfläche in einer Sprache lesen und Antworten in einer
anderen entwerfen lassen. Die Hilfe gibt es auf Deutsch, Englisch, Spanisch und Französisch.

<!-- claim:feat-interface-2 -->
EmailOps hat ein helles und ein dunkles Farbschema. **Einstellungen → Erscheinungsbild →
Farbschema** bietet **Hell**, **Dunkel** und **System**, das dem Erscheinungsbild des
Betriebssystems folgt; die Wahl bleibt über Neustarts erhalten. Im dunklen Farbschema werden auch
E-Mails dunkel angezeigt, wann immer es möglich ist: eine E-Mail mit eigenem dunklem Design nutzt
es, eine einfache E-Mail oder ein helles Design wird angepasst, und ein bereits dunkles Design
bleibt, wie es ist.

<!-- claim:feat-interface-3 -->
**Einstellungen → Über** zeigt die laufende Version, mit Links zur Website, zum Quellcode auf
GitHub und zu **Projekt unterstützen ♥**, das die GitHub-Sponsors-Seite des Projekts öffnet.

<!-- claim:feat-interface-4 -->
Die Werkzeugleiste beim Verfassen hat je eine Auswahl für **Schriftart**, **Schriftgröße** und
**Textfarbe**. Alle drei folgen dem Cursor und zeigen Schriftart, Größe und Farbe des Textes, in dem
Sie gerade schreiben. Aus einer anderen App eingefügter Text behält seine Farben nur dort, wo sie
lesbar sind: Eine Farbe, die sich zu schwach von ihrem Hintergrund abhebt, etwa der weiße Text einer
App im Dunkelmodus, wird entfernt, damit die Nachricht nicht mit unsichtbarem Text ankommt. Die
Schaltfläche **Formatierung entfernen** daneben macht den markierten Text wieder zu normalem Text:
Sie entfernt Fett, Kursiv, Schriftarten, Größen und Farben und macht aus einer Überschrift einen
normalen Absatz, behält aber Links, Listen und Tabellen.

<!-- claim:feat-interface-5 -->
**Einstellungen → Erscheinungsbild → Dichte der Seitenleiste** bietet **Kompakt**, die
Voreinstellung, das die Zeilen der Seitenleistenliste niedriger macht, damit mehr davon ohne Scrollen
hineinpassen, und **Komfortabel**, mit mehr Abstand zwischen den Zeilen. Text, Symbole sowie der obere
und untere Bereich der Seitenleiste sind in beiden gleich, und die Wahl bleibt über Neustarts
erhalten.

<!-- claim:feat-interface-6 -->
Die Ordnerleiste und, in der geteilten Ansicht, die E-Mail-Liste lassen sich breiter oder schmaler
machen: Ziehen Sie die Linie an ihrem rechten Rand, oder springen Sie mit Tab dorthin und verwenden
Sie die Pfeiltasten (Umschalt für größere Schritte), Pos1 und Ende. Ein Doppelklick auf die Linie
stellt die Standardbreite wieder her. Eine Spalte wächst nur so weit, dass der Lesebereich
mindestens 320 px breit bleibt, und die Breiten bleiben über Neustarts erhalten. Öffnet sich das
Panel rechts (Chat oder Kalender) oder wird das Fenster schmaler, gibt eine verbreiterte Spalte
diese Breite zurück, zuerst die Liste, bis zu ihrer Standardbreite, und erhält sie wieder, sobald
Platz frei wird.

<!-- claim:feat-interface-7 -->
In der Ansicht mit voller Breite hat die E-Mail-Liste Spaltenköpfe. Klicken Sie auf **Absender**,
**Betreff**, **Datum** oder **Größe**, um die ganze Liste nach dieser Spalte zu sortieren, mit allen
ihren Seiten, und klicken Sie erneut, um die Reihenfolge umzukehren. Die Liste beginnt mit den
neuesten E-Mails und kehrt in der geteilten Ansicht zu dieser Reihenfolge zurück; eine Suche, ein
intelligenter Filter und **Zurückgestellt** behalten ihre eigene Reihenfolge, und in **Gesendet**
zeigt die erste Spalte die Empfänger und sortiert nicht. Die Schaltfläche **Spalten** am Ende der
Kopfzeile blendet **Größe** und **Mit Anhang** ein oder aus, und die Auswahl bleibt über Neustarts
erhalten. Die Größe ist die der ganzen Nachricht, Anhänge eingeschlossen, so wie Gmail oder der
IMAP-Server sie beim Synchronisieren der Nachricht angibt. Outlook gibt keine an, und E-Mails, die
vor dieser Spalte synchronisiert wurden, haben auch keine: Beide zeigen einen Strich.

<!-- claim:feat-interface-8 -->
**Einstellungen → Erscheinungsbild → Konversationsansicht** legt fest, wie eine geöffnete
Konversation angezeigt wird. **Neueste Nachricht öffnen, die anderen einzeln aufklappen**, die
Voreinstellung, öffnet die neueste Nachricht und zeigt die früheren geschlossen, zum Öffnen per Klick.
**Ihre letzte Nachricht zuerst, alle Nachrichten geöffnet** zeigt oben die letzte Nachricht, die Sie
von diesem Konto gesendet haben, und darunter den Rest der Konversation, die älteste zuerst, mit allen
Nachrichten geöffnet und jeder nur einmal; eine Konversation, in der Sie nichts geschrieben haben,
weist darauf hin und zeigt alle Nachrichten, die älteste zuerst. Eine andere Konversation beginnt
beim Öffnen oben, außer sie wurde über einen Link bei einer bestimmten Nachricht geöffnet, die wie in
der Standardansicht angezeigt wird. Die Ansicht ändert nur, was zu sehen ist: **Antworten**, **Allen antworten** und
**Weiterleiten** beantworten, zitieren und hängen in beiden dieselben Nachrichten an, und die Wahl
bleibt über Neustarts erhalten.

<!-- claim:feat-interface-9 -->
In Konversationen mit mehreren Nachrichten wird der am Ende einer Antwort zitierte bisherige Verlauf
standardmäßig hinter einer `···`-Schaltfläche eingeklappt. Ein Klick auf `···` zeigt oder verbirgt
ihn, und die Suche in der Konversation öffnet ein eingeklapptes Zitat automatisch, wenn der aktive
Treffer darin liegt. Weitergeleitete Nachrichten, Inline-Antworten und einzelne E-Mails bleiben
aufgeklappt.

## Tastenkombinationen {#keyboard-shortcuts}

<!-- claim:feat-shortcuts-1 -->
Drücken Sie `?` irgendwo außerhalb eines Textfelds, um alle Tastenkombinationen zu sehen. Sie folgen
denen von Gmail:

| Tasten | Aktion |
|---|---|
| `j` / `k` | nächste / vorherige Konversation |
| `Enter` oder `o`, `u` | Konversation öffnen, zurück zur Liste |
| `x` | Konversation auswählen oder abwählen |
| `e`, `#`, `s`, `b` | archivieren, löschen, mit Stern markieren, zurückstellen |
| `Shift+U` / `Shift+I` | als ungelesen / gelesen markieren |
| `c`, `r`, `a`, `f` | neue Nachricht, antworten, allen antworten, weiterleiten |
| `g`, dann `i`, `s`, `b`, `a`, `l` | zu Posteingang, Mit Stern, Zurückgestellt, Archiv, Geplant |
| `/` | suchen |

<!-- claim:feat-shortcuts-2 -->
Die Tastenkombinationen pausieren, während Sie tippen und solange ein Dialog oder Menü offen ist.
Die Schaltflächen, für die sie stehen, nennen ihre Taste im Tooltip, etwa „Archivieren (E)".
**Einstellungen → Erscheinungsbild → Tastenkombinationen** schaltet sie ab, und **Liste anzeigen**
öffnet dieselbe Übersicht wie `?`.
