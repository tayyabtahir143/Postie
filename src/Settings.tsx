import { Badge, Button, NavLink, ColorSwatch, Fieldset, Group, Kbd, List, PasswordInput, SegmentedControl, Select, Stack, Switch, Table, Text, Textarea, TextInput, Title, Tooltip, useMantineTheme } from "@mantine/core";
import { Bell, Bot, Check, HardDrive, MonitorCog, Palette, Plus, RefreshCw, ShieldCheck, Trash2, Users } from "lucide-react";
import { useEffect, useState } from "react";
import { api, hasAutoReply, type Account, type AutoReply, type Density, type Prefs, type ReadingPane, type SignInClients, type SignInSetup, type ThemeName } from "./api";
import { AiAccess } from "./AiAccess";
import { MailFiles } from "./MailFiles";
import { setUi, useUi } from "./local";
import { DesktopSettings, SoundAndReminders } from "./Desktop";
import { accents, themeNames } from "./theme";
import { ConfirmButton, providerNames } from "./util";

export const shortcuts: [string, string][] = [
  ["Ctrl+N", "New message"],
  ["R", "Reply"],
  ["Shift+R", "Reply all"],
  ["F", "Forward"],
  ["E", "Archive"],
  ["Delete", "Delete"],
  ["U", "Mark read or unread"],
  ["S", "Flag or unflag"],
  ["J / K", "Next / previous message"],
  ["/", "Search"],
];

const sections = [
  {
    key: "general",
    label: "General",
    hint: "Look, layout, shortcuts",
    icon: Palette,
  },
  {
    key: "accounts",
    label: "Accounts",
    hint: "Mailboxes, sign-in, auto-replies",
    icon: Users,
  },
  {
    key: "notifications",
    label: "Notifications",
    hint: "Alerts, sound, reminders",
    icon: Bell,
  },
  {
    key: "desktop",
    label: "Desktop",
    hint: "Start-up, tray, default app",
    icon: MonitorCog,
  },
  {
    key: "security",
    label: "Security and privacy",
    hint: "App lock, PGP, saved mail",
    icon: ShieldCheck,
  },
  {
    key: "files",
    label: "Mail files and storage",
    hint: "Export, import, storage folder",
    icon: HardDrive,
  },
  {
    key: "ai",
    label: "AI access",
    hint: "Let an assistant use your mail",
    icon: Bot,
  },
] as const;

export type SettingsSection = (typeof sections)[number]["key"];

let wanted: SettingsSection | null = null;

/** Open Settings on a given section (also works before the page is on screen). */
export function showSettingsSection(section: SettingsSection) {
  wanted = section;
  window.dispatchEvent(new CustomEvent("settings:section", { detail: section }));
}

