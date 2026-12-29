import { ActionIcon, Avatar, Badge, Button, Checkbox, Divider, Group, Loader, Menu, SegmentedControl, Text, TextInput, Tooltip } from "@mantine/core";
import { notifications } from "@mantine/notifications";
import { confirm } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useHotkeys } from "@mantine/hooks";
import { listen } from "@tauri-apps/api/event";
import {
  Archive,
  ArrowLeft,
  Bell,
  BellOff,
  ArrowDownUp,
  ChevronDown,
  AlarmClock,
  Eye,
  ExternalLink,
  MailX,
  Printer,
  Save,
  LockKeyhole,
  CalendarDays,
  Bookmark,
  ChevronRight,
  Tag,
  Zap,
  Copy,
  Ban,
  Pin,
  PinOff,
  Search,
  Download,
  FileText,
  Flag,
  Folder as FolderIcon,
  FolderInput,
  FolderPlus,
  Forward,
  Image,
  Inbox,
  Mail as MailIcon,
  TriangleAlert,
  MailOpen,
  Paperclip,
  PenLine,
  RefreshCw,
  Reply,
  ReplyAll,
  Send,
  ShieldAlert,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, muteKey, PAGE_SIZE, type Account, type AttachmentInfo, type Delivery, type Folder, type MessageFull, type MessageSummary, type Prefs, type Scheduled } from "./api";
import { Compose, UNDO_SECONDS, type Draft, type Sent } from "./Compose";
import { disk, learnContacts, newId, setUi, ui, useUi, type QuickStep } from "./local";
import { Preview, previewKind } from "./Preview";
import { DetailedSearch, ManageTriage, snoozeChoices, swatch } from "./Triage";
import { escapeHtml, formatSize, formatWhen, initials, who } from "./util";

const folderIcons: Record<string, typeof Inbox> = {
  inbox: Inbox,
  drafts: FileText,
  sentitems: Send,
  archive: Archive,
  junkemail: ShieldAlert,
  deleteditems: Trash2,
};

type Filter = "all" | "unread" | "flagged" | "files";
type Sort = "newest" | "oldest" | "sender" | "subject" | "unread";
const sortNames: [Sort, string][] = [
  ["newest", "Newest first"],
  ["oldest", "Oldest first"],
  ["sender", "Sender, A to Z"],
  ["subject", "Subject, A to Z"],
  ["unread", "Unread first"],
];

/** The heading a message sits under when the list is in date order. */
function dayLabel(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "Older";
  const midnight = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const now = new Date();
  const days = Math.round((midnight(now) - midnight(d)) / 86400000);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 7) return d.toLocaleDateString(undefined, { weekday: "long" });
  if (days < 14) return "Last week";
  if (d.getFullYear() === now.getFullYear()) return d.toLocaleDateString(undefined, { month: "long" });
  return String(d.getFullYear());
}
/** The message being read; `loading` while its text is still on the way. */
type OpenMessage = MessageFull & { loading?: boolean };

// Kept for the life of the window, so going back to a folder or a message
// you've already seen is instant. The folder list is refreshed behind it.
const listCache = new Map<string, { messages: MessageSummary[]; hasMore: boolean; pages: number }>();
const bodyCache = new Map<string, MessageFull>();
const bodyRequests = new Map<string, Promise<MessageFull>>();
const BODY_CACHE_SIZE = 200;

function fetchBody(account: string, id: string): Promise<MessageFull> {
  const key = `${account}/${id}`;
  const cached = bodyCache.get(key);
  if (cached) return Promise.resolve(cached);
  let request = bodyRequests.get(key);
  if (!request) {
    request = disk
      .get<MessageFull>(`body/${key}`)
      .then((kept) => {
        if (kept) return kept;
        return api.getMessage(account, id).then((full) => {
          disk.put(`body/${key}`, full);
          return full;
        });
      })
      .then((full) => {
        bodyCache.set(key, full);
        if (bodyCache.size > BODY_CACHE_SIZE) bodyCache.delete(bodyCache.keys().next().value as string);
        return full;
      })
      .finally(() => bodyRequests.delete(key));
    bodyRequests.set(key, request);
  }
  return request;
}

function forgetBodies(account: string, ids: string[]) {
  for (const id of ids) bodyCache.delete(`${account}/${id}`);
}
/** The account id that stands for "every account" in the All inboxes view. */
const UNIFIED = "*";

interface Selection {
  account: string;
  folder: string;
}

