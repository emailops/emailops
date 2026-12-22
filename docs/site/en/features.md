---
title: 'Standard Features'
description: 'The email client itself: accounts, unified inbox, archive, snooze, scheduled send, signatures, calendar, attachments, search, junk filtering, notifications and keyboard shortcuts.'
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
Everything on this page works with AI switched off. The AI layer is covered separately in
[AI features](../ai-features/).

## Accounts and sync

<!-- claim:feat-accounts-sync-1 -->
Connect as many mailboxes as you like — Gmail, Outlook / Microsoft 365 (Graph API), and any
IMAP/SMTP server (iCloud, Yahoo, Fastmail, ProtonMail Bridge, self-hosted). Mail is synced
into a local SQLite database, so reading and searching stay fast and work offline.

<!-- claim:feat-accounts-sync-2 -->
The name on each account is the sender name recipients see on the mail you send from it.
Set it in the **Sender name** field of the account's settings, or leave it empty to send with
the address only. Gmail accounts start with the name from Gmail's send-as setting, and IMAP
accounts with the display name you gave when connecting them. Mail sent through Outlook
carries the name Microsoft has for the mailbox.

<!-- claim:feat-accounts-smtp-security -->
An IMAP account also chooses how it sends mail. **SMTP security**, in the form that adds the
account and in the account's settings, is **Automatic (by port)** (port 465 uses SSL/TLS and
any other port must upgrade with STARTTLS), **SSL/TLS**, **STARTTLS** or
**None (unencrypted)**. Every encrypted mode checks the server's certificate and that it was
issued for that server. Turn off **The SMTP server requires a username and password** for a
relay that accepts mail without a login. EmailOps never sends a login over an unencrypted
connection: choosing **None (unencrypted)** turns the login off.

<!-- claim:feat-accounts-default-sender -->
**Settings → Appearance → Send new messages from** picks the account a new message starts
from, whichever account the sidebar shows; left at **Account of the selected view**, a new
message starts from the account you are looking at. Replies and forwards keep the account of
their message, and drafts the account they were saved in. Every **From** list puts the account
you send the most mail from first, counted on your computer.

## Unified inbox {#unified-inbox}

<!-- claim:feat-unified-inbox-1 -->
An **All accounts** view merges every enabled mailbox into one list, alongside the
per-account views. Custom IMAP folders are synced too, and you can create, rename, delete
and drag messages between folders from inside the app.

## Replying

<!-- claim:reading-pane-reply -->
**Reply** answers the sender, or the address the message names in its *Reply-To* header, as a
mailing list or a shop's no-reply address does. **Reply all** adds everyone else in the
conversation. The subject of a reply or a forward can be edited before it goes, and a reply
stays in its conversation. Every composer has **Cc** and **Bcc**: blind copies reach their
recipients without the others seeing them, and a message can go to Cc or Bcc alone.
Every open message of a conversation has its own **Reply** button and a ⋮ menu with **Reply**,
**Reply all**, **Forward** and **Delete**, so any message can be answered, not only the latest.
**Reply all** on a message keeps that message's To and Cc; **Reply all** in the toolbar writes
to everyone in the conversation. A line above the reply names the message it answers.

<!-- claim:compose-drafts-keep-files -->
What you write is saved as a draft as you type, attached files included, so closing a composer
or the app keeps it; a forward is kept too. A message holds up to 32 files of at most 25 MB
each.

<!-- claim:compose-drafts-imap-folder -->
On an IMAP account, drafts another mail client saved in the account's Drafts folder appear in
**Drafts** too, with their recipients, subject, text or formatting, attached files and the
conversation they answer, and they follow the changes made to them there. EmailOps only reads
that folder: a draft you edit here keeps your changes on this computer, and one you delete or
send here stays in the folder for your other mail clients.

## Forwarding

<!-- claim:reading-pane-forward -->
**Forward** sits next to **Reply** and **Reply all** in the reading pane. The draft opens with
no recipients and carries the whole conversation, oldest message first: each message under
its own *Forwarded message* header with its sender, date and recipients, without the history
an earlier message already shows, together with the original attachments (up to 20 MB in
total). **Forward** in a message's ⋮ menu carries that message and its attachments only.
It goes out as a new message, so it does not join the recipient's existing conversations.

