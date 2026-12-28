// Settings for mail as files: export to and import from a mailbox file, and
// where the local copy of mail is kept.
import { Alert, Badge, Button, Code, Fieldset, Group, PasswordInput, Progress, Select, Stack, Switch, Text } from "@mantine/core";
import { open as pickPath, save as pickTarget } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import { FolderInput, FolderOutput, HardDrive } from "lucide-react";
import { useEffect, useState } from "react";
import { api, type Account, type Folder, type MailStorage, type TransferOutcome } from "./api";

type Notify = (message: string, bad?: boolean) => void;

function size(bytes: number) {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(0)} MB`;
  return `${Math.max(1, Math.round(bytes / 1e3))} kB`;
}

function report(what: string, r: TransferOutcome) {
  const parts = [`${r.done.toLocaleString()} ${r.done === 1 ? "message" : "messages"} ${what}`];
  if (r.stopped) parts.push("stopped before the end");
  if (r.skipped) parts.push(`${r.skipped.toLocaleString()} skipped${r.problem ? ` (${r.problem})` : ""}`);
  return `${parts.join(", ")}.`;
}

export function MailFiles(props: { accounts: Account[]; notify: Notify }) {
  const { accounts, notify } = props;
  const [account, setAccount] = useState<string | null>(accounts[0]?.id ?? null);
  const [folders, setFolders] = useState<Folder[]>([]);
  const [from, setFrom] = useState<string>("*");
  const [into, setInto] = useState<string | null>(null);
  const [keepFolders, setKeepFolders] = useState(true);
  const [password, setPassword] = useState("");
  const [running, setRunning] = useState<"" | "export" | "import" | "move">("");
  const [progress, setProgress] = useState<{ done: number; total: number; note: string } | null>(null);
  const [storage, setStorage] = useState<MailStorage | null>(null);

  useEffect(() => {
    if (!account && accounts[0]) setAccount(accounts[0].id);
  }, [accounts, account]);

  useEffect(() => {
    setFolders([]);
    setFrom("*");
    setInto(null);
    if (!account) return;
    let current = true;
    api
      .listFolders(account)
      .then((list) => {
        if (!current) return;
        setFolders(list);
        setInto(list.find((f) => f.wellKnown === "inbox")?.id ?? list[0]?.id ?? null);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [account]);

  useEffect(() => {
    api.mailStorage().then(setStorage).catch(() => {});
    const un = listen<{ done: number; total: number; note: string }>("transfer:progress", (e) => setProgress(e.payload));
    return () => {
      un.then((f) => f());
    };
  }, []);

  const folderChoices = folders.map((f) => ({ value: f.id, label: `${"\u2003".repeat(f.depth)}${f.name}` }));
  const email = accounts.find((a) => a.id === account)?.email ?? "mail";

  async function exportNow() {
    if (!account) return;
    const folder = from === "*" ? null : from;
    const label = folder ? (folders.find((f) => f.id === folder)?.name ?? "folder") : "all";
    const path = await pickTarget({ title: "Export mail to a file", defaultPath: `${email} ${label}.${password ? "mbox.age" : "mbox"}`.replace(/[/\\]/g, "-"), filters: [password ? { name: "Protected mailbox file", extensions: ["age"] } : { name: "Mailbox file", extensions: ["mbox"] }] });
    if (!path) return;
    setRunning("export");
    setProgress(null);
    try {
      const r = await api.exportMail(account, folder, path, password || null);
      notify(report("exported", r), r.done === 0);
    } catch (e) {
      notify(String(e), true);
    }
    setRunning("");
  }

  async function importNow() {
    if (!account || !into) return;
    const path = await pickPath({ title: "Import mail from a file", multiple: false, filters: [{ name: "Mail files", extensions: ["mbox", "age", "eml", "mbx"] }, { name: "All files", extensions: ["*"] }] });
    if (!path || Array.isArray(path)) return;
    setRunning("import");
    setProgress(null);
    try {
      const r = await api.importMail(account, into, path, keepFolders, password || null);
      notify(report("imported", r), r.done === 0);
    } catch (e) {
      notify(String(e), true);
    }
    setRunning("");
  }

  async function move(dir: string | null) {
    setRunning("move");
    try {
      await api.setMailDir(dir);
      notify("The local copy of your mail has been moved.");
    } catch (e) {
      notify(String(e), true);
    }
    setStorage(await api.mailStorage().catch(() => storage));
    setRunning("");
  }

  async function chooseFolder() {
    const dir = await pickPath({ title: "Folder for the local copy of mail", directory: true, multiple: false, defaultPath: storage?.dir });
    if (dir && !Array.isArray(dir)) await move(dir);
  }

  const busy = running !== "";
  const percent = progress && progress.total > 0 ? Math.min(100, (progress.done / progress.total) * 100) : 0;

  return (
    <Fieldset legend="Mail files and storage">
      <Stack gap="md">
        <Stack gap="xs">
          <Text size="sm" fw={500}>
            Export and import
          </Text>
          <Text size="xs" c="dimmed">
            Export saves whole messages, with their attachments, into one mailbox file (.mbox) that Postie and other mail apps such as Thunderbird can open. Import uploads the messages of such a file, or a single .eml message, into
            an account, where they then live like any other mail.
          </Text>
          <Group align="flex-end" gap="sm">
            <Select label="Account" w={280} data={accounts.map((a) => ({ value: a.id, label: a.email }))} value={account} onChange={setAccount} disabled={busy} allowDeselect={false} />
            <PasswordInput
              label="File password (optional)"
              description="Export: protects the file. Import: opens a protected file."
              w={300}
              value={password}
              onChange={(e) => setPassword(e.currentTarget.value)}
              disabled={busy}
            />
          </Group>
          <Text size="xs" c="dimmed">
            Without a password the exported file can be read by anyone who gets it. With one it is encrypted (as a .mbox.age file, which the free “age” tool can also open); there is no way to recover a forgotten password.
          </Text>
          <Group align="flex-end" gap="sm">
            <Select label="Export" w={280} data={[{ value: "*", label: "All folders (except Junk and Deleted)" }, ...folderChoices]} value={from} onChange={(v) => setFrom(v ?? "*")} disabled={busy} allowDeselect={false} searchable />
            <Button leftSection={<FolderOutput size={16} />} onClick={exportNow} disabled={busy || !account} loading={running === "export"}>
              Export to a file…
            </Button>
          </Group>
          <Group align="flex-end" gap="sm">
            <Select label="Import into" w={280} data={folderChoices} value={into} onChange={setInto} disabled={busy} allowDeselect={false} searchable />
            <Button variant="default" leftSection={<FolderInput size={16} />} onClick={importNow} disabled={busy || !account || !into} loading={running === "import"}>
              Import from a file…
            </Button>
          </Group>
          <Switch
            size="sm"
            checked={keepFolders}
            onChange={(e) => setKeepFolders(e.currentTarget.checked)}
            disabled={busy}
            label="Put messages back in the folders they were exported from"
            description="Missing folders are created. Messages from files that don't say their folder go to the folder chosen above."
          />
          {(running === "export" || running === "import") && (
            <Stack gap={4}>
              <Progress value={percent} animated={!progress} />
              <Group justify="space-between">
                <Text size="xs" c="dimmed">
                  {progress ? `${progress.done.toLocaleString()} of about ${progress.total.toLocaleString()}${progress.note ? ` · ${progress.note}` : ""}` : "Starting…"}
                </Text>
                <Button size="compact-xs" variant="subtle" color="red" onClick={() => api.stopTransfer()}>
                  Stop
                </Button>
              </Group>
            </Stack>
          )}
        </Stack>

        <Stack gap="xs">
          <Text size="sm" fw={500}>
            Where mail is kept on this computer
          </Text>
          <Text size="xs" c="dimmed">
            The local copy of your mail is one file, mail.db. It is a mirror of what is on the mail servers, so it does not need backing up; moving it is useful when the home disk is small. It is encrypted with a key kept in your desktop keyring, so the file is unreadable when copied elsewhere.
          </Text>
          {storage && (
            <Group gap="sm" align="center">
              <HardDrive size={16} />
              <Code>{storage.dir}</Code>
              <Text size="xs" c="dimmed">
                {size(storage.bytes)}
              </Text>
              <Badge variant="light" color={storage.encrypted ? "green" : "yellow"}>
                {storage.encrypted ? "encrypted" : "not encrypted"}
              </Badge>
            </Group>
          )}
          {storage?.unreachable && (
            <Alert color="yellow" p="xs">
              The chosen folder {storage.unreachable} could not be opened when Postie started, so the folder above is being used for now.
            </Alert>
          )}
          <Group gap="sm">
            <Button variant="default" onClick={chooseFolder} disabled={busy} loading={running === "move"}>
              Change folder…
            </Button>
            {storage && !storage.isStandard && (
              <Button variant="subtle" onClick={() => move(null)} disabled={busy}>
                Move back to the standard place
              </Button>
            )}
          </Group>
        </Stack>
      </Stack>
    </Fieldset>
  );
}
