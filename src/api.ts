import { invoke } from "@tauri-apps/api/core";

export interface Address {
  name: string;
  address: string;
}

export interface Folder {
  id: string;
  name: string;
  parentId: string | null;
  depth: number;
  unread: number;
  total: number;
  wellKnown: string | null;
}

export interface MessageSummary {
  id: string;
  folderId: string;
  subject: string;
  from: Address;
  to: Address[];
  received: string;
  isRead: boolean;
  flagged: boolean;
  preview: string;
  hasAttachments: boolean;
  /** Messages in one conversation share this. */
  threadId: string;
  /** Set by the window when a list mixes several accounts ("All inboxes"). */
  account?: string;
}

export interface AttachmentInfo {
  id: string;
  name: string;
  contentType: string;
  size: number;
}

export interface MessageFull extends MessageSummary {
  cc: Address[];
  bodyHtml: string;
  attachments: AttachmentInfo[];
  /** Reasons to be careful with this message. */
  warnings: string[];
  /** How to leave the mailing list this came from, if the sender says how. */
  unsubscribe?: { url: string; mailto: string; oneClick: boolean } | null;
}

export interface Rule {
  id: string;
  name: string;
  enabled: boolean;
  senderContains: string[];
  subjectContains: string[];
  moveToFolder: string | null;
  markRead: boolean;
  stopProcessing: boolean;
  extra: boolean;
  recipientContains: string[];
  hasAttachment: boolean;
  /** One filled-in condition is enough; otherwise all must match. */
  matchAny?: boolean;
  flag: boolean;
  delete: boolean;
  /** Set when the mail service itself keeps a copy of this rule (a Gmail filter). */
  serverId: string;
}

/** A named block of text: a signature or a message template. */
export interface Snippet {
  id: string;
  name: string;
  text: string;
}

export type ThemeName = "auto" | "normal" | "light" | "dark";
export type Density = "compact" | "cozy" | "roomy";
export type ReadingPane = "right" | "bottom" | "off";

export interface Prefs {
  notificationsEnabled: boolean;
  /** Entries are "accountId/folderId". */
  mutedFolders: string[];
  signatures: Snippet[];
  defaultSignatureNew: string | null;
  defaultSignatureReply: string | null;
  templates: Snippet[];
  theme: ThemeName;
  accent: string;
  density: Density;
  readingPane: ReadingPane;
  eventReminders: boolean;
  reminderMinutes: number;
  soundEnabled: boolean;
  /** A stock sound's name, or the path of a sound file. */
  sound: string;
  /** 10 to 200 (percent). */
  soundVolume: number;
  closeToTray: boolean;
}

export type Provider = "office365" | "outlook" | "gmail" | "imap" | "demo";

export interface Account {
  id: string;
  kind: "microsoft" | "imap" | "demo";
  provider: Provider;
  name: string;
  email: string;
  clientId: string;
  tenant: string;
  imapHost: string;
  imapPort: number;
  smtpHost: string;
  smtpPort: number;
  username: string;
  /** How an IMAP account signs in: "password" or "google". */
  auth: string;
  connected: boolean;
  error: string;
}

export interface ImapSetup {
  provider: Provider;
  name: string;
  email: string;
  imapHost: string;
  imapPort: number;
  smtpHost: string;
  smtpPort: number;
  username: string;
  password: string;
}

export interface Outgoing {
  to: string[];
  cc: string[];
  subject: string;
  bodyHtml: string;
  replyToId: string | null;
  forwardOfId: string | null;
  attachments: string[];
  important: boolean;
  requestReceipt: boolean;
}

/** A message waiting in the send queue. */
export interface Scheduled {
  id: string;
  account: string;
  sendAt: string;
  message: Outgoing;
}

/** AI access: the local MCP server and what it has been asked to do. */
export interface McpStatus {
  enabled: boolean;
  level: string;
  port: number;
  running: boolean;
  error: string;
  token: string;
  activity: string[];
  program: string;
}

/** How the app is tied into the desktop. */
export interface Integration {
  autostart: boolean;
  defaultMail: boolean;
  gpg: boolean;
  /** Addresses with a private key here, which can sign and decrypt. */
  gpgKeys: string[];
}

/** The app's own registrations with Microsoft and Google (set once). */
export interface SignInClients {
  microsoftClientId: string;
  googleClientId: string;
  googleClientSecret: string;
}