<!-- claim:feat-copy-markdown -->
**Copy to Markdown**, in a conversation's **More actions** (⋮) menu in the list and in the reading
pane, puts the whole conversation on the clipboard as Markdown to paste into another app: the
subject and the number of messages, then one block per message with its sender, date, the text it
adds to the conversation and the names of its attachments. **Copy to Markdown without names**
replaces every sender and recipient with their initials, in the headings, the subject and the text.

## Organizing conversations {#organizing-conversations}

<!-- claim:feat-organize-1 -->
**Archive** takes a conversation out of the inbox without deleting it, and **Move to Inbox**
brings it back. Both, along with **Mark as unread** and **Star**, are in the reading pane and in
each conversation's **More actions** (⋮) menu; the star also sits on every row of the list. The
change is made at your mail provider too, so Gmail or Outlook show the same thing.

<!-- claim:feat-organize-2 -->
**Starred** in the sidebar lists your starred conversations. **Archive** lists archived mail
for Gmail and Outlook accounts and in **All accounts**; an IMAP account archives into its own
Archive folder, which appears with its other folders. Archived mail is only out of the inbox:
search, the smart filters and the AI features still reach it.

<!-- claim:feat-list-sent-rows -->
In every list, a row for a message you sent names who it went to (“To: Ana, Luis +1”) instead
of your own name, and its tooltip lists every recipient. A recipient's name comes from the
message itself or from how that person signs when they write to you; failing that, the row
shows the address.

<!-- claim:feat-organize-3 -->
Tick the box at the start of a row to select it. With one or more selected, a toolbar above the
list acts on all of them at once — archive, snooze, delete, mark as read or unread, star — and
**Clear selection** ends it. Accounts with folders of their own also get **Move to folder**.

<!-- claim:feat-organize-4 -->
Archiving or deleting removes the conversations from the list at once and shows a notice with
**Undo** for 6 seconds. Your mail provider is only told when those seconds are up (or sooner, if
you archive or delete something else or open another view), so Undo simply puts them back.
**Delete** in a message's ⋮ menu works the same way for that message alone; deleting a
conversation's only message deletes the conversation.

<!-- claim:feat-organize-undo-window -->
**Settings → Appearance → Undo archive and delete** sets that wait: off, 6, 10, 20 or 30 seconds,
6 by default. With it off, archiving and deleting reach your mail provider at once, without Undo.
The Undo offered after a snooze lasts as long. **Undo send** is a separate setting.

<!-- claim:feat-organize-delete-forever -->
In **Trash** and **Spam**, **Delete forever** in the selection toolbar erases the selected
messages, and **Empty Trash** or **Empty Spam** above the list erases them all. You see how many
messages will go and confirm first; a bar shows the progress, **Cancel** stops after the current
batch, and the end says how many were erased and why any could not be. Only that folder is
touched. This works on IMAP and Outlook accounts. Gmail erases what has been in Trash or Spam
for 30 days on its own; erasing sooner from EmailOps would need full access to the Gmail
account, which EmailOps does not ask for.

<!-- claim:feat-organize-5 -->
When the conversation you are reading leaves the list — archived, deleted, snoozed, or moved to
Spam — the next one opens. **Settings → Appearance → After archiving or deleting** chooses
between the next conversation, the previous one, or going back to the list. Marking a
conversation as unread always goes back to the list.

<!-- claim:feat-organize-6 -->
**All** and **Unread** at the top of the list choose what it shows. **Unread** keeps only the
conversations with an unread message — in views that list single messages, such as sent mail
and folders, only the unread messages — in every view, with a smart filter on and while you
search. A conversation you open stays in the list until the list reloads, and the
choice lasts until you quit EmailOps.

<!-- claim:feat-organize-virtual-categories -->
**Virtual categories** add custom tabs alongside the inbox category strip, each matching
conversations where any message carries at least one tag in its group (`priority`, `intent`,
`topic` or `company`, with company autocomplete). **Newsletters** is included by default, and
**Hide matching threads from Primary** splits matching conversations out of **Primary** while
**All** still shows everything; IMAP accounts gain a **Primary** tab whenever a virtual
category is enabled. Each virtual category can apply to **All accounts** or **Selected
accounts**, and **Also show in All accounts** (on by default) keeps it visible in the unified
view filtered strictly to those accounts with a banner above the list naming them. Every
category and virtual category tab displays its unread conversation count, capped at `99+`.

