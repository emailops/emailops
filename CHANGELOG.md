# Changelog

All notable changes to EmailOps are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

No unreleased changes yet.

## [0.7.2] — 2026-12-23

### Added

- **EmailOps keeps running when you close the window** (macOS and Windows). New
  mail, notifications and scheduled messages no longer stop with the window; the
  first time, a notification says so. The Dock icon, or a new tray icon on
  Windows, brings it back, and **Quit** still quits. A main password is asked
  for again after closing. **Settings → System** turns it off.
- **Open EmailOps when you sign in to your computer**, off by default, in
  **Settings → System**.
- **`mailto:` links open in EmailOps.** Links on websites and in other apps can
  start a new message, with the link's recipients (Cc and Bcc included), subject
  and text. **Settings → System → Use EmailOps for email links** asks the system
  to send them here. Links inside an email now keep their Cc and Bcc too.
- Opening EmailOps again on Windows or Linux while it is running brings its
  window forward instead of doing nothing.
- **⌘K opens places, not only mail search.** Type in the ⌘K palette and the
  places your words name list above a **Search mail for "…"** row: sidebar
  views, inbox category and virtual category tabs, accounts, the active
  account's folders, smart filters, lenses and Settings tabs. Enter opens the
  highlighted row, the arrow keys move it, and anything else (or search syntax
  such as `from:`, quotes or `-word`) searches mail as before. Matching works
  word by word, ignores accents, accepts the English names in every language,
  and leaves a lone kind word such as "settings" to the mail search. Accounts
  show their colour, and every mail hit carries its account's colour band on
  the left, in every account scope.
- **Reply to, forward or delete any message of a conversation.** Every open
  message has its own **Reply** button and a ⋮ menu with **Reply**, **Reply
  all**, **Forward** and **Delete**, not only the latest one. A line above the
  reply names the message it answers; **Forward** there carries that message and
  its attachments only, and **Delete** can be undone.
- **Search ranks the best matches first.** With more than one word or a quoted
  phrase, an exact phrase in the subject or sender comes first, then one in the
  body, then words that appear together, newest first within each group.
  Filters, single words and `OR` searches stay in date order.
- **Virtual inbox categories and secondary tag-filter chips.** Create custom
  inbox tabs backed by OR-groups of tags (`priority`, `intent`, `topic`,
  `company`, with company autocomplete that resolves domain stems) alongside
  provider category tabs. Each virtual category offers **Hide matching threads
  from Primary** (on by default) so matching threads leave **Primary** while
  **All** still shows everything; ships with a default **Newsletters** tab,
  adds a **Primary** tab on IMAP accounts, and lets you scope a tab to **All
  accounts** or **Selected accounts** (with **Also show in All accounts** on by
  default and a top banner listing the accounts it applies to). Every category
  and virtual category tab shows a capped (`99+`) unread conversation badge. A
  collapsible tag-filter chip bar below the tabs applies ad-hoc secondary
  filters inside the active tab and lets you promote a selection with **Save as
  tab**.
- **Quoted thread history collapsed in conversations.** In multi-message threads,
  the quoted earlier correspondence included inside a reply is collapsed behind
  a compact `···` button by default, like Gmail. Click `···` to expand or fold
  it back; searching inside the thread automatically opens a collapsed quote if
  the active match sits inside it. Standalone messages, forwarded messages and
  interleaved inline replies stay expanded.
- **Lens charts.** **Chart** in a Lens's header draws a bar chart above the
  table: one bar per week, month or year, counting the rows or adding up a
  number or currency column, optionally only the rows where a text or choice
  column has one of the ticked values (for example, monthly spend on new invoices). It covers
  every row the table's column filters keep, not only the loaded page, and is
  saved with the Lens. Amounts in different currencies are never added up:
  each currency gets its own bars, side by side, up to three.
- **Lenses read attached PDFs.** A Lens now reads the text of the PDFs an
  email carries that are already on this computer, so an invoice whose amount
  is only in the attached PDF fills its amount column. Re-extract a row
  (**↻**) to read an existing one again.
- **Indent in the editor.** The compose and reply toolbars have Increase and
  Decrease indent buttons (⌘] / ⌘[, Ctrl+] / Ctrl+[ elsewhere): a paragraph
  moves one step from the margin, and a list item nests under the one above.
- **HTML signature editor and preview.** **Settings → Signatures** now lets you
  switch between **Visual** and **HTML** source views, preview the cleaned
  signature before saving, and see upfront notices for stripped tags, styles,
  unsafe or relative URLs, unresolved `cid:` images, and remote images (blocked
  in the preview by default with a per-session button to load them). **Add
  image** inserts inline `<img>` markup with explicit dimensions at the cursor
  in HTML mode.
- **Signed checksums for macOS and Windows.** Every release now carries
  `EmailOps-macos-SHA256SUMS` and `EmailOps-windows-SHA256SUMS`, signed with the
  same release key as the Linux ones, so you can check that a DMG or installer
  is the one the project published.

### Fixed

- **Task extraction failed with reasoning models on your own AI server.** Every
  reply could end in "held no JSON object". EmailOps now asks the model not to
  reason first and leaves more room for the answer, and does the same for memory
  facts. After five failures in a row the batch stops instead of spending more
  calls, and the log says how long the answer was and whether it was cut off.
