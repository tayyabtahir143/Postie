// Sorting tools: categories, quick steps and the detailed search form.
import { ActionIcon, Button, Checkbox, ColorSwatch, Group, Modal, Popover, Select, Stack, Text, TextInput } from "@mantine/core";
import { Plus, SlidersHorizontal, Trash2 } from "lucide-react";
import { useState } from "react";
import type { Account } from "./api";
import { newId, setUi, useUi, type QuickStep } from "./local";

export const CATEGORY_COLORS = ["red", "orange", "yellow", "green", "teal", "blue", "violet", "pink", "gray"];

export const swatch = (color: string) => `var(--mantine-color-${color}-6)`;

/** When a snoozed message should come back. */
export function snoozeChoices(): { label: string; until: Date }[] {
  const now = new Date();
  const at = (days: number, hour: number) => {
    const d = new Date(now);
    d.setDate(d.getDate() + days);
    d.setHours(hour, 0, 0, 0);
    return d;
  };
  const toMonday = (8 - now.getDay()) % 7 || 7;
  const choices = [
    { label: "In one hour", until: new Date(now.getTime() + 3_600_000) },
    { label: "In three hours", until: new Date(now.getTime() + 3 * 3_600_000) },
    { label: "Tomorrow at 8:00", until: at(1, 8) },
    { label: "Next Monday at 8:00", until: at(toMonday, 8) },
  ];
  if (now.getHours() < 17) choices.splice(2, 0, { label: "This evening at 18:00", until: at(0, 18) });
  return choices;
}

/**
 * Turn the search form into the wording each mail service understands.
 * Plain IMAP and the sample mailbox only search for words.
 */
export function buildQuery(account: Account | null, f: { words: string; from: string; subject: string; files: boolean; after: string; before: string }): string {
  const words = f.words.trim();
  const quote = (v: string) => (/\s/.test(v) ? `"${v}"` : v);
  if (account?.auth === "google") {
    return [words, f.from && `from:${quote(f.from.trim())}`, f.subject && `subject:${quote(f.subject.trim())}`, f.files && "has:attachment", f.after && `after:${f.after.replace(/-/g, "/")}`, f.before && `before:${f.before.replace(/-/g, "/")}`]
      .filter(Boolean)
      .join(" ");
  }
  if (account?.kind === "microsoft") {
    return [words, f.from && `from:${f.from.trim()}`, f.subject && `subject:${f.subject.trim()}`, f.files && "hasattachment:true", f.after && `received>=${f.after}`, f.before && `received<=${f.before}`].filter(Boolean).join(" ");
  }
  return [words, f.from.trim(), f.subject.trim()].filter(Boolean).join(" ");
}

export function DetailedSearch(props: { account: Account | null; onSearch: (query: string) => void }) {
  const [opened, setOpened] = useState(false);
  const [f, setF] = useState({ words: "", from: "", subject: "", files: false, after: "", before: "" });
  const rich = props.account?.auth === "google" || props.account?.kind === "microsoft";
  const query = buildQuery(props.account, f);
  return (
    <Popover opened={opened} onChange={setOpened} position="bottom-start" withinPortal trapFocus shadow="md" width={300}>
      <Popover.Target>
        <Button variant="subtle" color="gray" size="compact-xs" leftSection={<SlidersHorizontal size={13} />} onClick={() => setOpened((o) => !o)}>
          Detailed search
        </Button>
      </Popover.Target>
      <Popover.Dropdown>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (!query) return;
            props.onSearch(query);
            setOpened(false);
          }}
        >
          <Stack gap="xs">
            <TextInput size="xs" label="Words" value={f.words} onChange={(e) => setF({ ...f, words: e.currentTarget.value })} />
            <TextInput size="xs" label="From" placeholder="name or address" value={f.from} onChange={(e) => setF({ ...f, from: e.currentTarget.value })} />
            <TextInput size="xs" label="Subject" value={f.subject} onChange={(e) => setF({ ...f, subject: e.currentTarget.value })} />
            {rich ? (
              <>
                <Checkbox size="xs" label="Has attachments" checked={f.files} onChange={(e) => setF({ ...f, files: e.currentTarget.checked })} />
                <Group grow gap="xs">
                  <TextInput size="xs" type="date" label="After" value={f.after} onChange={(e) => setF({ ...f, after: e.currentTarget.value })} />
                  <TextInput size="xs" type="date" label="Before" value={f.before} onChange={(e) => setF({ ...f, before: e.currentTarget.value })} />
                </Group>
              </>
            ) : (
              <Text size="xs" c="dimmed">
                This type of account can only search for words. Dates and attachments can't be searched.
              </Text>
            )}
            <Button size="xs" type="submit" disabled={!query}>
              Search this folder
            </Button>
          </Stack>
        </form>
      </Popover.Dropdown>
    </Popover>
  );
}

const blankStep: QuickStep = { id: "", name: "", markRead: true, flag: false, category: "", then: "archive", moveTo: "" };

