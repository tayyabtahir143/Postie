import { Alert, Button, Group, Loader, Modal, NumberInput, PasswordInput, Stack, Text, TextInput, UnstyledButton } from "@mantine/core";
import { AtSign, ChevronRight, FlaskConical, Mail, Server } from "lucide-react";
import { useState } from "react";
import { api, SETUP_NEEDED } from "./api";

type Step = "choose" | "browser" | "imap";

export function AddAccount(props: { opened: boolean; hasDemo: boolean; onClose: () => void; onAdded: (id: string) => void; onOpenSetup: () => void }) {
  const [step, setStep] = useState<Step>("choose");
  const [waitingFor, setWaitingFor] = useState("");
  const [problem, setProblem] = useState("");
  const [needsSetup, setNeedsSetup] = useState(false);
  const [busy, setBusy] = useState(false);

  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [imapHost, setImapHost] = useState("");
  const [imapPort, setImapPort] = useState(993);
  const [smtpHost, setSmtpHost] = useState("");
  const [smtpPort, setSmtpPort] = useState(465);

  function reset() {
    setStep("choose");
    setProblem("");
    setNeedsSetup(false);
    setBusy(false);
    setPassword("");
  }

  function close() {
    if (step === "browser") api.cancelSignIn().catch(() => {});
    reset();
    props.onClose();
  }

  async function run(work: () => Promise<string>, backTo: Step) {
    setProblem("");
    setNeedsSetup(false);
    setBusy(true);
    try {
      const id = await work();
      reset();
      props.onAdded(id);
    } catch (e) {
      const text = String(e);
      setNeedsSetup(text.startsWith(SETUP_NEEDED));
      setProblem(text.startsWith(SETUP_NEEDED) ? text.slice(SETUP_NEEDED.length) : text);
      setStep(backTo);
      setBusy(false);
    }
  }

  function browserSignIn(provider: "microsoft" | "google", label: string) {
    setWaitingFor(label);
    setStep("browser");
    run(() => api.signIn(provider), "choose");
  }

  const options: { key: string; icon: typeof Mail; title: string; hint: string; go: () => void }[] = [
    { key: "microsoft", icon: AtSign, title: "Sign in with Microsoft", hint: "Microsoft 365, Outlook.com, Hotmail, Live", go: () => browserSignIn("microsoft", "Microsoft") },
    { key: "google", icon: Mail, title: "Sign in with Google", hint: "Gmail and Google Workspace", go: () => browserSignIn("google", "Google") },
    { key: "imap", icon: Server, title: "Other email account", hint: "Any provider, using IMAP and SMTP", go: () => setStep("imap") },
  ];
  if (!props.hasDemo) {
    options.push({ key: "demo", icon: FlaskConical, title: "Sample mailbox", hint: "Made-up mail to explore with", go: () => run(() => api.addDemoAccount(), "choose") });
  }

  return (
    <Modal opened={props.opened} onClose={close} title={step === "imap" ? "Add another email account" : "Add an account"} size={step === "imap" ? "lg" : "md"} centered>
      {step === "choose" && (
        <Stack gap="xs">
          {options.map((o) => (
            <UnstyledButton key={o.key} className="tile" onClick={o.go} disabled={busy}>
              <o.icon size={22} />
              <div style={{ flex: 1 }}>
                <Text fw={600}>{o.title}</Text>
                <Text size="sm" c="dimmed">
                  {o.hint}
                </Text>
              </div>
              <ChevronRight size={16} />
            </UnstyledButton>
          ))}
        </Stack>
      )}

      {step === "browser" && (
        <Stack align="center" py="lg" gap="sm">
          <Loader />
          <Text fw={600}>Finish signing in with {waitingFor} in your browser</Text>
          <Text size="sm" c="dimmed" ta="center">
            A browser tab has opened on {waitingFor}'s own sign-in page. Postie never sees your password. Come back here when you're done.
          </Text>
          <Button variant="default" onClick={close}>
            Cancel
          </Button>
        </Stack>
      )}

      {step === "imap" && (
        <Stack>
          <Group grow>
            <TextInput label="Your name" value={name} onChange={(e) => setName(e.currentTarget.value)} />
            <TextInput label="Email address" value={email} onChange={(e) => setEmail(e.currentTarget.value)} spellCheck={false} />
          </Group>
          <Group grow align="flex-start">
            <TextInput label="Username" description="Leave empty to use the email address." value={username} onChange={(e) => setUsername(e.currentTarget.value)} spellCheck={false} />
            <PasswordInput label="Password" description="Stored in your desktop keyring." value={password} onChange={(e) => setPassword(e.currentTarget.value)} />
          </Group>
          <Group grow align="flex-start">
            <TextInput label="Incoming server (IMAP)" value={imapHost} onChange={(e) => setImapHost(e.currentTarget.value)} placeholder="imap.example.com" spellCheck={false} />
            <NumberInput label="Port" description="Secure IMAP, usually 993." value={imapPort} onChange={(v) => setImapPort(Number(v) || 993)} min={1} max={65535} />
          </Group>
          <Group grow align="flex-start">
            <TextInput label="Outgoing server (SMTP)" value={smtpHost} onChange={(e) => setSmtpHost(e.currentTarget.value)} placeholder="smtp.example.com" spellCheck={false} />
            <NumberInput label="Port" description="465, or 587 for STARTTLS." value={smtpPort} onChange={(v) => setSmtpPort(Number(v) || 465)} min={1} max={65535} />
          </Group>
        </Stack>
      )}

      {problem && (
        <Alert color={needsSetup ? "yellow" : "red"} mt="md" title={needsSetup ? "One-time setup needed" : "That didn't work"}>
          <Stack gap="xs" align="flex-start">
            <Text size="sm">{problem}</Text>
            {needsSetup && (
              <Button
                size="xs"
                variant="light"
                onClick={() => {
                  close();
                  props.onOpenSetup();
                }}
              >
                Open sign-in setup
              </Button>
            )}
          </Stack>
        </Alert>
      )}

      {step === "imap" && (
        <Group justify="space-between" mt="lg">
          <Button variant="subtle" onClick={reset} disabled={busy}>
            Back
          </Button>
          <Button
            loading={busy}
            disabled={!email.trim() || !password || !imapHost.trim() || !smtpHost.trim()}
            onClick={() => run(() => api.addImapAccount({ provider: "imap", name, email, username, password, imapHost, imapPort, smtpHost, smtpPort }), "imap")}
          >
            Connect
          </Button>
        </Group>
      )}
    </Modal>
  );
}