- **Tasks for things someone else has to do, and deadlines a day off.** The
  default prompt now knows which address is yours, so a seller preparing your
  order is not your task, and it leaves out conditional notices ("if this was
  not you…"). Deadlines use your local time. A task prompt you customised keeps
  your text: reset it to get the new rules.
- **"Chat about this thread" could lose the thread.** If the chat was on another
  account, the new conversation was dropped before you sent your question, which
  then searched the whole mailbox.
- **A chat about a thread dropped correct links to its emails.** The messages of
  the thread now count as valid sources; made-up links are still removed.
- **Chat answers showed "? tokens".** The count now adds up every round of an
  answer, and the reasoning details list the time spent on query rewrite and
  reranking.
- **All accounts → Archive was empty for IMAP accounts** such as iCloud. It now includes each account's archive folder, whatever its name.
- **A label outside your own classification list was replaced silently.** The
  email still gets `notification` or `operations` instead, but a warning in Logs
  now says so, so you can spot a prompt that does not match your list.
- **Repeated failed requests to AI servers and iCloud.** Addresses a remote
  server does not have, options a model refuses and the attachment search iCloud
  rejects are no longer tried again and again.
- **Tag Board columns listed mail from custom folders** that their counts left
  out.
- **Deleting a message whose copy was already in Trash** on IMAP now removes it
  from EmailOps only, without touching the server.
- **Inline images missing from Outlook mail.** A message whose only attachments
  were the images inside its text showed empty boxes in their place, whatever
  the remote content setting, and so did images over about 3 MB and those past
  the first page of a long attachment list. New mail now arrives with them, and
  mail already downloaded gets them back when you open it. In new mail those
  images also appear as attachments, as they do for Gmail and IMAP (#423).
- **Inline images that some mail programs write differently.** Images whose
  reference is percent-encoded or in capitals now load on every provider, and
  on Gmail also those sent with a generic file type. On IMAP this covers new
  mail only (#423).
- **Images with an `http://` address never loaded.** Many newsletters still link
  their images that way, and they stayed blank even after **Show images** or for
  a trusted sender. EmailOps now asks for them over `https://`. When an
  image in the message cannot be loaded that way, a warning above the message says so.
- **The remote content setting did not reach the open email.** Turning
  **Settings → Privacy → Allow remote content in emails** on or off, or revoking
  a trusted sender there, now updates the email behind the dialog, its banner
  included, without reopening it. **Trust sender** likewise shows the images of
  every open email from that sender (#423).
- **Pasted HTML signatures dropped hyperlinks on images.** Images in the shared
  compose and signature editor are now inline nodes that keep surrounding links,
  explicit dimensions, alternative text, inline styles, and side-by-side table
  layout through paste, save, compose insertion, and plain-text fallback. You
  can also edit or remove an image's link from the toolbar when the image is
  selected.
- **Creating a classification rule from an email in All accounts targeted the
  wrong account.** Choosing **Create classification rule…** on an email while in
  the unified view now selects that email's account in **Settings →
  Classification**, and the inbox refreshes automatically when background
  reclassification finishes so virtual categories and **Primary** stay current.
- **A space after `before:` or `after:` made the search find nothing.** With
  `before: 2024-07-23` the date was also searched as a word. It now works as
  without the space, and so do `domain:` and `ext:`.
- **Dark mode could show dark-grey text over a dark canvas on some newsletters.**
  Light emails without an explicit page background (or with dark buttons/badges
  that outnumbered white backgrounds, or `@media (prefers-color-scheme: dark)`
  blocks that only load a tracking pixel or swap a logo) were mistakenly left
  un-inverted on the dark theme. The scheme planner now inspects surface
  backgrounds, canvas body-text luminance, and real dark-media colour rules while
  leaving genuinely dark designs untouched.
- **A Lens column filter could show an email a newer one had replaced.** With
  a unique key, the table keeps the most recent email of each value, but a
  filter used to pick among all of them first: filtering an invoice Lens on
  "unpaid" listed an invoice whose latest email said "paid". Filters now apply
  to the rows the table shows, and the counts in a column filter match them.
- **A Lens column filter read a cell emptied by hand as its extracted value.**
  Filtering a column by its values now matches what the table shows: a cell
  you cleared counts as empty.
- **Re-extracting several Lens rows showed 0/1 and a still progress bar.**
  Each row you re-extract now counts in one run, so the header reads 0/3,
  1/3… and the bar moves as each row finishes.
- **A Lens column filter lost the unticked values when closed by a click
  outside.** Clicking outside the filter or on its funnel now applies what is
  ticked; Escape still cancels.

### Changed

- **The app opens on All accounts.** With more than one account, EmailOps now
  starts on the unified view instead of the first account in the sidebar. With
  one account nothing changes.
- **AI leaves Spam and Trash alone.** Classification, task extraction and memory
  skip both folders, so a paid AI server no longer spends tokens on them.
- **The sidebar keeps up with background work.** Tag filters, the Tasks badge and
  the Tag Board refresh by themselves when classification or task extraction
  finishes.
- **The connection check no longer contacts Cloudflare.** To know whether you
  are online, the app sent an empty request to `1.1.1.1` every 15 seconds. It
  now asks only your own mail servers, every three minutes, or every 15 seconds
  while there is no connection.
- **Bulk mark as read/unread and star apply locally immediately.** Selecting
  many conversations and changing their read or star state now writes every
  conversation locally first (updating unread counters and views right away)
  before pushing the changes to Gmail or Outlook with bounded concurrency
  (and serially on IMAP).
- **A Lens row opens its email beside the table.** Clicking a row's subject
  shows the email in the same reading pane as the inbox, attachments
  included, instead of a preview drawer. **Open in the inbox** moves it to the
  inbox's reader.
- **`emailops-cli doctor` shows the database schema version** next to the
  newest migration the CLI ships (`schemaVersion` and `latestMigration` with
  `--json`). When the database is older, doctor warns that a write command
  would upgrade it and skips the email and account counts instead of failing
  on them.

### Security

- Updated `ammonia`, the library that cleans the HTML of emails, for
  RUSTSEC-2026-0716.

## [0.7.1] — 2026-12-11

### Added

- **Simplified Chinese (中文)** is a fifth interface and AI language, building
  on a community translation (#241). Choose it in **Settings → Appearance**;
  the AI then answers in Chinese, and notifications, calendar replies and
  attachment tags use it too. A Traditional Chinese system locale starts in
  English. Search and the help guides work best in English, Spanish, French
  and German.
- **External tools (MCP).** The chat can call tools that other apps publish
  through an MCP server. Add a server in **Settings → External tools**, fetch
  its tools and switch on the ones the assistant may use; nothing is on by
  default. Every call waits for your approval and shows the server, the tool
  and exactly what would be sent, unless you chose **Always allow** for that
  tool. **Edit** changes a server's name, address or token. Servers are reached over HTTP (`https://`,
  or `http://` on this computer); the URL and token are kept in the system
  keychain. External tools are offered to the model only when its context
  window is 16,384 tokens or larger.
- **My own server in the first-run wizard.** People who already run Ollama,
  LM Studio or another OpenAI-compatible server can connect it while setting
  up: enter its address (Ollama and LM Studio are one click away), pick one of
  the models it lists, and start. It replaces the wizard's Ollama card.
- **Donate button** next to Star on GitHub. It opens a dialog to support
  EmailOps through GitHub Sponsors or a one-off Mollie payment, where you
  choose the amount. The Give feedback button is now just **Feedback**, so
  the three fit on one row.
- **Copy a thread to Markdown.** The email ⋮ menu, in the list and now also
  on the open email's toolbar, puts the whole thread on the clipboard as
  Markdown: subject, then one block per message with its sender, date, new
  text and attachment names. **Copy to Markdown without names** replaces every
  sender and recipient with their initials.

### Changed

- **The first-run wizard asks for your mailbox first and no longer waits for
  the AI model.** The steps are now account, inbox layout, then AI. The AI
  step's button says how much it will download; pressing it finishes the
  wizard and the model downloads in the background while your inbox fills.
  Until it is ready, the chat says so and keeps its input disabled, and the
  status bar shows the progress with **Resume** or **Retry** if the download
  stops. AI stays off until you finish that step, and closing the app halfway
  brings the wizard back on the next launch.
- **The calendar agenda opens on the right only when you open it.** On a first
  launch, or with AI turned off, the right side used to show the agenda in
  place of the chat; it now stays collapsed, with the calendar button in its
  rail.

### Fixed

- **The first-run wizard marks the model recommended for your machine.** On a
  machine with more memory it marked the smallest model even though the larger
  one carried the Recommended badge.
- **No classification errors while the chat model is missing.** Without the
  model, classification still applies your rules; the rest of the mail waits
  without an error per message and is classified once the download finishes.
- **A Gmail draft with an unfinished address now reaches Gmail.** An address
  still being typed when the draft saved itself (such as `ana@exam`) made
  Gmail refuse the whole draft, so it never appeared in Gmail's Drafts. The
  draft now goes up without that address; sending to it still fails until the
  address is complete.
- **Switching the From account of a message no longer breaks sending.** A
  draft saved under the first account (the prefilled Feedback message, for
  example) stayed tied to it, and sending from the other account failed with
  "Draft not found". The draft now moves to the account you picked.
- **Pasted preformatted text wraps in the editor** instead of widening it.
- **OpenAI-compatible servers.** Loading models works with a bare address such
  as `http://localhost:1234` (the `/v1` path is tried for you), the models a
  server lists show as buttons under the model fields, and Settings notices
  stay in view above the scrolled panel. Mistral and Scaleway accept the
  chat's tool calls, reasoning models classify mail without running out of
  room, and a server that refuses `temperature` (Anthropic's) is asked again
  without it and remembered.
- **Chat.** The chat history is listed right after startup without reopening
  the panel, the chat panel's picker lists the 20 most recent conversations,
  an attachment chip in an answer opens the attachment in a viewer tab, and a
  server error reads without a repeated "AI error:" prefix.
- **Faster deletes and lookups on large mailboxes.** Deleting mail no longer
  scans the whole search index for each message, and a few queries that read
  every message of a large account use indexes now. The first launch after
  updating realigns the search index once.

### Security

- **The main password is enforced by the app itself, not only by its lock
  screen.** While EmailOps is locked, every command except unlocking is
  refused.
- Settings can read and change only the preferences the interface owns;
  credentials and server addresses kept by the app are out of its reach.
- Defense-in-depth fixes from the v0.7.0 audit: account removal and draft
  attachments stay inside their own folders, an IMAP password is not reused
  for a different server, chat lenses stay within the account, calendar
  feeds and provider paging are bounded and checked, OAuth sign-in and
  attachment previews are hardened, and email content handed to the AI is
  framed as data.
- lettre 0.11.26 (RUSTSEC-2026-0665 to RUSTSEC-2026-0669).

## [0.7.0] — 2026-12-04

### Added

- **Choose SMTP security and login per IMAP account.** Adding an IMAP account
  and its account settings have **SMTP security** (Automatic (by port),
  SSL/TLS, STARTTLS, None (unencrypted)) and **The SMTP server requires a
  username and password**, for relays that accept mail without a login.
  Without encryption no login is sent, and every encrypted mode still checks
  the server's certificate.

### Changed

- **Chat answers are faster and stay closer to your mail.** Replies stream
  more smoothly, and search results give the AI the passage that matches
  your question.
- **A first Gmail sync slows down when Gmail limits it**, instead of repeating
  requests Gmail rejects. A message that failed to download is retried on a
  growing schedule (the next sync, then 10 minutes, an hour, six hours and a
  day), not on every sync.
- **The update-check setting says the site's host records your IP address.**
  The request still carries no identifier, app version or system details.

### Fixed

- Marking as junk, archiving or trashing on a large IMAP folder no longer
  fails with "Resource temporarily unavailable", and moves no longer take up
  to 15 seconds longer.
- An IMAP server that takes too long now reads "timed out waiting for the
  server" instead of an operating-system error.

### Security

- Updated the spreadsheet reader (calamine 0.39, RUSTSEC-2026-0628).

## [0.6.21] — 2026-11-26

### Added

- **Import .ics files into your calendar.** **Calendar → Import .ics** previews
  the events in a file, says why any of them cannot be imported, and adds the
  rest to the primary Google or Outlook calendar. A recurring series goes in
  whole or not at all.
- **Answer an invitation that never reached your calendar.** Answering from the
  invitation card adds the event to the receiving account's calendar and sends
  your answer to the organizer. When the organizer moves a meeting EmailOps
  added, answering the updated invitation moves EmailOps' copy too. The event
  detail can mail the organizer or the participants and change **Your
  response**, for one occurrence or the whole series.
- **Delete forever, Empty Trash and Empty Spam** on IMAP and Outlook accounts.
  Each asks first and says how many messages will go. Gmail accounts do not
  offer them: deleting for good needs wider access to the mailbox than
  EmailOps asks for.
- **Polish your own draft.** In the composer, **Polish** edits the text you
  wrote as your instructions say, keeping its facts and meaning; **Generate
  with AI** still writes a draft from them. The instructions box is never sent
  and never saved with the draft. Polish works on plain text, so it is not
  offered while the draft holds a link or an image.
- **Size and Has attachment columns.** In the full-width email list,
  **Columns** shows or hides them, and the Sender, Subject, Date and Size
  headers sort the whole list, not only the loaded page. Outlook mail, and mail
  synced before this version, show no size.
- **Your latest message first.** **Settings → Appearance → Conversation view**
  can open every message of a conversation, with the last one you wrote on top
  and the rest oldest first.
- **Attachments from every account in one list.** The Attachments view and its
  rules work on **All accounts**, each row with its account. Tags are shared
  across accounts, and a rule's sender field suggests senders as you type.
- **Keep only the latest version of each file in a thread.** A new attachment
  rule option, on by default: a file with the same name sent again in the same
  conversation replaces the earlier copy.
- **A switch to turn the update check off.** **Settings → Privacy & Security →
  Check for new versions** is on by default. Turned off, the app never contacts
  getemailops.com and no longer tells you about new versions.

### Changed

- **The daily update check asks getemailops.com instead of GitHub.** EmailOps
  already asked GitHub once a day whether a new version exists; that same
  request now goes to the project's own site, and no request was added. It
  downloads one small file that names the latest version,
  <https://getemailops.com/update/latest.json>, which anyone can open in a
  browser. The file and its address are the same for everyone, and the request
  carries no identifier, no app version and no operating system (the request
  to GitHub did carry the app version). The number of requests per day is the only figure the project has
  on how many copies are in use;
  [Privacy & security](https://getemailops.com/en/docs/privacy-security/)
  describes it.
- **Attachment rules you already have keep only the latest version too.** The
  new option is on for existing rules: when a file arrives again in the same
  conversation, or when you edit or re-apply the rule, the older copies that
  rule held are removed. Turn the option off in the rule to keep every copy.

### Fixed

- Outlook finds invitations organised outside Exchange again, so answering
  them updates the right event, and an Outlook calendar shows your own answer
  in **Your response**.
- Deleting an Outlook meeting you were invited to no longer fails with an
  error.
- A click in the calendar grid lands on the event under the pointer instead of
  hours away until you scrolled.
- **Create attachment rule** from an email creates the rule in that email's
  account.
- A chat reply no longer starts with text from a step the AI threw away, and a
  stray reasoning marker no longer shows. Ollama errors are short and carry no
  HTML.

### Security

- url 2.5.9 (RUSTSEC-2026-0592) and cookie 0.18.3 (RUSTSEC-2026-0594).
- The OpenRouter client no longer follows redirects, and AI error and log text
  carries less server and message content.

## [0.6.20] — 2026-11-20

### Added

- **Scheduled backups in a new Data & Backups tab.** **Settings → Data &
  Backups** holds Data location and Backups. Copies run while the app is open,
  at the time of day you choose (03:00 by default), and a copy missed while the
  computer was off or asleep is made at the next check. The **local data copy**
  (daily by default, the newest 7 kept) holds what exists only on this
  computer, such as accounts without their passwords, settings, rules, memory,
  tasks, Lenses, chats and shared documents, and Settings can restore one. The
  **full database copy** can be daily, weekly or off and keeps 1 to 3 copies,
  1 by default; Time Machine now skips its folder.
- **The chat panel reads the email you are writing.** With a compose tab or a
  reply open, a chip above the chat input offers the draft as context: ask
  whether it answers every question, or for a better version to copy. Switch
  the chip off to leave the draft out. The chat never writes into the draft.
- **Word documents open in the app.** A `.docx` attachment opens read-only in a
  tab or in the Attachments view, and the chat can use it as context the way
  it already uses an open PDF.
- **Drafts saved elsewhere show up on IMAP accounts.** The sync reads the
  Drafts folder of an IMAP account, so a draft another mail client saved there
  appears in Drafts. EmailOps only reads that folder; it never writes to it.
- **Choose the account new messages come from.** **Settings → Appearance →
  Send new messages from** picks a fixed account, or keeps following the view
  you are in. Replies, forwards and drafts keep their own account, and every
  From list now puts the accounts you send from most at the top.
- **Undo window for archive and delete.** **Settings → Appearance → Undo
  archive and delete** offers Off, 6, 10, 20 or 30 seconds; 6 stays the
  default. The Undo of a snooze lasts as long.
- **Resizable columns and a compact sidebar.** Drag the right edge of the
  folder sidebar or of the email list, or use the arrow keys on it, to resize
  them; the widths are kept across restarts. **Settings → Appearance → Sidebar
  density** offers Compact, the new default, and Comfortable, the sidebar as it
  was.
- **Paste files into a message.** Files copied in Finder (PDFs, spreadsheets,
  any file) and pasted into the body of a message are attached, the same as a
  dropped file. Pasted images are still placed in the text, all of them now,
  not only the first.
- **Text colour and Clear formatting in the composer.** A colour picker with
  colours that read on white, and a button that turns the selection back into
  plain text. The toolbar is more compact.
- **Batched Embeddings requests to your own server.** When an OpenAI-compatible
  server computes the email index, **Settings → AI Backend & Models → Chunks
  per Embeddings request** (1 to 64) sends several chunks per request. A new
  **Email index** section shows how many emails are waiting to be indexed and,
  while indexing runs, how many it gets through per minute.

### Changed

- **Meeting reminders come only from your own calendars.** A calendar someone
  shared with you no longer reminds you of their meetings.
- **The email list writes dates in your regional format.** An English UI shows
  `08/12/2026` on a US system and `12/08/2026` on a UK one.
- **Pasted text keeps only readable colours.** A pasted colour too close to its
  background is dropped; readable colours stay.
- **Spreadsheet import takes `.xlsx` only.** `.xls` and `.ods` files are refused
  with a hint to save them as `.xlsx` first.

### Fixed

- **Opening a draft no longer saves it.** A Gmail or Outlook draft you only
  opened is no longer rewritten on the provider.
- An empty category tab, such as Updates right after adding a Gmail account,
  stays empty during a sync instead of showing Primary mail.
- Previews in the email list no longer show HTML codes such as `&#39;`; the
  ones already stored are repaired once at startup.
- Invitations and calendar feeds whose time zone is a fixed offset with a
  non-standard name show at the right time. A recurring event with an
  unreadable extra date keeps the rest of its series, and a cancelled
  occurrence never comes back.
- A drop that mixes images and other files no longer loses the files.

### Security

- **A forged sender is harder to pass off.** An address hidden in a comment of
  the From header is no longer taken as the sender, a DMARC pass vouches only
  for the domain it names, and Outlook's authentication results are now read.
- Message-ID values are quoted in IMAP search commands, so a crafted
  Message-ID cannot add commands of its own.
- A message that repeats one inline image thousands of times, or a small
  spreadsheet with a far-away cell, no longer makes the app do huge amounts of
  work.
- lettre 0.11.24 (RUSTSEC-2026-0560..0565) and ammonia 4.2.5
  (RUSTSEC-2026-0533; EmailOps was not exploitable).

## [0.6.19] — 2026-11-12

### Added

- **Bcc, editable reply subjects and replies to Reply-To.** Every composer has
  a Bcc field, and a message can go to Cc or Bcc alone. Drafts keep their blind
  copies. The subject of a reply or a forward can be edited before it goes. A
  reply goes to the address a message names in its Reply-To header, such as a
  mailing list's, instead of its sender.
- **Drafts keep their attachments, and forwards are drafts too.** A file you
  attach is saved with the draft as soon as it is added, so closing the
  composer or the app no longer loses it, and a forward is saved as a draft
  like a reply. A message takes up to 32 files of at most 25 MB each; an empty
  file is refused with a message.
- **Boolean search and two more operators.** In the search box, quotes find an
  exact phrase, `OR` finds either word, `-word` or `NOT word` leaves mail with
  that word out, and brackets group: `(invoice OR receipt) -draft`. `cc:` finds
  mail copied to someone, and `has:attachment` or `-has:attachment` keeps only
  mail with or without attachments.

### Changed

- **New mail is ready for AI search before older mail.** Embeddings are now
  generated newest first, across all your accounts. Mail that arrives while a
  large mailbox is still being processed goes ahead of that backlog.

### Fixed

- **A deleted IMAP message shows once in Deleted.** Deleting a message on an
  IMAP account listed it twice in Deleted: once where it had been and once as
  the copy the next sync found in the server's Trash. The message now moves to
  Trash in EmailOps too, keeping its tags and AI data.
- **IMAP accounts connect when the first address of their server does not
  answer.** EmailOps tried only the first address a mail server's name
  resolves to, so one unreachable address, IPv6 or IPv4, failed every sync. It
  now tries each address in turn for up to 20 seconds, moves on after a
  timeout, and the error says what happened on each address.
- **Deleting, archiving or filing a message can no longer erase others on
  older IMAP servers.** On a server without the MOVE and UIDPLUS extensions,
  moving one message purged every message another mail app had marked for
  deletion in that folder. EXPUNGE now runs only when no other message there
  is marked; otherwise the original stays marked for deletion, its copy is
  already in the new folder, and the log says so. Sync skips messages marked
  for deletion, so that original does not come back as a new message.
- **A long brief for a new AI email is no longer cut short.** When the brief
  did not fit the prompt, its end and the instruction after it were dropped
  without a word, and the draft ignored them. Now the brief is never cut: the
  draft is not generated, and the log says how many characters to remove.
- **AI replies follow your instructions with any prompt template.** With a
  reply template of your own that leaves out `{instructions}` (Settings → AI
  drafts), the instructions you typed for Generate or Regenerate never reached
  the model. They are now added after the template, as the language and
  sign-off rules already were.
- **Gmail attachments kept with the message open again.** A small attachment,
  or one on a message you sent from EmailOps, failed to open, download or
  forward with a "not found" error: EmailOps asked Gmail for it instead of
  reading the copy it already had.
- **A draft Gmail refuses is no longer sent again every minute.** Each sync used
  to repeat the refused upload; now the draft waits until you edit it, and the
  Logs panel shows Gmail's reason once.
- **An IMAP server reply EmailOps cannot read no longer crashes the sync.** If a
  command fails because of one, Logs shows the shape of the reply with its text
  masked. A server whose list of supported features ends in a space now moves
  mail with its own move command when it has one, instead of a copy and a
  delete.
- **Deleting a conversation on Proton Mail Bridge no longer erases a message
  for good.** A message you sent to yourself is listed in both Inbox and Sent;
  deleting its conversation moved it to Trash twice, and Bridge then deleted
  it permanently. On IMAP accounts each message now goes to Trash once.

## [0.6.18] — 2026-11-03

### Added

- **Skills included with the app.** Reviewed skills you can read in full and
  switch on one by one, with no download. They are off by default, and
  **Edit a copy** makes one your own, and the Skills view links to the guide for
  contributing a skill.

### Changed

- **Skills run only when you ask.** Start a message with `/name` to apply one;
  the chat no longer picks a skill on its own.
- **Skills are on by default.** They left the experimental stage. The skills
  included with the app stay off until you switch them on, and if you turned
  skills off they stay off.
- **Search and filters list every match.** A search or a filter lists every
  conversation it matches, newest first, and loads more as you scroll; it used
  to stop at 100 per account. Searching from Inbox covers all your mail except
  Spam and Trash, and the other views search what they show. Mail the junk
  check flagged is listed with its warning instead of left out. The Load more
  buttons are gone, in Contacts too.
- **Adding an account syncs faster.** The next batch of mail downloads while the
  current one is processed, and on IMAP the Sent folder waits until the inbox is
  in.

### Fixed

- **Images in older mail come back.** Mail stored before inline images were
  downloaded properly showed empty boxes. Such a message is now fetched again
  when you open it.
- **AI drafts stay in one language.** A reply is written in the language of the
  message it answers, greeting and closing included, whatever the language of
  your instructions, your past messages or the earlier messages in the thread.
  A note for a missing fact comes in that language too.
- **AI drafts no longer sign twice.** When your signature applies, a draft stops
  at its closing line and the app adds the signature.
- The "Sent with EmailOps" line is no longer read as part of a message, so it
  stays out of AI drafts and of the text a forward quotes.
- **The chat no longer skips a tool the local model called slightly wrong.** A
  call one brace short used to run nothing, and the answer made up a result.
- **Forwarding is safer.** Send waits for the forwarded files, and files or text
  that finish loading after you moved on no longer reach another conversation.
- **Discard in a compose tab now removes the draft**, after asking. Closing a
  composer that holds attached files asks first, as drafts keep only the text.
- Reply All switched to from an open Reply now addresses everyone, and asking
  the AI for a new draft keeps the recipients of the reply you have open.
- Escape closes only the top dialog, dialogs keep the keyboard inside them, and
  a failed send stays on screen however long the message is.
- Failed or empty lists offer a way forward: a page that fails to load offers
  Retry, and empty lists offer to show all mail, show all categories or sync.
- A background sync no longer clears an error, the email you navigated to or the
  list around it, and switching lists during an undo can no longer show the
  wrong one.
- The same thread id on two accounts now opens two tabs, and a failed lock check
  shows an error with Retry instead of a blank window.
- Dates and the labels of the list, the thread view and the composers follow the
  app language. The Drafts view shows when drafts fail to load or delete.
- **Drafts from Gmail and Outlook keep their attachments.** A draft written
  elsewhere now arrives with its files, and editing or sending it keeps them.
  Before, the first edit removed them from the provider and the send went out
  without them. Until a file has been downloaded, the draft cannot be sent, and
  your edits wait here without touching the provider's copy.
- **Sync keeps running on networks that block the connectivity check.** The app
  now checks that it can reach your mail servers before it reports that it is
  offline.
- **The chat reads open PDFs reliably.** Some PDFs made the chat turn fail or
  lost letters from words; their text now comes through whole.
- **Asking the chat for the first email you sent gets it.** It used to find
  the right email and then say it had only found the most recent one.

## [0.6.17] — 2026-10-29

### Added

- **Chat reads the open PDF.** With a PDF open in a tab, or selected in the
  Attachments view, the chat answers about that document, and a new
  conversation offers document starters (summarise it, key points/dates/amounts,
  ask about it). A PDF too long for the context window is read in parts.
- **Zoom in the PDF viewer.**
- **Suggested requests** when opening a new chat conversation.
- **Calendar feeds (ICS) for IMAP accounts** (Proton Calendar and others) and a
  calendar panel docked on the right.
- **All accounts in the calendar view**, with a colour per account.
- **OpenAI-compatible AI provider** with a custom base URL.
- **Choose the data folder location** from the app.
- **Star on GitHub** button next to Give feedback.

### Fixed

- A message whose only content is an attachment now sends (Send was enabled
  but did nothing).
- A Gmail account no longer stops syncing for good when a sender's name contains
  `<` or `>`.
- An internal error while syncing no longer stops an account for good or leaves
  the app waiting: a message that cannot be read is skipped, the sync carries on,
  and the error appears in Logs.
- A file dragged onto a composer is attached instead of opening full screen.
- The block-sender dialog closes on confirm and reads well in dark mode.
- The checked email row stays readable in dark mode.

### Security

- Chat and AI prompts handle mailbox text more defensively.
- Dependency updates (tokio, rusqlite).

## [0.6.16] — 2026-10-19

### Added

- **Dark theme.** **Settings → Appearance → Theme** chooses **Light**, **Dark** or
  **System**, which follows the operating system (the default); the onboarding's
  inbox-layout step offers the same choice. The choice survives restarts and
  the window title bar follows it. The sidebar, settings and dialogs keep
  their look. Messages follow the dark theme whenever they can: one that brings
  its own dark styles uses them, a plain message or a light design is adapted
  (with its images intact), and a design that is already dark is left alone.
- **About tab in Settings** with the app version and links to the website,
  the source code and the new GitHub Sponsors page: EmailOps now accepts
  sponsorships. If you find it useful, **Sponsor the project** in Settings →
  About opens the sponsor page.
- **Test a Lens's filters before saving.** **Test** in the Lens settings shows
  how many emails the filters match and the three most recent ones.
- **Not spam.** A conversation filed in Spam offers **Not spam** (also in the
  email row menu): it moves back to the Inbox, its junk flags are cleared and
  the move is written back to the provider.
- **All / Unread toggle on email lists.** **Unread** keeps the conversations
  with any unread message (the unread messages themselves in a flat view).
- **Font and font size in the compose toolbar**, which follows the cursor.

### Fixed

- **IMAP on ports other than 993** (Proton Mail Bridge on 1143, plain IMAP on
  143) upgrades with STARTTLS instead of failing with "record overflow", and
  refuses to continue in clear text if the server declines.
- IMAP sync reuses one session per sync pass and retries failed connections.
- **Linux AppImage:** the webview recovers from COLRv1 color-font crashes, and
  the AppImage now builds on Ubuntu 24.04.
- AI drafts sign with the account's name instead of a "[Your name]"
  placeholder.
- A PDF tab keeps its scroll position across tab switches.
- **Linux: every dropdown follows the theme.** The chat's account and
  conversation pickers, EO Docs' kind and folder selects and the onboarding
  language picker were native `<select>` elements, whose popup WebKitGTK
  paints light whatever the app's theme; they now use the same owned dropdown
  as the rest of the app (native on macOS and Windows, where the popup follows
  the theme).
- Adding a column to a Lens (or editing its prompt) and running the backfill
  again now fills the new column for emails the Lens had already extracted,
  keeping values edited by hand.
- Long values no longer take over the Lens table: they are cut to three lines,
  with **more** to show the rest.
- Forwarding a conversation now carries every message of it, oldest first,
  each under its own forwarded-message header, plus every message's
  attachments. It used to carry only the latest message, so anything that
  reply had not quoted, such as the opening message, was lost.

### Security

- rustls 0.23.46 (RUSTSEC-2026-0346..0349) and quinn-proto 0.11.19
  (RUSTSEC-2026-0338..0342).

## [0.6.15] — 2026-10-08

### Added

- **Chat search filters by priority** alongside intent and topic, so a
  question such as "urgent promotions" finds the matching mail.
- **Signed downloads.** Windows installers are code-signed, and each release
  publishes GPG-signed SHA256 checksums for the Linux packages; the install
  docs explain how to check them.
- **The CUDA build says when it cannot find CUDA**, with a link to the
  toolkit download, instead of silently running AI on the CPU.
- **Smart filters write their query into the search box.** Clicking a filter
  replaces the search with its query (`tag:priority=urgent`, `from:`, …),
  right-click adds it to the current one, and a filter applies inside the
  view you are in. New `domain:` and `ext:` search operators.
- **"Show more" in smart-filter groups** with more than ten values.

### Fixed

- **Reply from another account.** A reply can be sent from a different
  account than the one that received the email, and is queued with its draft.
- **Replying to a note to self** prefills **To** and **Reply All**.
- **The All-accounts view is faster**: sidebar stats refresh only for the
  account that synced, and idle syncs skip the refresh.
- **Adding a Gmail category downloads its existing mail**, not only mail that
  arrives afterwards.
- **Drafts with no recipients yet are saved to the provider.**
- **Long notifications wrap** instead of being cut off.
- **The chat's priority filter only returns mail at that priority.** Asking
  for urgent mail in a week with none says so, instead of listing other mail.
- **Chat summaries read the whole thread**, first message included.
- **Chat links open the email they point at** and show as chips, also on
  IMAP accounts.
- **A new chat puts the cursor in the input.**
- **Smart filters and the search box list the same threads**, sorted by their
  latest activity, and junk stays out of sender and domain filters.

### Security

- **Ollama endpoints off this computer must use HTTPS**; plain HTTP is
  allowed only for localhost.
- **Windows hardening**: a restricted DLL search order, Control Flow Guard,
  an `asInvoker` manifest, and download names that always stay inside the
  Downloads folder. Linux builds link with full RELRO.
- **Dependency updates**, including fixes for two advisories in frontend
  dependencies (`source-map-js`, `sprintf-js`).

## [0.6.14] — 2026-10-06

### Added

- **EO Docs (experimental, on by default).** Write documents and spreadsheets
  together with other EmailOps users with no cloud in between: every change
  travels as an ordinary email and each copy merges what arrives. Folders,
  change history, search, undo/redo, sheet formulas (`SUM`, `AVERAGE`, `MIN`,
  `MAX`, `COUNT`) and filters, import from Word and Excel, save as PDF, and
  **From EO Docs** in the composer to attach and share a document. Sheets are
  basic for now (text, numbers and five formulas), and a note above each sheet
  says so until you close it. Turn it off in **Settings → EO Docs**.
  [Watch the EO Docs video](https://getemailops.com/videos/eodocs).
- **Archive, star and mark as unread**, from the reading pane, the row menu
  and the list, written back to Gmail, Outlook and IMAP. **Starred** and
  **Archive** views in the sidebar.
- **Multi-select and bulk actions.** Tick rows to archive, snooze, delete,
  mark as read or unread, star or move them at once; archive and delete show
  **Undo** for 6 seconds. The next conversation opens after archiving,
  deleting or snoozing (configurable in **Settings → Appearance**).
- **Snooze** a conversation until later today, tomorrow, this weekend, next
  week or a date you pick; it comes back to the top of the inbox, unread.
- **Undo send and scheduled send.** Sent mail waits a few seconds with
  **Undo** (configurable, 10 s by default); **Schedule send** queues it for
  later. Waiting messages are listed under **Scheduled**.
- **Per-account signatures** in every composer, with images and **Import from
  Gmail**. AI drafts leave the sign-off to the signature.
- **One-click unsubscribe and block sender.** Blocked senders are listed in
  **Settings → Junk → Blocked senders**.
- **Desktop notifications for new mail**, per account, with an option to hide
  the sender and subject.
- **A preview card follows the pointer** while you drag an email to a
  folder.
- **Keyboard shortcuts** following Gmail's, with a `?` overlay listing them;
  toolbar tooltips show each action's key.
- **OpenRouter chat** with streaming and tool calls, a context budget for
  remote models, and an OpenRouter embedding model for semantic search.
- **What's new after an update.** The first time you open EmailOps after
  updating, a dialog shows the release notes in your language.

### Changed

- **Read state and deletions sync both ways with IMAP and Outlook**, and
  Gmail changes are followed through the History API.
- **The chat prompt fits the context window**, so long conversations no
  longer overflow small local models.
- **The AI backend is changed in Settings only**, and EmailOps asks before
  a change that would stop AI work in progress or re-index your mail.
- **Tables and safe inline styles survive** the compose editor and outgoing
  HTML.
- **Large Outlook attachments** upload through upload sessions.
- **The update notice comes back.** Closing the "new version available"
  notice hides it for 24 hours; it returns until you install the update.

### Security

- **Attachments that can run code ask for confirmation** before opening, and
  saved attachments carry the system's quarantine flag.
- **Commands that act on a record by id check it belongs to the account**,
  including the outbox, so one account can never send another's draft.
- **Draft HTML is sanitized** on save and before sending; remote background
  images stay blocked while remote content is off.
- **The data folder is readable by your user only**, account credentials are
  wiped from memory after use, and meeting reminders show the title only if
  you opt in.

### Fixed

- **The inbox is fast again on large mailboxes.** Listing conversations no
  longer re-reads the whole account to mark starred threads, and pages far
  down the inbox load as quickly as the first.
- **The inbox keeps its scroll position** when the next page of mail loads,
  instead of jumping back to the conversation you last opened.
- **Mail is never re-sent** after a provider error, and a draft with unsaved
  edits is never dropped on sync.
- **IMAP sync**: the `\Seen` flag maps to read state, mail is re-keyed when a
  folder's UIDVALIDITY changes, IDLE reconnects and catches up, and truncated
  sync windows finish.
- **Archived mail stays in sender, domain and tag filters**, and tag counts
  exclude junk like the list does.
- **The chat and research honour Cancel** at every step, and the embedded AI
  recovers if its inference thread dies.
- **Search** handles operators, symbol-only keywords and same-second ties
  correctly.
- **"What was this vendor billing me?"** finds the invoice: when the chat
  filters by your own address as the sender, it is told that only searched
  mail you sent, and searches again without it.
- **The `#` shortcut deletes on keyboards that type it with Option or AltGr**
  (a Spanish Mac, for one); any symbol shortcut now works however your
  layout types it.
- **Escape no longer takes the window out of full screen.**
- **Inbox holes left by an interrupted catch-up sync are filled**: each
  account lists its whole inbox once and downloads what is missing.
- **Mail that keyword search could not find is indexed**: a one-time repair at
  startup adds stored emails the search index had skipped.
- **Dragging a checked row moves only what Move could move**, and a selection
  spanning several accounts or Sent falls back to the dragged email.
- **A search covers every inbox tab**: while it is active the tabs show All
  and are disabled.

## [0.6.13] — 2026-10-06

Withdrawn the same day (slow inbox on large mailboxes, scroll jumping back to
the top). Everything it contained ships in 0.6.14.

## [0.6.12] — 2026-09-29

### Added

- **Chat skills (experimental, off by default).** Save a procedure the chat
  should follow for one kind of request as a `SKILL.md` in a folder under the
  data folder. Turn them on in **Settings → AI Skills**; a **Skills** view in
  the sidebar lists them with a switch each and edits, creates and deletes
  them. The chat applies a skill when its description matches your question,
  when the assistant loads one, or when you start a message with `/name`
  (typing `/` suggests your skills). The reasoning trace shows which skill a
  turn followed.
- **Suggested attachment rules.** EmailOps spots recurring document
  attachments (monthly invoices, receipts) and offers rules for them, which
  you can review or dismiss. Attachment rules now also collect from Sent and
  filed folders, not only the inbox.
- **`/clear` in the chat** starts a new conversation without calling the model.
- **The research estimate shows the search it ran**, even when it found
  nothing, and lists only the filters that bound the set.

### Changed

- **OpenRouter never routes your mail to providers that train on it.** Every
  chat and embedding request asks OpenRouter to exclude providers that collect
  data; zero data retention is an opt-in switch in the OpenRouter settings. A
  model no compliant provider serves fails with an error naming it.

### Security

- **Google sign-in uses PKCE.** Adding or re-authenticating a Gmail account
  now sends a PKCE (S256) challenge, so an intercepted authorization code
  cannot be exchanged by another app.
- **Removing a Gmail account revokes EmailOps' access at Google.** Before,
  the tokens were only deleted locally and access stayed granted until you
  removed it in your Google Account. If revocation fails, the Logs panel
  says how to remove it by hand.
- **Bulk-downloading attachments can no longer write outside Downloads.** A
  crafted attachment filename containing `../` or an absolute path is now
  reduced to a plain file name, as single downloads already were.
- **The main password is throttled.** After five wrong attempts the lock
  screen waits 30 seconds, doubling up to 15 minutes, and restarting the app
  does not reset the count.

### Fixed

- **Lens columns whose key contains a quote** no longer break sorting,
  filtering or the column-value list.
- **Signing in to Gmail no longer times out during Google's consent
  screens**, and a callback that arrives just after the browser connects is
  no longer dropped.
- **"Sign in again" retries a failed account add** instead of doing nothing or
  re-authenticating another account, and a failed add no longer leaves an
  unhandled error behind.
- **Removing an account while it syncs** no longer logs spurious errors or
  leaves the inbox spinner running.
- **AI drafts render bold text** instead of showing the asterisks.
- **Composing with inline images** no longer warns about unfilled
  placeholders, and a long reply no longer hides the thread it answers.
- **Date windows in chat and research include their last day**, and a window
  ending today includes today's mail.
- **Bracketed `email://` citations in answers become links.**
- **Mail you received keeps the chat's category scope.**
- **Research no longer returns nothing** when a semantic query met a sender
  filter.

## [0.6.11] — 2026-09-27

### Fixed

- **Windows: the app no longer crashes when a sync starts.** 0.6.10 closed
  with a stack overflow (`0xc00000fd`) as soon as an account began syncing,
  and when sending a reply or a new email. Queued work no longer inflates the
  stack, and the Windows app now reserves the same 8 MiB main-thread stack as
  macOS and Linux.

## [0.6.10] — 2026-09-25

### Added

- **Research mode in chat.** A per-message toggle reads every email that
  matches a question, in batches, instead of the handful of sources a normal
  answer uses. It estimates the size first and asks before a large run, can be
  stopped, re-researches when you correct it, and answers counts and lists
  exactly, with a link to each matching conversation. Also available from the
  CLI.
- **Create a Lens from chat.** Ask for one ("track my suppliers' invoices with
  amount and date") and the Create Lens form opens with the fields filled in,
  for you to review and save. The chat never creates it by itself.
- **Steer AI reply drafts.** Drafts are written from what the thread actually
  says up to the message being answered, in your own voice, and you can tell
  the draft what to say.
- **Lens improvements.** Lenses can scope custom IMAP folders; a new
  contact-form template; Excel-style column filters and sorting by date; each
  run's errors in a row of their own. Creating a Lens asks whether to build it
  with the chat or by hand.
- **Reopen the chat from any view.** A collapsed chat leaves a slim rail on
  the right edge.
- **Cancel a running chat turn.**
- The status bar shows long-running AI work.

### Changed

- **Lenses are on by default** and no longer marked experimental. Turn them off
  in Settings → AI Lenses.
- "Emails with X" searches mail both from and to X.
- The chat takes the open Lens as context and leaves out unrelated sources.
- Calendar questions without a date range also list the past 7 days.
- The error shown when an account's sign-in cannot be refreshed is clearer.

### Fixed

- **Search from All accounts covers every account.** The busiest account no
  longer fills the results, each hit shows its account, and the selected
  category tab no longer narrows the search.
- **Email text stays readable with macOS in dark mode.** Newsletters with
  dark-mode styles no longer show white text on the white reading pane.
- Chat state is kept when leaving a running turn or reloading accounts, and
  switching account or conversation drops a pending research.
- A Lens whose columns are all optional retries extraction when a column comes
  back empty, and values the model keyed by column label are read.
- **The AI no longer throws away what an email is about.** Quoted text,
  signatures and repeated paragraphs are left out only when an earlier
  message of the same conversation already contains them. Forwards (with or
  without a note, Apple Mail's included), quotes of mail that was never
  synced, contact-form notifications and a first signature now reach the
  chat, drafts, Lenses, Tasks and Memory whole, so Lenses fill in a form's
  sender again. Replies in French and German, and bodies some clients wrap
  in `<pre>`, are recognised as replies.
- **"The first email I sent" finds the first one.** Oldest-first searches ranked
  a conversation by its latest reply, so a thread started months ago and
  answered yesterday was skipped.
- Semantic search no longer fails on large mailboxes.
- AI providers report when a reply was cut at its output limit.
- The installation guide explains the Windows SmartScreen warning.

## [0.6.9] — 2026-09-22

### Added

- **Ask the chat about EmailOps itself.** Questions about the app ("how do I
  add an account?", "what are Lenses?") are answered from the guides bundled
  with the app, with a link to the section used. The chat only draws on the
  guides for questions about the app, never for questions about your mail.
- **Show a chat answer's emails in the list.** A "Show in email list" button
  under an answer puts exactly the emails it cites into the email list.
- **New search operators.** `id:` finds one email by id and `tag:` filters by a
  classifier tag. Long result sets page through instead of being cut off.

### Changed

- **Chat cites emails by link.** Answers link the email a fact comes from
  instead of numbered `[n]` sources, and the sources listed under an answer are
  the emails the chat's tools actually returned.
- **Chat searches rank by tag instead of filtering on it.** A single wrong
  classifier tag no longer hides an email from the chat, and the answer says
  when a filter could not reach some matches.
- **The reasoning panel reads in order.** Every step of a chat turn is shown in
  the order it ran, and the route row says in words what was decided.
- **Faster follow-up questions on the embedded model.** The query planner's
  fixed prompt stays decoded between calls, so it is not re-processed on every
  question.
- **Newly added accounts sync first.** Small accounts are processed whole
  before the daily AI limit applies, and a busy mailbox no longer starves an
  account that was just added.
- **Spam is followed both ways.** Moving mail into or out of Spam (including
  Gmail's "Not spam") in the provider's own client is reflected locally, and
  Spam is rechecked every 7 minutes instead of 15.

### Fixed

- **IMAP sync no longer marks every message as read on the server.** Bodies
  were fetched in a way that sets the read flag, so syncing marked every
  downloaded message as read on your phone, webmail and other clients. Gmail
  and Outlook were not affected.
- **Replies stay in the thread they answer**, and are addressed the way each
  provider expects.
- **The IMAP account address is kept separate from the server login**, so an
  account whose login is not its email address sends and shows the right
  address.
- **Turning AI off turns it off everywhere.** Lenses still ran extraction with
  AI switched off — with OpenRouter selected, that sent mail content off the
  machine. The switch is now enforced for every AI call.
- **Remote images stay blocked in every email preview.** The previews in
  Tasks, Memory and Lens rows loaded remote images (tracking pixels included)
  regardless of the privacy setting; they now follow it and the trusted-sender
  list like the reading pane.
- **Every one-way action can be undone.** Privacy settings list your trusted
  senders with a way to revoke each one; the OpenRouter panel shows spend
  against your budget with a reset; excluded Lens rows can be shown and
  included again.
- Re-downloading an email no longer wipes what was attached to it — tags,
  junk verdict (including a "not junk" override), Lens rows, chat citations and
  embeddings. Sending a message no longer does the same to its synced copy in
  Sent.
- Gmail batch responses are matched to their requests by Content-ID, not by
  position.
- The offline banner no longer stays on while sync is working.
- The inbox refreshes again after jumping to an email from chat.
- Settings panels no longer flicker or reset resized text boxes while a sync
  is running.
- Narrow compact email rows keep the subject visible.
- Local models: malformed tool calls with a `name=` key or arguments wrapped in
  a one-element array are repaired; "no-think" priming is chosen from the
  model's architecture.

### Security

- Removed the vulnerable `extract-zip` from the dependency tree; Tauri updated
  to 2.11.6, ammonia to 4.2.0.

## [0.6.8] — 2026-09-15

### Added

- **Tag Board view.** A new entry under Views lays the classified tags out as a
  grid: pick Company, Priority, Intent or Topic and every tag value becomes a
  block listing its threads — one block per account in All accounts. Each
  thread appears once, under the tag of its newest classified message. Blocks
  are ordered by how much attention a tag actually gets (replies and reads,
  weighted towards recent mail; promotions and notifications last), and the
  sidebar's smart filters now follow the same order. The board narrows by
  time range, Gmail category, tag search and the inbox's "Hide junk" switch;
  blocks can be dragged into a remembered order or hidden, with the next tag
  moving up to take a hidden one's place. Cards carry the inbox row's ⋮ menu,
  and the reading pane gained a chat icon that opens a conversation with the
  shown thread as context.

- **Forward an email.** A Forward button sits next to Reply and Reply All. The
  draft opens with no recipients, a `Fwd:` subject that does not stack an
  existing prefix, the usual forwarded-message header in your language, the
  original text and the original attachments (up to 20 MB in total; anything
  left out is named in the output panel). It goes out as a new message, so the
  recipient's client does not file it into a conversation they were never in.
- **Your name on the mail you send.** Mail sent through Gmail and IMAP/SMTP
  carried a bare address, so recipients saw no sender name. The account name
  now goes into the From header, and Account settings has an editable sender
  name. Gmail accounts take their name from Gmail's send-as setting; accounts
  connected earlier pick it up on their next sync, without replacing a name
  you set. Outlook is unchanged: Microsoft sets the sender from the mailbox.

### Changed

- **Summaries of an exchange read the whole conversation.** Chat search returns
  one row per thread, so "summarise my exchange with …" could be answered from
  the latest message of a six-message thread. Each result now says how many
  messages its thread holds, and the chat reads the thread when the answer
  needs it.
- **The chat knows which mail you have read.** Asked for the oldest unread
  email, it answered from reply state and could name one you had read. Search
  now filters by read state and marks unread mail.
- **With an email open, the chat can still search your mailbox.** Every
  question was grounded in the open thread with no search available, so "what
  mail do I have today?" was refused. The open email now rides along as
  context: questions about it are answered from it, and mailbox-wide questions
  use the tools.
- **Chat dates follow your local day, and its links point at the right email.**
  "Today", date ranges and message dates are your local day; answers built from
  retrieved mail link the email they cite; and a plain lookup can no longer
  save a draft.
- **Local models' malformed tool calls are repaired instead of rejected.** A
  dropped arguments key, quoted values or arguments nested under an extra key
  used to fail the search; a repeated call now ends the round instead of
  looping.
- The EmailOps link in the footer of sent mail carries `utm_source=email_footer`.

### Fixed

- **The sender shows when a message has no display name.** A From header with
  only an address synced over IMAP with an empty name, leaving the inbox row,
  the thread and the preview blank. They now show the address.
- **Compose and reading pane.** A typed recipient that has not become a chip yet
  counts in the tab composer; the inbox header shows one chat button instead of
  two; the subject stays visible in the full-width reading pane.

### Security

- **rustls 0.23.45** fixes RUSTSEC-2026-0285 (TLS 1.3 handshake messages
  accepted across encryption level boundaries) in the TLS library behind every
  HTTPS connection the app makes.

## [0.6.7] — 2026-09-09

### Added

- **Reading and deleting mail now reaches Gmail itself.** Marking a message read
  or deleting it only ever changed EmailOps' local copy, so a message you had
  read here stayed unread everywhere else, and a deleted one stayed in your
  inbox on the web and on your phone. Both now push to the account. Deletes go
  to Gmail's Trash, so they stay recoverable there for 30 days. Reading stays
  instant and works offline; the account catches up in the background.
- **The recommended chat model now follows your hardware.** The badge in
  onboarding was fixed when the catalog was written, so an 8 GB laptop and a
  64 GB workstation were both pointed at the smallest model — and since the
  picker pre-selects the recommendation, that was also the model you continued
  with. It now suggests the largest model the machine can carry comfortably,
  from system RAM or from a discrete GPU's memory when one can hold the weights.

### Fixed

- **Changing an account's sync time frame takes effect immediately.** Picking a
  narrower range only wrote it to the database; the sync already running kept
  walking the old one — and for IMAP, which syncs on new-mail notifications,
  "already running" could mean "until new mail happens to arrive". An account
  set to "last 7 days" kept pulling years of history, across restarts. The run
  in flight now stops at its next batch boundary, keeping what it has already
  downloaded, and a replacement starts on the new range.
- **Widening the range reaches Sent, Spam, Trash and custom folders again.**
  Those mailboxes record how far back they have been swept, which stops being
  true when the range widens. The marker is now cleared by the next sync, where
  the run being replaced can no longer write it back.
- **Mail appears while a large first sync is still running.** The sync listed
  every page of your history before downloading anything, which on a big
  mailbox is minutes of an empty inbox behind a spinner. It now downloads each
  slice as it goes, so mail arrives within seconds and the full history still
  finishes in one run.
- **A message with no date no longer cuts a mailbox's history short.** Mail
  providers occasionally report no usable received time. Stored as 1970, such a
  message convinced the backfill it had reached the beginning of that mailbox
  and marked it complete, hiding everything older for good. Affected installs
  repair themselves on the next sync.
- **Mail in a category you sync is no longer hidden from the inbox.** Choosing
  to sync Promotions downloaded and stored it, then filtered it out of the list
  by a default nobody had chosen. Category tabs also went missing when picked
  during onboarding, and were unreachable past the fourth one in a narrow list
  pane.
- **Drafts edited elsewhere show up without waiting for a sync.** A draft
  changed in Gmail was pulled into the database correctly, but the Drafts screen
  kept showing the snapshot it read when you opened it. It now refreshes when a
  sync completes, and checks the account when you open the Drafts list or a
  draft itself.
- **Oversized secrets no longer fail to store on Windows.** Values beyond the
  platform credential limit are split across chunks instead of being rejected.

### Changed

- **Faster first sync.** Messages are fetched a chunk at a time over a single
  connection rather than one at a time — for IMAP that removes a full
  connection and login per message, which also stops servers that limit logins
  from refusing connections mid-sync. The fixed pause between batches is now
  derived from each provider's own published limit instead of one conservative
  value for everyone.
- Password hashing moved to argon2 0.6. Existing passwords keep working — the
  stored hashes remain valid and are unchanged.
- Daily release metrics now archive repository traffic alongside download
  counts.

### Security

- Updated the `h2` HTTP/2 library to 0.4.19, picking up the fix for
  RUSTSEC-2026-0258.

## [0.6.6] — 2026-08-14

### Added

- **Chat panel docked on the right** — a resizable chat alongside the inbox, in
  addition to the full-page view. With an email open the panel offers that
  thread as context via a removable chip, and answers from it instead of
  searching. The context applies to one turn and is never saved onto the
  conversation, so you can move between emails inside a single chat.
- **Chat shows which account it is answering from, and lets you change it.**
  Chat searches one account at a time. A picker in both the docked panel and the
  full-page view names that account and switches it. Each account keeps its own
  conversation for as long as the app is open, so moving between them returns
  you to where you were instead of a blank chat.
- **Every calendar of an account, each in its own colour** — previously only the
  primary calendar was fetched, so a calendar shared with you was invisible in
  EmailOps while visible in Google/Outlook. All calendars now sync, tinted with
  the colour the provider gives them, and each can be hidden or shown from the
  legend above the grid or from Settings → Calendar.

### Changed

- **The chat panel is docked open by default.** Closing it still sticks.
- **"Chat" in the sidebar opens the full-page chat view** instead of toggling
  the docked panel. The panel has its own close button, and the new-chat icon
  beside the inbox reopens it.
- **Choosing an account keeps mail and chat in step.** Selecting a single
  account in the sidebar points chat at it, and changing chat's account moves
  the mail list to match — except in "All accounts", which stays as you left it.
- **One macOS download for every Mac.** The separate Intel build is retired; the
  universal download launches on both Apple Silicon and Intel.
- **Embedded local AI is no longer offered on Intel Macs.** Its GPU kernels
  require Apple Silicon, so on Intel it now says so up front and points at
  Ollama or OpenRouter, instead of failing mid-answer with a decode error.

### Fixed

- **The app crashed on quit** for anyone using the embedded local AI. Quitting
  produced a macOS crash report every time because the AI runtime was still
  loaded as the process exited. It now shuts down cleanly. The standalone
  `emailops-cli` was affected the same way.
- **Asking about the open email searched the whole inbox instead.** With an
  email open and its context chip showing, a question like "summarise this
  email" could answer "you haven't said which email you mean" and then
  summarise unrelated threads — whenever the open email belonged to a different
  account than the one the chat was running on, which is the normal case in the
  "All accounts" view. When context genuinely cannot be used, the app now says
  so rather than silently answering from search.
- **An answer still being written is no longer lost** if you switch account or
  conversation while it generates. Coming back showed an empty reply with no
  sign anything was still running, and only a second visit revealed the answer.
  The reply and its progress now come back with you.
- **Asking about an email from another account now says so.** In "All accounts"
  you can be reading an email from one account while chat answers from another.
  Chat now names the account that email belongs to and offers to switch, rather
  than quietly answering from the wrong mailbox.
- **Calendar questions in chat could not reach your calendar.** "What's my next
  meeting?" (or the Spanish equivalent) was answered from email instead, since
  nothing routed calendar wording to the calendar. Phrasings that happened to
  include a date word worked by accident; the rest did not.
- **Internal tool names leaked into answers** — a reply could end with a stray
  `list_calendar_events` line.
- **"Generate with AI" disappeared when the compose window was maximised.**
- **A blank gap above the inbox rows after closing an email.** Going back from
  an email left the list looking empty, with a few rows stranded at the bottom
  edge, until you scrolled. An earlier fix restored the scroll position but not
  the list's own idea of where it was, and hiding the list also made every
  visible row measure as zero-height. Both are now handled, so the list comes
  back exactly as you left it.
- **A background sync no longer throws away the pages you had loaded.** Scrolled
  a long way down, a sync could snap the list back to the first 50 messages
  underneath you.

### Security

- Updated `dompurify` (3.4.13), which sanitises email HTML — the advisory covers
  an XSS via a subtree left executable after a hook is removed, the exact
  pattern EmailOps uses.
- Updated `js-yaml` (4.3.1) and `nanoid` (3.3.18), both denial-of-service
  advisories in build-time tooling.
- Updated `postcss`, `undici` and `brace-expansion` for known advisories.

## [0.6.5] — 2026-08-03

### Added

- **Linux and Windows releases** — `.deb`/`.AppImage` for Linux, `.msi`/NSIS
  installer for Windows, both with optional GPU acceleration via Vulkan
  (auto-detects a compatible driver, falls back to CPU otherwise).
- **Windows CUDA build** — an additional NVIDIA-only download for users who
  specifically want it; Vulkan remains the recommended default since it
  covers more hardware.

### Fixed

- **Security:** stopped sending the stored IMAP password to the frontend
  process; malformed stored password hashes are now rejected instead of
  silently accepted.
- **Security:** block remote media and unsafe URL schemes in untrusted email
  content.
- OAuth account connection no longer hangs indefinitely after the browser
  opens.
- Calendar sync no longer treats a rate-limited retry response as success.
- Fixed dropdown popup styling and positioning issues on Linux and Windows.
- Fixed a blank band appearing above inbox rows after returning from an
  email.

## [0.6.4] — 2026-07-24

### Fixed

- **Gmail sync respects Google's rate-limit window**: when Gmail says
  "retry after \<time\>", sync stops retrying, pauses that account's requests
  until the window reopens, and resumes on the next scheduled sync —
  previously each operation burned six rapid retries against the exhausted
  quota and flooded the log with warnings.

## [0.6.3] — 2026-07-24

### Added

- **Calendar view** with provider sync, invites, and reminders.
- **Unified "All accounts" inbox** across enabled accounts.
- **IMAP custom folder sync and in-app folder management** — create, rename,
  delete, and move folders (including drag-and-drop), with localized folder
  detection.
- **New-release notifications** via a sticky toast and sidebar link.
- **Attachment downloads to the Downloads folder** with a "Show in Finder"
  toast.
- **In-thread search and pinch-zoom** in email bodies.
- **Sent emails appear instantly** via optimistic local insert.
- **App version and commit SHA** shown under the sidebar logo.
- **Homebrew distribution** — install via the `emailops/homebrew-tap` cask.

### Fixed

- **Send and account-save errors are surfaced** instead of being silently
  hidden.
- **Chat answers that contradict tool results are retried.**
- **Keychain secrets consolidated into one vault item**, reducing keychain
  prompts.
- **Sync error banner shows which account is failing.**
- **Email row menu flips above the button** when near the viewport bottom.

### Changed

- Dependency bumps to latest compatible versions.

## [0.6.2] — 2026-07-09

### Fixed

- **Chat no longer returns empty replies or "can't access your mailbox"
  refusals on long analytical prompts**: degenerate tool calls are repaired
  (filterless searches get the question's verbatim address, id-less body reads
  walk the search results), mangled sender addresses are auto-corrected on
  empty results, and malformed tool-call syntax (flattened args, trailing
  braces, missing closing tags) is tolerated.
- **Empty final answers now retry with tool-call salvage** and, as a last
  resort, show a localized rephrase hint instead of a blank bubble.
- **Chat input auto-grows with the message** instead of a fixed 2-row height.

## [0.6.1] — 2026-07-08

### Added

- **Give feedback button** in the sidebar — opens a pre-filled email
  (general feedback / bug report / idea) to hello@getemailops.com in the user's
  chosen UI language, with the app version, OS, and active AI provider/model
  auto-filled into a "technical info" line.
- **Draft-with-AI button in compose** — generates a draft from the recipients,
  subject, and notes, honoring the configured output language.
- **Compose + provider drafts with Gmail / Outlook sync** — drafts saved locally
  push to the provider on save and pull back on sync.
- **Qwen 3.6 35B A3B** and **Qwen 3.5 4B Q8** chat models added to the local
  catalog.
- **Configurable embedded context window (`n_ctx`)** for the llama.cpp runtime.
- **Model-backed query planner** with oldest-first email search.
- **Styled CLI terminal output** plus run-scoped prompt overrides.

### Fixed

- **Chat category scope no longer widens beyond the current selection.**
- **Raised the `get_email_body` cap to 16,000 characters** so long emails are no
  longer truncated for the model.
- **Chat model selection from the CLI is honored** (`/model` and `--model`).
- **Sync re-extracts attachments** that were missed at their original sync time.

### Changed

- **Hardened chat**: no-think fast path, tool-call salvage, and planner dates +
  trace surfaced in the reasoning trace.

### Security

- Patched 5 RustSec advisories via dependency bumps:
  - **ammonia** 4.1.2 → 4.1.3 — mXSS via MathML `annotation-xml` encoding strip
    (RUSTSEC-2026-0193). ammonia is the email-HTML sanitizer, so this is
    directly relevant.
  - **plist** 1.9.0 → 1.10.0, pulling **quick-xml** 0.39.4 → 0.41.0 — quadratic
    parse time on duplicate attributes + unbounded namespace-declaration
    allocation (RUSTSEC-2026-0194 / RUSTSEC-2026-0195, both high).
  - **quinn-proto** 0.11.14 → 0.11.16 — remote memory exhaustion from unbounded
    out-of-order stream reassembly (RUSTSEC-2026-0185, high).
  - **crossbeam-epoch** 0.9.18 → 0.9.20 — invalid pointer dereference in the
    `fmt::Pointer` impl (RUSTSEC-2026-0204).

## [0.6.0] — 2026-06-16

### Added

- **Headless CLI (`emailops-cli`)** — power-user / agent command line over the
  same `services::*` entry points the desktop app uses. One-shot mode for
  scripting plus an interactive REPL. A signed universal binary now ships
  alongside the app DMG, with a dedicated user guide under `docs/`.
- **Reusable llama.cpp KV cache across chat turns.** Chat prefill drops ~50%
  on follow-up questions; cache reuse and prefill latency are surfaced in the
  reasoning trace.
- **File attachments on email replies.**
- **Compose opens directly from `mailto:` links** in email bodies.
- **Classification uses the main AI model.** Drops the per-feature override
  that forced a llama.cpp runtime swap on every background classification.
- **`classify --id <ID>`** CLI flag for targeted single-email reclassification,
  with the full result (priority / intent / topic / confidence / method)
  returned in the response.

### Fixed

- **"AI returned empty response for classification" on Qwen 3.5.** One-shot
  completions now prime Qwen 3 family models with the canonical
  `<think>\n\n</think>` block, so they skip the unbounded reasoning span and
  emit JSON directly. Confirmed on 10 real-inbox emails: 100% success at
  ~1.8 s avg (was 30% at ~8.3 s avg before the fix).
- **Release builds compile warning-free again.** Dev-only trace formatters
  are now `#[cfg(debug_assertions)]`-gated alongside their call sites.
- **Frontend CI.** `@biomejs/cli-darwin-x64` moved to `optionalDependencies`
  so Linux `npm ci` no longer fails with `EBADPLATFORM`.

### Security

- Patched 5 npm advisories (2 high, 2 moderate, 1 low):
  - **vite** 8.0.14 → 8.0.16 (Windows NTLMv2 hash disclosure via launch-editor
    + `server.fs.deny` bypass on Windows alternate paths).
  - **dompurify** 3.4.7 → 3.4.10 (Trusted Types policy survives `clearConfig`
    + `SAFE_FOR_TEMPLATES` bypass inside `<template>`).
  - **js-yaml** → 4.2.0 via npm `overrides` (merge-key quadratic-time DoS).
  - **esbuild** → 0.28.1 via npm `overrides` (Deno-only NPM_CONFIG_REGISTRY
    binary integrity bypass; not exercised by our Node-only build but pinned
    for cleanliness).

## [0.5.2] — 2026-06-08

### Added

- **Gemma 4 12B Instruct** is available as a local chat model (replaces Gemma 3
  12B; runs in 16 GB+ RAM).
- **Per-tool chat status labels** show which tool the assistant is running.
- **Live assistant prose** now streams during the tool-calling round instead of
  appearing only after the tools finish.

### Fixed

- **Latest email by sender** now returns the newest message regardless of Gmail
  category — an `updates`-category newsletter no longer hides behind an older
  `primary` email for an explicit "last email from X" query.
- **Reasoning and tool-call markup no longer leak into chat answers.** Gemma
  `<|channel>` / `<|tool_call>` and Qwen `<think>` spans are stripped from
  user-visible output, including mid-stream.
- **Startup no longer aborts opaquely**, and local backups no longer grow
  unbounded.
- **Reasoning "Flow" panel** is unified, tool ordering is corrected, and prompt
  status is shown.
- **Thread-bound chat** drafts real emails, dedupes chip warnings, decodes HTML
  entities, and no longer clips conversation context.
- **Full-width layout** closes the open email when switching views.
- **Email footer** no longer clips, and list/sidebar render bugs are fixed.
- **Sent view** shows sent copies, and the EmailOps footer is localized.

## [0.5.1] — 2026-06-01

### Fixed

- **Case-insensitive `from:` search.** Sender-address searches now match
  regardless of the casing used in the query or the stored address.
- **PDF attachment previews render** instead of opening a blank tab.
- **Send with a typed-but-untokenized recipient.** Composing now sends even
  when the recipient address was typed but not yet converted into a chip/token.
- **Account setup ordering.** The account row is now inserted before its
  credentials are stored, avoiding a setup failure during account creation.

### Changed

- **Stable release DMG names.** Release builds publish a versionless
  `EmailOps-macos.dmg` so the GitHub `latest` download link is permanent.

## [0.5.0] — 2026-05-29

First public release, re-released with the multi-language UI and AI language
preference updates. Source history was squashed prior to publication; commits
with hashes before this release exist only in the private archive.

### Added

- **Multi-language UI (i18n).** EmailOps now ships in **English**, **Spanish**,
  **French**, and **German**. The UI language is auto-detected from the OS
  locale on first launch and falls back to English when the system locale is
  not one of the four supported languages. Override it any time in
  **Settings → Appearance**.
- **Decoupled AI output language.** A new dropdown in **Settings → AI**
  controls which language the assistant replies in. The default is
  **"Same as UI"** — pick a specific language only if you want the AI to
  always respond in (for example) English while keeping the UI in Spanish.
  The legacy Portuguese / Italian / Catalan options have been removed (they
  were never fully supported elsewhere in the product).
- `get_system_locale` Tauri command used by the frontend bootstrap to
  pick a sensible default when `ui_language` is unset.
- Multi-account **Gmail** sync (OAuth via PKCE; tokens stored in the OS keychain).
- **Outlook / Microsoft 365** sync via Microsoft Graph OAuth.
- **IMAP / SMTP** support with presets for iCloud, Yahoo, Fastmail, Outlook,
  and ProtonMail Bridge (plus arbitrary custom servers).
- Local-first storage: emails, threads, attachments, and embeddings in SQLite.
- **Sandboxed email HTML rendering** in a null-origin iframe, with a
  DOMPurify-based sanitizer that preserves `<style>` blocks and inline CSS
  while blocking `javascript:` / `expression(...)` / data-URL HTML/SVG payloads.
- **Remote-content gating** per sender (load-images banner with persistent
  trusted-sender allowlist).
- **AI provider abstraction** with embedded **llama.cpp** (default), local
  **Ollama**, and remote **OpenRouter** backends.
- **Semantic search** powered by `sqlite-vec` and configurable embedding models.
- **AI classification** (priority, intent, topic, company) with rule-based
  short-circuits.
- **Lenses**: saved scopes that combine search + filter + classification.
- **AI draft generation** using persona + thread history.
- **Rich-text compose** with inline images.
- Background **task queue** (separate `ai_queue` and `db_queue` so a long
  AI job cannot starve lightweight DB work).
- Tauri 2.x desktop bundle (macOS `.app` + `.dmg`).

### Changed

- **AI output language default flipped from Spanish to English.** Existing
  installs that previously had no `ai_output_language` preference set were
  implicitly defaulting to Spanish; that default is now English. Users who
  prefer Spanish output can re-select it under Settings → AI. Saved
  preferences are honoured — only the previously-implicit default changes.
- Backend AI services (classification, chat, memory extraction, task
  extraction) now resolve the AI output language through a single
  `services::i18n::resolve_ai_language` helper instead of duplicating the
  preference-read logic. The chain is:
  `ai_output_language_v2` → legacy `ai_output_language` → `ui_language` →
  English default.
- Eval rubrics and judges no longer assume Spanish-only mailboxes. The
  shortcuts language heuristic now scores stop-word ratios for English,
  Spanish, French, and German; the agent-search LLM judge is no longer
  primed with "most emails are in Spanish".

### Security

- Production CSP enabled in `src-tauri/tauri.conf.json`.
- Dev-only plaintext token storage gated behind `cfg!(debug_assertions)`.
- OAuth state validated on every callback; the local listener tolerates
  malformed requests without crashing.
- Sync errors fail loudly rather than masquerading as "already processed".

### Known limitations

- Bundle is currently macOS-only; Windows and Linux targets are planned.

[Unreleased]: https://github.com/emailops/emailops/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/emailops/emailops/releases/tag/v0.5.0
