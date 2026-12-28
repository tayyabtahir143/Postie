// Settings for how the app sits on the desktop, plus the lock screen.
import { Alert, Badge, Button, Fieldset, Group, NumberInput, PasswordInput, Select, Slider, Stack, Switch, Text, Title } from "@mantine/core";
import { open as pickFile } from "@tauri-apps/plugin-dialog";
import { Lock, Play } from "lucide-react";
import { useEffect, useState } from "react";
import { api, type Integration, type Prefs } from "./api";
import { disk, setUi, useUi } from "./local";

type Notify = (message: string, bad?: boolean) => void;

export function SoundAndReminders(props: { prefs: Prefs; updatePrefs: (p: Prefs) => Promise<void>; notify: Notify }) {
  const { prefs, updatePrefs, notify } = props;
  const [sounds, setSounds] = useState<string[]>([]);
  useEffect(() => {
    api
      .listSounds()
      .then(setSounds)
      .catch(() => {});
  }, []);
  const custom = prefs.sound.startsWith("/");

  const pickCustom = async () => {
    try {
      const picked = await pickFile({
        multiple: false,
        title: "Choose a sound",
        filters: [{ name: "Sound", extensions: ["oga", "ogg", "wav", "mp3", "flac"] }],
      });
      if (typeof picked === "string") await updatePrefs({ ...prefs, sound: picked });
    } catch (e) {
      notify(String(e), true);
    }
  };

  return (
    <Fieldset legend="Sound and reminders">
      <Stack gap="sm">
        <Switch label="Play a sound when new mail arrives" checked={prefs.soundEnabled} onChange={(e) => updatePrefs({ ...prefs, soundEnabled: e.currentTarget.checked })} />
        <Group align="flex-end" gap="sm">
          <Select
            label="Sound"
            w={260}
            disabled={!prefs.soundEnabled}
            allowDeselect={false}
            value={prefs.sound}
            onChange={(v) => v && updatePrefs({ ...prefs, sound: v })}
            data={[
              ...sounds.map((s) => ({ value: s, label: s.replace(/-/g, " ") })),
              ...(custom
                ? [
                    {
                      value: prefs.sound,
                      label: `Your file: ${prefs.sound.split("/").pop()}`,
                    },
                  ]
                : []),
            ]}
          />
          <Button variant="default" disabled={!prefs.soundEnabled} onClick={pickCustom}>
            Use my own file…
          </Button>
          <Button variant="light" leftSection={<Play size={14} />} disabled={!prefs.soundEnabled} onClick={() => api.testSound(prefs.sound, prefs.soundVolume).catch((e) => notify(String(e), true))}>
            Test
          </Button>
        </Group>
        <div style={{ maxWidth: 360 }}>
          <Text size="sm" fw={500} mb={4}>
            Volume
          </Text>
          <Slider
            min={10}
            max={200}
            step={10}
            disabled={!prefs.soundEnabled}
            defaultValue={prefs.soundVolume}
            label={(v) => `${v}%`}
            marks={[
              { value: 100, label: "100%" },
              { value: 200, label: "200%" },
            ]}
            onChangeEnd={(v) => updatePrefs({ ...prefs, soundVolume: v })}
          />
          <Text size="xs" c="dimmed" mt={22}>
            Above 100% the sound is boosted and may distort. It still follows your system volume.
          </Text>
        </div>
        <Group gap="sm" align="center">
          <Switch label="Remind me before calendar events" checked={prefs.eventReminders} onChange={(e) => updatePrefs({ ...prefs, eventReminders: e.currentTarget.checked })} />
          <NumberInput w={80} min={1} max={120} aria-label="Minutes before" disabled={!prefs.eventReminders} value={prefs.reminderMinutes} onChange={(v) => updatePrefs({ ...prefs, reminderMinutes: Number(v) || 10 })} />
          <Text size="sm">minutes before</Text>
        </Group>
      </Stack>
    </Fieldset>
  );
}