export function Settings(props: {
  prefs: Prefs;
  accounts: Account[];
  updatePrefs: (p: Prefs) => Promise<void>;
  onAddAccount: () => void;
  onAccountsChanged: (accounts?: Account[]) => Promise<void>;
  notify: (message: string, bad?: boolean) => void;
}) {
  const { prefs, accounts, updatePrefs, notify } = props;
  const theme = useMantineTheme();
  const kept = useUi();
  const [section, setSection] = useState<SettingsSection>(() => wanted ?? "general");

  useEffect(() => {
    wanted = null;
    const go = (e: Event) => setSection((e as CustomEvent<SettingsSection>).detail);
    window.addEventListener("settings:section", go);
    return () => window.removeEventListener("settings:section", go);
  }, []);

  async function remove(a: Account) {
    try {
      await api.removeAccount(a.id);
      await props.onAccountsChanged();
    } catch (e) {
      notify(String(e), true);
    }
  }

  async function retry(a: Account) {
    try {
      const list = await api.retryAccount(a.id);
      await props.onAccountsChanged(list);
      const now = list.find((x) => x.id === a.id);
      notify(now?.connected ? `${a.email} is connected.` : now?.error || "Still not connected.", !now?.connected);
    } catch (e) {
      notify(String(e), true);
    }
  }

  return (
    <div className="page wide">
      <Title order={2}>Settings</Title>

      <div className="settings">
        <nav className="settings-nav" aria-label="Settings sections">
          {sections.map((x) => (
            <NavLink key={x.key} active={section === x.key} label={x.label} description={x.hint} leftSection={<x.icon size={18} />} onClick={() => setSection(x.key)} />
          ))}
        </nav>
        <div className="settings-body">
          {section === "general" && (
            <>
              <Fieldset legend="Appearance">
                <Stack>
                  <div>
                    <Text size="sm" fw={500} mb={4}>
                      Theme
                    </Text>
                    <SegmentedControl value={prefs.theme} onChange={(v) => updatePrefs({ ...prefs, theme: v as ThemeName })} data={themeNames} />
                  </div>
                  <div>
                    <Text size="sm" fw={500} mb={4}>
                      Accent colour
                    </Text>
                    <Group gap="xs">
                      {accents.map((a) => (
                        <Tooltip key={a.id} label={a.label}>
                          <ColorSwatch
                            component="button"
                            aria-label={a.label}
                            aria-pressed={prefs.accent === a.id}
                            color={theme.colors[a.id][6]}
                            onClick={() => updatePrefs({ ...prefs, accent: a.id })}
                            style={{ cursor: "pointer", color: "#fff" }}
                          >
                            {prefs.accent === a.id && <Check size={14} />}
                          </ColorSwatch>
                        </Tooltip>
                      ))}
                    </Group>
                  </div>
                  <Group align="flex-end">
                    <div>
                      <Text size="sm" fw={500} mb={4}>
                        Layout
                      </Text>
                      <SegmentedControl
                        value={prefs.readingPane}
                        onChange={(v) =>
                          updatePrefs({
                            ...prefs,
                            readingPane: v as ReadingPane,
                          })
                        }
                        data={[
                          {
                            value: "right",
                            label: "Reading pane on the right",
                          },
                          { value: "bottom", label: "Reading pane below" },
                          { value: "off", label: "List only" },
                        ]}
                      />
                    </div>
                    <div>
                      <Text size="sm" fw={500} mb={4}>
                        Spacing
                      </Text>
                      <SegmentedControl
                        value={prefs.density}
                        onChange={(v) => updatePrefs({ ...prefs, density: v as Density })}
                        data={[
                          { value: "compact", label: "Compact" },
                          { value: "cozy", label: "Cozy" },
                          { value: "roomy", label: "Roomy" },
                        ]}
                      />
                    </div>
                  </Group>
                </Stack>
              </Fieldset>

              <Fieldset legend="Message list">
                <Switch
                  label="Group replies into conversations"
                  description="Applies to every folder and every account. A conversation shows as one row; use the arrow at its left to open it."
                  checked={kept.conversations}
                  onChange={(e) => setUi({ conversations: e.currentTarget.checked })}
                />
              </Fieldset>
            </>
          )}
          {section === "accounts" && (
            <>
              <Fieldset legend="Accounts">
                <Stack gap="xs">
                  {accounts.map((a) => (
                    <div key={a.id} className="card">
                      <div className="card-main">
                        <Text fw={600}>
                          {a.name}{" "}
                          <Text span c="dimmed" fw={400}>
                            {a.email}
                          </Text>
                        </Text>
                        <Text size="sm" c={a.connected ? "dimmed" : "red"}>
                          {providerNames[a.provider]}
                          {a.kind === "imap" && ` · ${a.imapHost}`}
                          {!a.connected && ` · ${a.error || "Not connected"}`}
                        </Text>
                      </div>
                      <Badge variant="light" color={a.connected ? "green" : "red"}>
                        {a.connected ? "Connected" : "Problem"}
                      </Badge>
                      {!a.connected && (
                        <Button size="xs" variant="default" leftSection={<RefreshCw size={14} />} onClick={() => retry(a)}>
                          Try again
                        </Button>
                      )}
                      <ConfirmButton size="xs" onConfirm={() => remove(a)} leftSection={<Trash2 size={14} />}>
                        Remove
                      </ConfirmButton>
                    </div>
                  ))}
                  <Group>
                    <Button variant="light" leftSection={<Plus size={16} />} onClick={props.onAddAccount}>
                      Add account
                    </Button>
                  </Group>
                  <Text size="xs" c="dimmed">
                    Removing an account takes it out of Postie and forgets its saved sign-in. Nothing in the mailbox itself is deleted.
                  </Text>
                </Stack>
              </Fieldset>

              <AutoReplies accounts={accounts.filter((a) => a.connected && hasAutoReply(a))} notify={notify} />

              <SignInSetupPanel notify={notify} />
            </>
          )}
          {section === "notifications" && (
            <>
              <Fieldset legend="Notifications">
                <Stack gap="xs">
                  <Switch
                    label="Show a desktop notification when new mail arrives"
                    checked={prefs.notificationsEnabled}
                    onChange={(e) =>
                      updatePrefs({
                        ...prefs,
                        notificationsEnabled: e.currentTarget.checked,
                      })
                    }
                  />
                  <Text size="xs" c="dimmed">
                    Silence individual folders with the bell next to each folder in the mail view. {prefs.mutedFolders.length} folder
                    {prefs.mutedFolders.length === 1 ? " is" : "s are"} silent now.
                  </Text>
                </Stack>
              </Fieldset>

              <SoundAndReminders prefs={prefs} updatePrefs={updatePrefs} notify={notify} />
            </>
          )}
          {(section === "desktop" || section === "security") && <DesktopSettings part={section} prefs={prefs} updatePrefs={updatePrefs} notify={notify} />}
          {section === "files" && <MailFiles accounts={accounts} notify={notify} />}
          {section === "ai" && <AiAccess notify={notify} />}
          {section === "general" && (
            <Fieldset legend="Keyboard shortcuts">
              <Table withRowBorders={false} verticalSpacing={4} w="auto">
                <Table.Tbody>
                  {shortcuts.map(([keys, what]) => (
                    <Table.Tr key={keys}>
                      <Table.Td>
                        <Kbd>{keys}</Kbd>
                      </Table.Td>
                      <Table.Td>{what}</Table.Td>
                    </Table.Tr>
                  ))}
                </Table.Tbody>
              </Table>
            </Fieldset>
          )}
        </div>
      </div>
    </div>
  );
}

