// Things the window keeps between runs, on this computer only: pins,
// categories, drafts, contacts, saved searches and so on. One document, held
// in memory, written to disk a moment after any change.
import { invoke } from "@tauri-apps/api/core";
import { useSyncExternalStore } from "react";

export interface Contact {
  name: string;
  address: string;
  /** How often this address has been seen; frequent ones are suggested first. */
  seen: number;
}

export interface SavedDraft {
  id: string;
  account: string;
  to: string;
  cc: string;
  subject: string;
  bodyHtml: string;
  replyToId: string | null;
  forwardOfId: string | null;
  saved: string;
  /** The copy in the mailbox's own Drafts folder, once it has been saved there. */
  serverId?: string;
  /** Files to attach. They stay on this computer until the message is sent. */
  files?: string[];
}

export interface Category {
  id: string;
  name: string;
  color: string;
}

export interface Snooze {
  account: string;
  /** Where the message sits while it is snoozed. */
  id: string;
  /** The folder to put it back in. */
  backTo: string;
  subject: string;
  until: string;
}

export interface SavedSearch {
  id: string;
  name: string;
  account: string;
  folder: string;
  query: string;
}

export interface QuickStep {
  id: string;
  name: string;
  markRead: boolean;
  flag: boolean;
  /** A category id to add, or "". */
  category: string;
  /** "", "archive", "delete", or "move". */
  then: "" | "archive" | "delete" | "move";
  /** Folder name to move to (matched by name, so it works across accounts). */
  moveTo: string;
}

export interface FollowUp {
  id: string;
  account: string;
  to: string;
  subject: string;
  due: string;
}

export interface UiState {
  /** "account/messageId" */
  pins: string[];
  contacts: Contact[];
  drafts: SavedDraft[];
  categories: Category[];
  /** "account/messageId" -> category ids */
  tagged: Record<string, string[]>;
  snoozes: Snooze[];
  savedSearches: SavedSearch[];
  quickSteps: QuickStep[];
  followUps: FollowUp[];
  /** Show replies grouped with the message they answer. */
  conversations: boolean;
  /** Lock the app after this many minutes without use; 0 = only at start. */
  lockAfterMinutes: number;
  /** Widths, in pixels, of the folder pane and the message list. */
  foldersWidth: number;
  listWidth: number;
}

const defaults: UiState = {
  pins: [],
  contacts: [],
  drafts: [],
  categories: [
    { id: "red", name: "Urgent", color: "red" },
    { id: "blue", name: "Work", color: "blue" },
    { id: "green", name: "Personal", color: "green" },
    { id: "yellow", name: "Waiting", color: "yellow" },
  ],
  tagged: {},
  snoozes: [],
  savedSearches: [],
  quickSteps: [],
  followUps: [],
  conversations: true,
  lockAfterMinutes: 0,
  foldersWidth: 236,
  listWidth: 380,
};

let state: UiState = defaults;
const listeners = new Set<() => void>();
let saveTimer: number | undefined;

export async function loadUi(): Promise<void> {
  try {
    const saved = await invoke<Partial<UiState>>("get_ui_state");
    state = { ...defaults, ...saved };
    // Pins used to live in the browser's own storage.
    const old = localStorage.getItem("postie.pins");
    if (old && state.pins.length === 0) {
      state = { ...state, pins: JSON.parse(old) as string[] };
      localStorage.removeItem("postie.pins");
    }
  } catch {
    state = defaults;
  }
  listeners.forEach((l) => l());
}

export const ui = () => state;

export function setUi(change: Partial<UiState> | ((s: UiState) => Partial<UiState>)): void {
  state = { ...state, ...(typeof change === "function" ? change(state) : change) };
  listeners.forEach((l) => l());
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    invoke("save_ui_state", { value: state }).catch(() => {});
  }, 400);
}

export function useUi(): UiState {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

export const newId = () => `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

const CONTACTS_AT_MOST = 3000;

/** Remember people seen in mail, so their addresses can be suggested later. */
export function learnContacts(people: { name: string; address: string }[]): void {
  if (people.length === 0) return;
  const byAddress = new Map(state.contacts.map((c) => [c.address.toLowerCase(), c]));
  let changed = false;
  for (const p of people) {
    const address = p.address.trim();
    if (!address.includes("@") || /no-?reply|do-?not-?reply|mailer-daemon/i.test(address)) continue;
    const key = address.toLowerCase();
    const known = byAddress.get(key);
    if (known) {
      if (!known.name && p.name) {
        byAddress.set(key, { ...known, name: p.name });
        changed = true;
      }
    } else {
      byAddress.set(key, { name: p.name, address, seen: 1 });
      changed = true;
    }
  }
  if (!changed) return;
  let list = [...byAddress.values()];
  if (list.length > CONTACTS_AT_MOST) list = list.sort((a, b) => b.seen - a.seen).slice(0, CONTACTS_AT_MOST);
  setUi({ contacts: list });
}

/** Writing to someone makes them a stronger suggestion next time. */
export function usedContacts(addresses: string[]): void {
  const used = new Set(addresses.map((a) => a.toLowerCase()));
  const known = new Set(state.contacts.map((c) => c.address.toLowerCase()));
  const list = state.contacts.map((c) => (used.has(c.address.toLowerCase()) ? { ...c, seen: c.seen + 5 } : c));
  for (const a of addresses) if (!known.has(a.toLowerCase())) list.push({ name: "", address: a, seen: 5 });
  setUi({ contacts: list });
}

export function suggestContacts(typed: string, limit = 6): Contact[] {
  const q = typed.trim().toLowerCase();
  if (q.length < 1) return [];
  return state.contacts
    .filter((c) => c.address.toLowerCase().includes(q) || c.name.toLowerCase().includes(q))
    .sort((a, b) => {
      const starts = (c: Contact) => (c.address.toLowerCase().startsWith(q) || c.name.toLowerCase().startsWith(q) ? 1 : 0);
      return starts(b) - starts(a) || b.seen - a.seen;
    })
    .slice(0, limit);
}

/** A small cache on disk, so lists and messages show at once after a restart. */
export const disk = {
  async get<T>(key: string): Promise<T | null> {
    try {
      const text = await invoke<string | null>("cache_get", { key });
      return text ? (JSON.parse(text) as T) : null;
    } catch {
      return null;
    }
  },
  put(key: string, value: unknown): void {
    invoke("cache_put", { key, value: JSON.stringify(value) }).catch(() => {});
  },
  clear: () => invoke<void>("cache_clear"),
};