export function Mail(props: {
  accounts: Account[];
  folders: Record<string, Folder[]>;
  prefs: Prefs;
  search: string;
  clearSearch: () => void;
  /** Switch to the calendar (to answer an invitation). */
  openCalendar?: () => void;
  /** Search the open folder for this text. */
  findRelated: (query: string) => void;
  updatePrefs: (p: Prefs) => Promise<void>;
  reloadFolders: (account: string) => Promise<void>;
  /** Refresh unread counts soon, in the background. */
  touchCounts: (account: string, delay?: number) => void;
  adjustUnread: (account: string, folder: string, by: number) => void;
  notify: (message: string, bad?: boolean) => void;
  onAddAccount: () => void;
}) {
  const { accounts, prefs, notify, reloadFolders, touchCounts, adjustUnread, search } = props;
  const [sel, setSel] = useState<Selection | null>(null);
  const [messages, setMessages] = useState<MessageSummary[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(false);
  const [open, setOpen] = useState<OpenMessage | null>(null);
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [filter, setFilter] = useState<Filter>("all");
  const [sort, setSort] = useState<Sort>("newest");
  /** The messages being dragged towards a folder. */
  const dragging = useRef<MessageSummary[]>([]);
  const [dropOn, setDropOn] = useState("");
  const [showImages, setShowImages] = useState(false);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [newFolder, setNewFolder] = useState<{ account: string; name: string } | null>(null);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  // Every account starts folded up when the app opens; ones added later start open.
  const foldedAtStart = useRef(false);
  useEffect(() => {
    if (foldedAtStart.current || props.accounts.length === 0) return;
    foldedAtStart.current = true;
    setCollapsed(new Set(props.accounts.map((a) => a.id)));
  }, [props.accounts]);
  // The message that was right-clicked, and where.
  const [ctx, setCtx] = useState<{ m: MessageSummary; x: number; y: number } | null>(null);
  const kept = useUi();
  // Dragging a pane's edge changes the width on the page directly, so it
  // follows the mouse exactly; the new width is saved when the mouse lets go.
  const foldersW = kept.foldersWidth;
  const listW = kept.listWidth;
  const dragEdge = (which: "folders" | "list") => ({
    onPointerDown: (e: React.PointerEvent<HTMLDivElement>) => {
      e.preventDefault();
      const handle = e.currentTarget;
      const frame = handle.parentElement;
      if (!frame) return;
      handle.setPointerCapture(e.pointerId);
      handle.classList.add("dragging");
      frame.classList.add("resizing");
      const startX = e.clientX;
      const start = { folders: foldersW, list: listW };
      let now = start;
      const room = frame.clientWidth;
      const move = (ev: PointerEvent) => {
        const by = ev.clientX - startX;
        // Leave the other panes enough room to stay usable.
        now =
          which === "folders"
            ? { ...start, folders: Math.round(Math.min(Math.max(start.folders + by, 150), Math.max(150, room - start.list - 260), 520)) }
            : { ...start, list: Math.round(Math.min(Math.max(start.list + by, 260), Math.max(260, room - start.folders - 260), 900)) };
        frame.style.setProperty("--folders-w", `${now.folders}px`);
        frame.style.setProperty("--list-w", `${now.list}px`);
      };
      const done = () => {
        handle.removeEventListener("pointermove", move);
        handle.removeEventListener("pointerup", done);
        handle.removeEventListener("pointercancel", done);
        handle.classList.remove("dragging");
        frame.classList.remove("resizing");
        setUi({ foldersWidth: now.folders, listWidth: now.list });
      };
      handle.addEventListener("pointermove", move);
      handle.addEventListener("pointerup", done);
      handle.addEventListener("pointercancel", done);
    },
    // Double-click puts the pane back to its usual width.
    onDoubleClick: () => setUi(which === "folders" ? { foldersWidth: 236 } : { listWidth: 380 }),
  });
  const [catFilter, setCatFilter] = useState("");
  const [managing, setManaging] = useState(false);
  // Pinned messages stay at the top of their folder. Kept on this computer only.
  const pins = useMemo(() => new Set(kept.pins), [kept.pins]);
  // Conversations whose replies are shown one by one.
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  // Where the link under the pointer really goes.
  const [scheduled, setScheduled] = useState<Scheduled[]>([]);
  // The attachment being looked at inside the app.
  const [previewing, setPreviewing] = useState<AttachmentInfo | null>(null);
  // A PGP message that has been decrypted, shown in place of the scrambled text.
  const [opened, setOpened] = useState<{ id: string; text: string; signedBy: string } | null>(null);

  const account = accounts.find((a) => a.id === sel?.account) ?? null;
  const folders = sel ? (props.folders[sel.account] ?? []) : [];
  const folder = folders.find((f) => f.id === sel?.folder) ?? null;
  /**
   * How pins and categories remember a message. Google keeps one id wherever
   * the message is filed; the folder part is dropped so a tag survives a move.
   */
  const unified = sel?.account === UNIFIED;
  /** The account a message lives in: its own in All inboxes, otherwise the open one. */
  const acct = (m: MessageSummary) => m.account ?? sel?.account ?? "";
  const accountOf = (m: MessageSummary) => accounts.find((a) => a.id === acct(m)) ?? null;
  const foldersFor = (a: string) => props.folders[a] ?? [];
  /** Where a message sits, as an account and folder. */
  const homeOf = (m: MessageSummary): Selection => ({ account: acct(m), folder: unified ? m.folderId : (sel?.folder ?? m.folderId) });
  /** Do something once for each account among these messages. */
  const perAccount = (list: MessageSummary[], run: (s: Selection, group: MessageSummary[]) => void) => {
    const groups = new Map<string, MessageSummary[]>();
    for (const m of list) groups.set(acct(m), [...(groups.get(acct(m)) ?? []), m]);
    for (const group of groups.values()) run(homeOf(group[0]), group);
  };
  const keyOf = (m: MessageSummary) => `${acct(m)}/${accountOf(m)?.auth === "google" ? m.id.split(":")[0] : m.id}`;
  // The latest accounts and folders, for code that runs later (loading, timers).
  const world = useRef({ accounts, folders: props.folders });
  world.current = { accounts, folders: props.folders };
  const isMuted = useCallback((a: string, f: string) => prefs.mutedFolders.includes(muteKey(a, f)), [prefs.mutedFolders]);

  // Pick the first Inbox once folders arrive, or if the selection disappears.
  useEffect(() => {
    const valid = sel && (sel.account === UNIFIED ? accounts.filter((a) => a.connected).length > 1 : props.folders[sel.account]?.some((f) => f.id === sel.folder));
    if (valid) return;
    for (const a of accounts) {
      const list = props.folders[a.id];
      const inbox = list?.find((f) => f.wellKnown === "inbox") ?? list?.[0];
      if (inbox) return setSel({ account: a.id, folder: inbox.id });
    }
  }, [accounts, props.folders, sel]);

  // Each filtered view (Unread, Flagged…) is a list of its own, fetched from
  // the server, so old matching mail shows without loading everything before it.
  const keyFor = (s: Selection, f: Filter) => `${s.account}/${s.folder}${f === "all" ? "" : `#${f}`}`;
  const selKey = sel ? keyFor(sel, filter) : "";
  // What is on screen right now, for replies that arrive after a switch.
  const current = useRef({ sel, search, selKey, filter });
  current.current = { sel, search, selKey, filter };

  const load = useCallback(
    async (s: Selection, query: string, append = false, skip = 0) => {
      const only = current.current.filter;
      const key = `${s.account}/${s.folder}${only === "all" ? "" : `#${only}`}`;
      const matches = (m: MessageSummary) => (only === "unread" ? !m.isRead : only === "flagged" ? m.flagged : true);
      const stillHere = () => current.current.selKey === key && current.current.search === query;
      setLoading(true);
      try {
        let page: MessageSummary[];
        if (s.account === UNIFIED) {
          // Every account's Inbox, newest first.
          const was = append ? listCache.get(key) : undefined;
          const parts = await Promise.all(
            world.current.accounts
              .filter((a) => a.connected)
              .map(async (a) => {
                const inbox = world.current.folders[a.id]?.find((f) => f.wellKnown === "inbox");
                if (!inbox) return [];
                const from = !append ? 0 : a.auth === "google" ? (was?.pages ?? 1) * PAGE_SIZE : (was?.messages ?? []).filter((m) => m.account === a.id && matches(m)).length;
                const list = query ? await api.searchMessages(a.id, inbox.id, query) : await api.listMessages(a.id, inbox.id, from, only);
                return list.map((m) => ({ ...m, account: a.id }));
              }),
          );
          page = parts.flat().sort((x, y) => y.received.localeCompare(x.received));
        } else {
          page = query ? await api.searchMessages(s.account, s.folder, query) : await api.listMessages(s.account, s.folder, skip, only);
        }
        // A page can come back short without being the last one, so only an
        // empty page means the end of the folder.
        const hasMore = !query && page.length > 0;
        const fresh = (before: MessageSummary[]) => {
          const have = new Set(before.map((m) => m.id));
          return page.filter((m) => !have.has(m.id));
        };
        if (!query) {
          const was = append ? listCache.get(key) : undefined;
          const before = was?.messages ?? [];
          listCache.set(key, { messages: [...before, ...fresh(before)], hasMore, pages: (was?.pages ?? 0) + 1 });
          if (!append && only === "all") disk.put(`list/${key}`, page);
          learnContacts(page.flatMap((m) => [m.from, ...m.to]));
        }
        // The person may have moved to another folder while this was loading.
        if (!stillHere()) return;
        setMessages((prev) => {
          if (!append) return page;
          const all = [...prev, ...fresh(prev)];
          return s.account === UNIFIED ? all.sort((x, y) => y.received.localeCompare(x.received)) : all;
        });
        setHasMore(hasMore);
      } catch (e) {
        if (stillHere() && !append && !listCache.has(key)) setMessages([]);
        notify(String(e), true);
      } finally {
        if (stillHere()) setLoading(false);
      }
    },
    [notify],
  );

  // Where the next page starts. Gmail counts in whole pages; the others count
  // messages, which stays right after some have been deleted from the list.
  // In the Unread and Flagged views only messages that still match are counted,
  // because the server's list shrinks as they are read or unflagged.
  const nextSkip = () =>
    account?.auth === "google"
      ? (listCache.get(selKey)?.pages ?? 1) * PAGE_SIZE
      : filter === "unread"
        ? messages.filter((m) => !m.isRead).length
        : filter === "flagged"
          ? messages.filter((m) => m.flagged).length
          : messages.length;

  // Older mail loads by itself when the end of the list scrolls into view.
  const moreMarker = useRef<HTMLLIElement | null>(null);
  const loadingMore = useRef(false);
  // With a filter on (Unread, Flagged…) a page of older mail may add nothing
  // to the list. After several such pages in a row, stop and offer a button,
  // rather than reading the whole mailbox unasked.
  const shownNow = useRef(0);
  const shownAtLastLoad = useRef(-1);
  const emptyLoads = useRef(0);
  const [stalled, setStalled] = useState(false);
  useEffect(() => {
    emptyLoads.current = 0;
    shownAtLastLoad.current = -1;
    setStalled(false);
  }, [sel, filter]);
  useEffect(() => {
    const marker = moreMarker.current;
    if (!marker || !sel || !hasMore || loading || search || stalled) return;
    const watcher = new IntersectionObserver(
      (seen) => {
        if (!seen.some((e) => e.isIntersecting) || loadingMore.current) return;
        emptyLoads.current = shownNow.current === shownAtLastLoad.current ? emptyLoads.current + 1 : 0;
        shownAtLastLoad.current = shownNow.current;
        if (emptyLoads.current >= 6) return setStalled(true);
        loadingMore.current = true;
        load(sel, "", true, nextSkip()).finally(() => (loadingMore.current = false));
      },
      { root: marker.parentElement, rootMargin: "600px 0px" },
    );
    watcher.observe(marker);
    return () => watcher.disconnect();
  }, [sel, hasMore, loading, search, filter, stalled, messages.length, load]);

  useEffect(() => {
    setOpen(null);
    setChecked(new Set());
    // Show what we already have straight away, then refresh behind it.
    const cached = !search && sel ? listCache.get(selKey) : undefined;
    setMessages(cached?.messages ?? []);
    setHasMore(cached?.hasMore ?? false);
    setExpanded(new Set());
    if (sel && !cached && !search) {
      // After a restart, show what was here last time while the real list loads.
      const key = selKey;
      disk.get<MessageSummary[]>(`list/${key}`).then((old) => {
        if (old && current.current.selKey === key && !current.current.search) setMessages((now) => (now.length === 0 ? old : now));
      });
    }
    if (sel) load(sel, search);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selKey, search, load]);

  // Keep the remembered copy of this folder in step with on-screen changes.
  const remember = (next: MessageSummary[]) => {
    const now = current.current;
    if (now.selKey && !now.search) listCache.set(now.selKey, { messages: next, hasMore: listCache.get(now.selKey)?.hasMore ?? false, pages: listCache.get(now.selKey)?.pages ?? 1 });
  };

  useEffect(() => {
    const un = listen<Delivery[]>("mail:new", (e) => {
      for (const id of new Set(e.payload.map((d) => d.account))) {
        reloadFolders(id);
        // Some servers take a few seconds to count a message that just arrived.
        window.setTimeout(() => touchCounts(id, 0), 6000);
      }
      const now = current.current;
      const inboxOf = (a: string) => world.current.folders[a]?.find((f) => f.wellKnown === "inbox")?.id;
      const here = (d: Delivery) => (now.sel?.account === UNIFIED ? d.folderId === inboxOf(d.account) : d.account === now.sel?.account && d.folderId === now.sel?.folder);
      if (now.sel && !now.search && e.payload.some(here)) load(now.sel, "");
    });
    return () => {
      un.then((f) => f());
    };
  }, [reloadFolders, touchCounts, load]);

  const visible = useMemo(() => {
    const shown =
      filter === "unread" ? messages.filter((m) => !m.isRead) : filter === "flagged" ? messages.filter((m) => m.flagged) : filter === "files" ? messages.filter((m) => m.hasAttachments) : messages;
    const picked = catFilter ? shown.filter((m) => (kept.tagged[keyOf(m)] ?? []).includes(catFilter)) : shown;
    const text = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: "base" });
    // The server sends newest first; every other order is worked out here.
    const tagged =
      sort === "newest"
        ? picked
        : [...picked].sort((a, b) =>
            sort === "oldest"
              ? a.received.localeCompare(b.received)
              : sort === "sender"
                ? text(who(a.from), who(b.from)) || b.received.localeCompare(a.received)
                : sort === "subject"
                  ? text(a.subject.replace(/^((re|fwd?):\s*)+/i, ""), b.subject.replace(/^((re|fwd?):\s*)+/i, "")) || b.received.localeCompare(a.received)
                  : Number(a.isRead) - Number(b.isRead) || b.received.localeCompare(a.received),
          );
    if (!sel || pins.size === 0) return tagged;
    const pinned = (m: MessageSummary) => pins.has(keyOf(m));
    return [...tagged.filter(pinned), ...tagged.filter((m) => !pinned(m))];
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [messages, filter, pins, sel, catFilter, kept.tagged, sort]);

  shownNow.current = visible.length;

  const isPinned = (m: MessageSummary) => !!sel && pins.has(keyOf(m));
  const tagsOf = (m: MessageSummary) => (kept.tagged[keyOf(m)] ?? []).map((id) => kept.categories.find((c) => c.id === id)).filter((c) => c !== undefined);
  const toggleTag = (list: MessageSummary[], category: string, force?: boolean) => {
    const add = force ?? !list.every((m) => (ui().tagged[keyOf(m)] ?? []).includes(category));
    setUi((u) => {
      const tagged = { ...u.tagged };
      for (const m of list) {
        const key = keyOf(m);
        const next = (tagged[key] ?? []).filter((c) => c !== category);
        if (add) next.push(category);
        if (next.length) tagged[key] = next;
        else delete tagged[key];
      }
      return { tagged };
    });
  };
  const togglePin = (m: MessageSummary) => {
    if (!sel) return;
    const key = keyOf(m);
    setUi((s) => ({ pins: s.pins.includes(key) ? s.pins.filter((p) => p !== key) : [...s.pins, key] }));
  };

  // Replies grouped under the newest message of their conversation.
  const rows = useMemo(() => {
    const out: { lead: MessageSummary; members: MessageSummary[] }[] = [];
    if (!kept.conversations || search) return visible.map((m) => ({ lead: m, members: [m] }));
    const byThread = new Map<string, MessageSummary[]>();
    for (const m of visible) {
      const group = m.threadId ? byThread.get(m.threadId) : undefined;
      if (group) group.push(m);
      else {
        const members = [m];
        if (m.threadId) byThread.set(m.threadId, members);
        out.push({ lead: m, members });
      }
    }
    return out;
  }, [visible, kept.conversations, search]);

  /** What a row's own buttons act on: the whole conversation while it is folded up. */
  const scope = (m: MessageSummary): MessageSummary[] => {
    const row = rows.find((r) => r.lead.id === m.id);
    return row && row.members.length > 1 && !expanded.has(m.threadId) ? row.members : [m];
  };

  async function act(work: () => Promise<void>) {
    try {
      await work();
    } catch (e) {
      notify(String(e), true);
    }
  }

  const patch = (ids: string[], change: Partial<MessageSummary>) => {
    setMessages((list) => {
      const next = list.map((m) => (ids.includes(m.id) ? { ...m, ...change } : m));
      remember(next);
      return next;
    });
    setOpen((o) => (o && ids.includes(o.id) ? { ...o, ...change } : o));
  };

  const dropFromList = (ids: string[]) => {
    setMessages((list) => {
      const next = list.filter((m) => !ids.includes(m.id));
      remember(next);
      return next;
    });
    setChecked(new Set());
    if (!open || !ids.includes(open.id)) return;
    // The open message is going: show the one below it, or the one above
    // when it was the last, so reading can carry on without another click.
    const order = rows.flatMap((r) => r.members);
    const at = order.findIndex((m) => m.id === open.id);
    const stays = (m: MessageSummary) => !ids.includes(m.id);
    const next = at < 0 ? undefined : (order.slice(at + 1).find(stays) ?? order.slice(0, at).reverse().find(stays));
    if (next) openMessage(next);
    else setOpen(null);
  };

  /**
   * The screen has already been updated. Say it worked only once the server
   * agrees; if it refuses, say that instead and show the truth again.
   */
  const settle = (s: Selection, work: Promise<unknown>, done?: string) =>
    work
      .then(() => {
        if (done) notify(done);
        touchCounts(s.account);
      })
      .catch((e) => {
        notify(String(e), true);
        // Show the truth again, whichever list is on screen now.
        listCache.delete(`${s.account}/${s.folder}`);
        const now = current.current;
        if (now.sel && ((now.sel.account === s.account && now.sel.folder === s.folder) || now.sel.account === UNIFIED)) {
          listCache.delete(now.selKey);
          load(now.sel, now.search);
        }
        reloadFolders(s.account);
      });

  /** What the toolbar acts on: ticked messages, or else the open one. */
  const targets = (): MessageSummary[] => (checked.size > 0 ? messages.filter((m) => checked.has(m.id)) : open ? [open] : []);
  const hasTargets = checked.size > 0 || open !== null;

  const openMessage = (m: MessageSummary) =>
    act(async () => {
      if (!sel) return;
      const s = homeOf(m);
      // A message in Drafts is unfinished: opening it carries on writing.
      if (foldersFor(s.account).find((f) => f.id === s.folder)?.wellKnown === "drafts") return continueDraft(s.account, m);
      setShowImages(false);
      // Show the header at once; the text follows (instantly if seen before).
      const cached = bodyCache.get(`${s.account}/${m.id}`);
      setOpen(cached ? { ...cached, account: m.account, isRead: true, flagged: m.flagged } : { ...m, isRead: true, cc: [], bodyHtml: "", attachments: [], warnings: [], loading: true });
      const body = cached ? null : fetchBody(s.account, m.id);
      if (!m.isRead) {
        patch([m.id], { isRead: true });
        adjustUnread(s.account, s.folder, -1);
        settle(s, api.setRead(s.account, m.id, true));
      }
      if (body) {
        try {
          const full = await body;
          setOpen((o) => (o && o.id === m.id ? { ...full, account: m.account, isRead: o.isRead, flagged: o.flagged } : o));
        } catch (e) {
          setOpen((o) => (o && o.id === m.id ? null : o));
          throw e;
        }
      }
    });

  /** Open a message from the Drafts folder in the compose window. */
  const continueDraft = async (owner: string, m: MessageSummary) => {
    // The copy on this computer knows the files to attach and what it replies to.
    const local = ui().drafts.find((d) => d.account === owner && d.serverId && (d.serverId === m.id || d.serverId.replace(/^draft:/, "") === m.id.split(":")[0]));
    const full = await api.getMessage(owner, m.id);
    setDraft({
      account: owner,
      to: full.to.map((a) => a.address).filter(Boolean).join(", "),
      cc: full.cc.map((a) => a.address).filter(Boolean).join(", "),
      subject: full.subject,
      bodyHtml: full.bodyHtml,
      replyToId: local?.replyToId ?? null,
      forwardOfId: local?.forwardOfId ?? null,
      files: local?.files,
      localId: local?.id,
      serverId: m.id,
    });
  };

  // Start fetching a message when the pointer rests on it, so the click feels instant.
  const hoverTimer = useRef<number | undefined>(undefined);
  const warm = (m: MessageSummary) => {
    window.clearTimeout(hoverTimer.current);
    // Password IMAP accounts work through one connection, where fetching
    // ahead would only get in the way of the next click.
    const owner = accountOf(m);
    if (!sel || (owner?.kind === "imap" && owner.auth !== "google")) return;
    const s = homeOf(m);
    hoverTimer.current = window.setTimeout(() => fetchBody(s.account, m.id).catch(() => {}), 150);
  };

  const setRead = (list: MessageSummary[], read: boolean) => {
    if (!sel || list.length === 0) return;
    patch(list.map((m) => m.id), { isRead: read });
    perAccount(list, (s, group) => {
      const changing = group.filter((m) => m.isRead !== read);
      adjustUnread(s.account, s.folder, read ? -changing.length : changing.length);
      settle(s, (async () => {
        for (const m of changing) await api.setRead(s.account, m.id, read);
      })());
    });
  };

  const setFlag = (list: MessageSummary[], flagged: boolean) => {
    if (!sel || list.length === 0) return;
    patch(list.map((m) => m.id), { flagged });
    perAccount(list, (s, group) =>
      settle(s, (async () => {
        for (const m of group) await api.setFlag(s.account, m.id, flagged);
      })()),
    );
  };

  const count = (n: number) => (n === 1 ? "1 message" : `${n} messages`);

  /** Move messages of one account to one of that account's folders. */
  const moveIn = (s: Selection, list: MessageSummary[], dest: string) => {
    if (list.length === 0 || dest === s.folder) return;
    const ids = list.map((m) => m.id);
    dropFromList(ids);
    adjustUnread(s.account, s.folder, -list.filter((m) => !m.isRead).length);
    forgetBodies(s.account, ids);
    listCache.delete(`${s.account}/${dest}`);
    const done = `Moved ${count(list.length)} to ${foldersFor(s.account).find((f) => f.id === dest)?.name ?? "the folder"}.`;
    settle(
      s,
      (async () => {
        for (const id of ids) await api.moveMessage(s.account, id, dest);
      })(),
      done,
    );
  };

  /** Move to a folder; it must belong to the account the messages are in. */
  const moveTo = (list: MessageSummary[], dest: string) => {
    if (!sel) return;
    perAccount(list, (s, group) => {
      if (foldersFor(s.account).some((f) => f.id === dest)) moveIn(s, group, dest);
    });
  };

  /** Move to each account's own folder of a kind (archive, junk…). */
  const moveToKind = (list: MessageSummary[], kind: string, missing: string) => {
    if (!sel) return;
    perAccount(list, (s, group) => {
      const dest = foldersFor(s.account).find((f) => f.wellKnown === kind);
      if (dest) moveIn(s, group, dest.id);
      else notify(missing, true);
    });
  };

  const remove = (list: MessageSummary[]) => {
    if (!sel || list.length === 0) return;
    perAccount(list, (s, group) => {
      const all = foldersFor(s.account);
      const bin = all.find((f) => f.wellKnown === "deleteditems");
      const permanent = all.find((f) => f.id === s.folder)?.wellKnown === "deleteditems";
      const ids = group.map((m) => m.id);
      dropFromList(ids);
      adjustUnread(s.account, s.folder, -group.filter((m) => !m.isRead).length);
      forgetBodies(s.account, ids);
      if (bin) listCache.delete(`${s.account}/${bin.id}`);
      const done = permanent ? "Deleted permanently." : `Moved ${count(group.length)} to ${bin?.name ?? "Deleted Items"}.`;
      settle(
        s,
        (async () => {
          for (const id of ids) await api.deleteMessage(s.account, id, permanent);
        })(),
        done,
      );
    });
  };

  const archive = (list: MessageSummary[]) => moveToKind(list, "archive", "This account has no Archive folder.");

  function compose() {
    const from = account?.connected ? account : accounts.find((a) => a.connected);
    if (!from) return notify("Add an account before writing a message.", true);
    setDraft({ account: from.id, to: "", cc: "", subject: "", replyToId: null, forwardOfId: null });
  }

  function replyTo(m: MessageFull, all: boolean) {
    const owner = accountOf(m);
    if (!sel || !owner) return;
    const me = owner.email.toLowerCase();
    const others = all ? [...m.to, ...m.cc].map((a) => a.address).filter((a) => a && a.toLowerCase() !== me && a !== m.from.address) : [];
    setDraft({
      account: owner.id,
      to: m.from.address,
      cc: [...new Set(others)].join(", "),
      subject: /^re:/i.test(m.subject) ? m.subject : `Re: ${m.subject}`,
      quoteHtml: m.bodyHtml,
      quoteHeader: escapeHtml(`On ${formatWhen(m.received, true)}, ${who(m.from)} wrote:`),
      replyToId: m.id,
      forwardOfId: null,
    });
  }

  function forwardOf(m: MessageFull) {
    if (!sel) return;
    const lines = [`From: ${who(m.from)} <${m.from.address}>`, `Sent: ${formatWhen(m.received, true)}`, `To: ${m.to.map(who).join(", ")}`, `Subject: ${m.subject}`];
    setDraft({
      account: acct(m),
      to: "",
      cc: "",
      subject: /^fwd?:/i.test(m.subject) ? m.subject : `Fwd: ${m.subject}`,
      quoteHtml: m.bodyHtml,
      quoteHeader: `<b>Forwarded message</b><br>${lines.map(escapeHtml).join("<br>")}`,
      replyToId: null,
      forwardOfId: m.id,
    });
  }

  const reply = (all: boolean) => {
    if (open && !open.loading) replyTo(open, all);
  };
  const forward = () => {
    if (open && !open.loading) forwardOf(open);
  };

  /** Fetch a message's text (instant if already seen), then do something with it. */
  const withBody = (m: MessageSummary, then: (full: MessageFull) => void) =>
    act(async () => {
      if (!sel) return;
      then({ ...(await fetchBody(acct(m), m.id)), account: m.account });
    });

  /** Folders these messages could move to; none when they span accounts. */
  const allUnread = accounts.reduce((sum, a) => sum + (foldersFor(a.id).find((f) => f.wellKnown === "inbox")?.unread ?? 0), 0);
  const moveChoices = (list: MessageSummary[]): Folder[] => {
    const owners = new Set(list.map(acct));
    if (owners.size !== 1) return [];
    const from = homeOf(list[0]).folder;
    return foldersFor([...owners][0]).filter((f) => f.id !== from && f.wellKnown !== "drafts");
  };

  const reportJunk = (m: MessageSummary) => moveToKind([m], "junkemail", "This account has no junk folder.");

  /** A rule that sends everything from this sender to junk, plus this message. */
  const blockSender = (m: MessageSummary) =>
    act(async () => {
      if (!sel || !m.from.address) return;
      const s = homeOf(m);
      const all = foldersFor(s.account);
      const dest = all.find((f) => f.wellKnown === "junkemail") ?? all.find((f) => f.wellKnown === "deleteditems");
      if (!dest) return notify("This account has no junk folder to send blocked mail to.", true);
      await api.saveRule(s.account, { id: "", name: `Block ${m.from.address}`, enabled: true, senderContains: [m.from.address], subjectContains: [], moveToFolder: dest.id, markRead: true, stopProcessing: true, extra: false, recipientContains: [], hasAttachment: false, flag: false, delete: false, serverId: "" });
      notify(`Blocked ${m.from.address}. New mail from them goes to ${dest.name}. Undo this under Rules.`);
      moveIn(s, [m], dest.id);
    });

  const copyAddress = (m: MessageSummary) =>
    act(async () => {
      await navigator.clipboard.writeText(m.from.address);
      notify(`Copied ${m.from.address}.`);
    });

  const step = (by: number) => {
    if (visible.length === 0) return;
    const at = open ? visible.findIndex((m) => m.id === open.id) : -1;
    const next = visible[Math.min(visible.length - 1, Math.max(0, at + by))];
    if (next && next.id !== open?.id) openMessage(next);
  };

  useHotkeys(
    draft
      ? []
      : [
          ["mod+N", compose],
          ["R", () => reply(false)],
          ["shift+R", () => reply(true)],
          ["F", forward],
          ["E", () => archive(targets())],
          ["Delete", () => remove(targets())],
          ["U", () => setRead(targets(), !targets().every((m) => m.isRead))],
          ["S", () => setFlag(targets(), !targets().every((m) => m.flagged))],
          ["mod+P", () => printMessage()],
          ["J", () => step(1)],
          ["K", () => step(-1)],
        ],
  );

  const refresh = () =>
    act(async () => {
      // The open folder first, since that is what the person is looking at.
      if (sel) await load(sel, search);
      await Promise.all(accounts.filter((a) => a.connected).map((a) => reloadFolders(a.id)));
    });

  const toggleMute = (a: string, f: Folder) => {
    const key = muteKey(a, f.id);
    return props.updatePrefs({ ...prefs, mutedFolders: prefs.mutedFolders.includes(key) ? prefs.mutedFolders.filter((x) => x !== key) : [...prefs.mutedFolders, key] });
  };

  const addFolder = () =>
    act(async () => {
      const pending = newFolder;
      setNewFolder(null);
      const name = pending?.name.trim();
      if (!pending || !name) return;
      await api.createFolder(pending.account, name, null);
      await reloadFolders(pending.account);
    });

  const removeFolder = (a: string, f: Folder) =>
    act(async () => {
      await api.deleteFolder(a, f.id);
      const key = muteKey(a, f.id);
      if (prefs.mutedFolders.includes(key)) await props.updatePrefs({ ...prefs, mutedFolders: prefs.mutedFolders.filter((x) => x !== key) });
      await reloadFolders(a);
      notify(`Deleted the folder ${f.name}.`);
    });

  const simulate = (a: string) =>
    act(async () => {
      const d = await api.simulateIncoming(a);
      const name = props.folders[a]?.find((f) => f.id === d.folderId)?.name ?? "a folder";
      notify(d.notified ? `Sample mail delivered to ${name}. A desktop notification was shown.` : `Sample mail delivered to ${name}. No notification, because that folder is silent or notifications are off.`);
    });

  /** Hide messages until a chosen time: they wait in a "Snoozed" folder and come back unread. */
  const snooze = (list: MessageSummary[], until: Date) => {
    if (!sel || list.length === 0) return;
    perAccount(list, (s, group) =>
      act(async () => {
        let parking = foldersFor(s.account).find((f) => f.name.toLowerCase() === "snoozed");
        if (!parking) {
          await api.createFolder(s.account, "Snoozed", null);
          await reloadFolders(s.account);
          parking = (await api.listFolders(s.account)).find((f) => f.name.toLowerCase() === "snoozed");
        }
        if (!parking) throw new Error("Couldn't make a Snoozed folder in this account.");
        if (parking.id === s.folder) return notify("These messages are already snoozed.", true);
        const dest = parking.id;
        dropFromList(group.map((m) => m.id));
        adjustUnread(s.account, s.folder, -group.filter((m) => !m.isRead).length);
        listCache.delete(`${s.account}/${dest}`);
        settle(
          s,
          (async () => {
            for (const m of group) {
              const id = await api.moveMessage(s.account, m.id, dest);
              setUi((u) => ({ snoozes: [...u.snoozes, { account: s.account, id, backTo: s.folder, subject: m.subject, until: until.toISOString() }] }));
            }
          })(),
          `Snoozed until ${formatWhen(until.toISOString(), true)}.`,
        );
      }),
    );
  };

  // Bring snoozed messages back when their time comes, and chase unanswered mail.
  useEffect(() => {
    const tick = async () => {
      const now = Date.now();
      for (const z of ui().snoozes.filter((x) => new Date(x.until).getTime() <= now)) {
        if (!accounts.some((a) => a.id === z.account && a.connected)) continue;
        setUi((u) => ({ snoozes: u.snoozes.filter((x) => x.id !== z.id) }));
        try {
          const id = await api.moveMessage(z.account, z.id, z.backTo);
          await api.setRead(z.account, id, false).catch(() => {});
          listCache.delete(`${z.account}/${z.backTo}`);
          notifications.show({ message: `Back from snooze: ${z.subject || "(no subject)"}`, autoClose: 8000 });
          reloadFolders(z.account);
          const here = current.current;
          if (here.sel && !here.search && (here.sel.account === UNIFIED || (here.sel.account === z.account && here.sel.folder === z.backTo))) load(here.sel, "");
        } catch (e) {
          notify(`A snoozed message couldn't be brought back: ${String(e)}`, true);
        }
      }
      for (const f of ui().followUps.filter((x) => new Date(x.due).getTime() <= now)) {
        if (!accounts.some((a) => a.id === f.account && a.connected)) continue;
        setUi((u) => ({ followUps: u.followUps.filter((x) => x.id !== f.id) }));
        const inbox = props.folders[f.account]?.find((x) => x.wellKnown === "inbox");
        const bare = f.subject.replace(/^((re|fwd?|fw):\s*)+/i, "");
        const found = inbox ? await api.searchMessages(f.account, inbox.id, bare).catch(() => []) : [];
        if (found.some((m) => m.from.address.toLowerCase() === f.to.toLowerCase())) continue;
        notifications.show({ title: "No reply yet", message: `${f.to} hasn't answered "${f.subject}".`, autoClose: false, color: "yellow" });
      }
    };
    const timer = window.setInterval(tick, 30_000);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [accounts, props.folders, load]);

  const runQuickStep = (q: QuickStep, list: MessageSummary[]) => {
    if (list.length === 0) return;
    if (q.markRead) setRead(list, true);
    if (q.flag) setFlag(list, true);
    if (q.category) toggleTag(list, q.category, true);
    if (q.then === "archive") archive(list);
    else if (q.then === "delete") remove(list);
    else if (q.then === "move")
      perAccount(list, (s, group) => {
        const dest = foldersFor(s.account).find((f) => f.name === q.moveTo);
        if (dest) moveIn(s, group, dest.id);
        else notify(`This account has no folder called ${q.moveTo}.`, true);
      });
  };

  const saveSearch = () => {
    if (!sel || !search) return;
    setUi((u) => ({ savedSearches: [...u.savedSearches.filter((x) => !(x.account === sel.account && x.folder === sel.folder && x.query === search)), { id: newId(), name: search, account: sel.account, folder: sel.folder, query: search }] }));
    notify("Search saved. It's listed above your folders.");
  };

  /** Open a link from a message: in the browser, after a check. */
  const followLink = (href: string, shown: string) =>
    act(async () => {
      if (/^mailto:/i.test(href)) return linkHandler.current(href);
      if (!/^https?:\/\//i.test(href)) return notify("That link can't be opened from here.", true);
      // A link that shows one web address but leads to another is a common trick.
      const shownHost = /^(?:https?:\/\/)?((?:[a-z0-9-]+\.)+[a-z]{2,})(?:[/:?#]|$)/i.exec(shown.trim())?.[1]?.toLowerCase().replace(/^www\./, "");
      const realHost = new URL(href).hostname.toLowerCase().replace(/^www\./, "");
      if (shownHost && shownHost !== realHost && !realHost.endsWith(`.${shownHost}`)) {
        const go = await confirm(`This link says "${shownHost}" but really goes to "${realHost}".\n\nOpen it anyway?`, { title: "Check this link", kind: "warning" });
        if (!go) return;
      }
      await openUrl(href);
    });
  const followRef = useRef(followLink);
  followRef.current = followLink;

  /**
   * Prepare the links in a message. The frame runs no scripts at all, so a
   * click is not seen here: it becomes a navigation, which the backend stops
   * and reports as "mail:link".
   */
  const wireFrame = (frame: HTMLIFrameElement) => {
    const doc = frame.contentDocument;
    if (!doc) return;
    doc.querySelectorAll("a[href]").forEach((a) => {
      a.removeAttribute("target");
      if (!a.getAttribute("title")) a.setAttribute("title", a.getAttribute("href") ?? "");
    });
  };
  useEffect(() => {
    const un = listen<string>("mail:link", (e) => {
      const frame = document.querySelector<HTMLIFrameElement>('iframe[title="Message"]');
      const links = Array.from(frame?.contentDocument?.querySelectorAll<HTMLAnchorElement>("a[href]") ?? []);
      const link = links.find((a) => a.href === e.payload || a.getAttribute("href") === e.payload);
      followRef.current(e.payload, link?.textContent ?? "");
    });
    return () => {
      un.then((f) => f());
    };
  }, []);

  const refreshQueue = () => api.listScheduled().then(setScheduled).catch(() => {});
  useEffect(() => {
    refreshQueue();
  }, []);

  /** Take a message back out of the send queue and open it for editing. */
  const takeBack = (queueId: string) =>
    act(async () => {
      const item = await api.cancelScheduled(queueId);
      notifications.hide(`undo-${queueId}`);
      refreshQueue();
      const m = item.message;
      setDraft({ account: item.account, to: m.to.join(", "), cc: m.cc.join(", "), subject: m.subject, replyToId: m.replyToId, forwardOfId: m.forwardOfId, bodyHtml: m.bodyHtml, files: m.attachments });
    });

  const afterSend = (sent: Sent) => {
    setDraft(null);
    refreshQueue();
    if (sent.later) return notify(`Scheduled for ${formatWhen(sent.later.toISOString(), true)}. It is sent only while Postie is running.`);
    notifications.clean();
    notifications.show({
      id: `undo-${sent.queueId}`,
      autoClose: UNDO_SECONDS * 1000,
      message: (
        <Group gap="sm" justify="space-between" wrap="nowrap">
          <Text size="sm">Sending…</Text>
          <Button size="compact-xs" variant="light" onClick={() => takeBack(sent.queueId)}>
            Undo
          </Button>
        </Group>
      ),
    });
  };

  // The send queue reports back when each message has really gone.
  useEffect(() => {
    const un = listen<{ id: string; account: string; ok: boolean; error: string }>("mail:sent", (e) => {
      const { id, account: from, ok, error } = e.payload;
      refreshQueue();
      if (!ok) {
        notify(`Not sent: ${error} The message has been opened again so nothing is lost.`, true);
        takeBack(id);
        return;
      }
      notify("Message sent.");
      touchCounts(from);
      const sentFolder = props.folders[from]?.find((f) => f.wellKnown === "sentitems");
      if (sentFolder) listCache.delete(`${from}/${sentFolder.id}`);
      const now = current.current;
      if (sentFolder && now.sel?.account === from && now.sel.folder === sentFolder.id && !now.search) load(now.sel, "");
    });
    return () => {
      un.then((f) => f());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.folders, load]);

  /** Start a message from an email link (mailto:), or a blank one. */
  const composeFromLink = (link: string) => {
    const from = accounts.find((a) => a.connected);
    if (!from) return;
    let to = "";
    let subject = "";
    let cc = "";
    if (/^mailto:/i.test(link)) {
      const [address, query = ""] = link.slice(7).split("?");
      const params = new URLSearchParams(query);
      try {
        to = [decodeURIComponent(address), params.get("to") ?? ""].filter(Boolean).join(", ");
      } catch {
        to = address;
      }
      subject = params.get("subject") ?? "";
      cc = params.get("cc") ?? "";
    }
    setDraft({ account: from.id, to, cc, subject, replyToId: null, forwardOfId: null });
  };
  const linkHandler = useRef(composeFromLink);
  linkHandler.current = composeFromLink;
  const startedWithLink = useRef(false);
  useEffect(() => {
    // An email link the app was started with, once the accounts are ready.
    if (startedWithLink.current || !accounts.some((a) => a.connected)) return;
    startedWithLink.current = true;
    api
      .takeStartupLink()
      .then((link) => link && linkHandler.current(link))
      .catch(() => {});
  }, [accounts]);
  useEffect(() => {
    const links = listen<string>("compose:link", (e) => linkHandler.current(e.payload));
    // The AI assistant put a message in the send queue.
    const queued = listen<string>("mail:queued", () => refreshQueue());
    // A button on a desktop notification changed something: show the truth.
    // A folder shown from this computer's copy was compared with the server
    // and differs: fold the fresh newest page into what is on screen, keeping
    // the place in the list and any older mail already loaded.
    const synced = listen<{ account: string; folderId: string }>("mail:synced", (e) => {
      const now = current.current;
      const { account, folderId } = e.payload;
      // Mail found this way did not come through the new-mail check, so the
      // unread badges have to be asked for here.
      touchCounts(account);
      if (!now.sel || now.search) return;
      const only = now.filter;
      const unified = now.sel.account === UNIFIED;
      if (unified ? world.current.folders[account]?.find((f) => f.wellKnown === "inbox")?.id !== folderId : now.sel.account !== account || now.sel.folder !== folderId) return;
      const key = now.selKey;
      api
        .listMessages(account, folderId, 0, only)
        .then((list) => {
          if (current.current.selKey !== key || current.current.search) return;
          // Nothing unread (or flagged) is a real answer; an empty plain page is not worth acting on here.
          if (list.length === 0 && only === "all") return;
          const page = unified ? list.map((m) => ({ ...m, account })) : list;
          setMessages((prev) => {
            const mine = unified ? prev.filter((m) => m.account === account) : prev;
            const have = new Set(page.map((m) => m.id));
            const oldest = page.reduce((least, m) => (m.received < least ? m.received : least), page[0]?.received ?? "");
            const older = page.length ? mine.filter((m) => m.received < oldest && !have.has(m.id)) : [];
            const merged = [...page, ...older];
            const mark = (l: MessageSummary[]) => l.map((m) => `${m.id}${m.isRead ? "r" : "u"}${m.flagged ? "f" : ""}`).join("|");
            if (mark(merged) === mark(mine)) return prev;
            const next = unified ? [...prev.filter((m) => m.account !== account), ...merged].sort((x, y) => y.received.localeCompare(x.received)) : merged;
            remember(next);
            return next;
          });
        })
        .catch(() => {});
    });
    // A search was answered from this computer first; these are the server's
    // finds, which may include matches inside message texts.
    const found = listen<{ account: string; folderId: string; query: string; messages: MessageSummary[] }>("mail:found", (e) => {
      const now = current.current;
      const { account, folderId, query, messages: list } = e.payload;
      if (!now.sel || now.search.trim() !== query) return;
      const unified = now.sel.account === UNIFIED;
      if (unified ? world.current.folders[account]?.find((f) => f.wellKnown === "inbox")?.id !== folderId : now.sel.account !== account || now.sel.folder !== folderId) return;
      setMessages((prev) => {
        const have = new Set(prev.map((m) => m.id));
        const extra = list.filter((m) => !have.has(m.id)).map((m) => (unified ? { ...m, account } : m));
        return extra.length ? [...prev, ...extra].sort((x, y) => y.received.localeCompare(x.received)) : prev;
      });
    });
    const changes = listen<string>("mail:changed", (e) => {
      reloadFolders(e.payload);
      const now = current.current;
      if (now.sel && (now.sel.account === e.payload || now.sel.account === UNIFIED)) {
        listCache.delete(now.selKey);
        load(now.sel, now.search);
      }
    });
    return () => {
      links.then((f) => f());
      queued.then((f) => f());
      changes.then((f) => f());
      synced.then((f) => f());
      found.then((f) => f());
    };
  }, [reloadFolders, load]);

  const openSavedDraft = (id: string) => {
    const d = kept.drafts.find((x) => x.id === id);
if (d) {
      const usable = accounts.some((a) => a.id === d.account && a.connected);
      setDraft({ account: usable ? d.account : (accounts.find((a) => a.connected)?.id ?? d.account), to: d.to, cc: d.cc, subject: d.subject, replyToId: d.replyToId, forwardOfId: d.forwardOfId, bodyHtml: d.bodyHtml, localId: d.id, files: d.files, serverId: usable ? d.serverId : undefined });
    }
  };

  const openAttachment = (id: string) =>
    act(async () => {
      if (!open || !sel) return;
      await api.openAttachment(acct(open), open.id, id);
    });

  /** Save the whole message as a mail file other apps can open. */
  const saveAsFile = () =>
    act(async () => {
      if (!open || !sel) return;
      notify(`Saved to ${await api.saveMessage(acct(open), open.id, open.subject)}`);
    });

  /** Print the open message, with who it is from and when. The print window can also save a PDF. */
  const printMessage = () => {
    if (!open || open.loading) return;
    const line = (label: string, value: string) => (value ? `<tr><th>${label}</th><td>${escapeHtml(value)}</td></tr>` : "");
    const people = (list: { name: string; address: string }[]) => list.map((a) => (a.name ? `${a.name} <${a.address}>` : a.address)).join(", ");
    const head = `<table class="tm-head">${line("From", people([open.from]))}${line("To", people(open.to))}${line("Cc", people(open.cc))}${line("Date", formatWhen(open.received, true))}${line("Attachments", open.attachments.map((a) => a.name).join(", "))}</table>`;
    const body = opened?.id === open.id ? `<pre style="white-space:pre-wrap;font-family:inherit">${escapeHtml(opened.text)}</pre>` : open.bodyHtml;
    const img = showImages ? "data: https:" : "data:";
    const frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-same-origin allow-modals");
    frame.style.cssText = "position:fixed;right:0;bottom:0;width:0;height:0;border:0;visibility:hidden";
    frame.srcdoc = `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src ${img}; style-src 'unsafe-inline'"><title>${escapeHtml(open.subject)}</title><style>body{font:14px/1.45 system-ui,sans-serif;color:#000;margin:24px}h1{font-size:20px;margin:0 0 10px}.tm-head{border-collapse:collapse;margin-bottom:14px;font-size:13px}.tm-head th{text-align:left;vertical-align:top;padding:1px 12px 1px 0;color:#555;font-weight:600}.tm-rule{border:0;border-top:1px solid #999;margin:0 0 16px}img{max-width:100%;height:auto}</style></head><body><h1>${escapeHtml(open.subject || "(no subject)")}</h1>${head}<hr class="tm-rule">${body}</body></html>`;
    frame.onload = () => {
      try {
        frame.contentWindow?.focus();
        frame.contentWindow?.print();
      } catch (e) {
        notify(`Printing didn't start: ${String(e)}`, true);
      }
      // Leave it in place while the print window is open, then tidy up.
      window.setTimeout(() => frame.remove(), 120_000);
    };
    document.body.appendChild(frame);
  };

  /** Leave a mailing list, the way its sender asks for it to be done. */
  const unsubscribe = () =>
    act(async () => {
      const how = open?.unsubscribe;
      if (!open || !how) return;
      const sender = who(open.from);
      if (how.oneClick) {
        if (!(await confirm(`Unsubscribe from ${sender}?\n\nPostie will tell their server directly to stop sending you this mailing.`, { title: "Unsubscribe", kind: "warning" }))) return;
        await api.unsubscribeOneClick(how.url);
        return notify(`Asked ${sender} to stop. It can take a few days to take effect.`);
      }
      if (how.mailto) {
        const [address, query = ""] = how.mailto.split("?");
        const params = new URLSearchParams(query);
        if (!(await confirm(`Unsubscribe from ${sender}?\n\nThis sends an email from your account to ${address} asking to be taken off the list.`, { title: "Unsubscribe", kind: "warning" }))) return;
        await api.sendMessage(acct(open), { to: [decodeURIComponent(address)], cc: [], subject: params.get("subject") ?? "unsubscribe", bodyHtml: escapeHtml(params.get("body") ?? "unsubscribe"), replyToId: null, forwardOfId: null, attachments: [], important: false, requestReceipt: false });
        return notify(`Sent an unsubscribe request to ${address}.`);
      }
      if (await confirm(`Unsubscribe from ${sender}?\n\nThis opens their unsubscribe page in your browser:\n${how.url}`, { title: "Unsubscribe", kind: "warning" })) await openUrl(how.url);
    });

  const saveAttachment = (id: string) =>
    act(async () => {
      if (!open || !sel) return;
      notify(`Saved to ${await api.saveAttachment(acct(open), open.id, id)}`);
    });

  // Message HTML is untrusted: it is shown in a sandboxed frame that cannot run
  // scripts, and remote images stay blocked until asked for.
  // The PGP block inside the open message, if there is one.
  const armored = useMemo(() => {
    if (!open || !open.bodyHtml.includes("-----BEGIN PGP ")) return "";
    const text = new DOMParser().parseFromString(open.bodyHtml.replace(/<br\s*\/?>/gi, "\n"), "text/html").body.textContent ?? "";
    return /-----BEGIN PGP (?:MESSAGE|SIGNED MESSAGE)-----[\s\S]*?-----END PGP (?:MESSAGE|SIGNATURE)-----/.exec(text)?.[0] ?? "";
  }, [open]);
  const decrypt = () =>
    act(async () => {
      if (!open || !armored) return;
      const id = open.id;
      const result = await api.pgpOpen(armored);
      setOpened({ id, ...result });
    });

  const frameDoc = useMemo(() => {
    if (!open) return "";
    const img = showImages ? "data: https:" : "data:";
    if (opened && opened.id === open.id) {
      return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'"><style>body{font:15px/1.5 system-ui,sans-serif;color:#1d1b19;background:#fff;margin:16px;white-space:pre-wrap;overflow-wrap:anywhere}</style></head><body>${escapeHtml(opened.text)}</body></html>`;
    }
    return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src ${img}; style-src 'unsafe-inline'"><base target="_self"><style>body{font:15px/1.5 system-ui,sans-serif;color:#1d1b19;background:#fff;margin:16px;overflow-wrap:anywhere}img{max-width:100%;height:auto}blockquote{margin:0 0 0 8px;padding-left:12px;border-left:3px solid #d6d0c8;color:#55504a}</style></head><body>${open.bodyHtml}</body></html>`;
  }, [open, showImages, opened]);
  const hasRemoteImages = !!open && /<img[^>]+src\s*=\s*["']?https?:/i.test(open.bodyHtml);

  const allChecked = visible.length > 0 && visible.every((m) => checked.has(m.id));
  const toggleCheck = (id: string) =>
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  /** Where a Shift-selection starts: the message last clicked or ticked. */
  const anchor = useRef<string | null>(null);
  /** Select every message from the anchor to this one, as shown on screen.
   *  A folded conversation counts as all of its messages. */
  const selectTo = (id: string, keep: boolean) => {
    const shown = rows.flatMap(({ lead, members }) => (members.length > 1 && !expanded.has(lead.threadId) ? [{ id: lead.id, ids: members.map((x) => x.id) }] : members.map((x) => ({ id: x.id, ids: [x.id] }))));
    const to = shown.findIndex((r) => r.id === id);
    if (to < 0) return;
    const start = anchor.current ?? open?.id ?? id;
    const found = shown.findIndex((r) => r.ids.includes(start));
    const from = found < 0 ? to : found;
    const range = shown.slice(Math.min(from, to), Math.max(from, to) + 1).flatMap((r) => r.ids);
    setChecked((prev) => new Set(keep ? [...prev, ...range] : range));
    if (anchor.current === null) anchor.current = start;
  };
  /** Shift-click selects a range and Ctrl-click adds or removes one message,
   *  without opening anything. Returns whether the click was one of those. */
  const pickWith = (m: MessageSummary, e: { shiftKey: boolean; ctrlKey: boolean; metaKey: boolean }) => {
    if (e.shiftKey) {
      selectTo(m.id, e.ctrlKey || e.metaKey);
      return true;
    }
    if (e.ctrlKey || e.metaKey) {
      // The open message joins the selection, as it was the one "selected" until now.
      if (checked.size === 0 && open && open.id !== m.id) setChecked(new Set([open.id]));
      toggleCheck(m.id);
      anchor.current = m.id;
      return true;
    }
    return false;
  };

  const tool = (label: string, Icon: typeof Inbox, run: () => void, disabled = false, text?: string) => (
    <Tooltip label={label} openDelay={400} key={label}>
      <Button variant="subtle" color="gray" size="compact-md" leftSection={<Icon size={16} />} onClick={run} disabled={disabled} aria-label={label}>
        {text ?? label}
      </Button>
    </Tooltip>
  );

  const paneOff = prefs.readingPane === "off";

  return (
    <div
      className={`mail pane-${prefs.readingPane} ${paneOff && open ? "reading" : ""}`}
      style={{ "--folders-w": `${foldersW}px`, "--list-w": `${listW}px` } as React.CSSProperties}
    >
      <div className="split split-folders" title="Drag to resize. Double-click to reset." {...dragEdge("folders")} />
      <div className="split split-list" title="Drag to resize. Double-click to reset." {...dragEdge("list")} />
      <div className="commands">
        <Button.Group>
          <Button leftSection={<PenLine size={16} />} onClick={compose}>
            New message
          </Button>
          <Menu position="bottom-start" withinPortal onOpen={refreshQueue}>
            <Menu.Target>
              <Button px={8} aria-label="Drafts and scheduled messages">
                <ChevronDown size={16} />
                {kept.drafts.length + scheduled.length > 0 && <span className="count-dot">{kept.drafts.length + scheduled.length}</span>}
              </Button>
            </Menu.Target>
            <Menu.Dropdown maw={360} mah={420} style={{ overflowY: "auto" }}>
              <Menu.Label>Drafts</Menu.Label>
              {kept.drafts.length === 0 && <Menu.Item disabled>No drafts</Menu.Item>}
              {kept.drafts.map((d) => (
                <Menu.Item
                  key={d.id}
                  leftSection={<FileText size={15} />}
                  onClick={() => openSavedDraft(d.id)}
                  rightSection={
                    <ActionIcon
                      component="span"
                      variant="subtle"
                      color="gray"
                      size="sm"
                      aria-label="Delete this draft"
                      onClick={(e) => {
                        e.stopPropagation();
                        setUi((u) => ({ drafts: u.drafts.filter((x) => x.id !== d.id) }));
                      }}
                    >
                      <Trash2 size={13} />
                    </ActionIcon>
                  }
                >
                  <Text size="sm" lineClamp={1}>
                    {d.subject || "(no subject)"}
                  </Text>
                  <Text size="xs" c="dimmed" lineClamp={1}>
                    {d.to || "No recipient yet"} · {formatWhen(d.saved)}
                  </Text>
                </Menu.Item>
              ))}
              <Menu.Divider />
              <Menu.Label>Waiting to be sent</Menu.Label>
              {scheduled.length === 0 && <Menu.Item disabled>Nothing scheduled</Menu.Item>}
              {scheduled.map((x) => (
                <Menu.Item key={x.id} leftSection={<Send size={15} />} onClick={() => takeBack(x.id)}>
                  <Text size="sm" lineClamp={1}>
                    {x.message.subject}
                  </Text>
                  <Text size="xs" c="dimmed" lineClamp={1}>
                    {x.sendAt.startsWith("9999") ? "Could not be sent" : formatWhen(x.sendAt, true)} · click to cancel and edit
                  </Text>
                </Menu.Item>
              ))}
            </Menu.Dropdown>
          </Menu>
        </Button.Group>
        <Divider orientation="vertical" />
        {tool("Reply", Reply, () => reply(false), !open)}
        {tool("Reply all", ReplyAll, () => reply(true), !open)}
        {tool("Forward", Forward, forward, !open)}
        <Divider orientation="vertical" />
        {tool("Archive", Archive, () => archive(targets()), !hasTargets)}
        {tool(folder?.wellKnown === "deleteditems" ? "Delete permanently" : "Delete", Trash2, () => remove(targets()), !hasTargets, "Delete")}
        <Menu position="bottom-start" withinPortal>
          <Menu.Target>
            <Button variant="subtle" color="gray" size="compact-md" leftSection={<FolderInput size={16} />} disabled={!hasTargets}>
              Move
            </Button>
          </Menu.Target>
          <Menu.Dropdown mah={360} style={{ overflowY: "auto" }}>
            {moveChoices(targets()).length === 0 && <Menu.Item disabled>Pick messages from one account to move them</Menu.Item>}
            {moveChoices(targets())
              .map((f) => (
                <Menu.Item key={f.id} pl={12 + f.depth * 14} onClick={() => moveTo(targets(), f.id)}>
                  {f.name}
                </Menu.Item>
              ))}
          </Menu.Dropdown>
        </Menu>
        <Divider orientation="vertical" />
        {tool("Flag or unflag", Flag, () => setFlag(targets(), !targets().every((m) => m.flagged)), !hasTargets, "Flag")}
        {tool("Mark read or unread", MailOpen, () => setRead(targets(), !targets().every((m) => m.isRead)), !hasTargets, "Read / unread")}
        <Menu position="bottom-start" withinPortal>
          <Menu.Target>
            <Button variant="subtle" color="gray" size="compact-md" leftSection={<AlarmClock size={16} />} disabled={!hasTargets}>
              Snooze
            </Button>
          </Menu.Target>
          <Menu.Dropdown>
            {snoozeChoices().map((c) => (
              <Menu.Item key={c.label} onClick={() => snooze(targets(), c.until)}>
                {c.label}
              </Menu.Item>
            ))}
          </Menu.Dropdown>
        </Menu>
        <Menu position="bottom-start" withinPortal>
          <Menu.Target>
            <Button variant="subtle" color="gray" size="compact-md" leftSection={<Zap size={16} />}>
              Quick steps
            </Button>
          </Menu.Target>
          <Menu.Dropdown>
            {kept.quickSteps.length === 0 && <Menu.Item disabled>No quick steps yet</Menu.Item>}
            {kept.quickSteps.map((q) => (
              <Menu.Item key={q.id} disabled={!hasTargets} onClick={() => runQuickStep(q, targets())}>
                {q.name}
              </Menu.Item>
            ))}
            <Menu.Divider />
            <Menu.Item onClick={() => setManaging(true)}>Edit quick steps and categories…</Menu.Item>
          </Menu.Dropdown>
        </Menu>
        <span className="grow" />
        {tool("Check for new mail", RefreshCw, refresh, false, "Sync")}
      </div>

      <aside className="folders">
        {kept.savedSearches.length > 0 && (
          <section className="account">
            <header>
              <span className="account-name" style={{ cursor: "default" }}>
                <Bookmark size={14} />
                <span>Saved searches</span>
              </span>
            </header>
            <ul className="folder-list">
              {kept.savedSearches.map((x) => (
                <li key={x.id} className={sel?.account === x.account && sel.folder === x.folder && search === x.query ? "active" : ""} style={{ paddingLeft: 6 }}>
                  <button
                    className="folder-main"
                    title={`"${x.query}" in ${props.folders[x.account]?.find((f) => f.id === x.folder)?.name ?? "a folder"}`}
                    onClick={() => {
                      setSel({ account: x.account, folder: x.folder });
                      props.findRelated(x.query);
                    }}
                  >
                    <Search size={15} />
                    <span className="name">{x.name}</span>
                  </button>
                  <ActionIcon variant="subtle" color="gray" size="sm" className="folder-tool" aria-label={`Remove saved search ${x.name}`} onClick={() => setUi((u) => ({ savedSearches: u.savedSearches.filter((y) => y.id !== x.id) }))}>
                    <X size={13} />
                  </ActionIcon>
                </li>
              ))}
            </ul>
          </section>
        )}
        {accounts.filter((a) => a.connected).length > 1 && (
          <ul className="folder-list">
            <li className={unified ? "active" : ""} style={{ paddingLeft: 6 }}>
              <button className="folder-main" onClick={() => setSel({ account: UNIFIED, folder: "inbox" })}>
                <Inbox size={15} />
                <span className="name">All inboxes</span>
                {allUnread > 0 && <span className="count">{allUnread}</span>}
              </button>
            </li>
          </ul>
        )}
        {accounts.map((a) => {
          const list = props.folders[a.id] ?? [];
          const closed = collapsed.has(a.id);
          return (
            <section key={a.id} className="account">
              <header>
                <button
                  className="account-name"
                  onClick={() =>
                    setCollapsed((prev) => {
                      const next = new Set(prev);
                      if (next.has(a.id)) next.delete(a.id);
                      else next.add(a.id);
                      return next;
                    })
                  }
                  aria-expanded={!closed}
                  title={a.email}
                >
                  {closed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}
                  <span>{a.email}</span>
                </button>
                {/* Unread mail in this account's Inbox, visible even when the account is folded up. */}
                {(() => {
                  const unread = props.folders[a.id]?.find((f) => f.wellKnown === "inbox")?.unread ?? 0;
                  return unread > 0 ? (
                    <span className="account-unread" title={`${unread} unread in Inbox`}>
                      {unread > 999 ? "999+" : unread}
                    </span>
                  ) : null;
                })()}
                {a.connected && (
                  <Tooltip label="New folder">
                    <ActionIcon variant="light" size={30} mr={6} aria-label={`New folder in ${a.email}`} onClick={() => setNewFolder({ account: a.id, name: "" })}>
                      <FolderPlus size={18} />
                    </ActionIcon>
                  </Tooltip>
                )}
              </header>
              {!closed && !a.connected && (
                <Text size="xs" c="red" px={8} pb={6}>
                  {a.error || "Not connected."} Open Settings to try again.
                </Text>
              )}
              {!closed && (
                <ul className="folder-list">
                  {list.map((f) => {
                    const Icon = (f.wellKnown && folderIcons[f.wellKnown]) || FolderIcon;
                    const muted = isMuted(a.id, f.id);
                    const active = sel?.account === a.id && sel.folder === f.id;
                    return (
                      <li
                        key={f.id}
                        className={`${active ? "active" : ""} ${muted ? "is-muted" : ""} ${dropOn === `${a.id}/${f.id}` ? "drop-here" : ""}`}
                        style={{ paddingLeft: 6 + f.depth * 14 }}
                        onDragOver={(e) => {
                          // Mail can only be dropped on a folder of its own account.
                          if (!dragging.current.some((m) => acct(m) === a.id)) return;
                          e.preventDefault();
                          e.dataTransfer.dropEffect = "move";
                          setDropOn(`${a.id}/${f.id}`);
                        }}
                        onDragLeave={() => setDropOn((now) => (now === `${a.id}/${f.id}` ? "" : now))}
                        onDrop={(e) => {
                          e.preventDefault();
                          const list = dragging.current.filter((m) => acct(m) === a.id);
                          dragging.current = [];
                          setDropOn("");
                          moveTo(list, f.id);
                          setChecked(new Set());
                        }}
                      >
                        <button className="folder-main" onClick={() => setSel({ account: a.id, folder: f.id })}>
                          <Icon size={16} />
                          <span className="folder-name">{f.name}</span>
                          {f.unread > 0 && <span className="count">{f.unread}</span>}
                        </button>
                        <Tooltip label={muted ? "Silent: no notifications. Click to turn back on." : "Silence notifications for this folder"} openDelay={400}>
                          <ActionIcon variant="subtle" color="gray" size="sm" className={`mute ${muted ? "on" : ""}`} onClick={() => toggleMute(a.id, f)} aria-label={muted ? `Unmute ${f.name}` : `Mute ${f.name}`} aria-pressed={muted}>
                            {muted ? <BellOff size={14} /> : <Bell size={14} />}
                          </ActionIcon>
                        </Tooltip>
                        {!f.wellKnown && (
                          <Menu position="right-start" withinPortal>
                            <Menu.Target>
                              <ActionIcon variant="subtle" color="gray" size="sm" className="hover-only" aria-label={`Delete folder ${f.name}`}>
                                <Trash2 size={14} />
                              </ActionIcon>
                            </Menu.Target>
                            <Menu.Dropdown>
                              <Menu.Label>Delete "{f.name}" and move its mail to Deleted Items?</Menu.Label>
                              <Menu.Item color="red" onClick={() => removeFolder(a.id, f)}>
                                Delete folder
                              </Menu.Item>
                            </Menu.Dropdown>
                          </Menu>
                        )}
                      </li>
                    );
                  })}
                  {newFolder?.account === a.id && (
                    <li className="new-folder">
                      <TextInput
                        size="xs"
                        autoFocus
                        value={newFolder.name}
                        placeholder="Folder name"
                        onChange={(e) => setNewFolder({ account: a.id, name: e.currentTarget.value })}
                        onBlur={addFolder}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") addFolder();
                          if (e.key === "Escape") setNewFolder(null);
                        }}
                      />
                    </li>
                  )}
                </ul>
              )}
              {!closed && a.kind === "demo" && a.connected && (
                <Button variant="light" size="xs" fullWidth leftSection={<Sparkles size={14} />} onClick={() => simulate(a.id)} mt={4}>
                  Deliver a sample email
                </Button>
              )}
            </section>
          );
        })}
        <Button variant="subtle" size="xs" onClick={props.onAddAccount} mt="auto">
          Add account
        </Button>
      </aside>

      <section className="list" aria-label="Messages">
        <header className="list-head">
          <Group justify="space-between" wrap="nowrap">
            <Group gap={8} wrap="nowrap">
              <Checkbox
                size="xs"
                aria-label="Select all"
                checked={allChecked}
                indeterminate={checked.size > 0 && !allChecked}
                onChange={() => setChecked(allChecked ? new Set() : new Set(visible.map((m) => m.id)))}
              />
              <Text fw={650} size="lg" lineClamp={1}>
                {search ? "Search results" : unified ? "All inboxes" : (folder?.name ?? "")}
              </Text>
              {folder && sel && isMuted(sel.account, folder.id) && (
                <Badge variant="light" color="gray" leftSection={<BellOff size={11} />}>
                  silent
                </Badge>
              )}
            </Group>
          </Group>
          {checked.size > 0 && (
            <div className="selection-bar" role="status">
              <Text size="sm" fw={650}>
                {checked.size.toLocaleString()} {checked.size === 1 ? "message" : "messages"} selected
              </Text>
              <Button variant="subtle" size="compact-xs" leftSection={<X size={12} />} onClick={() => setChecked(new Set())}>
                Clear
              </Button>
            </div>
          )}
          {search && (
            <Group gap={6} wrap="nowrap">
              <Text size="xs" c="dimmed" lineClamp={1}>
                "{search}" in {unified ? "all inboxes" : folder?.name}
              </Text>
              <ActionIcon variant="subtle" color="gray" size="xs" aria-label="Clear search" onClick={props.clearSearch}>
                <X size={12} />
              </ActionIcon>
              <Button variant="subtle" size="compact-xs" leftSection={<Bookmark size={12} />} onClick={saveSearch}>
                Save
              </Button>
            </Group>
          )}
          <Group gap={4} wrap="nowrap">
            <DetailedSearch account={account} onSearch={props.findRelated} />
            <Menu position="bottom-start" withinPortal>
              <Menu.Target>
                <Button variant={catFilter ? "light" : "subtle"} color={catFilter ? undefined : "gray"} size="compact-xs" leftSection={<Tag size={13} />}>
                  {kept.categories.find((c) => c.id === catFilter)?.name ?? "Category"}
                </Button>
              </Menu.Target>
              <Menu.Dropdown>
                <Menu.Item onClick={() => setCatFilter("")}>All messages</Menu.Item>
                {kept.categories.map((c) => (
                  <Menu.Item key={c.id} leftSection={<span className="dot" style={{ background: swatch(c.color) }} />} onClick={() => setCatFilter(c.id)}>
                    {c.name}
                  </Menu.Item>
                ))}
                <Menu.Divider />
                <Menu.Item onClick={() => setManaging(true)}>Edit categories…</Menu.Item>
              </Menu.Dropdown>
            </Menu>
            <Menu position="bottom-end" withinPortal>
              <Menu.Target>
                <Button variant={sort === "newest" ? "subtle" : "light"} color={sort === "newest" ? "gray" : undefined} size="compact-xs" leftSection={<ArrowDownUp size={13} />}>
                  {sort === "newest" ? "Sort" : sortNames.find(([v]) => v === sort)?.[1]}
                </Button>
              </Menu.Target>
              <Menu.Dropdown>
                <Menu.Label>Order</Menu.Label>
                {sortNames.map(([value, label]) => (
                  <Menu.Item key={value} fw={sort === value ? 700 : undefined} onClick={() => setSort(value)}>
                    {label}
                  </Menu.Item>
                ))}
                <Menu.Divider />
                <Menu.Item disabled={!visible.some((m) => !m.isRead)} onClick={() => setRead(visible.filter((m) => !m.isRead), true)}>
                  Mark everything shown as read
                </Menu.Item>
                {kept.conversations && !search && (
                  <>
                    <Menu.Item onClick={() => setExpanded(new Set(rows.filter((r) => r.members.length > 1).map((r) => r.lead.threadId)))}>Open all conversations</Menu.Item>
                    <Menu.Item onClick={() => setExpanded(new Set())}>Fold all conversations</Menu.Item>
                  </>
                )}
              </Menu.Dropdown>
            </Menu>
          </Group>
          <SegmentedControl
            size="xs"
            fullWidth
            value={filter}
            onChange={(v) => setFilter(v as Filter)}
            data={[
              { value: "all", label: "All" },
              { value: "unread", label: "Unread" },
              { value: "flagged", label: "Flagged" },
              { value: "files", label: "With files" },
            ]}
          />
        </header>
        <ul className="message-list">
          {rows.flatMap(({ lead, members }, at) => {
            const folded = members.length > 1 && !expanded.has(lead.threadId);
            const shown = folded ? [lead] : members;
            // Headings by day, only while the list is in date order.
            const headOf = (m: MessageSummary) => (isPinned(m) ? "Pinned" : dayLabel(m.received));
            const dated = sort === "newest" || sort === "oldest";
            const head = dated && (at === 0 || headOf(rows[at - 1].lead) !== headOf(lead)) ? headOf(lead) : "";
            const heading = head
              ? [
                  <li key={`day-${head}-${lead.id}`} className="day-head">
                    {head}
                  </li>,
                ]
              : [];
            return heading.concat(shown.map((m, i) => {
              const group = folded ? members : [m];
              const unread = group.some((x) => !x.isRead);
              return (
                <li
                  key={m.id}
                  className={`message ${unread ? "unread" : ""} ${open?.id === m.id ? "active" : ""} ${checked.has(m.id) ? "checked" : ""} ${ctx?.m.id === m.id ? "menu-open" : ""} ${members.length > 1 && i > 0 ? "reply" : ""}`}
                  onContextMenu={(e) => {
                    e.preventDefault();
                    setCtx({ m, x: e.clientX, y: e.clientY });
                  }}
                  draggable
                  onDragStart={(e) => {
                    // Dragging a ticked message takes every ticked one along.
                    dragging.current = checked.has(m.id) ? visible.filter((x) => checked.has(x.id)) : group;
                    e.dataTransfer.effectAllowed = "move";
                    e.dataTransfer.setData("text/plain", count(dragging.current.length));
                  }}
                  onDragEnd={() => {
                    dragging.current = [];
                    setDropOn("");
                  }}
                >
                  <div className="row-lead">
                    <Checkbox size="xs" className="pick" aria-label={`Select message from ${who(m.from)}`} checked={checked.has(m.id)}
                      onChange={(e) => {
                        if ((e.nativeEvent as MouseEvent).shiftKey) return selectTo(m.id, true);
                        toggleCheck(m.id);
                        anchor.current = m.id;
                      }}
                    />
                    {members.length > 1 && i === 0 && (
                      <button
                        className="thread-toggle"
                        aria-expanded={!folded}
                        aria-label={folded ? `Show all ${members.length} messages in this conversation` : "Fold this conversation up"}
                        title={folded ? `Show all ${members.length} messages` : "Fold this conversation up"}
                        onClick={() =>
                          setExpanded((prev) => {
                            const next = new Set(prev);
                            if (next.has(lead.threadId)) next.delete(lead.threadId);
                            else next.add(lead.threadId);
                            return next;
                          })
                        }
                      >
                        {folded ? <ChevronRight size={16} /> : <ChevronDown size={16} />}
                      </button>
                    )}
                  </div>
                  <button
                    className="message-main"
                    onMouseDown={(e) => {
                      // Keeps Shift-click from highlighting the text in between.
                      if (e.shiftKey) e.preventDefault();
                    }}
                    onClick={(e) => {
                      if (pickWith(m, e)) return;
                      anchor.current = m.id;
                      openMessage(m);
                    }} onMouseEnter={() => warm(m)} onMouseLeave={() => window.clearTimeout(hoverTimer.current)}>
                    <span className="line">
                      <span className="sender">{folder?.wellKnown === "sentitems" ? `To: ${m.to.map(who).join(", ")}` : folded ? [...new Set(members.map((x) => who(x.from)))].slice(0, 3).join(", ") : who(m.from)}</span>
                      {members.length > 1 && i === 0 && <span className="thread-size" title={`${members.length} messages in this conversation`}>{members.length}</span>}
                      {isPinned(m) && <Pin size={13} aria-label="Pinned" />}
                      {group.some((x) => x.hasAttachments) && <Paperclip size={13} aria-label="Has attachments" />}
                      <time>{formatWhen(m.received)}</time>
                    </span>
                    <span className="subject">
                      {tagsOf(m).map((c) => (
                        <span key={c.id} className="dot" title={c.name} style={{ background: swatch(c.color) }} />
                      ))}
                      {m.subject || "(no subject)"}
                    </span>
                    {m.preview && <span className="preview">{m.preview}</span>}
                  </button>
                  <div className="row-actions">
                    <ActionIcon variant="subtle" size="sm" color={m.flagged ? "red" : "gray"} className={`flag ${m.flagged ? "on" : ""}`} aria-label={m.flagged ? "Remove flag" : "Flag"} aria-pressed={m.flagged} onClick={() => setFlag([m], !m.flagged)}>
                      <Flag size={14} fill={m.flagged ? "currentColor" : "none"} />
                    </ActionIcon>
                    <ActionIcon
                      variant="light"
                      size={32}
                      color="red"
                      className="row-delete"
                      aria-label={folder?.wellKnown === "deleteditems" ? "Delete permanently" : folded ? "Delete this conversation" : "Delete"}
                      title={folder?.wellKnown === "deleteditems" ? "Delete permanently" : folded ? `Delete all ${members.length} messages` : "Delete"}
                      onClick={() => remove(group)}
                    >
                      <Trash2 size={17} />
                    </ActionIcon>
                  </div>
                </li>
              );
            }));
          })}
          {/* Reaching this marker while scrolling loads the next page of older mail. */}
          {hasMore && sel && !stalled && <li ref={moreMarker} className="more-marker" aria-hidden="true" />}
          {loading && messages.length > 0 && (
            <li className="more-loading">
              <Loader size="sm" />
            </li>
          )}
        </ul>
        {loading && messages.length === 0 && (
          <Group justify="center" p="md">
            <Loader size="sm" />
          </Group>
        )}
        {!loading && visible.length === 0 && (
          <Text c="dimmed" ta="center" p="lg" size="sm">
            {accounts.length === 0 ? "Add an account to see your mail." : search ? "No messages match your search." : filter !== "all" ? "No messages match this filter." : "Nothing in this folder."}
          </Text>
        )}
        {hasMore && !loading && sel && stalled && (
          <Button
            variant="default"
            size="xs"
            m="sm"
            onClick={() => {
              emptyLoads.current = 0;
              setStalled(false);
            }}
          >
            Keep looking in older mail
          </Button>
        )}
      </section>

      {/* One shared right-click menu, opened where the pointer was. */}
      <Menu opened={ctx !== null} onChange={(o) => !o && setCtx(null)} position="bottom-start" offset={2} withinPortal shadow="md" width={230}>
        <Menu.Target>
          <div style={{ position: "fixed", left: ctx?.x ?? 0, top: ctx?.y ?? 0, width: 1, height: 1, pointerEvents: "none" }} />
        </Menu.Target>
        {ctx && (
          <Menu.Dropdown>
            <Menu.Item leftSection={<Reply size={15} />} onClick={() => withBody(ctx.m, (f) => replyTo(f, false))}>
              Reply
            </Menu.Item>
            <Menu.Item leftSection={<ReplyAll size={15} />} onClick={() => withBody(ctx.m, (f) => replyTo(f, true))}>
              Reply all
            </Menu.Item>
            <Menu.Item leftSection={<Forward size={15} />} onClick={() => withBody(ctx.m, forwardOf)}>
              Forward
            </Menu.Item>
            <Menu.Divider />
            <Menu.Item leftSection={ctx.m.isRead ? <MailIcon size={15} /> : <MailOpen size={15} />} onClick={() => setRead(scope(ctx.m), !ctx.m.isRead)}>
              {ctx.m.isRead ? "Mark as unread" : "Mark as read"}
            </Menu.Item>
            <Menu.Item leftSection={<Flag size={15} />} onClick={() => setFlag([ctx.m], !ctx.m.flagged)}>
              {ctx.m.flagged ? "Remove flag" : "Flag"}
            </Menu.Item>
            <Menu.Item leftSection={isPinned(ctx.m) ? <PinOff size={15} /> : <Pin size={15} />} onClick={() => togglePin(ctx.m)}>
              {isPinned(ctx.m) ? "Unpin" : "Pin to top"}
            </Menu.Item>
            <Menu.Sub>
              <Menu.Sub.Target>
                <Menu.Sub.Item leftSection={<Tag size={15} />}>Categorise</Menu.Sub.Item>
              </Menu.Sub.Target>
              <Menu.Sub.Dropdown>
                {kept.categories.map((c) => (
                  <Menu.Item key={c.id} leftSection={<span className="dot" style={{ background: swatch(c.color) }} />} onClick={() => toggleTag(scope(ctx.m), c.id)}>
                    {(kept.tagged[keyOf(ctx.m)] ?? []).includes(c.id) ? `Remove ${c.name}` : c.name}
                  </Menu.Item>
                ))}
                <Menu.Divider />
                <Menu.Item onClick={() => setManaging(true)}>Edit categories…</Menu.Item>
              </Menu.Sub.Dropdown>
            </Menu.Sub>
            <Menu.Sub>
              <Menu.Sub.Target>
                <Menu.Sub.Item leftSection={<AlarmClock size={15} />}>Snooze</Menu.Sub.Item>
              </Menu.Sub.Target>
              <Menu.Sub.Dropdown>
                {snoozeChoices().map((c) => (
                  <Menu.Item key={c.label} onClick={() => snooze(scope(ctx.m), c.until)}>
                    {c.label}
                  </Menu.Item>
                ))}
              </Menu.Sub.Dropdown>
            </Menu.Sub>
            {kept.quickSteps.length > 0 && (
              <Menu.Sub>
                <Menu.Sub.Target>
                  <Menu.Sub.Item leftSection={<Zap size={15} />}>Quick steps</Menu.Sub.Item>
                </Menu.Sub.Target>
                <Menu.Sub.Dropdown>
                  {kept.quickSteps.map((q) => (
                    <Menu.Item key={q.id} onClick={() => runQuickStep(q, scope(ctx.m))}>
                      {q.name}
                    </Menu.Item>
                  ))}
                </Menu.Sub.Dropdown>
              </Menu.Sub>
            )}
            <Menu.Divider />
            {foldersFor(acct(ctx.m)).some((f) => f.wellKnown === "archive" && f.id !== homeOf(ctx.m).folder) && (
              <Menu.Item leftSection={<Archive size={15} />} onClick={() => archive(scope(ctx.m))}>
                Archive
              </Menu.Item>
            )}
            <Menu.Sub>
              <Menu.Sub.Target>
                <Menu.Sub.Item leftSection={<FolderInput size={15} />}>Move to</Menu.Sub.Item>
              </Menu.Sub.Target>
              <Menu.Sub.Dropdown mah={360} style={{ overflowY: "auto" }}>
                {moveChoices(scope(ctx.m))
                  .map((f) => (
                    <Menu.Item key={f.id} onClick={() => moveTo(scope(ctx.m), f.id)}>
                      {f.name}
                    </Menu.Item>
                  ))}
              </Menu.Sub.Dropdown>
            </Menu.Sub>
            <Menu.Item color="red" leftSection={<Trash2 size={15} />} onClick={() => remove(scope(ctx.m))}>
              {folder?.wellKnown === "deleteditems" ? "Delete permanently" : "Delete"}
            </Menu.Item>
            <Menu.Divider />
            {foldersFor(acct(ctx.m)).some((f) => f.wellKnown === "junkemail" && f.id !== homeOf(ctx.m).folder) && (
              <Menu.Item leftSection={<ShieldAlert size={15} />} onClick={() => reportJunk(ctx.m)}>
                Report junk
              </Menu.Item>
            )}
            <Menu.Item leftSection={<Ban size={15} />} disabled={!ctx.m.from.address} onClick={() => blockSender(ctx.m)}>
              Block sender
            </Menu.Item>
            <Menu.Divider />
            <Menu.Item leftSection={<Search size={15} />} disabled={!ctx.m.from.address} onClick={() => props.findRelated(ctx.m.from.address)}>
              More from this sender
            </Menu.Item>
            <Menu.Item leftSection={<Copy size={15} />} disabled={!ctx.m.from.address} onClick={() => copyAddress(ctx.m)}>
              Copy sender address
            </Menu.Item>
          </Menu.Dropdown>
        )}
      </Menu>

      <section className="reader" aria-label="Reading pane">
        {open ? (
          <>
            <header className="reader-head">
              <Group gap="sm" wrap="nowrap" align="flex-start">
                {paneOff && (
                  <Tooltip label="Back to the list">
                    <ActionIcon variant="default" aria-label="Back to the list" onClick={() => setOpen(null)}>
                      <ArrowLeft size={16} />
                    </ActionIcon>
                  </Tooltip>
                )}
                <Text component="h1" fw={650} size="xl" style={{ overflowWrap: "anywhere", flex: 1 }}>
                  {open.subject || "(no subject)"}
                </Text>
                {open.flagged && (
                  <Badge color="red" variant="light" leftSection={<Flag size={11} />}>
                    Flagged
                  </Badge>
                )}
                {open.unsubscribe && (
                  <Tooltip label="Stop getting mail from this mailing list" openDelay={400}>
                    <Button variant="light" size="compact-sm" leftSection={<MailX size={14} />} onClick={unsubscribe}>
                      Unsubscribe
                    </Button>
                  </Tooltip>
                )}
                <Tooltip label="Print, or save as a PDF from the print window (Ctrl+P)" openDelay={400}>
                  <ActionIcon variant="default" aria-label="Print" onClick={printMessage} disabled={open.loading}>
                    <Printer size={16} />
                  </ActionIcon>
                </Tooltip>
                <Tooltip label="Save this message as a file (.eml)" openDelay={400}>
                  <ActionIcon variant="default" aria-label="Save this message as a file" onClick={saveAsFile} disabled={open.loading}>
                    <Save size={16} />
                  </ActionIcon>
                </Tooltip>
              </Group>
              <Group gap="sm" wrap="nowrap" align="flex-start">
                <Avatar color="initials" name={who(open.from)} radius="xl">
                  {initials(who(open.from))}
                </Avatar>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <Text fw={600} lineClamp={1}>
                    {who(open.from)}{" "}
                    <Text span c="dimmed" fw={400} size="sm">
                      &lt;{open.from.address}&gt;
                    </Text>
                  </Text>
                  <Text size="sm" c="dimmed" lineClamp={2}>
                    To: {open.to.map(who).join(", ")}
                    {open.cc.length > 0 && <> · Cc: {open.cc.map(who).join(", ")}</>}
                  </Text>
                </div>
                <Text size="sm" c="dimmed" style={{ whiteSpace: "nowrap" }}>
                  {formatWhen(open.received, true)}
                </Text>
              </Group>
              {open.attachments.length > 0 && (
                <Group gap={6}>
                  {open.attachments.map((a) => (
                    <Menu key={a.id} position="bottom-start" withinPortal>
                      <Menu.Target>
                        <Button variant="default" size="xs" leftSection={<Paperclip size={13} />} rightSection={<ChevronDown size={13} />}>
                          {a.name}
                          {a.size > 0 && ` · ${formatSize(a.size)}`}
                        </Button>
                      </Menu.Target>
                      <Menu.Dropdown>
                        {previewKind(a) !== "none" && (
                          <Menu.Item leftSection={<Eye size={15} />} onClick={() => setPreviewing(a)}>
                            Preview
                          </Menu.Item>
                        )}
                        <Menu.Item leftSection={<ExternalLink size={15} />} onClick={() => openAttachment(a.id)}>
                          Open in its usual app
                        </Menu.Item>
                        <Menu.Item leftSection={<Download size={15} />} onClick={() => saveAttachment(a.id)}>
                          Save to Downloads
                        </Menu.Item>
                      </Menu.Dropdown>
                    </Menu>
                  ))}
                </Group>
              )}
              {(open.warnings ?? []).map((w) => (
                <Group key={w} gap={6} className="notice warning" wrap="nowrap" align="flex-start">
                  <TriangleAlert size={15} style={{ flex: "none", marginTop: 2 }} />
                  <Text size="sm">{w}</Text>
                </Group>
              ))}
              {armored && (
                <Group gap={6} className="notice">
                  <LockKeyhole size={14} />
                  {opened?.id === open.id ? (
                    <Text size="sm">{opened.signedBy ? `Decrypted. Signed by ${opened.signedBy}.` : "Decrypted. It was not signed, so who wrote it can't be confirmed."}</Text>
                  ) : (
                    <>
                      <Text size="sm">{armored.includes("SIGNED MESSAGE") ? "This message is signed with PGP." : "This message is encrypted with PGP."}</Text>
                      <Button variant="subtle" size="compact-xs" onClick={decrypt}>
                        {armored.includes("SIGNED MESSAGE") ? "Check the signature" : "Decrypt"}
                      </Button>
                    </>
                  )}
                </Group>
              )}
              {open.attachments.some((a) => /\.ics$/i.test(a.name) || a.contentType.toLowerCase().startsWith("text/calendar")) && (
                <Group gap={6} className="notice">
                  <CalendarDays size={14} />
                  <Text size="sm">This is a meeting invitation.</Text>
                  {props.openCalendar && (
                    <Button variant="subtle" size="compact-xs" onClick={props.openCalendar}>
                      Answer it in Calendar
                    </Button>
                  )}
                </Group>
              )}
              {hasRemoteImages && !showImages && (
                <Group gap={6} className="notice">
                  <Image size={14} />
                  <Text size="sm">Pictures from the internet are hidden to protect your privacy.</Text>
                  <Button variant="subtle" size="compact-xs" onClick={() => setShowImages(true)}>
                    Show pictures
                  </Button>
                </Group>
              )}
            </header>
            {open.loading ? (
              <div className="reader-empty">
                <Loader size="sm" />
              </div>
            ) : (
              <>
                {/* No scripts can run in this frame; "same origin" only lets the app catch clicks on links. */}
                <iframe key={open.id + String(showImages) + String(opened?.id === open.id)} title="Message" sandbox="allow-same-origin" srcDoc={frameDoc} onLoad={(e) => wireFrame(e.currentTarget)} />
              </>
            )}
          </>
        ) : (
          <div className="reader-empty">
            <MailIcon size={44} strokeWidth={1.1} />
            <Text>Select a message to read it</Text>
          </div>
        )}
      </section>

      {previewing && open && (
        <Preview
          account={acct(open)}
          messageId={open.id}
          attachment={previewing}
          notify={notify}
          onClose={() => setPreviewing(null)}
          onSave={() => saveAttachment(previewing.id)}
          onOpen={() => openAttachment(previewing.id)}
        />
      )}
      {managing && <ManageTriage onClose={() => setManaging(false)} folderNames={folders.map((f) => f.name)} />}
      {draft && (
        <Compose
          draft={draft}
          accounts={accounts}
          prefs={prefs}
          onClose={(saved) => {
            const from = draft.account;
            setDraft(null);
            if (saved) notify("Saved to Drafts.");
            // The Drafts folder has changed behind the list; show it afresh.
            window.setTimeout(() => {
              const box = props.folders[from]?.find((f) => f.wellKnown === "drafts");
              if (!box) return;
              listCache.delete(`${from}/${box.id}`);
              touchCounts(from);
              const now = current.current;
              if (now.sel?.account === from && now.sel.folder === box.id && !now.search) load(now.sel, "");
            }, 2500);
          }}
          onError={(m) => notify(m, true)}
          onSent={afterSend}
        />
      )}
    </div>
  );
}