<!-- claim:feat-organize-tag-chips -->
A collapsible tag-filter bar below the inbox tabs lets you check tag chips to narrow the active
tab on the fly — matching any checked tag within the same tag type and requiring every active
tag type together — and **Save as tab** turns the checked chips into a permanent virtual
category.

## Snooze {#snooze}

<!-- claim:feat-snooze-1 -->
**Snooze** hides a conversation from the inbox until a time you choose: later today, tomorrow,
this weekend, next week, or a date and time you pick. It is offered in the reading pane, the
row's ⋮ menu and the selection toolbar.

<!-- claim:feat-snooze-2 -->
Snoozed conversations are listed under **Snoozed** in the sidebar, soonest first, where
**Unsnooze** brings one back early. When the time comes, the conversation returns to the top of
the inbox marked unread. A new message in a snoozed conversation brings it back straight away.

<!-- claim:feat-snooze-3 -->
Snoozing is kept on this computer only: other mail apps keep showing the conversation in the
inbox. Conversations wake while EmailOps is running; one whose time passed while the app was
closed comes back the next time you open it.

## Undo send and scheduled send {#undo-send-and-scheduled-send}

<!-- claim:feat-send-1 -->
After you press **Send**, the message waits for a few seconds with an **Undo** notice; Undo
takes it back and reopens it for editing. The wait is set in **Settings → Appearance → Undo
send**: off, 5, 10, 20 or 30 seconds, 10 by default. EmailOps has to keep running until the message
has gone.

<!-- claim:feat-send-2 -->
The arrow next to **Send** opens **Schedule send**: tomorrow morning, tomorrow afternoon, Monday
morning, or a date and time you pick.

<!-- claim:feat-send-3 -->
Messages waiting to go out are listed under **Scheduled** in the sidebar, where you can **Send
now**, **Edit** or **Delete** each one. A scheduled message only goes out while EmailOps is running;
one whose time passed while the app was closed is sent the next time you open it. A message
that could not be sent stays there marked **Not sent**, with **Retry**: EmailOps never resends
on its own.
## Signatures {#signatures}

<!-- claim:feat-signatures-1 -->
Each account has its own signature, set in **Settings → Signatures**. Two switches decide where
it goes: **Insert in new messages** and **Insert in replies and forwards**. In a new message or a
reply it sits below your text; in a forward, above the forwarded message. It is part of the
message body, so you can change or delete it in any message before sending.

<!-- claim:feat-signatures-2 -->
**Add image** puts a logo or a picture of your handwritten signature into it. PNG, JPEG, GIF and
WebP are accepted; SVG and other files are refused with the reason. A wide image is scaled down
to 600 px, each image may be 200 KB at most and the whole signature 512 KB. Gmail accounts also
offer **Import from Gmail**, which copies the signature Gmail has for that address into the
editor.

<!-- claim:feat-signatures-3 -->
In the plain-text version of a message, a signature that ends it is preceded by the standard
`-- ` line, so other mail apps can recognise it. When the account has a signature for that kind
of message, AI drafts leave your name and contact details out and let the signature sign.

<!-- claim:feat-signatures-4 -->
Below the signature, **Add "Sent with EmailOps" at the end of the messages I send** decides
whether the messages you send end with that line. It is on by default and applies to every
account; messages already sent keep their footer.

<!-- claim:feat-signatures-5 -->
You can switch between **Visual** and **HTML** views to paste or edit signature markup directly,
with a live **Preview** of the cleaned signature and upfront warnings for unsupported tags,
styles, unsafe URLs, or unresolved `cid:` images. Images keep their own links, dimensions, and
side-by-side table layout; remote images stay blocked in the preview until you click **Load remote
images in preview**.

## Smart filters