export interface SignInSetup {
  saved: SignInClients;
  microsoftReady: boolean;
  googleReady: boolean;
}

/** Prefix of the error returned when a provider has not been set up yet. */
export const SETUP_NEEDED = "setup-needed: ";

export interface Delivery {
  account: string;
  folderId: string;
  subject: string;
  notified: boolean;
}

export interface CalendarEvent {
  id: string;
  subject: string;
  start: string;
  end: string;
  allDay: boolean;
  location: string;
  organizer: string;
  notes: string;
  attendees: string[];
  /** accepted | declined | tentative | waiting, or "" for your own events. */
  myResponse: string;
  /** Link to join the online meeting, or "" when there is none. */
  joinUrl: string;
}

export interface NewEvent {
  subject: string;
  start: string;
  end: string;
  location: string;
  attendees: string[];
  notes: string;
}

export interface AutoReply {
  enabled: boolean;
  message: string;
}

export const PAGE_SIZE = 50;

export const muteKey = (account: string, folder: string) => `${account}/${folder}`;

/** Calendar and automatic replies exist only where the mail service has them. */
export const hasCalendar = (a: Account) => a.kind !== "imap" || a.auth === "google";
/** Microsoft and Gmail run automatic replies themselves; plain IMAP has no such setting. */
export const hasAutoReply = (a: Account) => a.kind !== "imap" || a.provider === "gmail";
/** Rules for IMAP accounts are run by this app instead of the mail server. */
export const rulesRunLocally = (a: Account) => a.kind === "imap";

