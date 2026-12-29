import { ActionIcon, Button, Loader, MantineProvider, Menu, Text, TextInput, Title, Tooltip } from "@mantine/core";
import "@mantine/core/styles.css";
import { useHotkeys, useMediaQuery } from "@mantine/hooks";
import { Notifications, notifications } from "@mantine/notifications";
import "@mantine/notifications/styles.css";
import { CalendarDays, Feather, LayoutPanelLeft, ListFilter, Mail as MailIcon, Palette, Search, Settings as SettingsIcon, Signature, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AddAccount } from "./Accounts";
import { LockScreen } from "./Desktop";
import { loadUi, useUi } from "./local";
import { api, type Account, type Folder, type Prefs } from "./api";
import "./App.css";
import { Calendar } from "./Calendar";
import { Mail } from "./Mail";
import { Rules } from "./Rules";
import { Settings, showSettingsSection } from "./Settings";
import { Snippets } from "./Snippets";
import { buildTheme, resolveTheme, themeNames } from "./theme";

type View = "mail" | "calendar" | "rules" | "snippets" | "settings";

const nav: { id: View; label: string; icon: typeof MailIcon }[] = [
  { id: "mail", label: "Mail", icon: MailIcon },
  { id: "calendar", label: "Calendar", icon: CalendarDays },
  { id: "rules", label: "Rules", icon: ListFilter },
  { id: "snippets", label: "Signatures", icon: Signature },
  { id: "settings", label: "Settings", icon: SettingsIcon },
];

function notify(message: string, bad = false) {
  // One notice at a time: a new one replaces whatever is showing, so a run
  // of quick actions never stacks up. Problems stay a little longer.
  notifications.clean();
  notifications.show({ message, color: bad ? "red" : undefined, autoClose: bad ? 5000 : 1500 });
}

