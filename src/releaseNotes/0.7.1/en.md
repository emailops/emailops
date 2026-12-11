**Enjoying EmailOps?** Support the project with a [star on GitHub](https://github.com/emailops/emailops): it helps more people find it.

### New

- **Simplified Chinese.** Choose it as the display language in **Settings → Appearance**; the AI answers in Chinese too. Search and the help guides work best in English, Spanish, French and German.
- **External tools (MCP).** The chat can use tools that other apps publish through an MCP server. Add a server in **Settings → External tools** and switch on the tools the assistant may use; every call waits for your approval and shows exactly what would be sent.
- **Your own AI server in the first-run wizard.** Connect Ollama, LM Studio or another OpenAI-compatible server while setting up, under **My own server**.
- **Copy a thread to Markdown** from the email ⋮ menu, with or without names.
- **Donate**, next to Star on GitHub, supports EmailOps through GitHub Sponsors or a one-off payment.

### Improvements

- **The first-run wizard starts with your mailbox** and no longer waits for the AI model: it downloads in the background while your inbox fills, with **Resume** or **Retry** if it stops.
- The calendar agenda opens on the right only when you open it.

### Privacy and security

- While EmailOps is locked with the main password, the app refuses every action except unlocking.
- Settings can reach only the preferences the interface owns.
- Hardening from the v0.7.0 security audit, and a security update for the library that sends mail.

### Fixes

- Switching the From account of a draft no longer breaks sending, and a Gmail draft with an unfinished address now reaches Gmail.
- OpenAI-compatible servers work with a bare address and list their models; Mistral, Scaleway and Anthropic work with the chat.
- The chat history shows right after startup, and deleting mail in large mailboxes is faster.
