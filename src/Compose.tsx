import { ActionIcon, Badge, Button, Checkbox, CloseButton, ColorSwatch, Group, Menu, Modal, NumberInput, Popover, Select, Text, TextInput, Tooltip } from "@mantine/core";
import { open as pickFiles } from "@tauri-apps/plugin-dialog";
import DOMPurify from "dompurify";
import { AlignCenter, AlignLeft, AlignRight, Baseline, Bold, ChevronDown, Clock, Eraser, FileText, Highlighter, Image as ImageIcon, IndentDecrease, IndentIncrease, Italic, Link, List, ListOrdered, LockKeyhole, Paperclip, Quote, Redo2, Send, Strikethrough, Table as TableIcon, Trash2, Underline, Undo2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { api, type Account, type Prefs } from "./api";
import { newId, setUi, suggestContacts, ui, usedContacts, type Contact } from "./local";
import { escapeHtml, parseAddresses, snippetHtml } from "./util";

export interface Draft {
  account: string;
  to: string;
  cc: string;
  subject: string;
  /** Untrusted HTML of the message being answered or forwarded. Sanitised before use. */
  quoteHtml?: string;
  quoteHeader?: string;
  replyToId: string | null;
  forwardOfId: string | null;
  /** A whole body to carry on from (a saved draft, or a send that was undone). */
  bodyHtml?: string;
  /** The saved draft this continues, if any. */
  localId?: string;
  /** Its copy in the mailbox's Drafts folder, if it has one. */
  serverId?: string;
  files?: string[];
}

/** What the window is told once a message is on its way. */
export interface Sent {
  account: string;
  /** Its place in the send queue, for undoing. */
  queueId: string;
  /** Set when it was scheduled for later rather than sent now. */
  later: Date | null;
}

/** How long a message waits before really going, so a send can be undone. */
export const UNDO_SECONDS = 8;

const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;

/** An address box that suggests people you have exchanged mail with. */
function AddressInput(props: { value: string; onChange: (v: string) => void; autoFocus?: boolean; placeholder?: string; label: string }) {
  const [focused, setFocused] = useState(false);
  const [active, setActive] = useState(0);
  const lastComma = Math.max(props.value.lastIndexOf(","), props.value.lastIndexOf(";"));
  const typing = props.value.slice(lastComma + 1).trim();
  const options: Contact[] = useMemo(() => (focused ? suggestContacts(typing) : []), [focused, typing]);
  const already = props.value.toLowerCase();
  const shown = options.filter((c) => !already.slice(0, lastComma + 1).includes(c.address.toLowerCase()));

  const pick = (c: Contact) => {
    const before = props.value.slice(0, lastComma + 1).trim();
    props.onChange(`${before ? `${before} ` : ""}${c.address}, `);
    setActive(0);
  };

  return (
    <div className="address-input">
      <input
        aria-label={props.label}
        value={props.value}
        autoFocus={props.autoFocus}
        placeholder={props.placeholder}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => {
          props.onChange(e.target.value);
          setActive(0);
        }}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onKeyDown={(e) => {
          if (shown.length === 0) return;
          if (e.key === "ArrowDown") {
            e.preventDefault();
            setActive((a) => (a + 1) % shown.length);
          } else if (e.key === "ArrowUp") {
            e.preventDefault();
            setActive((a) => (a - 1 + shown.length) % shown.length);
          } else if (e.key === "Enter" || e.key === "Tab") {
            e.preventDefault();
            pick(shown[Math.min(active, shown.length - 1)]);
          }
        }}
      />
      {shown.length > 0 && (
        <ul className="suggestions" role="listbox">
          {shown.map((c, i) => (
            // mousedown, so the choice lands before the box loses focus
            <li key={c.address} role="option" aria-selected={i === active} className={i === active ? "active" : ""} onMouseDown={(e) => (e.preventDefault(), pick(c))} onMouseEnter={() => setActive(i)}>
              <span>{c.name || c.address}</span>
              {c.name && <span className="dim">{c.address}</span>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** A time for <input type="datetime-local">, in local time. */
function localStamp(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function at(daysAhead: number, hour: number): Date {
  const d = new Date();
  d.setDate(d.getDate() + daysAhead);
  d.setHours(hour, 0, 0, 0);
  return d;
}

export function Compose(props: { draft: Draft; accounts: Account[]; prefs: Prefs; onClose: (saved: boolean) => void; onSent: (sent: Sent) => void; onError: (message: string) => void }) {
  const { draft, prefs } = props;
  const usable = props.accounts.filter((a) => a.connected);
  const isReply = draft.replyToId !== null;
  const defaultSig = (isReply ? prefs.defaultSignatureReply : prefs.defaultSignatureNew) ?? "";
  const [account, setAccount] = useState(draft.account);
  const [to, setTo] = useState(draft.to);
  const [cc, setCc] = useState(draft.cc);
  const [subject, setSubject] = useState(draft.subject);
  const [sigId, setSigId] = useState(prefs.signatures.some((s) => s.id === defaultSig) ? defaultSig : "");
  const [files, setFiles] = useState<string[]>(draft.files ?? []);
  const [important, setImportant] = useState(false);
  const [receipt, setReceipt] = useState(false);
  const [remind, setRemind] = useState(false);
  const [encrypt, setEncrypt] = useState(false);
  // Whether GnuPG is here, and which of your addresses can sign.
  const [pgp, setPgp] = useState<{ ready: boolean; keys: string[] }>({ ready: false, keys: [] });
  useEffect(() => {
    api
      .getIntegration()
      .then((i) => setPgp({ ready: i.gpg, keys: i.gpgKeys }))
      .catch(() => {});
  }, []);
  const [remindDays, setRemindDays] = useState(3);
  const [customTime, setCustomTime] = useState(localStamp(at(1, 8)));
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState("");
  const editor = useRef<HTMLDivElement>(null);
  const draftId = useRef(draft.localId ?? newId());
  // The copy in the mailbox's Drafts folder: where it is, and which account holds it.
  const server = useRef<{ id: string; account: string } | null>(draft.serverId ? { id: draft.serverId, account: draft.account } : null);
  // What was last saved to the mailbox, so nothing is sent twice.
  const synced = useRef("");
  // Saves run one after another, so two can never create two drafts.
  const syncing = useRef<Promise<void>>(Promise.resolve());
  // Set once the message has gone or been thrown away, so nothing saves it again.
  const finished = useRef(false);

  const filesNow = useRef(files);
  filesNow.current = files;
  const from = usable.find((a) => a.id === account);
  // Importance and read receipts are only sent by Microsoft accounts.
  const extras = from?.kind !== "imap";
  // A reply or forward has to go out from the mailbox that holds the original.
  const lockedAccount = draft.replyToId !== null || draft.forwardOfId !== null;

  // Build the body once; after that the editor owns its own content.
  useEffect(() => {
    const el = editor.current;
    if (!el) return;
    if (draft.bodyHtml !== undefined) {
      el.innerHTML = DOMPurify.sanitize(draft.bodyHtml, { FORBID_TAGS: ["style", "form", "input", "button"] });
      return;
    }
    const sig = snippetHtml(prefs.signatures.find((s) => s.id === sigId));
    let html = `<div><br></div><div data-signature>${sig}</div>`;
    if (draft.quoteHtml !== undefined) {
      const header = DOMPurify.sanitize(draft.quoteHeader ?? "", { ALLOWED_TAGS: ["br", "b"] });
      const quote = DOMPurify.sanitize(draft.quoteHtml, { FORBID_TAGS: ["style", "form", "input", "button"] });
      html += `<div><br></div><div>${header}</div><blockquote>${quote}</blockquote>`;
    }
    el.innerHTML = html;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // What was on screen when the window opened; a draft is only worth keeping once it differs.
  const opened = useRef("");
  const latest = useRef({ account, to, cc, subject });
  latest.current = { account, to, cc, subject };
  const fingerprint = () => `${latest.current.to}|${latest.current.cc}|${latest.current.subject}|${editor.current?.innerHTML ?? ""}`;

  /** Put the current text in the mailbox's Drafts folder, so it shows on your other devices too. */
  const syncDraft = (): Promise<void> => {
    const print = `${latest.current.account}|${fingerprint()}`;
    if (finished.current || print === synced.current || fingerprint() === opened.current) return syncing.current;
    synced.current = print;
    const now = latest.current;
    const message = {
      to: parseAddresses(now.to).ok,
      cc: parseAddresses(now.cc).ok,
      subject: now.subject.trim(),
      bodyHtml: editor.current?.innerHTML ?? "",
      replyToId: draft.replyToId,
      forwardOfId: draft.forwardOfId,
      attachments: [],
      important: false,
      requestReceipt: false,
    };
    syncing.current = syncing.current.then(async () => {
      if (finished.current) return;
      try {
        // Changing the sending account moves the draft to that mailbox.
        const old = server.current;
        if (old && old.account !== now.account) {
          await api.discardDraft(old.account, old.id).catch(() => {});
          server.current = null;
        }
        const id = await api.saveDraft(now.account, message, server.current?.id ?? null);
        server.current = { id, account: now.account };
        setUi((u) => ({ drafts: u.drafts.map((d) => (d.id === draftId.current ? { ...d, serverId: id } : d)) }));
      } catch {
        // The copy on this computer is still there; try again at the next change.
        synced.current = "";
      }
    });
    return syncing.current;
  };

  /** Remove the copy in the mailbox, once the message has gone or been thrown away. */
  const dropServerDraft = () => {
    syncing.current = syncing.current.then(async () => {
      const old = server.current;
      server.current = null;
      if (old) await api.discardDraft(old.account, old.id).catch(() => {});
    });
  };

  /** Keep a copy on this computer. Returns whether there was anything to keep. */
  const saveDraft = (): boolean => {
    if (finished.current || fingerprint() === opened.current) return false;
    const now = latest.current;
    const entry = {
      id: draftId.current,
      account: now.account,
      to: now.to,
      cc: now.cc,
      subject: now.subject,
      bodyHtml: editor.current?.innerHTML ?? "",
      replyToId: draft.replyToId,
      forwardOfId: draft.forwardOfId,
      saved: new Date().toISOString(),
      serverId: server.current?.id,
      files: filesNow.current,
    };
    setUi((s) => ({ drafts: [entry, ...s.drafts.filter((d) => d.id !== entry.id)].slice(0, 100) }));
    return true;
  };

  const dropDraft = () => {
    finished.current = true;
    dropServerDraft();
    if (ui().drafts.some((d) => d.id === draftId.current)) setUi((s) => ({ drafts: s.drafts.filter((d) => d.id !== draftId.current) }));
  };

  useEffect(() => {
    opened.current = draft.localId ? "" : fingerprint();
    const timer = window.setInterval(saveDraft, 4000);
    // The mailbox copy is refreshed less often: each save is a round trip.
    const slow = window.setInterval(syncDraft, 12000);
    return () => {
      window.clearInterval(timer);
      window.clearInterval(slow);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function changeSignature(id: string) {
    setSigId(id);
    const slot = editor.current?.querySelector("[data-signature]");
    if (slot) slot.innerHTML = snippetHtml(prefs.signatures.find((s) => s.id === id));
  }

  function format(command: string, value?: string) {
    editor.current?.focus();
    document.execCommand(command, false, value);
  }

  // The selection is lost when a box in the toolbar takes the focus, so it is kept and put back.
  const savedRange = useRef<Range | null>(null);
  const keepSelection = () => {
    const sel = window.getSelection();
    if (sel && sel.rangeCount > 0 && editor.current?.contains(sel.anchorNode)) savedRange.current = sel.getRangeAt(0).cloneRange();
  };
  const restoreSelection = () => {
    editor.current?.focus();
    const sel = window.getSelection();
    if (sel && savedRange.current) {
      sel.removeAllRanges();
      sel.addRange(savedRange.current);
    }
  };
  const insertHtml = (html: string) => {
    restoreSelection();
    document.execCommand("insertHTML", false, html);
  };

  const [linkUrl, setLinkUrl] = useState("https://");
  const [linkOpen, setLinkOpen] = useState(false);
  function addLink() {
    const url = linkUrl.trim();
    if (!/^(https?:\/\/|mailto:)/i.test(url)) return setProblem("A link has to start with https:// (or mailto:).");
    setProblem("");
    restoreSelection();
    const chosen = window.getSelection()?.toString() ?? "";
    if (chosen) document.execCommand("createLink", false, url);
    else document.execCommand("insertHTML", false, `<a href="${escapeHtml(url)}">${escapeHtml(url)}</a>`);
    setLinkOpen(false);
    setLinkUrl("https://");
  }

  const [tableSize, setTableSize] = useState({ rows: 3, cols: 3 });
  const [tableOpen, setTableOpen] = useState(false);
  function addTable() {
    const cell = '<td style="border:1px solid #999;padding:4px 8px;min-width:60px">&nbsp;</td>';
    const row = `<tr>${cell.repeat(Math.min(12, Math.max(1, tableSize.cols)))}</tr>`;
    insertHtml(`<table style="border-collapse:collapse">${row.repeat(Math.min(40, Math.max(1, tableSize.rows)))}</table><div><br></div>`);
    setTableOpen(false);
  }

  async function addPicture() {
    keepSelection();
    try {
      const picked = await pickFiles({ multiple: false, title: "Insert a picture", filters: [{ name: "Pictures", extensions: ["png", "jpg", "jpeg", "gif", "webp"] }] });
      if (typeof picked !== "string") return;
      insertHtml(`<img src="${await api.readPicture(picked)}" alt="" style="max-width:100%">`);
    } catch (e) {
      setProblem(String(e));
    }
  }

  /** A picture pasted from the clipboard goes into the text; anything else pastes as usual. */
  function pastePicture(e: React.ClipboardEvent) {
    const file = [...e.clipboardData.files].find((f) => /^image\/(png|jpeg|gif|webp)$/.test(f.type));
    if (!file) return;
    e.preventDefault();
    if (file.size > 3_000_000) return setProblem("That picture is larger than 3 MB. Attach it as a file instead.");
    keepSelection();
    const reader = new FileReader();
    reader.onload = () => insertHtml(`<img src="${String(reader.result)}" alt="" style="max-width:100%">`);
    reader.readAsDataURL(file);
  }

  function insertTemplate(id: string) {
    const t = prefs.templates.find((x) => x.id === id);
    if (!t) return;
    editor.current?.focus();
    document.execCommand("insertHTML", false, snippetHtml(t));
  }

  async function attach() {
    try {
      const picked = await pickFiles({ multiple: true, title: "Attach files" });
      const list = picked === null ? [] : Array.isArray(picked) ? picked : [picked];
      setFiles((f) => [...f, ...list.filter((p) => !f.includes(p))]);
    } catch (e) {
      props.onError(String(e));
    }
  }

  async function send(later: Date | null) {
    const toList = parseAddresses(to);
    const ccList = parseAddresses(cc);
    const bad = [...toList.bad, ...ccList.bad];
    if (bad.length) return setProblem(`Not a valid address: ${bad.join(", ")}`);
    if (!toList.ok.length) return setProblem("Add at least one recipient.");
    if (!from) return setProblem("Choose an account to send from.");
    if (later && later.getTime() < Date.now() + 30_000) return setProblem("Pick a time in the future.");
    setProblem("");
    setSending(true);
    try {
      const subjectLine = subject.trim() || "(no subject)";
      const when = later ?? new Date(Date.now() + UNDO_SECONDS * 1000);
      let bodyHtml = editor.current?.innerHTML ?? "";
      if (encrypt) {
        // Encrypted mail is plain text: formatting and pictures are left behind.
        const sign = pgp.keys.includes(from.email.toLowerCase());
        const armored = await api.pgpEncrypt(account, editor.current?.innerText ?? "", [...toList.ok, ...ccList.ok], sign);
        bodyHtml = `<pre style="white-space:pre-wrap">${escapeHtml(armored)}</pre>`;
      }
      const queueId = await api.scheduleMessage(
        account,
        {
          to: toList.ok,
          cc: ccList.ok,
          subject: subjectLine,
          bodyHtml,
          replyToId: draft.replyToId,
          forwardOfId: draft.forwardOfId,
          attachments: files,
          important: extras && important,
          requestReceipt: extras && receipt,
        },
        when.toISOString(),
      );
      dropDraft();
      usedContacts([...toList.ok, ...ccList.ok]);
      if (remind) {
        const due = new Date(when.getTime() + remindDays * 86_400_000).toISOString();
        setUi((s) => ({ followUps: [...s.followUps, { id: newId(), account, to: toList.ok[0], subject: subjectLine, due }] }));
      }
      props.onSent({ account, queueId, later });
    } catch (e) {
      props.onError(String(e));
      setSending(false);
    }
  }

  const tools: { label: string; icon: typeof Bold; run: () => void }[] = [
    { label: "Bold", icon: Bold, run: () => format("bold") },
    { label: "Italic", icon: Italic, run: () => format("italic") },
    { label: "Underline", icon: Underline, run: () => format("underline") },
    { label: "Bulleted list", icon: List, run: () => format("insertUnorderedList") },
    { label: "Numbered list", icon: ListOrdered, run: () => format("insertOrderedList") },
    { label: "Strikethrough", icon: Strikethrough, run: () => format("strikeThrough") },
    { label: "Align left", icon: AlignLeft, run: () => format("justifyLeft") },
    { label: "Centre", icon: AlignCenter, run: () => format("justifyCenter") },
    { label: "Align right", icon: AlignRight, run: () => format("justifyRight") },
    { label: "Indent less", icon: IndentDecrease, run: () => format("outdent") },
    { label: "Indent more", icon: IndentIncrease, run: () => format("indent") },
    { label: "Quote", icon: Quote, run: () => format("formatBlock", "blockquote") },
    { label: "Clear formatting", icon: Eraser, run: () => format("removeFormat") },
    { label: "Undo", icon: Undo2, run: () => format("undo") },
    { label: "Redo", icon: Redo2, run: () => format("redo") },
  ];
  const fonts = ["Sans-serif", "Serif", "Monospace", "Arial", "Georgia", "Times New Roman", "Verdana", "Courier New"];
  const sizes = [
    { value: "2", label: "Small" },
    { value: "3", label: "Normal" },
    { value: "5", label: "Large" },
    { value: "6", label: "Huge" },
  ];
  const inks = ["#1d1b19", "#c92a2a", "#e8590c", "#2b8a3e", "#1971c2", "#6741d9", "#868e96"];
  const markers = ["#fff3bf", "#d3f9d8", "#d0ebff", "#ffe3e3", "#f3d9fa", "transparent"];

  return (
    <Modal
      opened
      onClose={() => {
        const kept = saveDraft();
        if (kept) syncDraft();
        props.onClose(kept);
      }}
      title={draft.forwardOfId ? "Forward" : isReply ? "Reply" : "New message"}
      size="xl"
      centered
      closeOnClickOutside={false}
      classNames={{ body: "compose-body" }}
    >
      <label className="field-row">
        <span>From</span>
        <Select
          variant="unstyled"
          flex={1}
          value={account}
          onChange={(v) => v && setAccount(v)}
          data={usable.map((a) => ({ value: a.id, label: `${a.name} <${a.email}>` }))}
          disabled={lockedAccount}
          allowDeselect={false}
          aria-label="Send from"
        />
      </label>
      <div className="field-row">
        <span>To</span>
        <AddressInput label="To" value={to} onChange={setTo} autoFocus={!draft.to} placeholder="name@example.com, …" />
      </div>
      <div className="field-row">
        <span>Cc</span>
        <AddressInput label="Cc" value={cc} onChange={setCc} />
      </div>
      <label className="field-row">
        <span>Subject</span>
        <input value={subject} onChange={(e) => setSubject(e.target.value)} />
      </label>

      <Group gap={2} className="format-bar">
        <Select size="xs" w={118} aria-label="Font" placeholder="Font" value={null} data={fonts} onDropdownOpen={keepSelection} onChange={(v) => v && (restoreSelection(), document.execCommand("fontName", false, v.toLowerCase()))} comboboxProps={{ withinPortal: true }} />
        <Select size="xs" w={92} aria-label="Text size" placeholder="Size" value={null} data={sizes} onDropdownOpen={keepSelection} onChange={(v) => v && (restoreSelection(), document.execCommand("fontSize", false, v))} comboboxProps={{ withinPortal: true }} />
        <Select
          size="xs"
          w={110}
          aria-label="Paragraph style"
          placeholder="Style"
          value={null}
          data={[
            { value: "div", label: "Text" },
            { value: "h1", label: "Heading 1" },
            { value: "h2", label: "Heading 2" },
            { value: "h3", label: "Heading 3" },
          ]}
          onDropdownOpen={keepSelection}
          onChange={(v) => v && (restoreSelection(), document.execCommand("formatBlock", false, v))}
          comboboxProps={{ withinPortal: true }}
        />
        <Menu position="bottom-start" withinPortal onOpen={keepSelection}>
          <Menu.Target>
            <Tooltip label="Text colour" openDelay={400}>
              <ActionIcon variant="subtle" color="gray" aria-label="Text colour">
                <Baseline size={16} />
              </ActionIcon>
            </Tooltip>
          </Menu.Target>
          <Menu.Dropdown>
            <Group gap={6} p={6}>
              {inks.map((c) => (
                <ColorSwatch key={c} component="button" color={c} size={20} aria-label={`Text colour ${c}`} style={{ cursor: "pointer" }} onClick={() => (restoreSelection(), document.execCommand("foreColor", false, c))} />
              ))}
            </Group>
          </Menu.Dropdown>
        </Menu>
        <Menu position="bottom-start" withinPortal onOpen={keepSelection}>
          <Menu.Target>
            <Tooltip label="Highlight" openDelay={400}>
              <ActionIcon variant="subtle" color="gray" aria-label="Highlight">
                <Highlighter size={16} />
              </ActionIcon>
            </Tooltip>
          </Menu.Target>
          <Menu.Dropdown>
            <Group gap={6} p={6}>
              {markers.map((c) => (
                <ColorSwatch key={c} component="button" color={c} size={20} aria-label={c === "transparent" ? "No highlight" : `Highlight ${c}`} style={{ cursor: "pointer" }} onClick={() => (restoreSelection(), document.execCommand("hiliteColor", false, c))} />
              ))}
            </Group>
          </Menu.Dropdown>
        </Menu>
        {tools.map((t) => (
          <Tooltip key={t.label} label={t.label} openDelay={400}>
            <ActionIcon variant="subtle" color="gray" aria-label={t.label} onMouseDown={(e) => e.preventDefault()} onClick={t.run}>
              <t.icon size={16} />
            </ActionIcon>
          </Tooltip>
        ))}
        <Menu position="bottom-start" withinPortal>
          <Menu.Target>
            <Button variant="subtle" color="gray" size="compact-sm" leftSection={<FileText size={15} />} disabled={prefs.templates.length === 0}>
              Templates
            </Button>
          </Menu.Target>
          <Menu.Dropdown>
            {prefs.templates.map((t) => (
              <Menu.Item key={t.id} onClick={() => insertTemplate(t.id)}>
                {t.name}
              </Menu.Item>
            ))}
          </Menu.Dropdown>
        </Menu>
        <Popover opened={linkOpen} onChange={setLinkOpen} position="bottom-start" withinPortal trapFocus shadow="md">
          <Popover.Target>
            <Tooltip label="Insert a link" openDelay={400}>
              <ActionIcon variant="subtle" color="gray" aria-label="Insert a link" onMouseDown={keepSelection} onClick={() => setLinkOpen((o) => !o)}>
                <Link size={16} />
              </ActionIcon>
            </Tooltip>
          </Popover.Target>
          <Popover.Dropdown>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                addLink();
              }}
            >
              <Group gap="xs" align="flex-end">
                <TextInput size="xs" w={260} label="Web address" value={linkUrl} onChange={(e) => setLinkUrl(e.currentTarget.value)} data-autofocus />
                <Button size="xs" type="submit">
                  Add link
                </Button>
              </Group>
            </form>
          </Popover.Dropdown>
        </Popover>
        <Popover opened={tableOpen} onChange={setTableOpen} position="bottom-start" withinPortal trapFocus shadow="md">
          <Popover.Target>
            <Tooltip label="Insert a table" openDelay={400}>
              <ActionIcon variant="subtle" color="gray" aria-label="Insert a table" onMouseDown={keepSelection} onClick={() => setTableOpen((o) => !o)}>
                <TableIcon size={16} />
              </ActionIcon>
            </Tooltip>
          </Popover.Target>
          <Popover.Dropdown>
            <Group gap="xs" align="flex-end">
              <NumberInput size="xs" w={70} label="Rows" min={1} max={40} value={tableSize.rows} onChange={(v) => setTableSize((t) => ({ ...t, rows: Number(v) || 1 }))} />
              <NumberInput size="xs" w={70} label="Columns" min={1} max={12} value={tableSize.cols} onChange={(v) => setTableSize((t) => ({ ...t, cols: Number(v) || 1 }))} />
              <Button size="xs" onClick={addTable}>
                Insert
              </Button>
            </Group>
          </Popover.Dropdown>
        </Popover>
        <Tooltip label="Insert a picture into the text" openDelay={400}>
          <ActionIcon variant="subtle" color="gray" aria-label="Insert a picture" onMouseDown={keepSelection} onClick={addPicture}>
            <ImageIcon size={16} />
          </ActionIcon>
        </Tooltip>
        <Button variant="subtle" color="gray" size="compact-sm" leftSection={<Paperclip size={15} />} onClick={attach}>
          Attach
        </Button>
      </Group>

      <div ref={editor} className="editor" contentEditable suppressContentEditableWarning spellCheck lang={navigator.language} role="textbox" aria-label="Message body" aria-multiline onPaste={pastePicture} onBlur={keepSelection} />

      {files.length > 0 && (
        <Group gap={6} className="attach-row">
          {files.map((f) => (
            <Badge key={f} variant="light" size="lg" leftSection={<Paperclip size={12} />} rightSection={<CloseButton size="xs" aria-label={`Remove ${fileName(f)}`} onClick={() => setFiles((x) => x.filter((p) => p !== f))} />}>
              {fileName(f)}
            </Badge>
          ))}
        </Group>
      )}

      <Group className="compose-foot" justify="space-between" wrap="nowrap">
        <Group gap="md" wrap="nowrap">
          <Select
            size="xs"
            w={150}
            aria-label="Signature"
            value={sigId}
            onChange={(v) => changeSignature(v ?? "")}
            data={[{ value: "", label: "No signature" }, ...prefs.signatures.map((s) => ({ value: s.id, label: s.name }))]}
            allowDeselect={false}
          />
          <Group gap={6} wrap="nowrap">
            <Checkbox size="xs" label="Remind me if no reply in" checked={remind} onChange={(e) => setRemind(e.currentTarget.checked)} />
            <NumberInput size="xs" w={56} min={1} max={60} aria-label="Days to wait for a reply" value={remindDays} onChange={(v) => setRemindDays(Number(v) || 1)} disabled={!remind} />
            <Text size="xs">days</Text>
          </Group>
          {pgp.ready && (
            <Tooltip label="Encrypts the text with PGP for everyone you are writing to. Their public keys must be in your GnuPG keyring. Formatting and attachments are not encrypted." multiline w={300} openDelay={300}>
              <div>
                <Checkbox size="xs" label={<><LockKeyhole size={12} /> Encrypt</>} checked={encrypt} onChange={(e) => setEncrypt(e.currentTarget.checked)} />
              </div>
            </Tooltip>
          )}
          {extras && (
            <>
              <Checkbox size="xs" label="High importance" checked={important} onChange={(e) => setImportant(e.currentTarget.checked)} />
              <Checkbox size="xs" label="Read receipt" checked={receipt} onChange={(e) => setReceipt(e.currentTarget.checked)} />
            </>
          )}
        </Group>
        <Group gap="sm" wrap="nowrap">
          <Text size="sm" c="red" lineClamp={2}>
            {problem}
          </Text>
          <Tooltip label="Discard this message" openDelay={400}>
            <ActionIcon
              variant="subtle"
              color="gray"
              aria-label="Discard this message"
              onClick={() => {
                dropDraft();
                props.onClose(false);
              }}
            >
              <Trash2 size={16} />
            </ActionIcon>
          </Tooltip>
          <Button.Group>
            <Button leftSection={<Send size={16} />} onClick={() => send(null)} loading={sending}>
              Send
            </Button>
            <Menu position="top-end" withinPortal closeOnItemClick={false}>
              <Menu.Target>
                <Button px={8} aria-label="Send later" disabled={sending}>
                  <ChevronDown size={16} />
                </Button>
              </Menu.Target>
              <Menu.Dropdown>
                <Menu.Label>Send later (while Postie is running)</Menu.Label>
                <Menu.Item leftSection={<Clock size={15} />} onClick={() => send(new Date(Date.now() + 3_600_000))}>
                  In one hour
                </Menu.Item>
                <Menu.Item leftSection={<Clock size={15} />} onClick={() => send(at(1, 8))}>
                  Tomorrow at 8:00
                </Menu.Item>
                <Menu.Divider />
                <div style={{ padding: "4px 12px 8px", display: "grid", gap: 6 }}>
                  <input type="datetime-local" aria-label="Send at" value={customTime} min={localStamp(new Date())} onChange={(e) => setCustomTime(e.target.value)} />
                  <Button size="xs" variant="light" onClick={() => send(new Date(customTime))}>
                    Send at this time
                  </Button>
                </div>
              </Menu.Dropdown>
            </Menu>
          </Button.Group>
        </Group>
      </Group>
    </Modal>
  );
}