export function DesktopSettings(props: { part: "desktop" | "security"; prefs: Prefs; updatePrefs: (p: Prefs) => Promise<void>; notify: Notify }) {
  const { prefs, updatePrefs, notify } = props;
  const kept = useUi();
  const [info, setInfo] = useState<Integration | null>(null);
  const [locked, setLocked] = useState(false);
  const [current, setCurrent] = useState("");
  const [fresh, setFresh] = useState("");
  const refresh = () => {
    api
      .getIntegration()
      .then(setInfo)
      .catch(() => {});
    api
      .lockEnabled()
      .then(setLocked)
      .catch(() => {});
  };
  useEffect(refresh, []);

  const run = async (work: () => Promise<unknown>, done: string) => {
    try {
      await work();
      notify(done);
    } catch (e) {
      notify(String(e), true);
    }
    refresh();
  };

  return (
    <>
      {props.part === "desktop" && (
        <Fieldset legend="Desktop">
          <Stack gap="sm">
            <Switch
              label="Keep running in the system tray when the window is closed"
              description="Mail keeps arriving and rules keep running. Use the tray icon, or start Postie again, to bring the window back. Choose Quit in the tray menu to stop it."
              checked={prefs.closeToTray}
              onChange={(e) => updatePrefs({ ...prefs, closeToTray: e.currentTarget.checked })}
            />
            <Switch
              label="Start Postie when I log in"
              description="It starts hidden in the tray."
              checked={info?.autostart ?? false}
              onChange={(e) => {
                const on = e.currentTarget.checked;
                run(() => api.setAutostart(on), on ? "Postie will start when you log in." : "Postie will no longer start by itself.");
              }}
            />
            <Group gap="sm">
              <Button variant="default" disabled={info?.defaultMail} onClick={() => run(api.setDefaultMail, "Email links now open in Postie.")}>
                {info?.defaultMail ? "Postie is your default mail app" : "Make Postie my default mail app"}
              </Button>
              <Text size="xs" c="dimmed">
                Email links in your browser and other apps will open a new message here.
              </Text>
            </Group>
          </Stack>
        </Fieldset>
      )}

      {props.part === "security" && (
        <Fieldset legend="Security and privacy">
          <Stack gap="sm">
            <Group gap="xs">
              <Text size="sm" fw={500}>
                App lock
              </Text>
              <Badge variant="light" color={locked ? "green" : "gray"}>
                {locked ? "on" : "off"}
              </Badge>
            </Group>
            <Text size="xs" c="dimmed">
              Asks for a password before showing your mail, when the app starts and after a while of not being used. It keeps people at your desk out; it does not encrypt anything on disk.
            </Text>
            <Group align="flex-end" gap="sm">
              {locked && <PasswordInput label="Current password" w={200} value={current} onChange={(e) => setCurrent(e.currentTarget.value)} />}
              <PasswordInput label={locked ? "New password" : "Password"} w={200} value={fresh} onChange={(e) => setFresh(e.currentTarget.value)} />
              <Button
                disabled={fresh.length < 4}
                onClick={() =>
                  run(async () => {
                    await api.setLock(current, fresh);
                    setCurrent("");
                    setFresh("");
                  }, "App lock is on.")
                }
              >
                {locked ? "Change password" : "Turn on"}
              </Button>
              {locked && (
                <Button
                  variant="default"
                  onClick={() =>
                    run(async () => {
                      await api.setLock(current, null);
                      setCurrent("");
                    }, "App lock is off.")
                  }
                >
                  Turn off
                </Button>
              )}
            </Group>
            {locked && (
              <Group gap="sm" align="center">
                <Text size="sm">Lock again after</Text>
                <NumberInput w={80} min={0} max={240} aria-label="Minutes without use" value={kept.lockAfterMinutes} onChange={(v) => setUi({ lockAfterMinutes: Number(v) || 0 })} />
                <Text size="sm">minutes without use (0 = only when the app starts)</Text>
              </Group>
            )}

            <Group gap="xs" mt="xs">
              <Text size="sm" fw={500}>
                PGP encryption
              </Text>
              <Badge variant="light" color={info?.gpg ? (info.gpgKeys.length ? "green" : "yellow") : "gray"}>
                {info?.gpg ? (info.gpgKeys.length ? "ready" : "no key of your own") : "GnuPG not found"}
              </Badge>
            </Group>
            <Text size="xs" c="dimmed">
              {info?.gpg
                ? info.gpgKeys.length
                  ? `Uses the GnuPG keys on this computer. You can sign and decrypt as: ${info.gpgKeys.join(", ")}. To write encrypted mail to someone, their public key must be in your GnuPG keyring.`
                  : "GnuPG is installed, but it has no private key yet. Create one with “gpg --full-generate-key” to sign and decrypt mail."
                : "Install GnuPG to send and read encrypted mail."}
            </Text>

            <Group gap="sm" mt="xs">
              <Button variant="default" onClick={() => run(disk.clear, "Mail kept on this computer for quick starts has been removed.")}>
                Clear mail kept on this computer
              </Button>
              <Text size="xs" c="dimmed" maw={420}>
                So that mail opens at once and can be read offline, a copy of your mail is kept in a private folder on this computer, encrypted with a key from your desktop keyring.
              </Text>
            </Group>
          </Stack>
        </Fieldset>
      )}
    </>
  );
}

/** Covers the whole window until the right password is typed. */
export function LockScreen(props: { onUnlocked: () => void }) {
  const [password, setPassword] = useState("");
  const [wrong, setWrong] = useState(false);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setBusy(true);
    const ok = await api.unlock(password).catch(() => false);
    setBusy(false);
    if (ok) props.onUnlocked();
    else {
      setWrong(true);
      setPassword("");
    }
  };
  return (
    <div className="lock-screen">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <Stack align="center" gap="sm" w={280}>
          <Lock size={36} strokeWidth={1.4} />
          <Title order={3}>Postie is locked</Title>
          <PasswordInput w="100%" autoFocus aria-label="Password" placeholder="Password" value={password} onChange={(e) => (setPassword(e.currentTarget.value), setWrong(false))} />
          {wrong && (
            <Alert color="red" variant="light" w="100%" p="xs">
              That password isn't right.
            </Alert>
          )}
          <Button type="submit" fullWidth loading={busy} disabled={!password}>
            Unlock
          </Button>
        </Stack>
      </form>
    </div>
  );
}