export const api = {
  listAccounts: () => invoke<Account[]>("list_accounts"),
  retryAccount: (account: string) => invoke<Account[]>("retry_account", { account }),
  addDemoAccount: () => invoke<string>("add_demo_account"),
  addImapAccount: (setup: ImapSetup) => invoke<string>("add_imap_account", { setup }),
  signIn: (provider: "microsoft" | "google") => invoke<string>("sign_in", { provider }),
  cancelSignIn: () => invoke<void>("cancel_sign_in"),
  getSignInSetup: () => invoke<SignInSetup>("get_sign_in_setup"),
  saveSignInSetup: (clients: SignInClients) => invoke<void>("save_sign_in_setup", { clients }),
  removeAccount: (account: string) => invoke<void>("remove_account", { account }),
  getPrefs: () => invoke<Prefs>("get_prefs"),
  savePrefs: (prefs: Prefs) => invoke<void>("save_prefs", { prefs }),
  listFolders: (account: string) => invoke<Folder[]>("list_folders", { account }),
  refreshFolderCounts: (account: string) => invoke<Folder[]>("refresh_folder_counts", { account }),
  createFolder: (account: string, name: string, parentId: string | null) => invoke<void>("create_folder", { account, name, parentId }),
  deleteFolder: (account: string, id: string) => invoke<void>("delete_folder", { account, id }),
  /** `filter` (unread, flagged, files) asks the server for just those messages. */
  listMessages: (account: string, folderId: string, skip: number, filter?: string) =>
    invoke<MessageSummary[]>("list_messages", { account, folderId, top: PAGE_SIZE, skip, filter: filter && filter !== "all" ? filter : null }),
  searchMessages: (account: string, folderId: string, query: string) => invoke<MessageSummary[]>("search_messages", { account, folderId, query }),
  getMessage: (account: string, id: string) => invoke<MessageFull>("get_message", { account, id }),
  sendMessage: (account: string, message: Outgoing) => invoke<void>("send_message", { account, message }),
  moveMessage: (account: string, id: string, folderId: string) => invoke<string>("move_message", { account, id, folderId }),
  setRead: (account: string, id: string, read: boolean) => invoke<void>("set_read", { account, id, read }),
  setFlag: (account: string, id: string, flagged: boolean) => invoke<void>("set_flag", { account, id, flagged }),
  deleteMessage: (account: string, id: string, permanent: boolean) => invoke<void>("delete_message", { account, id, permanent }),
  saveAttachment: (account: string, messageId: string, attachmentId: string) => invoke<string>("save_attachment", { account, messageId, attachmentId }),
  listRules: (account: string) => invoke<Rule[]>("list_rules", { account }),
  saveRule: (account: string, rule: Rule) => invoke<Rule>("save_rule", { account, rule }),
  deleteRule: (account: string, id: string) => invoke<void>("delete_rule", { account, id }),
  runRule: (account: string, id: string) => invoke<number>("run_rule", { account, id }),
  listEvents: (account: string, start: string, end: string) => invoke<CalendarEvent[]>("list_events", { account, start, end }),
  createEvent: (account: string, event: NewEvent) => invoke<void>("create_event", { account, event }),
  updateEvent: (account: string, id: string, event: NewEvent) => invoke<void>("update_event", { account, id, event }),
  deleteEvent: (account: string, id: string) => invoke<void>("delete_event", { account, id }),
  respondEvent: (account: string, id: string, response: "accepted" | "declined" | "tentative") => invoke<void>("respond_event", { account, id, response }),
  getAutoReply: (account: string) => invoke<AutoReply>("get_auto_reply", { account }),
  setAutoReply: (account: string, reply: AutoReply) => invoke<void>("set_auto_reply", { account, reply }),
  /** Write a folder (or, with no folder, the whole account) into a mailbox file. */
  exportMail: (account: string, folderId: string | null, path: string, password: string | null) => invoke<TransferOutcome>("export_mail", { account, folderId, path, password }),
  /** Upload the messages of a mailbox file into an account. */
  importMail: (account: string, folderId: string, path: string, keepFolders: boolean, password: string | null) => invoke<TransferOutcome>("import_mail", { account, folderId, path, keepFolders, password }),
  stopTransfer: () => invoke<void>("stop_transfer"),
  mailStorage: () => invoke<MailStorage>("mail_storage"),
  /** Move the local copy of mail; `null` puts it back in the standard place. */
  setMailDir: (dir: string | null) => invoke<void>("set_mail_dir", { dir }),
  saveMessage: (account: string, id: string, subject: string) => invoke<string>("save_message", { account, id, subject }),
  previewAttachment: (account: string, messageId: string, attachmentId: string) => invoke<{ name: string; data: string }>("preview_attachment", { account, messageId, attachmentId }),
  openAttachment: (account: string, messageId: string, attachmentId: string) => invoke<void>("open_attachment", { account, messageId, attachmentId }),
  readPicture: (path: string) => invoke<string>("read_picture", { path }),
  unsubscribeOneClick: (url: string) => invoke<void>("unsubscribe_one_click", { url }),
  saveDraft: (account: string, message: Outgoing, draftId: string | null) => invoke<string>("save_draft", { account, message, draftId }),
  discardDraft: (account: string, draftId: string) => invoke<void>("discard_draft", { account, draftId }),
  scheduleMessage: (account: string, message: Outgoing, sendAt: string) => invoke<string>("schedule_message", { account, message, sendAt }),
  listScheduled: () => invoke<Scheduled[]>("list_scheduled"),
  cancelScheduled: (id: string) => invoke<Scheduled>("cancel_scheduled", { id }),
  setTrayUnread: (count: number) => invoke<void>("set_tray_unread", { count }),
  takeStartupLink: () => invoke<string | null>("take_startup_link"),
  getMcp: () => invoke<McpStatus>("get_mcp"),
  setMcp: (enabled: boolean, level: string, port: number) => invoke<McpStatus>("set_mcp", { enabled, level, port }),
  resetMcpToken: () => invoke<McpStatus>("reset_mcp_token"),
  getIntegration: () => invoke<Integration>("get_integration"),
  setAutostart: (on: boolean) => invoke<void>("set_autostart", { on }),
  setDefaultMail: () => invoke<void>("set_default_mail"),
  listSounds: () => invoke<string[]>("list_sounds"),
  testSound: (sound: string, volume: number) => invoke<void>("test_sound", { sound, volume }),
  lockEnabled: () => invoke<boolean>("lock_enabled"),
  unlock: (password: string) => invoke<boolean>("unlock", { password }),
  setLock: (current: string, next: string | null) => invoke<void>("set_lock", { current, new: next }),
  pgpEncrypt: (account: string, text: string, recipients: string[], sign: boolean) => invoke<string>("pgp_encrypt", { account, text, recipients, sign }),
  pgpOpen: (armored: string) => invoke<{ text: string; signedBy: string }>("pgp_open", { armored }),
  simulateIncoming: (account: string) => invoke<Delivery>("simulate_incoming", { account }),
};

export type TransferOutcome = { done: number; skipped: number; stopped: boolean; problem: string };
export type MailStorage = { dir: string; standard: string; isStandard: boolean; bytes: number; encrypted: boolean; unreachable: string | null };