<!-- claim:feat-smart-filters-1 -->
Narrow the list by domain, sender, or any classification tag — useful for triaging one
client, one project or one newsletter flood at a time. With AI on, the same tags also
feed the [Tag Board](../ai-features/#tag-board), which lays them out as a grid of blocks.

<!-- claim:feat-smart-filters-2 -->
Clicking a filter writes it into the search box as a query you can see and edit —
`tag:priority=urgent`, `from:`, `domain:`, `ext:` — and clicking it again clears it.
Right-click a filter and choose **Add to search** to combine it with what is already there.
A filter or search works inside the view you are in: Sent, Spam, Trash and folders list only their
own mail, and the inbox reaches everything except Spam and Trash. The search stays set when you switch accounts; when it finds nothing, the list says a
search is active and offers to clear it. Each tag group lists its ten most-used values first,
with a button under the group for the rest.

## Calendar {#calendar}

<!-- claim:feat-calendar-1 -->
Month, week and day views for Google Calendar and Outlook, for one account or for **All
accounts** together, where each event takes its account's colour. You get meeting
reminders ahead of each event with a one-click **Join** button for Meet, Teams, Webex and
Zoom links. Calendar sync is on by default for Gmail and Outlook accounts and can be
switched off per account, along with the notification lead time, in **Settings → Calendar**.

<!-- claim:feat-calendar-2 -->
Every calendar on an account is synced, not just the primary one — so a calendar a
colleague shared with you shows up here the same way it does in Google or Outlook. Each
one is tinted with the colour its provider gives it, and the legend above the grid hides
or shows individual calendars; the same switches live in **Settings → Calendar**. Meeting
reminders come only from your own calendars: a calendar someone shared with you shows its
meetings without reminding you of them. A meeting you are invited to still gets exactly one
reminder.

<!-- claim:feat-calendar-4 -->
IMAP accounts get a calendar by subscribing to a published calendar link (ICS), for example
Proton Calendar's share-via-link URL, under **Calendar feeds (IMAP accounts)** in
**Settings → Calendar**. A feed is read-only, refreshes every few minutes, and its link is kept
in your keychain, not in the database.

<!-- claim:feat-calendar-5 -->
Next to the inbox, the calendar also opens as a panel docked on the right, the **Agenda**;
**Open full calendar** switches to the full view.

<!-- claim:feat-calendar-6 -->
**Import .ics** in the calendar toolbar opens a file picker for an `.ics` file and then a preview that lists each event as **Will be imported**, **Already in the calendar** or **Can't be imported**, with the reason for the last (for example, a repeat rule Outlook can't represent). Choose the account under **Import into** (Gmail or Outlook) and the events go to that account's primary calendar. A file can be up to 10 MB and 500 events, and importing the same file again does not duplicate events. IMAP accounts are not offered, because their calendars are read-only feeds, and you cannot pick a secondary calendar.

<!-- claim:feat-calendar-7 -->
An invitation in an email shows a card with **Yes**, **No** and **Maybe**. If the invitation is not in your calendar yet, **Yes** or **Maybe** adds it to the calendar of the account that received the email and sends your reply to the organizer by email; the card says "Your reply will be sent to" the organizer, with a warning when the organizer is not the sender of the email. **No** removes a copy EmailOps added and sends the decline; for a single date of a series it only sends the decline. If the organizer moves a meeting EmailOps added, answering the updated invitation moves the copy to the new time; answering an older email does not move it back, and a recurring series is not moved. If the invitation arrived less than ten minutes ago, the card asks you to try again in a moment. Tickets and webinars with no organizer show a single **Add to calendar** button instead.

<!-- claim:feat-calendar-8 -->
In an event's detail, the envelope icons **Write to the organizer** and **Write to all participants** open a new message from the event's account with the event title as the subject. When you are invited, a **Your response** row (**Yes**, **No**, **Maybe**) changes your answer; for a recurring event you choose **Only this event** or **All events**.

<!-- claim:feat-calendar-3 -->
System notifications for a reminder leave the meeting title out unless you turn on
**Show the meeting title in notifications** in **Settings → Calendar**: they can appear on
the lock screen and in Notification Center, outside the app's lock. The reminder inside
EmailOps always shows the full meeting.

## Attachments view {#attachments-view}

<!-- claim:feat-attachments-view-1 -->
One place for the attachments you care about — invoices, contracts, receipts — with preview and
download, instead of digging back through threads. Open it from **Attachments** in the sidebar.

<!-- claim:feat-attachments-view-9 -->
A PDF opens in its own tab, where **Zoom in** and **Zoom out** change its size. A Word document
(.docx) opens read-only in its own tab too.