function AutoReplies(props: { accounts: Account[]; notify: (message: string, bad?: boolean) => void }) {
  const { accounts, notify } = props;
  const [accountId, setAccountId] = useState(accounts[0]?.id ?? "");
  const [saved, setSaved] = useState<AutoReply | null>(null);
  const [draft, setDraft] = useState<AutoReply>({
    enabled: false,
    message: "",
  });
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!accountId) return;
    setSaved(null);
    api
      .getAutoReply(accountId)
      .then((r) => {
        // The server stores the message as HTML; show it as plain text.
        const text = new DOMParser().parseFromString(r.message, "text/html").body.textContent ?? "";
        const plain = { ...r, message: text.trim() };
        setSaved(plain);
        setDraft(plain);
      })
      .catch((e) => notify(String(e), true));
  }, [accountId, notify]);

  if (accounts.length === 0) return null;
  const dirty = saved !== null && (saved.enabled !== draft.enabled || saved.message !== draft.message);

  async function save() {
    setBusy(true);
    try {
      await api.setAutoReply(accountId, draft);
      setSaved(draft);
      notify(draft.enabled ? "Automatic replies are on." : "Automatic replies are off.");
    } catch (e) {
      notify(String(e), true);
    }
    setBusy(false);
  }

  return (
    <Fieldset legend="Automatic replies (out of office)">
      <Stack gap="xs">
        {accounts.length > 1 && <Select aria-label="Account" value={accountId} onChange={(v) => v && setAccountId(v)} data={accounts.map((a) => ({ value: a.id, label: a.email }))} allowDeselect={false} w={280} />}
        <Switch label="Reply automatically to people who email me" checked={draft.enabled} disabled={saved === null} onChange={(e) => setDraft({ ...draft, enabled: e.currentTarget.checked })} />
        <Textarea
          aria-label="Automatic reply message"
          autosize
          minRows={3}
          maxRows={8}
          value={draft.message}
          disabled={saved === null}
          onChange={(e) => setDraft({ ...draft, message: e.currentTarget.value })}
          placeholder="I'm away until Monday and will reply when I'm back."
        />
        <Group>
          <Button onClick={save} disabled={!dirty} loading={busy}>
            {dirty ? "Save" : "Saved"}
          </Button>
        </Group>
      </Stack>
    </Fieldset>
  );
}

