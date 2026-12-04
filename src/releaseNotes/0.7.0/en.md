**Enjoying EmailOps?** Support the project with a [star on GitHub](https://github.com/emailops/emailops): it helps more people find it.

**Thank you to our first sponsor.** Want to be the next? [Sponsor the project](https://github.com/sponsors/emailops).

### New

- **SMTP security and login per IMAP account**: choose SMTP security (Automatic (by port), SSL/TLS, STARTTLS or None (unencrypted)) and whether the SMTP server requires a username and password, when you add the account or in its settings. Without encryption no login is sent.

### Improvements

- **Faster chat that stays closer to your mail**: replies stream more smoothly, and search gives the AI the passage that matches your question.
- **Gmail sync slows down when Gmail limits it**, and a message that failed to download is retried on a growing schedule instead of on every sync.

### Privacy and security

- The Check for new versions setting now says that the site's host records your IP address. The request still carries no identifier, app version or system details.
- Security update for the library that reads spreadsheets.

### Fixes

- Marking as junk, archiving or trashing in a large IMAP folder no longer fails with a timeout, and moves are faster.
- An IMAP server that takes too long shows a clear timeout message.