<!-- claim:feat-attachments-view-2 -->
The view collects attachments through **rules**, so it starts empty. Click **Manage Rules** (or
**Create a Rule** on the empty view) and fill in:

- **Rule Name** — how the rule is listed. <!-- claim:feat-attachments-view-3 -->
- **Sender Email Pattern** — comma-separated; an exact match unless it contains `*`
  (`*apple.com*` matches any sender containing "apple.com"). Leave it empty to match any sender. <!-- claim:feat-attachments-view-4 -->
- **Subject Pattern** and **Filename Pattern** — `*` is a wildcard; only matching filenames are
  collected. <!-- claim:feat-attachments-view-5 -->
- **Tags** — pick tags you already use or type to create a new one; they appear as filter buttons at the top of the view. <!-- claim:feat-attachments-view-6 -->

<!-- claim:feat-attachments-view-7 -->
Every pattern you fill in must match. Rules run on new mail as it syncs; tick **Apply to existing
emails after creating** to collect from the mail you already have. Rules reach the inbox, Sent, the
archive and your own folders, never Spam or Trash. Select attachments to download them together to your
Downloads folder.

<!-- claim:feat-attachments-view-8 -->
EmailOps also proposes rules on its own. When the same sender keeps mailing you documents
(PDFs, Office files or e-invoices) — at least two emails in two different months, in your inbox
or a folder you filed them in — a
**Suggested rules** section appears in **Manage Rules**, and a badge next to **Attachments** in
the sidebar counts them. **Review** opens the rule form already filled in (sender and filename
pattern); the rule is only created when you save it. **Dismiss** hides the suggestion for
good, even when the sender later mails from another address; **Undo**, or **Restore** under
**Dismissed suggestions**, brings it back. Mail from your own address, or
from colleagues at your own company, is never suggested.

<!-- claim:feat-attachments-view-10 -->
With **All accounts** selected in the sidebar, the view lists the attachments of every enabled
account in one list, and each row names its account. **Select all** marks every attachment of the
current filter, not only the rows loaded so far. When the files you download come from more than
one account, each file name starts with its account's address. Each rule belongs to one account
and collects that account's mail. With **All accounts** selected, **Manage Rules** lists the rules
and suggestions of every enabled account, each with its account, and a new rule goes to the
account you pick: the email's account when you open it from **Create attachment rule** in an
email's menu, otherwise the first enabled account. Tags are shared by all accounts: a rule's tag
field offers the tags of every account. The sender field suggests, as you type, the senders of the
rule's account, your own address included. **Keep only the latest version of each file in a thread**,
on by default, keeps one copy of a document sent back and forth: a file with the same name sent
again in the same conversation replaces the earlier copy. To collect the invoices you send, create the rule in the sending
account with your own address as the sender and a filename pattern such as `*invoice*`.

## EO Docs {#eo-docs}

<!-- claim:feat-eo-docs-1 -->
**EO Docs** lets you write documents and spreadsheets together with other EmailOps users,
with no cloud in between: every change travels as an ordinary email between your accounts,
and each copy merges what arrives without conflicts. It is experimental and on by default;
**Settings → EO Docs** turns it off, and while it is off nothing is received or sent.

<!-- claim:feat-eo-docs-2 -->
Open **EO Docs** in the sidebar and click **New** to create a document or a sheet. Documents
have headings, bold, italic, underline, lists, links, tables and images. Sheets grow with
rows and columns, take a block pasted from Excel, and a column is resized by dragging the
edge of its header. Undo and redo only take back your own changes.

<!-- claim:feat-eo-docs-3 -->
A sheet cell that starts with `=` is a formula: `SUM`, `AVERAGE`, `MIN`, `MAX` and `COUNT`
(or `SUMA`, `PROMEDIO` and `CONTAR`) over ranges such as `=SUM(B2:B10)`. Inserting or deleting
rows keeps the ranges pointing at the same cells. The filter button on a column header hides
the rows you untick; filters only change your own view.

<!-- claim:feat-eo-docs-9 -->
Sheets are basic for now: text, numbers and those formulas, with no formatting, charts or other
functions yet. A note above each sheet says so until you close it.

<!-- claim:feat-eo-docs-8 -->
When two people change the same cell before either has seen the other's change, every copy
keeps the same one of the two values. The cell is then marked, a notice names the value that
was dropped, and you choose: bring it back or keep the one shown. **History** lists these cells
as well, settled or not.