/** One-time registration of the app itself with Microsoft and Google. */
function SignInSetupPanel(props: { notify: (message: string, bad?: boolean) => void }) {
  const { notify } = props;
  const [setup, setSetup] = useState<SignInSetup | null>(null);
  const [draft, setDraft] = useState<SignInClients>({
    microsoftClientId: "",
    googleClientId: "",
    googleClientSecret: "",
  });
  const [busy, setBusy] = useState(false);

  const load = () =>
    api
      .getSignInSetup()
      .then((s) => {
        setSetup(s);
        setDraft(s.saved);
      })
      .catch((e) => notify(String(e), true));
  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (!setup) return null;
  const dirty = JSON.stringify(draft) !== JSON.stringify(setup.saved);
  const status = (ready: boolean) => (
    <Badge variant="light" color={ready ? "green" : "gray"}>
      {ready ? "Ready" : "Not set up"}
    </Badge>
  );

  async function save() {
    setBusy(true);
    try {
      await api.saveSignInSetup(draft);
      await load();
      notify("Sign-in setup saved.");
    } catch (e) {
      notify(String(e), true);
    }
    setBusy(false);
  }

  return (
    <Fieldset legend="Sign-in setup (one time)" id="sign-in-setup">
      <Stack gap="sm">
        <Text size="sm" c="dimmed">
          Microsoft and Google only show their sign-in page to apps registered with them. Register Postie once with each and paste the IDs here. After that, adding an account is a single click, and nobody using this app is asked for these
          again.
        </Text>

        <Group gap="xs">
          <Text fw={600}>Microsoft</Text>
          {status(setup.microsoftReady)}
        </Group>
        <TextInput label="Application (client) ID" value={draft.microsoftClientId} onChange={(e) => setDraft({ ...draft, microsoftClientId: e.currentTarget.value })} placeholder="00000000-0000-0000-0000-000000000000" spellCheck={false} />
        <details className="help">
          <summary>How to get it</summary>
          <List type="ordered" size="sm" spacing={4} mt="xs">
            <List.Item>In the Microsoft Entra admin centre, register a new application. For account types, choose work or school accounts and personal Microsoft accounts.</List.Item>
            <List.Item>
              Under Authentication, add the platform "Mobile and desktop applications" with the redirect address <span className="mono">http://localhost</span>.
            </List.Item>
            <List.Item>
              Under API permissions, add these delegated Microsoft Graph permissions: <span className="mono">User.Read</span>, <span className="mono">Mail.ReadWrite</span>, <span className="mono">Mail.Send</span>,{" "}
              <span className="mono">MailboxSettings.ReadWrite</span>, <span className="mono">Calendars.ReadWrite</span>, <span className="mono">offline_access</span>.
            </List.Item>
            <List.Item>Copy the Application (client) ID from the Overview page.</List.Item>
          </List>
          <Text size="sm" mt="xs">
            A work organisation's admin may still need to approve the app before its staff can sign in.
          </Text>
        </details>

        <Group gap="xs" mt="xs">
          <Text fw={600}>Google</Text>
          {status(setup.googleReady)}
        </Group>
        <Group grow align="flex-start">
          <TextInput label="Client ID" value={draft.googleClientId} onChange={(e) => setDraft({ ...draft, googleClientId: e.currentTarget.value })} placeholder="….apps.googleusercontent.com" spellCheck={false} />
          <PasswordInput label="Client secret" value={draft.googleClientSecret} onChange={(e) => setDraft({ ...draft, googleClientSecret: e.currentTarget.value })} />
        </Group>
        <details className="help">
          <summary>How to get them</summary>
          <List type="ordered" size="sm" spacing={4} mt="xs">
            <List.Item>In Google Cloud Console, create a project and turn on the Gmail API.</List.Item>
            <List.Item>
              Set up the OAuth consent screen and add the scope <span className="mono">https://mail.google.com/</span>. While the app is in testing, add each Google address that will sign in as a test user.
            </List.Item>
            <List.Item>Under Credentials, create an OAuth client ID of type "Desktop app".</List.Item>
            <List.Item>Copy its client ID and client secret here.</List.Item>
          </List>
          <Text size="sm" mt="xs">
            Gmail must also have IMAP turned on (Gmail settings, Forwarding and POP/IMAP). To offer sign-in to people beyond your test users, Google requires the app to pass its verification.
          </Text>
        </details>

        <Group>
          <Button onClick={save} disabled={!dirty} loading={busy}>
            {dirty ? "Save" : "Saved"}
          </Button>
        </Group>
      </Stack>
    </Fieldset>
  );
}
