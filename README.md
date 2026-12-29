<p align="center">
  <img src="docs/icon.png" width="120" alt="Postie icon">
</p>

<h1 align="center">Postie</h1>

<p align="center">
  A fast, full-featured desktop mail client for Linux.<br>
  Gmail, Microsoft 365, Outlook.com and any IMAP mailbox in one window.
</p>

![Postie showing an inbox, a conversation and the reading pane](docs/screenshots/mail-light.png)

> The screenshots on this page show the real interface filled with made-up
> sample mail. No real mailbox appears in them.

## Contents

- [What it does](#what-it-does)
- [Screenshots](#screenshots)
- [Install](#install)
- [Build from source](#build-from-source)
- [Adding your accounts](#adding-your-accounts)
- [AI access (MCP)](#ai-access-mcp)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where your data lives](#where-your-data-lives)
- [How it is built](#how-it-is-built)
- [Project layout](#project-layout)
- [Development](#development)
- [Status and known limits](#status-and-known-limits)

## What it does

### Accounts

- **Gmail and Google Workspace** through the Gmail API, with "Sign in with Google".
- **Microsoft 365, Outlook.com and Hotmail** through Microsoft Graph, with "Sign in with Microsoft".
- **Yahoo Mail** with just your address and an app password (AOL and iCloud addresses are recognised too).
- **Any other mailbox** over IMAP and SMTP.
- Several accounts side by side, plus an **All inboxes** view that merges them.
- Each account's unread count is shown next to its address, even when its folders are folded away.

### Reading and organising

- Folder pane, message list and reading pane, with the reading pane on the right, at the bottom, or off.
- **Conversations**: replies are grouped under one row that opens with an arrow.
- **A local copy of your mail.** Postie downloads the newest 2,000 messages of every folder in the background and keeps them on disk, so folders open at once, older mail scrolls without waiting, and mail you have already opened can be read offline.
- **Unread, Flagged and With files** views, answered from the local copy once a folder is downloaded, and by the mail server before that.
- Older mail loads by itself as you scroll.
- **Sorting** by date, sender, subject or unread first, with day headings (Today, Yesterday, Last week…).
- **Categories** with colours, **pins**, **snooze**, **follow-up reminders** and **quick steps** (several actions in one click).
- **Search** that answers from the local copy first (sender, recipients, subject, opening words) and then adds what the server finds inside message texts. Detailed search and **saved searches**.
- Right-click menu on every message: reply, forward, flag, pin, categorise, snooze, move, archive, junk, block sender and more.
- **Select several messages** with the tick boxes, Shift+click for a range or Ctrl+click for single ones; a bar shows how many are selected, and the toolbar then acts on all of them.
- **Drag a message onto a folder** to move it. Create and delete folders from the folder pane.
- Folder pane and message list can be **resized with the mouse**; the widths are remembered.
- **Silent folders**: mute notifications for any folder.

### Rules

- Conditions: sender, recipient, subject, has attachments. On Gmail and IMAP accounts a rule can match when **all** conditions hold or when **any one** does.
- Actions: move to a folder, mark as read, flag, delete, stop processing.
- On Gmail, rules are saved as **Gmail filters**, so they also run when Postie is closed. On Microsoft they are saved as server rules. On plain IMAP, Postie runs them while it is open. A rule that sends mail to Spam can't be a Gmail filter, so Postie runs that one itself.
- "Run now" applies a rule to mail already in the Inbox.
- Mail that arrived while Postie was closed or the computer was asleep is checked against the rules when Postie catches up (the last seven days of the Inbox).

### Writing

- Rich editor: fonts, sizes, headings, text colour, highlight, lists, alignment, quotes, links, tables and pictures (from a file or pasted).
- **Spell check** using the dictionaries installed on your computer.
- **Signatures** and **templates**, with a default signature for new mail and for replies.
- **Undo send** (8 seconds) and **send later**.
- **Drafts are saved to the mailbox**, so they appear in Gmail, Outlook and on your phone.
- Address suggestions from people you have written to.
- Attachments, importance and read receipts.
- **PGP**: encrypt, sign and decrypt through the `gpg` already on your computer.

### Message tools

- **Attachment preview** for pictures, PDFs and text, or open in the usual app. Files that can run a program are never opened straight from mail.
- **Print** (Ctrl+P), and **save a message** as an `.eml` file.
- **Export and import**: save a folder or a whole account, attachments included, into one `.mbox` file that other mail apps can open too, and import such a file (or a single `.eml`) into any account. Folders and read/flagged marks are put back. A password makes the file an encrypted `.mbox.age`, which the [age](https://age-encryption.org) tool can also open.
- **Unsubscribe** button when the sender offers a way to leave a list.
- Remote pictures are blocked until you allow them.
- Warnings on messages that look forged, and a check before opening a link whose text shows one site but leads to another.

### Calendar

- Day, week and month views for Google Calendar and Microsoft 365.
- **Join meeting** button on events that have an online meeting link (Google Meet, Teams, Zoom, Webex and others).
- Create, edit and delete events; accept, decline or mark an invitation as "maybe".
- Reminders shortly before an event.

### Desktop

- System tray icon with an unread count; closing the window keeps mail arriving.
- Desktop notifications with **Open**, **Mark as read** and **Delete** buttons, and a notification sound you can choose.
- Start at login, and act as the default app for `mailto:` links.
- **App lock** with a password, including locking after a period without use.
- Light, dark and "normal" themes, accent colours, and compact, cozy or roomy spacing.

### AI access

- A built-in **MCP server** lets an AI assistant such as Claude read and manage your mail through the app, at a permission level you choose. See [AI access (MCP)](#ai-access-mcp).

## Screenshots

| Dark theme | Writing a message |
|---|---|
| ![Dark theme](docs/screenshots/mail-dark.png) | ![Compose window with the rich editor](docs/screenshots/compose.png) |

| Calendar | Rules |
|---|---|
| ![Week view of the calendar](docs/screenshots/calendar.png) | ![Rules list](docs/screenshots/rules.png) |

| Settings, in sections | Adding an account |
|---|---|
| ![Settings page with its sections](docs/screenshots/settings.png) | ![Add an account: Microsoft, Google, Yahoo, other, sample](docs/screenshots/add-account.png) |

| Accounts and automatic replies | Export, import and storage |
|---|---|
| ![Accounts section of Settings](docs/screenshots/settings-accounts.png) | ![Mail files and storage section](docs/screenshots/mail-files.png) |

| Security and privacy | AI access |
|---|---|
| ![Security and privacy section](docs/screenshots/security.png) | ![AI access settings](docs/screenshots/ai-access.png) |

The screenshots show made-up sample mail.

## Install

Postie is built for Linux (x86-64). Ready-made packages are on the [Releases page](https://github.com/tayyabtahir143/Postie/releases).

**Ubuntu 22.04 or newer, Debian 12 or newer, Linux Mint 21 or newer**

```bash
sudo apt install ./Postie_0.1.1_amd64.deb
```

**Fedora 45 or newer**

```bash
sudo dnf install ./Postie-0.1.1-1.x86_64.rpm
```

The RPM is built on Fedora 45 and needs its system libraries; on an older Fedora or another RPM distribution, build from source instead.

Either way you need a desktop keyring (GNOME Keyring or KWallet), which most desktops already run: Postie keeps sign-ins and the key of its local mail copy there.

After installing, start **Postie** from the applications menu, then follow [Adding your accounts](#adding-your-accounts).

## Build from source

### What you need

- **Rust** (stable) and Cargo
- **Node.js** 20 or newer, with npm
- The system libraries Tauri uses on Linux

Fedora:

```bash
sudo dnf install webkit2gtk4.1-devel openssl-devel curl wget file \
  libappindicator-gtk3-devel librsvg2-devel libxdo-devel \
  gcc gcc-c++ make rpm-build
```

Debian and Ubuntu:

```bash
sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

For other distributions, see the [Tauri prerequisites](https://tauri.app/start/prerequisites/).

Optional, used at run time if present:

- `gpg` for PGP encryption and signing
- `pw-play` (PipeWire) or `paplay` for the notification sound
- Hunspell or Enchant dictionaries for spell check
- A Secret Service keyring (GNOME Keyring, KWallet) to store sign-ins. This one is required to add accounts.

### Build

```bash
git clone https://github.com/tayyabtahir143/Postie.git
cd Postie
npm install

# The program only
npm run tauri build -- --no-bundle

# Or an RPM package
npm run tauri build -- --bundles rpm

# Or a .deb package
npm run tauri build -- --bundles deb
```

The program is written to `src-tauri/target/release/postie`, and packages to `src-tauri/target/release/bundle/`.

A package built this way links against the libraries of the system it was built on, so a `.deb` built on Fedora will not run on Ubuntu. To build the `.deb` for Ubuntu and Debian from any distribution, use the script that builds it inside an Ubuntu 22.04 container (needs podman or docker):

```bash
./scripts/build-deb.sh      # writes packages/Postie_0.1.1_amd64.deb
```

## Adding your accounts

Google and Microsoft only show their sign-in page to apps registered with them. Postie ships without any registration of its own, so you register it once under your own account and paste the IDs into **Settings → Accounts → Sign-in setup (one time)**. After that, adding an account is one click.

### Google (Gmail, Google Workspace)

1. In the [Google Cloud console](https://console.cloud.google.com/), create a project.
2. Enable the **Gmail API** and the **Google Calendar API**.
3. Configure the OAuth consent screen and add yourself as a test user.
4. Create an OAuth client of type **Desktop app**.
5. Paste its **Client ID** and **Client secret** into Postie's settings.
6. Click **Sign in with Google**.

Postie asks for these permissions: mail (`https://mail.google.com/`), Gmail filters and the vacation responder (`gmail.settings.basic`), calendar events (`calendar.events`), and your basic profile.

### Microsoft (Microsoft 365, Outlook.com, Hotmail)

1. In the [Microsoft Entra admin centre](https://entra.microsoft.com/), register a new application.
2. For account types, choose **Any Entra ID tenant + personal Microsoft accounts**.
3. Add the redirect address `http://localhost` under **Public client/native (mobile & desktop)**.
4. Under **API permissions**, add these delegated Microsoft Graph permissions: `User.Read`, `Mail.ReadWrite`, `Mail.Send`, `MailboxSettings.ReadWrite`, `Calendars.ReadWrite`, `offline_access`.
5. Paste the **Application (client) ID** into Postie's settings. No client secret is needed.
6. Click **Sign in with Microsoft**.

A work organisation's administrator may need to approve the app before its staff can sign in.

### Yahoo Mail

Choose **Yahoo Mail** and enter your address and an **app password** (Yahoo account → Security → Generate app password). Yahoo does not accept your normal password in mail apps.

### Other mailboxes (IMAP and SMTP)

Choose **Other email account**, then enter your address, the IMAP and SMTP servers, and your password or app password. Rules for these accounts are run by Postie itself while it is open.

### Try it without an account

In the **Add account** window, choose **Sample mailbox** to get made-up mail to explore the app with.

## AI access (MCP)

Postie can run a small [Model Context Protocol](https://modelcontextprotocol.io/) server so an AI assistant can work with your mail through the app. It is **off by default**.

Turn it on in **Settings → AI access (MCP)**, choose a level, and copy one of the ready-made setups shown there.

| Level | What the assistant can do |
|---|---|
| **Read only** (default) | List accounts and folders; list, search and read messages |
| **Read and organise** | Also mark read or unread, flag, move, move to the bin, create folders |
| **Also write drafts** | Also leave a draft in your Drafts folder. Nothing is sent. |
| **Also send mail** | Also send. Each message waits 15 seconds in the send queue and you get a notification, so you can cancel it. |

**Claude Code:**

```bash
claude mcp add --transport http postie http://127.0.0.1:47391/mcp \
  --header "Authorization: Bearer <token from Settings>"
```

**Claude Desktop, Cursor and other assistants** that start the program themselves:

```json
{
  "mcpServers": {
    "postie": { "command": "/usr/bin/postie", "args": ["--mcp-stdio"] }
  }
}
```

The second form starts a small go-between that reads the token from your keyring, so no secret is written into the assistant's settings file.

### Safety

- The server listens on `127.0.0.1` only and needs a secret token with every request. The token is kept in the desktop keyring.
- Requests from web pages, or addressed to any other host, are refused.
- Mail is never deleted for good through it; deleting moves it to the bin.
- "Make a new token" cuts off every assistant set up with the old one.
- Settings shows a list of what the assistant did recently.
- An email can contain text written to trick an assistant into acting. Prefer the "write drafts" level over "send".

### Tools

`list_accounts`, `list_folders`, `list_messages`, `search_messages`, `get_message`, `mark_read`, `set_flag`, `move_messages`, `delete_messages`, `create_folder`, `create_draft`, `send_message`.

It works while Postie is running; in the tray is enough.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| `Ctrl+N` | New message |
| `R` | Reply |
| `Shift+R` | Reply all |
| `F` | Forward |
| `E` | Archive |
| `Delete` | Delete |
| `U` | Mark read or unread |
| `S` | Flag or unflag |
| `J` / `K` | Next / previous message |
| `/` | Search |
| `Ctrl+P` | Print the open message |

## Where your data lives

| What | Where |
|---|---|
| Accounts, preferences, rules for IMAP accounts, send queue | `~/.config/dev.postie.app/postie.json` |
| Pins, categories, snoozes, saved searches, pane widths | `~/.config/dev.postie.app/postie-ui.json` |
| Passwords, sign-in tokens, the app-lock record, the AI access token | The desktop keyring (Secret Service), under `dev.postie.app`. Never in a file. |
| Saved copies of message lists, for fast start-up | `~/.cache/dev.postie.app/` (clear it from Settings) |
| The local copy of your mail: message lists and the texts of messages you opened or that were fetched ahead | `~/.local/share/dev.postie.app/mail.db` (SQLite, readable only by your user and **encrypted** with a key kept in the keyring; clear it or move it to another folder from Settings) |

Postie talks only to your mail providers. It has no server of its own and sends no usage data anywhere.

Messages are shown in a locked-down frame that runs no scripts, and links open in your browser rather than inside the app.

## How it is built

| Part | Technology |
|---|---|
| Desktop shell | [Tauri 2](https://tauri.app/) (Rust, with the system WebKitGTK web view) |
| Interface | React 19, TypeScript, [Mantine 9](https://mantine.dev/), Vite |
| Gmail | Gmail REST API and Google Calendar API |
| Microsoft | Microsoft Graph |
| Other mailboxes | `imap` and `lettre` (SMTP) |
| Sign-in | OAuth 2 with PKCE over a loopback address |
| Secrets | `keyring` (Secret Service) |
| Local mail copy | SQLite with SQLCipher encryption, through `rusqlite` |
| Protected export files | `age` |
| PDF preview | pdf.js |
| AI access | MCP over HTTP on localhost, served with `axum` |

Every account type implements the same set of operations in Rust, so the interface does not care which kind of mailbox it is showing.

## Project layout

```
src/                  Interface (React + TypeScript)
  App.tsx             Window frame, navigation, themes, app lock
  Mail.tsx            Folder pane, message list, reading pane
  Compose.tsx         Message editor
  Calendar.tsx        Calendar views
  Rules.tsx           Rule editor
  Settings.tsx        Settings page
  AiAccess.tsx        AI access (MCP) settings
  Desktop.tsx         Tray, sound, lock and desktop settings
  Preview.tsx         Attachment preview
  Triage.tsx          Snooze, categories, detailed search
  api.ts              Typed calls into the Rust side
  local.ts            Saved interface state and on-disk cache

src-tauri/src/        Backend (Rust)
  lib.rs              Commands, polling, notifications, tray, send queue
  gmail.rs            Gmail API backend
  google_calendar.rs  Google Calendar
  graph.rs            Microsoft Graph backend (mail, rules, calendar)
  imap_backend.rs     IMAP and SMTP backend
  demo.rs             Sample mailbox
  mcp.rs              AI access (MCP) server
  oauth.rs            Sign-in with Google and Microsoft
  rules.rs            Rule matching
  store.rs            Local mail copy (encrypted SQLite)
  transfer.rs         Export and import of mail files, storage folder
  sync.rs             Background download of folders and message texts
  desktop.rs          Autostart, launcher, sound, PGP, app lock
  secrets.rs          Keyring storage
  model.rs            Shared data types and helpers
```

## Development

```bash
npm install
npm run tauri dev        # run with live reload

npx tsc --noEmit         # type-check the interface
cd src-tauri && cargo test   # backend tests
```

## Status and known limits

Postie is a young project, used daily by its author on Fedora with GNOME.

- **Gmail** is the most exercised backend. **Microsoft** accounts work for mail; their rules and calendar have had less use. **Plain IMAP** has had the least testing against real servers.
- Linux only. The code is built on Tauri, which also targets Windows and macOS, but the tray, sound, keyring, launcher and PGP parts are written for a Linux desktop.
- Scheduled messages are sent only while Postie is running.
- Rules for IMAP accounts run only while Postie is open.
- The "With files" view on plain IMAP filters the mail already loaded, because those servers cannot search for attachments.
- The AI assistant reads messages as plain text (up to 30,000 characters) and cannot open attachments or use the calendar.
- The local copy holds the newest 2,000 messages per folder; older mail, and searches that use operators or quotes, are answered by the server. Gmail's "All Mail" is not downloaded. A change made on another device to older mail can take a few minutes to show.
- The local copy is encrypted against being copied or read from outside your session; it does not protect against programs running as you while you are logged in. If the keyring loses its key, the copy is downloaded again.
- Importing into a Microsoft account rebuilds each message from its parts (text, people, date, attachments); the original technical headers are not kept. A whole-account export fetches messages one at a time and can take a long while.
- On Gmail, rules and automatic replies need the settings permission. An account signed in before Postie asked for it can be renewed by signing in with Google again with the same address; the account, its rules and its settings are kept, and the rules are then saved as Gmail filters.
- Automatic replies are available for Microsoft and Google accounts. Plain IMAP (including Yahoo) has no such setting.
- No automatic updates yet.

Bug reports and suggestions are welcome in the issue tracker.