<!-- claim:feat-eo-docs-4 -->
**Share** asks for the email addresses, suggesting colleagues from your company first, and for
your consent: from then on EmailOps emails your changes to them on its own, about two minutes
after you stop typing, or straight away with **Send changes now**. Other EmailOps users get an
invitation to **Accept**; anyone else gets a read-only copy in the invitation. Changes arrive
with the next sync, are merged, and their emails are marked read and archived.

<!-- claim:feat-eo-docs-5 -->
A change is only applied when it comes from someone the document is shared with. On Gmail and
Outlook accounts it is also refused when the sender fails your provider's authentication check
(DMARC, or SPF without a valid DKIM signature). The emails are not end-to-end encrypted: they
are as private as the rest of your mail.

<!-- claim:feat-eo-docs-6 -->
Folders of your own (never shared) keep documents in order; drag a document onto a folder, or
use **Move to**. Search finds documents by title and content, and **History** shows earlier
versions. **Export PDF** saves the document as a PDF in your Downloads folder.
**Delete** asks first; deleting a shared document removes only your copy, and the others keep
theirs.

<!-- claim:feat-eo-docs-7 -->
**Import** turns a Word document (`.docx`) or a spreadsheet (`.xlsx`) into EO Docs,
one sheet per tab and formulas as their values; **Open in EO Docs** does the same for an email
attachment. In the composer, **From EO Docs** attaches a document, which shares it with the
email's recipients.

## Search

<!-- claim:feat-search-1 -->
Full-text search over subjects, bodies and senders. The list goes down to the last match in the
mail you have downloaded, and mail the junk detector flagged shows up with its warning.

<!-- claim:feat-search-2 -->
Searches can be narrowed with operators, on their own or next to free text:

| Operator | Matches |
|---|---|
| `from:ana` | sender address or name |
| `to:ana` | recipient |
| `cc:ana` | someone in Cc |
| `subject:invoice` | subject line |
| `before:2026-09-01` / `after:2026-09-01` | received date |
| `id:<email id>` | one specific email |
| `tag:newsletter` / `tag:intent=request` | a classifier tag, optionally within one facet |
| `domain:example.com` | the sender's domain |
| `ext:pdf` | an attachment of that file type |
| `has:attachment` / `-has:attachment` | mail with / without attachments |

<!-- claim:feat-search-3 -->
In the free text, a quoted phrase finds its words in that order, `OR` between two words finds
either, a `-` (or `NOT`) before a word leaves out the mail that has it, and brackets group:
`(invoice OR receipt) -draft`. Words side by side must all match, and they group before `OR`:
`invoice OR receipt march` means invoice, or receipt and march. Operators are written in
capitals; a lowercase "or" is an ordinary word.

<!-- claim:feat-search-4 -->
When you search with more than one word or a quoted phrase, results rank by match quality
first — exact phrase in subject or sender, then exact phrase in the body, then all words in
subject or sender, then words close together, then scattered matches — with newest
conversations first inside each tier. Filters, single-word searches and `OR` queries stay in
date order.

<!-- claim:feat-search-5 -->
`⌘K` (`Ctrl+K` on Windows and Linux) also opens places. As you type, the ones your words name
list above a **Search mail for "…"** row: sidebar views, inbox category and virtual category
tabs, accounts, the active account's folders, smart filters, lenses and Settings tabs. Enter
opens the highlighted row and the arrow keys move it; anything else, and any search syntax,
searches mail. Each word must start a word of the place's name, in your language or in
English, so a word that only names a kind of place ("settings", "account") still searches
mail. Accounts show their colour, and each mail hit carries its account's colour on the left.

## Junk and bulk mail {#junk-and-bulk-mail}

<!-- claim:feat-junk-bulk-1 -->
EmailOps scores every incoming message locally for spam and unwanted bulk mail. No model
and no network call is involved, and your corrections ("junk" / "not junk") train the filter
over time. You decide what happens to flagged mail:

- **Fade it in the list** — still there, just easy for the eye to skip. <!-- claim:feat-junk-bulk-2 -->
- **Keep it out of the inbox** — removed from the list, still reachable via search and your
  provider's own folders. <!-- claim:feat-junk-bulk-3 -->

