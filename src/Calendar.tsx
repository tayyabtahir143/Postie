import { ActionIcon, Badge, Button, Group, Modal, SegmentedControl, Select, Stack, Text, Textarea, TextInput, Title, Tooltip } from "@mantine/core";
import { Check, ChevronLeft, ChevronRight, CircleHelp, MapPin, Pencil, Plus, Users, Video, X } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useCallback, useEffect, useMemo, useState } from "react";
import { api, hasCalendar, type Account, type CalendarEvent } from "./api";
import { ConfirmButton, parseAddresses } from "./util";

type View = "day" | "week" | "month";

const day0 = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate());
const addDays = (d: Date, n: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);

function startOfWeek(d: Date): Date {
  // Weeks start on Monday.
  return addDays(day0(d), -((d.getDay() + 6) % 7));
}

/** Value for a datetime-local input, in local time. */
function localInput(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

const utc = (d: Date) => d.toISOString().slice(0, 19) + "Z";
const time = (iso: string) => new Date(iso).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

const answers: Record<string, { label: string; color: string }> = {
  accepted: { label: "Accepted", color: "green" },
  declined: { label: "Declined", color: "red" },
  tentative: { label: "Maybe", color: "yellow" },
  waiting: { label: "Needs your answer", color: "blue" },
};

/** The first day shown, and how many days, for a view around a date. */
function span(view: View, anchor: Date): { from: Date; days: number } {
  if (view === "day") return { from: day0(anchor), days: 1 };
  if (view === "week") return { from: startOfWeek(anchor), days: 7 };
  // Whole weeks covering the month.
  const first = startOfWeek(new Date(anchor.getFullYear(), anchor.getMonth(), 1));
  const last = new Date(anchor.getFullYear(), anchor.getMonth() + 1, 0);
  const days = Math.ceil((day0(last).getTime() - first.getTime()) / 86_400_000 + 1);
  return { from: first, days: Math.ceil(days / 7) * 7 };
}

export function Calendar(props: { accounts: Account[]; notify: (message: string, bad?: boolean) => void }) {
  const { notify } = props;
  const usable = props.accounts.filter((a) => a.connected && hasCalendar(a));
  const [accountId, setAccountId] = useState(usable[0]?.id ?? "");
  const [view, setView] = useState<View>("week");
  const [anchor, setAnchor] = useState(() => new Date());
  const [events, setEvents] = useState<CalendarEvent[] | null>(null);
  const [editing, setEditing] = useState<{ event: CalendarEvent | null; day: Date } | null>(null);
  const [showing, setShowing] = useState<CalendarEvent | null>(null);

  const { from, days: dayCount } = useMemo(() => span(view, anchor), [view, anchor]);
  const fromKey = from.getTime();

  const load = useCallback(() => {
    if (!accountId) return;
    setEvents(null);
    api
      .listEvents(accountId, utc(new Date(fromKey)), utc(addDays(new Date(fromKey), dayCount)))
      .then(setEvents)
      .catch((e) => {
        setEvents([]);
        notify(String(e), true);
      });
  }, [accountId, fromKey, dayCount, notify]);
  useEffect(load, [load]);

  const days = useMemo(() => Array.from({ length: dayCount }, (_, i) => addDays(new Date(fromKey), i)), [fromKey, dayCount]);
  const today = new Date().toDateString();
  const on = (d: Date) => (events ?? []).filter((e) => new Date(e.start).toDateString() === d.toDateString());
  const waiting = (events ?? []).filter((e) => e.myResponse === "waiting");

  const step = (by: number) => {
    if (view === "month") setAnchor(new Date(anchor.getFullYear(), anchor.getMonth() + by, 1));
    else setAnchor(addDays(anchor, by * (view === "week" ? 7 : 1)));
  };
  const title =
    view === "day"
      ? anchor.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long", year: "numeric" })
      : view === "month"
        ? anchor.toLocaleDateString(undefined, { month: "long", year: "numeric" })
        : `${days[0].toLocaleDateString(undefined, { day: "numeric", month: "short" })} – ${days[6].toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" })}`;

  const answer = async (e: CalendarEvent, response: "accepted" | "declined" | "tentative") => {
    try {
      await api.respondEvent(accountId, e.id, response);
      setEvents((list) => list?.map((x) => (x.id === e.id ? { ...x, myResponse: response } : x)) ?? list);
      setShowing((s) => (s && s.id === e.id ? { ...s, myResponse: response } : s));
      notify(`Answered: ${answers[response].label}.`);
    } catch (err) {
      notify(String(err), true);
    }
  };

  const remove = async (e: CalendarEvent) => {
    try {
      await api.deleteEvent(accountId, e.id);
      setShowing(null);
      notify("Event deleted.");
      load();
    } catch (err) {
      notify(String(err), true);
    }
  };

  if (usable.length === 0) {
    return (
      <div className="page">
        <Title order={2}>Calendar</Title>
        <div className="empty">
          <Text fw={600}>No calendar to show</Text>
          <Text c="dimmed" size="sm">
            The calendar works with accounts added through "Sign in with Microsoft" or "Sign in with Google". Accounts added with IMAP settings carry mail only.
          </Text>
        </div>
      </div>
    );
  }

  const card = (e: CalendarEvent, compact = false) => (
    <button key={e.id} className={`event ${e.myResponse}`} onClick={() => setShowing(e)}>
      {compact ? (
        <Text size="xs" lineClamp={1}>
          {!e.allDay && <span className="event-time">{time(e.start)} </span>}
          {e.subject || "(no title)"}
        </Text>
      ) : (
        <>
          <Text size="xs" c="dimmed">
            {e.allDay ? "All day" : `${time(e.start)} – ${time(e.end)}`}
          </Text>
          <Text size="sm" fw={600} lineClamp={2}>
            {e.subject || "(no title)"}
          </Text>
          {e.location && (
            <Text size="xs" c="dimmed" lineClamp={1}>
              <MapPin size={11} /> {e.location}
            </Text>
          )}
          {e.myResponse === "waiting" && (
            <Badge size="xs" variant="light" color="blue">
              Needs your answer
            </Badge>
          )}
        </>
      )}
    </button>
  );

  return (
    <div className="page wide">
      <Group justify="space-between">
        <Group>
          <Title order={2}>Calendar</Title>
          <Group gap={4}>
            <Tooltip label={`Previous ${view}`}>
              <ActionIcon variant="default" aria-label={`Previous ${view}`} onClick={() => step(-1)}>
                <ChevronLeft size={16} />
              </ActionIcon>
            </Tooltip>
            <Button variant="default" size="xs" onClick={() => setAnchor(new Date())}>
              Today
            </Button>
            <Tooltip label={`Next ${view}`}>
              <ActionIcon variant="default" aria-label={`Next ${view}`} onClick={() => step(1)}>
                <ChevronRight size={16} />
              </ActionIcon>
            </Tooltip>
          </Group>
          <Text fw={600}>{title}</Text>
        </Group>
        <Group>
          <SegmentedControl
            size="xs"
            value={view}
            onChange={(v) => setView(v as View)}
            data={[
              { value: "day", label: "Day" },
              { value: "week", label: "Week" },
              { value: "month", label: "Month" },
            ]}
          />
          <Select aria-label="Account" value={accountId} onChange={(v) => v && setAccountId(v)} data={usable.map((a) => ({ value: a.id, label: a.email }))} allowDeselect={false} w={240} />
          <Button leftSection={<Plus size={16} />} onClick={() => setEditing({ event: null, day: view === "day" ? anchor : (days.find((d) => d.toDateString() === today) ?? days[0]) })}>
            New event
          </Button>
        </Group>
      </Group>

      {waiting.length > 0 && (
        <div className="invites">
          <Text size="sm" fw={600}>
            Invitations waiting for your answer
          </Text>
          {waiting.map((e) => (
            <Group key={e.id} justify="space-between" wrap="nowrap" gap="sm">
              <Text size="sm" lineClamp={1}>
                {e.subject || "(no title)"} · {new Date(e.start).toLocaleString(undefined, { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })}
                {e.organizer && ` · from ${e.organizer}`}
              </Text>
              <Group gap={4} wrap="nowrap">
                <Button size="compact-xs" color="green" variant="light" leftSection={<Check size={12} />} onClick={() => answer(e, "accepted")}>
                  Accept
                </Button>
                <Button size="compact-xs" color="yellow" variant="light" leftSection={<CircleHelp size={12} />} onClick={() => answer(e, "tentative")}>
                  Maybe
                </Button>
                <Button size="compact-xs" color="red" variant="light" leftSection={<X size={12} />} onClick={() => answer(e, "declined")}>
                  Decline
                </Button>
              </Group>
            </Group>
          ))}
        </div>
      )}

      {view === "month" ? (
        <div className="month">
          {["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map((n) => (
            <div key={n} className="month-head">
              {n}
            </div>
          ))}
          {days.map((d) => {
            const mine = on(d);
            return (
              <section
                key={d.toISOString()}
                className={`month-day ${d.toDateString() === today ? "today" : ""} ${d.getMonth() === anchor.getMonth() ? "" : "other"}`}
                onDoubleClick={() => setEditing({ event: null, day: d })}
              >
                <button
                  className="month-date"
                  title="Show this day"
                  onClick={() => {
                    setAnchor(d);
                    setView("day");
                  }}
                >
                  {d.getDate()}
                </button>
                {mine.slice(0, 3).map((e) => card(e, true))}
                {mine.length > 3 && (
                  <Text size="xs" c="dimmed">
                    +{mine.length - 3} more
                  </Text>
                )}
              </section>
            );
          })}
        </div>
      ) : (
        <div className={view === "day" ? "week one" : "week"}>
          {days.map((d) => (
            <section key={d.toISOString()} className={`day ${d.toDateString() === today ? "today" : ""}`} onDoubleClick={() => setEditing({ event: null, day: d })}>
              <header>
                <span>{d.toLocaleDateString(undefined, { weekday: view === "day" ? "long" : "short" })}</span>
                <strong>{d.getDate()}</strong>
              </header>
              {events === null && (
                <Text size="xs" c="dimmed">
                  Loading…
                </Text>
              )}
              {events !== null && on(d).length === 0 && view === "day" && (
                <Text size="sm" c="dimmed">
                  Nothing planned. Double-click to add an event.
                </Text>
              )}
              {on(d).map((e) => card(e))}
            </section>
          ))}
        </div>
      )}

      {showing && (
        <Modal opened onClose={() => setShowing(null)} title={showing.subject || "(no title)"} centered>
          <Stack gap="sm">
            <Text size="sm">
              {showing.allDay
                ? `All day · ${new Date(showing.start).toLocaleDateString(undefined, { dateStyle: "full" })}`
                : `${new Date(showing.start).toLocaleString(undefined, { dateStyle: "full", timeStyle: "short" })} – ${time(showing.end)}`}
            </Text>
            {showing.joinUrl && (
              <Group gap="xs" wrap="nowrap">
                <Button size="xs" leftSection={<Video size={14} />} onClick={() => openUrl(showing.joinUrl).catch(() => {})}>
                  Join meeting
                </Button>
                <Text size="xs" c="dimmed" lineClamp={1} title={showing.joinUrl}>
                  {showing.joinUrl.replace(/^https:\/\//, "")}
                </Text>
              </Group>
            )}
            {showing.location && (
              <Text size="sm">
                <MapPin size={13} /> {showing.location}
              </Text>
            )}
            {showing.organizer && (
              <Text size="sm" c="dimmed">
                Organised by {showing.organizer}
              </Text>
            )}
            {showing.attendees.length > 0 && (
              <Text size="sm" c="dimmed">
                <Users size={13} /> {showing.attendees.join(", ")}
              </Text>
            )}
            {showing.notes && (
              <Text size="sm" style={{ whiteSpace: "pre-wrap" }}>
                {showing.notes}
              </Text>
            )}
            {showing.myResponse && (
              <Group gap="xs">
                <Badge variant="light" color={answers[showing.myResponse]?.color}>
                  {answers[showing.myResponse]?.label}
                </Badge>
                <Button size="compact-xs" variant="light" color="green" onClick={() => answer(showing, "accepted")}>
                  Accept
                </Button>
                <Button size="compact-xs" variant="light" color="yellow" onClick={() => answer(showing, "tentative")}>
                  Maybe
                </Button>
                <Button size="compact-xs" variant="light" color="red" onClick={() => answer(showing, "declined")}>
                  Decline
                </Button>
              </Group>
            )}
            <Group justify="flex-end">
              <ConfirmButton size="xs" onConfirm={() => remove(showing)}>
                Delete
              </ConfirmButton>
              {!showing.myResponse && !showing.allDay && (
                <Button
                  size="xs"
                  variant="default"
                  leftSection={<Pencil size={14} />}
                  onClick={() => {
                    setEditing({ event: showing, day: new Date(showing.start) });
                    setShowing(null);
                  }}
                >
                  Edit
                </Button>
              )}
            </Group>
          </Stack>
        </Modal>
      )}

      {editing && (
        <EventForm
          account={accountId}
          event={editing.event}
          day={editing.day}
          onClose={() => setEditing(null)}
          onSaved={(changed) => {
            setEditing(null);
            notify(changed ? "Event updated." : "Event added.");
            load();
          }}
        />
      )}
    </div>
  );
}

function EventForm(props: { account: string; event: CalendarEvent | null; day: Date; onClose: () => void; onSaved: (changed: boolean) => void }) {
  const old = props.event;
  const base = old ? new Date(old.start) : new Date(props.day.getFullYear(), props.day.getMonth(), props.day.getDate(), new Date().getHours() + 1);
  const [subject, setSubject] = useState(old?.subject ?? "");
  const [start, setStart] = useState(localInput(base));
  const [end, setEnd] = useState(localInput(old ? new Date(old.end) : new Date(base.getTime() + 30 * 60 * 1000)));
  const [location, setLocation] = useState(old?.location ?? "");
  const [attendees, setAttendees] = useState(old?.attendees.join(", ") ?? "");
  const [notes, setNotes] = useState(old?.notes ?? "");
  const [problem, setProblem] = useState("");
  const [busy, setBusy] = useState(false);

  async function save() {
    const people = parseAddresses(attendees);
    if (people.bad.length) return setProblem(`Not a valid address: ${people.bad.join(", ")}`);
    const s = new Date(start);
    const e = new Date(end);
    if (Number.isNaN(s.getTime()) || Number.isNaN(e.getTime())) return setProblem("Choose a start and end time.");
    setProblem("");
    setBusy(true);
    try {
      const event = { subject, start: utc(s), end: utc(e), location, attendees: people.ok, notes };
      if (old) await api.updateEvent(props.account, old.id, event);
      else await api.createEvent(props.account, event);
      props.onSaved(old !== null);
    } catch (err) {
      setProblem(String(err));
      setBusy(false);
    }
  }

  return (
    <Modal opened onClose={props.onClose} title={old ? "Edit event" : "New event"} centered>
      <Stack>
        <TextInput label="Title" value={subject} onChange={(e) => setSubject(e.currentTarget.value)} data-autofocus />
        <Group grow>
          <TextInput label="Starts" type="datetime-local" value={start} onChange={(e) => setStart(e.currentTarget.value)} />
          <TextInput label="Ends" type="datetime-local" value={end} onChange={(e) => setEnd(e.currentTarget.value)} />
        </Group>
        <TextInput label="Location" value={location} onChange={(e) => setLocation(e.currentTarget.value)} />
        <TextInput label="Invite people" description="Email addresses, separated by commas. They are sent an invitation." value={attendees} onChange={(e) => setAttendees(e.currentTarget.value)} />
        <Textarea label="Notes" autosize minRows={2} value={notes} onChange={(e) => setNotes(e.currentTarget.value)} />
        {problem && (
          <Text size="sm" c="red">
            {problem}
          </Text>
        )}
        <Group justify="flex-end">
          <Button variant="default" onClick={props.onClose}>
            Cancel
          </Button>
          <Button onClick={save} loading={busy}>
            {old ? "Save changes" : "Add event"}
          </Button>
        </Group>
      </Stack>
    </Modal>
  );
}