export default function App() {
  const [prefs, setPrefs] = useState<Prefs | null>(null);
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  const [folders, setFolders] = useState<Record<string, Folder[]>>({});
  const [view, setView] = useState<View>("mail");
  const [adding, setAdding] = useState(false);
  const [searchText, setSearchText] = useState("");
  const [search, setSearch] = useState("");
  const searchBox = useRef<HTMLInputElement>(null);
  const systemDark = useMediaQuery("(prefers-color-scheme: dark)") ?? false;

  // Unread counts are slow to ask for on some servers, so they are fetched
  // separately, in the background, and at most once per quiet moment.
  const countTimers = useRef<Record<string, number>>({});
  const countTurns = useRef<Record<string, number>>({});
  const touchCounts = useCallback((account: string, delay = 2500) => {
    window.clearTimeout(countTimers.current[account]);
    countTimers.current[account] = window.setTimeout(() => {
      // Two answers can come back out of order: only the latest request counts.
      const turn = (countTurns.current[account] = (countTurns.current[account] ?? 0) + 1);
      api
        .refreshFolderCounts(account)
        .then((list) => setFolders((prev) => (account in prev && countTurns.current[account] === turn ? { ...prev, [account]: list } : prev)))
        .catch(() => {});
    }, delay);
  }, []);

  const reloadFolders = useCallback(
    async (account: string) => {
      try {
        const list = await api.listFolders(account);
        setFolders((prev) => ({ ...prev, [account]: list }));
        touchCounts(account, 0);
      } catch (e) {
        notify(String(e), true);
      }
    },
    [touchCounts],
  );

  /** Change a folder's unread badge straight away; the server catches up later. */
  const adjustUnread = useCallback((account: string, folder: string, by: number) => {
    setFolders((prev) => {
      const list = prev[account];
      if (!list) return prev;
      return { ...prev, [account]: list.map((f) => (f.id === folder ? { ...f, unread: Math.max(0, f.unread + by) } : f)) };
    });
  }, []);

  const loadAccounts = useCallback(
    async (known?: Account[]) => {
      try {
        const list = known ?? (await api.listAccounts());
        setAccounts(list);
        setFolders((prev) => Object.fromEntries(Object.entries(prev).filter(([id]) => list.some((a) => a.id === id))));
        await Promise.all(list.filter((a) => a.connected).map((a) => reloadFolders(a.id)));
      } catch (e) {
        setAccounts([]);
        notify(String(e), true);
      }
    },
    [reloadFolders],
  );

  const updatePrefs = useCallback(async (p: Prefs) => {
    setPrefs(p);
    try {
      await api.savePrefs(p);
    } catch (e) {
      notify(String(e), true);
    }
  }, []);

  useEffect(() => {
    api.getPrefs().then(setPrefs).catch((e) => notify(String(e), true));
    loadUi();
    loadAccounts();
  }, [loadAccounts]);

  useHotkeys([["/", () => searchBox.current?.focus()]]);

  const look = resolveTheme(prefs?.theme ?? "normal", systemDark);
  const theme = useMemo(() => buildTheme(prefs?.accent ?? "rust"), [prefs?.accent]);

  useEffect(() => {
    document.documentElement.dataset.surface = look.surface;
    document.documentElement.dataset.density = prefs?.density ?? "cozy";
  }, [look.surface, prefs?.density]);

  // App lock: asked for at start, and again after a while without use.
  const [locked, setLocked] = useState<boolean | null>(null);
  const kept = useUi();
  useEffect(() => {
    api.lockEnabled().then(setLocked).catch(() => setLocked(false));
  }, []);
  useEffect(() => {
    if (locked !== false || kept.lockAfterMinutes <= 0) return;
    let timer = 0;
    const arm = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => api.lockEnabled().then((on) => on && setLocked(true)), kept.lockAfterMinutes * 60_000);
    };
    const events = ["pointerdown", "keydown", "wheel"] as const;
    events.forEach((e) => window.addEventListener(e, arm, { passive: true }));
    arm();
    return () => {
      window.clearTimeout(timer);
      events.forEach((e) => window.removeEventListener(e, arm));
    };
  }, [locked, kept.lockAfterMinutes]);

  // The tray icon shows how much is unread across all inboxes.
  const unreadTotal = Object.values(folders).reduce((sum, list) => sum + (list.find((f) => f.wellKnown === "inbox")?.unread ?? 0), 0);
  useEffect(() => {
    api.setTrayUnread(unreadTotal).catch(() => {});
  }, [unreadTotal]);

  let body;
  if (locked === null) {
    body = (
      <div className="center">
        <Loader />
      </div>
    );
  } else if (locked) {
    body = <LockScreen onUnlocked={() => setLocked(false)} />;
  } else if (!prefs || !accounts) {
    body = (
      <div className="center">
        <Loader />
      </div>
    );
  } else if (accounts.length === 0 && view === "mail") {
    body = (
      <div className="center">
        <div className="welcome">
          <Feather size={40} strokeWidth={1.4} />
          <Title order={1}>Postie</Title>
          <Text c="dimmed">All your mailboxes in one place: Microsoft 365, Outlook.com and Hotmail, Gmail, and anything that speaks IMAP.</Text>
          <Button size="md" onClick={() => setAdding(true)}>
            Add your first account
          </Button>
          <Button variant="subtle" size="xs" onClick={() => setView("settings")}>
            Settings and sign-in setup
          </Button>
        </div>
      </div>
    );
  } else {
    body = (
      <div className="app">
        <header className="topbar">
          <div className="brand">
            <Feather size={18} />
            <span>Postie</span>
          </div>
          <form
            className="search"
            onSubmit={(e) => {
              e.preventDefault();
              setSearch(searchText.trim());
              setView("mail");
            }}
          >
            <TextInput
              ref={searchBox}
              size="sm"
              placeholder="Search this folder  ( / )"
              aria-label="Search this folder"
              leftSection={<Search size={15} />}
              rightSection={
                searchText && (
                  <ActionIcon
                    variant="subtle"
                    color="gray"
                    size="sm"
                    aria-label="Clear search"
                    onClick={() => {
                      setSearchText("");
                      setSearch("");
                    }}
                  >
                    <X size={14} />
                  </ActionIcon>
                )
              }
              value={searchText}
              onChange={(e) => setSearchText(e.currentTarget.value)}
            />
          </form>
          <div className="top-actions">
            <Menu position="bottom-end" withinPortal>
              <Menu.Target>
                <Tooltip label="Layout">
                  <ActionIcon variant="subtle" color="gray" size="lg" aria-label="Layout">
                    <LayoutPanelLeft size={18} />
                  </ActionIcon>
                </Tooltip>
              </Menu.Target>
              <Menu.Dropdown>
                <Menu.Label>Reading pane</Menu.Label>
                {(
                  [
                    ["right", "On the right"],
                    ["bottom", "Below the list"],
                    ["off", "List only"],
                  ] as const
                ).map(([value, label]) => (
                  <Menu.Item key={value} onClick={() => updatePrefs({ ...prefs, readingPane: value })} fw={prefs.readingPane === value ? 700 : undefined}>
                    {label}
                  </Menu.Item>
                ))}
                <Menu.Divider />
                <Menu.Label>Spacing</Menu.Label>
                {(
                  [
                    ["compact", "Compact"],
                    ["cozy", "Cozy"],
                    ["roomy", "Roomy"],
                  ] as const
                ).map(([value, label]) => (
                  <Menu.Item key={value} onClick={() => updatePrefs({ ...prefs, density: value })} fw={prefs.density === value ? 700 : undefined}>
                    {label}
                  </Menu.Item>
                ))}
              </Menu.Dropdown>
            </Menu>
            <Menu position="bottom-end" withinPortal>
              <Menu.Target>
                <Tooltip label="Theme">
                  <ActionIcon variant="subtle" color="gray" size="lg" aria-label="Theme">
                    <Palette size={18} />
                  </ActionIcon>
                </Tooltip>
              </Menu.Target>
              <Menu.Dropdown>
                <Menu.Label>Theme</Menu.Label>
                {themeNames.map((t) => (
                  <Menu.Item key={t.value} onClick={() => updatePrefs({ ...prefs, theme: t.value })} fw={prefs.theme === t.value ? 700 : undefined}>
                    {t.label}
                  </Menu.Item>
                ))}
              </Menu.Dropdown>
            </Menu>
          </div>
        </header>

        <nav className="rail" aria-label="Sections">
          {nav.map((n) => (
            <button key={n.id} className={view === n.id ? "active" : ""} onClick={() => setView(n.id)} aria-current={view === n.id ? "page" : undefined}>
              <n.icon size={20} />
              <span>{n.label}</span>
            </button>
          ))}
        </nav>

        <main className="content">
          {view === "mail" && (
            <Mail
              accounts={accounts}
              folders={folders}
              prefs={prefs}
              search={search}
              clearSearch={() => {
                setSearch("");
                setSearchText("");
              }}
              openCalendar={() => setView("calendar")}
              findRelated={(q) => {
                setSearchText(q);
                setSearch(q);
              }}
              updatePrefs={updatePrefs}
              reloadFolders={reloadFolders}
              touchCounts={touchCounts}
              adjustUnread={adjustUnread}
              notify={notify}
              onAddAccount={() => setAdding(true)}
            />
          )}
          {view === "calendar" && <Calendar accounts={accounts} notify={notify} />}
          {view === "rules" && <Rules accounts={accounts} folders={folders} prefs={prefs} updatePrefs={updatePrefs} reloadFolders={reloadFolders} notify={notify} />}
          {view === "snippets" && <Snippets prefs={prefs} updatePrefs={updatePrefs} />}
          {view === "settings" && (
            <Settings
              prefs={prefs}
              accounts={accounts}
              updatePrefs={updatePrefs}
              onAddAccount={() => setAdding(true)}
              onAccountsChanged={async (known) => {
                // Muted folders of a removed account are dropped by the backend.
                setPrefs(await api.getPrefs());
                await loadAccounts(known);
              }}
              notify={notify}
            />
          )}
        </main>
      </div>
    );
  }

  return (
    <MantineProvider theme={theme} forceColorScheme={look.scheme}>
      <Notifications position="bottom-center" />
      {body}
      <AddAccount
        opened={adding}
        hasDemo={accounts?.some((a) => a.kind === "demo") ?? false}
        onClose={() => setAdding(false)}
        onOpenSetup={() => {
          setView("settings");
          showSettingsSection("accounts");
          setTimeout(() => document.getElementById("sign-in-setup")?.scrollIntoView({ behavior: "smooth" }), 150);
        }}
        onAdded={async () => {
          setAdding(false);
          await loadAccounts();
          notify("Account added.");
        }}
      />
    </MantineProvider>
  );
}