<!-- claim:feat-junk-bulk-4 -->
Neither option moves or deletes anything on the server; only an explicit **Confirm junk**,
**Block sender** or **Not junk** on a message in **Spam** does — the last one moves the
conversation back to the inbox. An optional impersonation/phishing warning is available and off by default.

## Unsubscribe and block sender {#unsubscribe-and-block-sender}

<!-- claim:feat-unsubscribe-1 -->
A newsletter or mailing-list message that says how to leave the list shows **Unsubscribe** next
to its sender. Before anything is sent, a confirmation says exactly what will happen: a request
sent straight to the sender's server (not through your mail provider), an unsubscribe email sent
from your account, or the sender's own page opened in your browser.

<!-- claim:feat-block-sender-1 -->
**Block sender**, in a conversation's ⋮ menu, sends that sender's new mail to Spam in this
account and reports it to your mail provider as spam. **Also move their existing messages to
Spam** files what is already there, and the conversation shows that the sender is blocked, with
**Unblock** at hand.

<!-- claim:feat-block-sender-2 -->
**Settings → Junk → Blocked senders** lists everyone you blocked, with **Unblock**, which can
also bring their messages back from Spam to the inbox. The ⋮ menu's **Hide from smart filters**
is a different thing: it only removes the sender from the sidebar's smart filters.

## New-mail notifications {#new-mail-notifications}

<!-- claim:feat-notifications-1 -->
EmailOps shows a desktop notification when new mail arrives in your inbox, and when a snoozed
conversation comes back — never for an account's first sync, older mail, mail you already
read, junk or blocked senders. More than three new messages at once become a single summary.
Clicking a notification brings EmailOps to the front; it does not open the message.

<!-- claim:feat-notifications-2 -->
**Settings → Notifications** has the main switch, one switch per account, the **Notification
content** (sender and subject, or **Hide content**, which shows only the account) and **Only
when EmailOps is not focused**; all are on by default, with sender and subject shown. The message
text is never shown, and while the app is locked with the main password neither are the sender
and subject.

## Background, sign-in and email links {#background-sign-in-and-email-links}

<!-- claim:feat-system-1 -->
On macOS and Windows, closing the window leaves EmailOps running, so new mail, notifications and
scheduled messages keep working; the first time, a notification says so. Click the Dock icon, or
the tray icon on Windows, to bring the window back. To quit, use **Quit** in the app menu on macOS
or **Quit EmailOps** in the tray icon's menu. **Settings → System → Keep running when the window is
closed** turns this off. On Linux, closing the window quits EmailOps.

<!-- claim:feat-system-2 -->
If you set a main password, EmailOps asks for it again after you close the window. While it is
locked, meeting reminders wait.

<!-- claim:feat-system-3 -->
**Open EmailOps when you sign in to your computer** is off until you turn it on. EmailOps then
starts in the background on macOS and Windows, and with its window on Linux.

<!-- claim:feat-system-4 -->
**Use EmailOps for email links** makes `mailto:` links on websites and in other apps open a new
message in EmailOps, with the recipients, subject and text the link carries. Nothing is sent until
you press **Send**. On Windows the button opens Windows Settings, where you pick EmailOps for
`mailto`. On Linux it needs the `.deb` package.

## Privacy and security controls {#privacy-and-security-controls}

<!-- claim:feat-privacy-security-1 -->
A main password locks the app on startup, remote images and tracking pixels are blocked
until you allow them, and credentials live in the system keyring. All of it is covered in
[Privacy & security](../privacy-security/).

## Interface {#interface}

<!-- claim:feat-interface-1 -->
Split or full-width inbox layout, and a UI available in English, Spanish, French, German and
Simplified Chinese. The AI's output language is set separately, so you can read the interface in
one language and have replies drafted in another. The help guides are in English, Spanish, French
and German.

<!-- claim:feat-interface-2 -->
EmailOps has a light and a dark theme. **Settings → Appearance → Theme** offers **Light**,
**Dark** and **System**, which follows the operating system's appearance; the choice is kept
across restarts. On the dark theme, messages are shown dark too whenever they can be: a message
that brings its own dark design uses it, a plain message or a light design is adapted, and a
design that is already dark is left as it is.

