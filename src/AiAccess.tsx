// Settings for AI access: the local MCP server an AI assistant connects to.
import { Alert, Badge, Button, Code, CopyButton, Fieldset, Group, NumberInput, Select, Stack, Switch, Text } from "@mantine/core";
import { useEffect, useState } from "react";
import { api, type McpStatus } from "./api";

type Notify = (message: string, bad?: boolean) => void;

const levels = [
  { value: "read", label: "Read only: list, search and read mail" },
  { value: "organise", label: "Read and organise: also mark, flag, move, bin, new folders" },
  { value: "draft", label: "Also write drafts (nothing is sent)" },
  { value: "send", label: "Also send mail" },
];

function Copyable(props: { label: string; text: string; shown?: string }) {
  return (
    <Stack gap={4}>
      <Group justify="space-between" wrap="nowrap">
        <Text size="sm" fw={600}>
          {props.label}
        </Text>
        <CopyButton value={props.text}>
          {({ copied, copy }) => (
            <Button size="compact-xs" variant={copied ? "filled" : "light"} onClick={copy}>
              {copied ? "Copied" : "Copy"}
            </Button>
          )}
        </CopyButton>
      </Group>
      <Code block style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}>
        {props.shown ?? props.text}
      </Code>
    </Stack>
  );
}

export function AiAccess(props: { notify: Notify }) {
  const { notify } = props;
  const [status, setStatus] = useState<McpStatus | null>(null);
  const [port, setPort] = useState(47391);
  const [reveal, setReveal] = useState(false);

  const take = (s: McpStatus) => {
    setStatus(s);
    setPort(s.port);
  };
  useEffect(() => {
    api.getMcp().then(take).catch(() => {});
  }, []);
  // Keep the activity list fresh while the page is open.
  useEffect(() => {
    if (!status?.enabled) return;
    const timer = window.setInterval(() => api.getMcp().then(setStatus).catch(() => {}), 5000);
    return () => window.clearInterval(timer);
  }, [status?.enabled]);

  if (!status) return null;

  const change = async (next: Partial<Pick<McpStatus, "enabled" | "level" | "port">>, done?: string) => {
    try {
      const now = await api.setMcp(next.enabled ?? status.enabled, next.level ?? status.level, next.port ?? status.port);
      take(now);
      if (now.error) notify(now.error, true);
      else if (done) notify(done);
    } catch (e) {
      notify(String(e), true);
    }
  };

  const url = `http://127.0.0.1:${status.port}/mcp`;
  const hidden = "•".repeat(12);
  const command = (token: string) => `claude mcp add --transport http postie ${url} --header "Authorization: Bearer ${token}"`;
  const config = JSON.stringify({ mcpServers: { postie: { command: status.program, args: ["--mcp-stdio"] } } }, null, 2);

  return (
    <Fieldset legend="AI access (MCP)">
      <Stack gap="sm">
        <Switch
          label="Let an AI assistant work with my mail"
          description="Runs a small server on this computer only, which an assistant such as Claude connects to with a secret token. It works while Postie is running."
          checked={status.enabled}
          onChange={(e) => {
            const on = e.currentTarget.checked;
            change({ enabled: on }, on ? "AI access is on." : "AI access is off.");
          }}
        />
        {status.enabled && (
          <>
            <Group gap="xs">
              <Badge color={status.running ? "green" : "red"} variant="light">
                {status.running ? "Running" : "Not running"}
              </Badge>
              {status.error && (
                <Text size="sm" c="red">
                  {status.error}
                </Text>
              )}
            </Group>
            <Select
              label="What the assistant may do"
              description="Mail is never deleted for good from here: deleting moves it to the bin."
              data={levels}
              value={status.level}
              allowDeselect={false}
              onChange={(v) => v && change({ level: v }, "Access level changed. Reconnect the assistant to see the new tools.")}
            />
            {status.level === "send" && (
              <Alert color="yellow" title="Sending is allowed">
                The assistant can send mail in your name. Each message waits 15 seconds in the send queue first and you get a notification; cancel it from New message, under the messages waiting to be sent. An email can contain text
                written to trick an assistant, so "write drafts" is the safer choice.
              </Alert>
            )}
            <Group align="flex-end" gap="xs">
              <NumberInput label="Port" w={140} min={1024} max={65535} value={port} onChange={(v) => setPort(Number(v) || 0)} allowDecimal={false} />
              <Button variant="light" disabled={port === status.port || port < 1024 || port > 65535} onClick={() => change({ port }, "Port changed. Set the assistant up again with the new address.")}>
                Use this port
              </Button>
            </Group>
            <Copyable label="Address" text={url} />
            <Group justify="space-between" wrap="nowrap">
              <Text size="sm" fw={600}>
                Access token
              </Text>
              <Group gap={6}>
                <Button size="compact-xs" variant="subtle" onClick={() => setReveal((r) => !r)}>
                  {reveal ? "Hide" : "Show"}
                </Button>
                <CopyButton value={status.token}>
                  {({ copied, copy }) => (
                    <Button size="compact-xs" variant={copied ? "filled" : "light"} onClick={copy}>
                      {copied ? "Copied" : "Copy"}
                    </Button>
                  )}
                </CopyButton>
                <Button
                  size="compact-xs"
                  variant="light"
                  color="red"
                  onClick={async () => {
                    try {
                      take(await api.resetMcpToken());
                      notify("New token made. Assistants using the old one have lost access.");
                    } catch (e) {
                      notify(String(e), true);
                    }
                  }}
                >
                  Make a new token
                </Button>
              </Group>
            </Group>
            <Code block style={{ overflowWrap: "anywhere", whiteSpace: "pre-wrap" }}>
              {reveal ? status.token : hidden}
            </Code>
            <Text size="xs" c="dimmed">
              The token is kept in your desktop keyring. Anyone who has it, and can run programs on this computer, can use your mail at the level above.
            </Text>
            <Copyable label="Claude Code: run this in a terminal" text={command(status.token)} shown={command(reveal ? status.token : hidden)} />
            <Copyable label="Claude Desktop, Cursor and others: add this to the assistant's MCP settings" text={config} />
            <Text size="xs" c="dimmed">
              The second way starts a small go-between that reads the token from the keyring itself, so no secret is written into the settings file.
            </Text>
            <Stack gap={4}>
              <Text size="sm" fw={600}>
                What the assistant did recently
              </Text>
              {status.activity.length === 0 ? (
                <Text size="sm" c="dimmed">
                  Nothing yet.
                </Text>
              ) : (
                <Code block style={{ maxHeight: 180, overflowY: "auto" }}>
                  {status.activity.join("\n")}
                </Code>
              )}
            </Stack>
          </>
        )}
      </Stack>
    </Fieldset>
  );
}