/** Make and remove quick steps and categories. */
export function ManageTriage(props: { onClose: () => void; folderNames: string[] }) {
  const kept = useUi();
  const [step, setStep] = useState<QuickStep>(blankStep);
  const [catName, setCatName] = useState("");
  const [catColor, setCatColor] = useState("teal");

  const addStep = () => {
    if (!step.name.trim() || (step.then === "move" && !step.moveTo)) return;
    setUi((s) => ({ quickSteps: [...s.quickSteps, { ...step, id: newId(), name: step.name.trim() }] }));
    setStep(blankStep);
  };
  const addCategory = () => {
    if (!catName.trim()) return;
    setUi((s) => ({ categories: [...s.categories, { id: newId(), name: catName.trim(), color: catColor }] }));
    setCatName("");
  };
  const describe = (q: QuickStep) =>
    [q.markRead && "mark read", q.flag && "flag", q.category && `tag ${kept.categories.find((c) => c.id === q.category)?.name ?? "category"}`, q.then === "move" ? `move to ${q.moveTo}` : q.then].filter(Boolean).join(", ") || "does nothing";

  return (
    <Modal opened onClose={props.onClose} title="Quick steps and categories" size="lg" centered>
      <Stack gap="lg">
        <Stack gap="xs">
          <Text fw={600}>Quick steps</Text>
          <Text size="sm" c="dimmed">
            A quick step does several things to the selected messages in one click.
          </Text>
          {kept.quickSteps.map((q) => (
            <Group key={q.id} justify="space-between" wrap="nowrap">
              <div>
                <Text size="sm">{q.name}</Text>
                <Text size="xs" c="dimmed">
                  {describe(q)}
                </Text>
              </div>
              <ActionIcon variant="subtle" color="gray" aria-label={`Remove ${q.name}`} onClick={() => setUi((s) => ({ quickSteps: s.quickSteps.filter((x) => x.id !== q.id) }))}>
                <Trash2 size={15} />
              </ActionIcon>
            </Group>
          ))}
          <Group gap="xs" align="flex-end">
            <TextInput size="xs" label="Name" placeholder="Done" value={step.name} onChange={(e) => setStep({ ...step, name: e.currentTarget.value })} w={130} />
            <Select
              size="xs"
              label="Then"
              w={140}
              allowDeselect={false}
              value={step.then}
              onChange={(v) => setStep({ ...step, then: (v ?? "") as QuickStep["then"] })}
              data={[
                { value: "", label: "Leave in place" },
                { value: "archive", label: "Archive" },
                { value: "delete", label: "Delete" },
                { value: "move", label: "Move to…" },
              ]}
            />
            {step.then === "move" && <Select size="xs" label="Folder" w={150} searchable value={step.moveTo} onChange={(v) => setStep({ ...step, moveTo: v ?? "" })} data={[...new Set(props.folderNames)]} />}
            <Select size="xs" label="Category" w={130} clearable value={step.category || null} onChange={(v) => setStep({ ...step, category: v ?? "" })} data={kept.categories.map((c) => ({ value: c.id, label: c.name }))} />
          </Group>
          <Group gap="md">
            <Checkbox size="xs" label="Mark as read" checked={step.markRead} onChange={(e) => setStep({ ...step, markRead: e.currentTarget.checked })} />
            <Checkbox size="xs" label="Flag" checked={step.flag} onChange={(e) => setStep({ ...step, flag: e.currentTarget.checked })} />
            <Button size="xs" leftSection={<Plus size={14} />} onClick={addStep} disabled={!step.name.trim() || (step.then === "move" && !step.moveTo)}>
              Add quick step
            </Button>
          </Group>
        </Stack>

        <Stack gap="xs">
          <Text fw={600}>Categories</Text>
          <Text size="sm" c="dimmed">
            Categories are coloured tags kept on this computer. They don't appear in other mail apps.
          </Text>
          <Group gap="xs">
            {kept.categories.map((c) => (
              <Group key={c.id} gap={4} wrap="nowrap" className="category-chip">
                <ColorSwatch color={swatch(c.color)} size={12} />
                <Text size="sm">{c.name}</Text>
                <ActionIcon variant="subtle" color="gray" size="xs" aria-label={`Remove ${c.name}`} onClick={() => setUi((s) => ({ categories: s.categories.filter((x) => x.id !== c.id) }))}>
                  <Trash2 size={12} />
                </ActionIcon>
              </Group>
            ))}
          </Group>
          <Group gap="xs" align="flex-end">
            <TextInput size="xs" label="New category" value={catName} onChange={(e) => setCatName(e.currentTarget.value)} w={160} />
            <Group gap={4}>
              {CATEGORY_COLORS.map((c) => (
                <ColorSwatch key={c} component="button" color={swatch(c)} size={18} aria-label={c} onClick={() => setCatColor(c)} style={{ cursor: "pointer", outline: catColor === c ? "2px solid var(--text)" : "none", outlineOffset: 1 }} />
              ))}
            </Group>
            <Button size="xs" leftSection={<Plus size={14} />} onClick={addCategory} disabled={!catName.trim()}>
              Add
            </Button>
          </Group>
        </Stack>
      </Stack>
    </Modal>
  );
}