<!-- claim:feat-interface-3 -->
**Settings → About** shows the version you are running, with links to the website, the source code
on GitHub and **Sponsor the project ♥**, which opens the project's GitHub Sponsors page.

<!-- claim:feat-interface-4 -->
The compose toolbar has a **Font**, a **Font size** and a **Text colour** picker. All three follow
the cursor, so they show the font, size and colour of the text you are in. Text pasted from another
app keeps its colours only where they can be read: a colour too faint against its background, such
as the white text of an app in dark mode, is dropped, so the message does not arrive with invisible
text. **Clear formatting**, the button after them, turns the selected text back into normal text: it
removes bold, italics, fonts, sizes and colours and turns a heading into a normal paragraph, but
keeps links, lists and tables.

<!-- claim:feat-interface-5 -->
**Settings → Appearance → Sidebar density** offers **Compact**, the default, which makes the rows
of the sidebar list shorter so more of them fit without scrolling, and **Comfortable**, with more
room between them. Text, icons, and the top and bottom of the sidebar are the same in both, and the
choice is kept across restarts.

<!-- claim:feat-interface-6 -->
The folder sidebar and, in the split view, the email list can be made wider or narrower: drag the
line on their right edge, or reach it with Tab and use the arrow keys (Shift for bigger steps),
Home and End. Double-click the line to go back to the default width. A column stops growing
before the reading pane gets narrower than 320 px, and the widths are kept across restarts. When
the panel on the right (chat or calendar) opens or the window gets narrower, a widened column gives
that width back, the list first, down to its default width, and gets it back when there is room
again.

<!-- claim:feat-interface-7 -->
In the full-width layout the email list has column headers. Click **Sender**, **Subject**, **Date**
or **Size** to sort the whole list by that column, every page of it, and click again to reverse the
order. The list starts newest first and goes back to that order in the split layout; a search, a
smart filter and **Snoozed** keep their own order, and in **Sent** the first column lists the
recipients and does not sort. The **Columns** button at the end of the header shows or hides
**Size** and **Has attachment**, and the choice is kept across restarts. The size is the whole
message, attachments included, as Gmail or the IMAP server reports it when the message is synced.
Outlook reports none, and mail synced before the column existed has none either: both show a dash.

<!-- claim:feat-interface-8 -->
**Settings → Appearance → Conversation view** chooses how an open conversation is shown. **Open
the latest message, expand the others one by one**, the default, opens the newest message and shows
the earlier ones closed, to open with a click. **Your latest message first, every message open**
puts the last message you sent from that account on top and the rest of the conversation below it,
oldest first, with every message open and each one shown once; a conversation you have not written
in says so and shows every message oldest first. Opening another conversation starts it from the
top, unless it was opened on one message, from a link, which is brought into view as in the default
view. The view only changes what is on screen: **Reply**, **Reply all** and **Forward** answer,
quote and attach the same messages in both, and the choice is kept across restarts.

<!-- claim:feat-interface-9 -->
In multi-message conversations, the quoted earlier thread included at the end of a reply is
collapsed behind a `···` button by default. Click `···` to show or hide it, and searching inside
the conversation opens a collapsed quote automatically when the active match sits inside it.
Forwarded messages, interleaved inline replies and single-message emails stay expanded.

## Keyboard shortcuts {#keyboard-shortcuts}

<!-- claim:feat-shortcuts-1 -->
Press `?` anywhere outside a text field to see every shortcut. They follow Gmail's:

| Keys | Action |
|---|---|
| `j` / `k` | next / previous conversation |
| `Enter` or `o`, `u` | open the conversation, back to the list |
| `x` | select or deselect the conversation |
| `e`, `#`, `s`, `b` | archive, delete, star, snooze |
| `Shift+U` / `Shift+I` | mark as unread / read |
| `c`, `r`, `a`, `f` | new message, reply, reply all, forward |
| `g` then `i`, `s`, `b`, `a`, `l` | go to Inbox, Starred, Snoozed, Archive, Scheduled |
| `/` | search |

<!-- claim:feat-shortcuts-2 -->
Shortcuts pause while you type and while a dialog or menu is open. The buttons they stand for
name their key in the tooltip, as in "Archive (E)". **Settings → Appearance → Keyboard
shortcuts** turns them off, and **Show the list** opens the same overview as `?`.
