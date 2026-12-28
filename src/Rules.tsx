import { ActionIcon, Alert, Badge, Button, Checkbox, Fieldset, Group, Modal, Select, Stack, Switch, Text, TextInput, Title, Tooltip } from "@mantine/core";
import { BellOff, FolderPlus, Play, Plus, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import { api, muteKey, rulesRunLocally, type Account, type Folder, type Prefs, type Rule } from "./api";
import { ConfirmButton, splitTerms } from "./util";

const blank: Rule = { id: "", name: "", enabled: true, senderContains: [], subjectContains: [], moveToFolder: null, markRead: false, stopProcessing: true, extra: false, recipientContains: [], hasAttachment: false, flag: false, delete: false, serverId: "" };

export function Rules(props: {
  accounts: Account[];
  folders: Record<string, Folder[]>;
  prefs: Prefs;
  updatePrefs: (p: Prefs) => Promise<void>;
  reloadFolders: (account: string) => Promise<void>;
  notify: (message: string, bad?: boolean) => void;
}) {
  const { prefs, notify } = props;
  const usable = props.accounts.filter((a) => a.connected);
  const [accountId, setAccountId] = useState(usable[0]?.id ?? "");
  const account = usable.find((a) => a.id === accountId);
  const folders = props.folders[accountId] ?? [];
  const [rules, setRules] = useState<Rule[] | null>(null);
  const [editing, setEditing] = useState<Rule | null>(null);
  const [sender, setSender] = useState("");
  const [subject, setSubject] = useState("");
  const [recipient, setRecipient] = useState("");
  const [muteTarget, setMuteTarget] = useState(false);
  const [busy, setBusy] = useState(false);
  // The name being typed for a new folder, or null when that box is closed.
  const [newFolder, setNewFolder] = useState<string | null>(null);
  // Chosen as the destination once the folder list has caught up.
  const [pendingFolder, setPendingFolder] = useState<string | null>(null);

  useEffect(() => {
    if (!pendingFolder) return;
    const made = folders.find((f) => f.name.toLowerCase() === pendingFolder.toLowerCase());
    if (!made) return;
    setPendingFolder(null);
    setEditing((e) => (e ? { ...e, moveToFolder: made.id } : e));
  }, [folders, pendingFolder]);

  const load = () => {
    if (!accountId) return;
    api.listRules(accountId).then(setRules).catch((e) => notify(String(e), true));
  };
  useEffect(() => {
    setRules(null);
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [accountId]);

  const folderName = (id: string | null) => folders.find((f) => f.id === id)?.name ?? "(folder not found)";
  const isMuted = (id: string | null) => !!id && prefs.mutedFolders.includes(muteKey(accountId, id));

  function open(rule: Rule) {
    setNewFolder(null);
    setEditing(rule);
    setSender(rule.senderContains.join(", "));
    setSubject(rule.subjectContains.join(", "));
    setRecipient((rule.recipientContains ?? []).join(", "));
    setMuteTarget(isMuted(rule.moveToFolder));
  }

  async function act(work: () => Promise<void>) {
    try {
      await work();
    } catch (e) {
      notify(String(e), true);
    }
  }

  async function addFolder() {
    const name = newFolder?.trim();
    if (!name) return;
    const existing = folders.find((f) => f.name.toLowerCase() === name.toLowerCase());
    if (existing) {
      setEditing((e) => (e ? { ...e, moveToFolder: existing.id } : e));
      setNewFolder(null);
      return;
    }
    setBusy(true);
    await act(async () => {
      await api.createFolder(accountId, name, null);
      setPendingFolder(name);
      await props.reloadFolders(accountId);
      setNewFolder(null);
      notify(`Created the folder ${name}.`);
    });
    setBusy(false);
  }

  async function save() {
    if (!editing) return;
    setBusy(true);
    await act(async () => {
      const rule = { ...editing, senderContains: splitTerms(sender), subjectContains: splitTerms(subject), recipientContains: splitTerms(recipient) };
      const saved = await api.saveRule(accountId, rule);
      if (account?.auth === "google" && rule.enabled && !saved.serverId) {
        notify("Saved, but Gmail didn't accept it as a filter, so this rule only runs while Postie is open. Removing this account and signing in again gives the app permission to save Gmail filters.", true);
      }
      const target = rule.moveToFolder;
      if (target && muteTarget !== isMuted(target)) {
        const key = muteKey(accountId, target);
        await props.updatePrefs({ ...prefs, mutedFolders: muteTarget ? [...prefs.mutedFolders, key] : prefs.mutedFolders.filter((f) => f !== key) });
      }
      setEditing(null);
      load();
    });
    setBusy(false);
  }

  const toggle = (rule: Rule) =>
    act(async () => {
      await api.saveRule(accountId, { ...rule, enabled: !rule.enabled });
      load();
    });

  const runNow = (rule: Rule) =>
    act(async () => {
      const n = await api.runRule(accountId, rule.id);
      notify(n === 0 ? "No Inbox messages matched this rule." : `Applied to ${n} message${n === 1 ? "" : "s"} in the Inbox.`);
      await props.reloadFolders(accountId);
    });

  const remove = (rule: Rule) =>
    act(async () => {
      await api.deleteRule(accountId, rule.id);
      load();
    });

  const describe = (r: Rule) => {
    const when = [
      r.senderContains.length ? `sender contains ${r.senderContains.join(" or ")}` : "",
      r.subjectContains.length ? `subject contains ${r.subjectContains.join(" or ")}` : "",
      r.recipientContains?.length ? `sent to ${r.recipientContains.join(" or ")}` : "",
      r.hasAttachment ? "has attachments" : "",
    ]
      .filter(Boolean)
      .join(r.matchAny ? " or " : " and ");
    const then = [r.delete ? "delete" : r.moveToFolder ? `move to ${folderName(r.moveToFolder)}` : "", r.markRead ? "mark as read" : "", r.flag ? "flag" : ""].filter(Boolean).join(", ");
    return `${when || "conditions set elsewhere"} → ${then || "other actions"}`;
  };

  return (
    <div className="page">
      <Group justify="space-between" align="flex-start">
        <div>
          <Title order={2}>Rules</Title>
          <Text c="dimmed" size="sm" maw={560}>
            Rules sort incoming mail into folders.{" "}
            {account?.auth === "google"
              ? "For this account each rule is also saved as a Gmail filter, so it keeps working when the app is closed. Rules marked “app only” run only while Postie is open."
              : account && rulesRunLocally(account)
                ? "For this account they are run by Postie, so they only work while the app is open."
              : account?.kind === "demo"
                ? "In the sample mailbox they run inside this app."
                : "For this account they are saved to the mailbox, so they keep working when the app is closed."}
          </Text>
        </div>
        <Group>
          <Select aria-label="Account" value={accountId} onChange={(v) => v && setAccountId(v)} data={usable.map((a) => ({ value: a.id, label: a.email }))} allowDeselect={false} w={240} />
          <Button leftSection={<Plus size={16} />} onClick={() => open(blank)} disabled={!account}>
            New rule
          </Button>
        </Group>
      </Group>

      {rules === null && account && <Text c="dimmed">Loading…</Text>}
      {rules?.length === 0 && (
        <div className="empty">
          <Text fw={600}>No rules yet</Text>
          <Text c="dimmed" size="sm">
            Create one to file mail from a sender or with a subject into a folder, then keep that folder silent if you don't want alerts for it.
          </Text>
        </div>
      )}

      <Stack gap="xs">
        {rules?.map((r) => (
          <div key={r.id} className={`card ${r.enabled ? "" : "off"}`}>
            <Switch checked={r.enabled} onChange={() => toggle(r)} aria-label={r.enabled ? `Turn off ${r.name}` : `Turn on ${r.name}`} />
            <button className="card-main" onClick={() => open(r)}>
              <Text fw={600}>{r.name}</Text>
              <Text size="sm" c="dimmed">
                {describe(r)}
              </Text>
            </button>
            {isMuted(r.moveToFolder) && (
              <Badge variant="light" color="gray" leftSection={<BellOff size={12} />}>
                silent
              </Badge>
            )}
            {account?.auth === "google" && r.enabled && (
              <Badge variant="light" color={r.serverId ? "green" : "yellow"}>
                {r.serverId ? "runs in Gmail" : "app only"}
              </Badge>
            )}
            {r.extra && (
              <Badge variant="light" color="gray">
                extra settings
              </Badge>
            )}
            <Tooltip label="Apply to mail already in the Inbox">
              <Button variant="default" size="xs" leftSection={<Play size={14} />} onClick={() => runNow(r)}>
                Run now
              </Button>
            </Tooltip>
            <ConfirmButton size="xs" onConfirm={() => remove(r)} leftSection={<Trash2 size={14} />}>
              Delete
            </ConfirmButton>
          </div>
        ))}
      </Stack>

      <Modal opened={editing !== null} onClose={() => setEditing(null)} title={editing?.id ? "Edit rule" : "New rule"} centered>
        {editing && (
          <Stack>
            {editing.extra && <Alert variant="light">This rule has conditions or actions that were set in another mail app. Saving here keeps them, but they can't be edited in Postie yet.</Alert>}
            <TextInput label="Name" value={editing.name} onChange={(e) => setEditing({ ...editing, name: e.currentTarget.value })} placeholder="Monitoring alerts" data-autofocus />
            <Fieldset legend="When a message arrives and…">
              <Stack gap="xs">
                <TextInput label="Sender contains" value={sender} onChange={(e) => setSender(e.currentTarget.value)} placeholder="alerts@example.com, Pager" />
                <TextInput label="Subject contains" value={subject} onChange={(e) => setSubject(e.currentTarget.value)} placeholder="[ALERT], invoice" />
                <TextInput label="Sent to (recipient contains)" value={recipient} onChange={(e) => setRecipient(e.currentTarget.value)} placeholder="team@example.com" />
                <Checkbox label="Has attachments" checked={editing.hasAttachment ?? false} onChange={(e) => setEditing({ ...editing, hasAttachment: e.currentTarget.checked })} />
                {account?.kind !== "microsoft" && (
                  <Select
                    label="A message matches when"
                    allowDeselect={false}
                    data={[
                      { value: "all", label: "Every condition above is true (AND)" },
                      { value: "any", label: "Any one condition above is true (OR)" },
                    ]}
                    value={editing.matchAny ? "any" : "all"}
                    onChange={(v) => setEditing({ ...editing, matchAny: v === "any" })}
                  />
                )}
                <Text size="xs" c="dimmed">
                  Separate alternatives with commas: any one of them counts for that box.
                  {account?.kind === "microsoft" ? " Every box you fill in must match; for either/or across boxes, make two rules." : ""}
                </Text>
              </Stack>
            </Fieldset>
            <Fieldset legend="Then…">
              <Stack gap="xs">
                <Select
                  label="Move to folder"
                  placeholder="Don't move"
                  clearable
                  value={editing.moveToFolder}
                  onChange={(v) => setEditing({ ...editing, moveToFolder: v })}
                  data={folders.filter((f) => !["inbox", "drafts", "sentitems"].includes(f.wellKnown ?? "")).map((f) => ({ value: f.id, label: `${"\u00a0\u00a0".repeat(f.depth)}${f.name}` }))}
                />
                {newFolder === null ? (
                  <Button variant="subtle" size="compact-sm" leftSection={<FolderPlus size={15} />} style={{ alignSelf: "flex-start" }} onClick={() => setNewFolder("")}>
                    New folder
                  </Button>
                ) : (
                  <Group gap="xs" wrap="nowrap" align="flex-end">
                    <TextInput
                      style={{ flex: 1 }}
                      label="New folder name"
                      placeholder="For example, Invoices"
                      autoFocus
                      value={newFolder}
                      onChange={(e) => setNewFolder(e.currentTarget.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          addFolder();
                        }
                      }}
                    />
                    <Button loading={busy} disabled={!newFolder.trim()} onClick={addFolder}>
                      Create
                    </Button>
                    <Button variant="default" onClick={() => setNewFolder(null)}>
                      Cancel
                    </Button>
                  </Group>
                )}
                <Checkbox label="Keep that folder silent (no notifications)" disabled={!editing.moveToFolder} checked={muteTarget && !!editing.moveToFolder} onChange={(e) => setMuteTarget(e.currentTarget.checked)} />
                <Checkbox label="Mark as read" checked={editing.markRead} onChange={(e) => setEditing({ ...editing, markRead: e.currentTarget.checked })} />
                {account?.kind !== "microsoft" && <Checkbox label="Flag it" checked={editing.flag ?? false} onChange={(e) => setEditing({ ...editing, flag: e.currentTarget.checked })} />}
                <Checkbox label="Delete it (send to the bin instead of a folder)" checked={editing.delete ?? false} onChange={(e) => setEditing({ ...editing, delete: e.currentTarget.checked })} />
                <Checkbox label="Stop checking other rules after this one" checked={editing.stopProcessing} onChange={(e) => setEditing({ ...editing, stopProcessing: e.currentTarget.checked })} />
              </Stack>
            </Fieldset>
            <Group justify="flex-end">
              <Button variant="default" onClick={() => setEditing(null)}>
                Cancel
              </Button>
              <Button onClick={save} loading={busy}>
                Save rule
              </Button>
            </Group>
          </Stack>
        )}
      </Modal>
    </div>
  );
}

/** Small icon-only delete used in dense rows elsewhere. */
export function IconDelete(props: { label: string; onClick: () => void }) {
  return (
    <Tooltip label={props.label}>
      <ActionIcon variant="subtle" color="gray" aria-label={props.label} onClick={props.onClick}>
        <Trash2 size={15} />
      </ActionIcon>
    </Tooltip>
  );
}
