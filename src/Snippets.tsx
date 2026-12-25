import { Button, Fieldset, Group, NavLink, Select, Stack, Tabs, Text, Textarea, TextInput, Title } from "@mantine/core";
import { Plus, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import type { Prefs, Snippet } from "./api";
import { ConfirmButton, newId } from "./util";

function Editor(props: { items: Snippet[]; noun: string; placeholder: string; emptyHint: string; onChange: (items: Snippet[], removed?: string, added?: string) => Promise<void> }) {
  const { items, noun } = props;
  const [selected, setSelected] = useState<string | null>(items[0]?.id ?? null);
  const current = items.find((s) => s.id === selected) ?? null;
  const [name, setName] = useState("");
  const [text, setText] = useState("");

  useEffect(() => {
    setName(current?.name ?? "");
    setText(current?.text ?? "");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected]);

  const dirty = current !== null && (name !== current.name || text !== current.text);
  const Noun = noun[0].toUpperCase() + noun.slice(1);

  async function add() {
    const item: Snippet = { id: newId(), name: `${Noun} ${items.length + 1}`, text: "" };
    await props.onChange([...items, item], undefined, item.id);
    setSelected(item.id);
  }

  async function remove(id: string) {
    const rest = items.filter((s) => s.id !== id);
    await props.onChange(rest, id);
    setSelected(rest[0]?.id ?? null);
  }

  return (
    <Stack>
      <Group justify="flex-end">
        <Button leftSection={<Plus size={16} />} onClick={add}>
          New {noun}
        </Button>
      </Group>
      {items.length === 0 ? (
        <div className="empty">
          <Text fw={600}>No {noun}s yet</Text>
          <Text c="dimmed" size="sm">
            {props.emptyHint}
          </Text>
        </div>
      ) : (
        <div className="split">
          <div>
            {items.map((s) => (
              <NavLink key={s.id} label={s.name} active={s.id === selected} onClick={() => setSelected(s.id)} />
            ))}
          </div>
          {current && (
            <Stack>
              <TextInput label="Name" value={name} onChange={(e) => setName(e.currentTarget.value)} />
              <Textarea label={`${Noun} text`} autosize minRows={6} maxRows={14} value={text} onChange={(e) => setText(e.currentTarget.value)} placeholder={props.placeholder} />
              <Group justify="flex-end">
                <ConfirmButton onConfirm={() => remove(current.id)} leftSection={<Trash2 size={14} />}>
                  Delete
                </ConfirmButton>
                <Button onClick={() => props.onChange(items.map((s) => (s.id === current.id ? { ...s, name: name.trim() || "Untitled", text } : s)))} disabled={!dirty}>
                  {dirty ? "Save" : "Saved"}
                </Button>
              </Group>
            </Stack>
          )}
        </div>
      )}
    </Stack>
  );
}

export function Snippets(props: { prefs: Prefs; updatePrefs: (p: Prefs) => Promise<void> }) {
  const { prefs, updatePrefs } = props;
  const options = [{ value: "", label: "None" }, ...prefs.signatures.map((s) => ({ value: s.id, label: s.name }))];

  return (
    <div className="page">
      <div>
        <Title order={2}>Signatures and templates</Title>
        <Text c="dimmed" size="sm">
          Both are stored on this computer and shared by all your accounts.
        </Text>
      </div>
      <Tabs defaultValue="signatures">
        <Tabs.List mb="md">
          <Tabs.Tab value="signatures">Signatures</Tabs.Tab>
          <Tabs.Tab value="templates">Templates</Tabs.Tab>
        </Tabs.List>
        <Tabs.Panel value="signatures">
          <Stack>
            <Editor
              items={prefs.signatures}
              noun="signature"
              placeholder={"Kind regards,\nYour name\nYour role"}
              emptyHint="Create one and it will be added to new messages and replies automatically."
              onChange={(signatures, removed, added) => {
                const first = prefs.signatures.length === 0 && added;
                const keep = (id: string | null) => (id === removed ? null : id);
                return updatePrefs({
                  ...prefs,
                  signatures,
                  // The first signature becomes the default so it works without more setup.
                  defaultSignatureNew: first ? added : keep(prefs.defaultSignatureNew),
                  defaultSignatureReply: first ? added : keep(prefs.defaultSignatureReply),
                });
              }}
            />
            {prefs.signatures.length > 0 && (
              <Fieldset legend="Use by default">
                <Group>
                  <Select label="New messages" data={options} value={prefs.defaultSignatureNew ?? ""} onChange={(v) => updatePrefs({ ...prefs, defaultSignatureNew: v || null })} allowDeselect={false} />
                  <Select label="Replies and forwards" data={options} value={prefs.defaultSignatureReply ?? ""} onChange={(v) => updatePrefs({ ...prefs, defaultSignatureReply: v || null })} allowDeselect={false} />
                </Group>
              </Fieldset>
            )}
          </Stack>
        </Tabs.Panel>
        <Tabs.Panel value="templates">
          <Editor
            items={prefs.templates}
            noun="template"
            placeholder={"Thanks for getting in touch.\nI'll come back to you by the end of the week."}
            emptyHint="Templates are reusable blocks of text. Insert one from the Templates menu when writing a message."
            onChange={(templates) => updatePrefs({ ...prefs, templates })}
          />
        </Tabs.Panel>
      </Tabs>
    </div>
  );
}
