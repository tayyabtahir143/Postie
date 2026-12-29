//! In-memory sample mailbox so the app can be explored without an account.
//! All people and addresses here are invented.

use crate::model::*;
use crate::rules;
use chrono::{Duration, SecondsFormat, Utc};
use std::sync::Mutex;

struct DFolder {
    id: String,
    name: String,
    well_known: Option<&'static str>,
    parent: Option<String>,
}

struct Data {
    folders: Vec<DFolder>,
    messages: Vec<MessageFull>,
    rules: Vec<Rule>,
    events: Vec<CalendarEvent>,
    auto_reply: AutoReply,
    seq: u32,
}

const SAMPLE_FILE: &str = "January schedule (sample)\n\nWeek 1: planning\nWeek 2: build\nWeek 3: review\nWeek 4: release\n";

pub struct Demo {
    data: Mutex<Data>,
}

pub const ME: (&str, &str) = ("Sample User", "you@postie.example");

const INCOMING: [(&str, &str, &str, &str); 4] = [
    ("Pager Robot", "alerts@monitoring.example", "[ALERT] Disk usage above 90% on build-04", "Volume /var is at 93%. This alert repeats every 30 minutes until it clears."),
    ("Garden Club Weekly", "news@gardenclub.example", "This week: winter pruning tips", "Five things to cut back before spring, and three to leave alone."),
    ("Priya Nair", "priya@team.example", "Lunch on Thursday?", "A few of us are trying the new noodle place at 12:30. Want to join?"),
    ("Pager Robot", "alerts@monitoring.example", "[RESOLVED] Disk usage back to normal on build-04", "Volume /var is at 61%."),
];

fn ago(minutes: i64) -> String {
    (Utc::now() - Duration::minutes(minutes)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn make(id: u32, folder: &str, from: (&str, &str), subject: &str, text: &str, minutes: i64, read: bool) -> MessageFull {
    MessageFull {
        summary: MessageSummary {
            id: format!("demo-{id}"),
            folder_id: folder.into(),
            subject: subject.into(),
            from: Address { name: from.0.into(), address: from.1.into() },
            to: vec![Address { name: ME.0.into(), address: ME.1.into() }],
            received: ago(minutes),
            is_read: read,
            flagged: false,
            preview: text.chars().take(140).collect(),
            has_attachments: false,
            thread_id: thread_key(subject),
        },
        cc: vec![],
        body_html: format!("<p>{}</p>", text.replace('\n', "</p><p>")),
        attachments: vec![],
        warnings: vec![],
        unsubscribe: None,
    }
}

impl Demo {
    pub fn new() -> Self {
        let f = |id: &str, name: &str, wk: Option<&'static str>| DFolder {
            id: id.into(),
            name: name.into(),
            well_known: wk,
            parent: None,
        };
        let folders = vec![
            f("inbox", "Inbox", Some("inbox")),
            f("drafts", "Drafts", Some("drafts")),
            f("sent", "Sent Items", Some("sentitems")),
            f("archive", "Archive", Some("archive")),
            f("deleted", "Deleted Items", Some("deleteditems")),
            f("alerts", "Alerts", None),
            f("newsletters", "Newsletters", None),
        ];
        let mut messages = vec![
            make(1, "inbox", ("Priya Nair", "priya@team.example"), "Notes from this morning", "Thanks for joining. I've written up the three actions we agreed on.\nCould you take the second one?", 25, false),
            make(2, "inbox", ("Tomás Ferreira", "tomas@team.example"), "Draft schedule for January", "Attached in the shared drive. Shout if any of the dates clash with your leave.", 140, false),
            make(3, "inbox", ("Pager Robot", "alerts@monitoring.example"), "[ALERT] Certificate expires in 14 days", "The certificate for intranet.example expires on 6 January.", 200, false),
            make(4, "inbox", ("Garden Club Weekly", "news@gardenclub.example"), "This week: frost-proofing your pots", "Wrap, raise, and move. Our short guide to keeping containers alive.", 900, true),
            make(5, "inbox", ("Helen Okafor", "helen@landlord.example"), "Boiler service booked", "The engineer will visit on Tuesday between 9 and 11.", 1500, true),
            make(6, "sent", (ME.0, ME.1), "Re: Boiler service booked", "Tuesday works, thank you.", 1400, true),
            make(7, "alerts", ("Pager Robot", "alerts@monitoring.example"), "[RESOLVED] Queue depth back to normal", "The queue drained at 02:14.", 3000, true),
        ];
        messages[1].summary.has_attachments = true;
        messages[1].summary.flagged = true;
        messages[1].attachments = vec![AttachmentInfo {
            id: "sample-file".into(),
            name: "january-schedule.txt".into(),
            content_type: "text/plain".into(),
            size: SAMPLE_FILE.len() as u64,
        }];
        let event = |id: &str, subject: &str, start: i64, minutes: i64, location: &str| CalendarEvent {
            id: id.into(),
            subject: subject.into(),
            start: ago(-start),
            end: ago(-start - minutes),
            all_day: false,
            location: location.into(),
            organizer: "Priya Nair".into(),
            notes: String::new(),
            attendees: vec![],
            my_response: if id == "e1" { "waiting".into() } else { String::new() },
            join_url: String::new(),
        };
        let events = vec![
            event("e1", "Team catch-up", 90, 30, "Video call"),
            event("e2", "Schedule review with Tomás", 60 * 26, 45, "Room 2"),
            event("e3", "Boiler service", 60 * 50, 120, "Home"),
            event("e4", "Quarterly planning", 60 * 24 * 6, 180, "Main meeting room"),
        ];
        Demo { data: Mutex::new(Data { folders, messages, rules: vec![], events, auto_reply: AutoReply::default(), seq: 100 }) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn well_known(&self, folder_id: &str) -> Option<String> {
        self.lock().folders.iter().find(|f| f.id == folder_id).and_then(|f| f.well_known).map(String::from)
    }

    pub async fn folders(&self) -> Res<Vec<Folder>> {
        let d = self.lock();
        Ok(d.folders
            .iter()
            .map(|f| {
                let mine = d.messages.iter().filter(|m| m.summary.folder_id == f.id);
                Folder {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    parent_id: f.parent.clone(),
                    depth: if f.parent.is_some() { 1 } else { 0 },
                    unread: mine.clone().filter(|m| !m.summary.is_read).count() as u32,
                    total: mine.count() as u32,
                    well_known: f.well_known.map(String::from),
                }
            })
            .collect())
    }

    pub async fn folder_counts(&self) -> Res<Vec<Folder>> {
        self.folders().await
    }

    pub async fn create_folder(&self, name: &str, parent: Option<&str>) -> Res<()> {
        let mut d = self.lock();
        d.seq += 1;
        let folder = DFolder { id: format!("folder-{}", d.seq), name: name.into(), well_known: None, parent: parent.map(String::from) };
        // Keep children directly after their parent so the list reads as a tree.
        let at = match parent {
            Some(p) => d.folders.iter().rposition(|f| f.id == p || f.parent.as_deref() == Some(p)).map(|i| i + 1),
            None => None,
        };
        match at {
            Some(i) => d.folders.insert(i, folder),
            None => d.folders.push(folder),
        }
        Ok(())
    }

    pub async fn delete_folder(&self, id: &str) -> Res<()> {
        let mut d = self.lock();
        if d.folders.iter().any(|f| f.id == id && f.well_known.is_some()) {
            return Err("Built-in folders can't be deleted.".into());
        }
        let gone: Vec<String> = d.folders.iter().filter(|f| f.id == id || f.parent.as_deref() == Some(id)).map(|f| f.id.clone()).collect();
        for m in d.messages.iter_mut().filter(|m| gone.contains(&m.summary.folder_id)) {
            m.summary.folder_id = "deleted".into();
        }
        d.folders.retain(|f| !gone.contains(&f.id));
        Ok(())
    }

    pub async fn messages(&self, folder: &str, top: u32, skip: u32) -> Res<Vec<MessageSummary>> {
        let d = self.lock();
        let mut list: Vec<MessageSummary> = d.messages.iter().filter(|m| m.summary.folder_id == folder).map(|m| m.summary.clone()).collect();
        list.sort_by(|a, b| b.received.cmp(&a.received));
        Ok(list.into_iter().skip(skip as usize).take(top as usize).collect())
    }

    pub async fn messages_where(&self, folder: &str, filter: &str, top: u32, skip: u32) -> Res<Option<Vec<MessageSummary>>> {
        let d = self.lock();
        let mut list: Vec<MessageSummary> = d
            .messages
            .iter()
            .map(|m| &m.summary)
            .filter(|m| m.folder_id == folder)
            .filter(|m| match filter {
                "unread" => !m.is_read,
                "flagged" => m.flagged,
                _ => m.has_attachments,
            })
            .cloned()
            .collect();
        list.sort_by(|a, b| b.received.cmp(&a.received));
        Ok(Some(list.into_iter().skip(skip as usize).take(top as usize).collect()))
    }

    pub async fn message(&self, id: &str) -> Res<MessageFull> {
        self.lock().messages.iter().find(|m| m.summary.id == id).cloned().ok_or_else(|| "Message not found.".to_string())
    }

    pub async fn send(&self, out: &Outgoing) -> Res<()> {
        let mut d = self.lock();
        d.seq += 1;
        let mut m = make(d.seq, "sent", ME, &out.subject, "", 0, true);
        m.summary.to = out.to.iter().map(|a| Address { name: a.clone(), address: a.clone() }).collect();
        m.cc = out.cc.iter().map(|a| Address { name: a.clone(), address: a.clone() }).collect();
        m.body_html = out.body_html.clone();
        m.summary.has_attachments = !out.attachments.is_empty();
        m.attachments = out
            .attachments
            .iter()
            .map(|p| AttachmentInfo {
                id: p.clone(),
                name: std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                content_type: "application/octet-stream".into(),
                size: std::fs::metadata(p).map(|md| md.len()).unwrap_or(0),
            })
            .collect();
        d.messages.push(m);
        Ok(())
    }

    /// The message as a mail file, for saving.
    pub async fn raw(&self, id: &str) -> Res<Vec<u8>> {
        let d = self.lock();
        let m = d.messages.iter().find(|m| m.summary.id == id).ok_or("Message not found.")?;
        let out = Outgoing { to: m.summary.to.iter().map(|a| a.address.clone()).collect(), subject: m.summary.subject.clone(), body_html: m.body_html.clone(), ..Default::default() };
        Ok(draft_mime(&m.summary.from.name, &m.summary.from.address, &out, &format!("{id}@postie.example")))
    }

    pub async fn import(&self, _folder: &str, _raw: &[u8], _read: bool, _flagged: bool) -> Res<()> {
        Err("The sample mailbox can't take imported mail.".into())
    }

    pub async fn save_draft(&self, out: &Outgoing, existing: Option<&str>) -> Res<String> {
        let mut d = self.lock();
        if let Some(old) = existing {
            d.messages.retain(|m| m.summary.id != old);
        }
        d.seq += 1;
        let mut m = make(d.seq, "drafts", ME, &out.subject, "", 0, true);
        m.summary.to = out.to.iter().map(|a| Address { name: String::new(), address: a.clone() }).collect();
        m.cc = out.cc.iter().map(|a| Address { name: String::new(), address: a.clone() }).collect();
        m.body_html = out.body_html.clone();
        let id = m.summary.id.clone();
        d.messages.push(m);
        Ok(id)
    }

    pub async fn delete_draft(&self, id: &str) -> Res<()> {
        self.lock().messages.retain(|m| m.summary.id != id);
        Ok(())
    }

    pub async fn move_message(&self, id: &str, dest: &str) -> Res<String> {
        let mut d = self.lock();
        let dest = if dest == "deleteditems" { "deleted" } else { dest };
        if !d.folders.iter().any(|f| f.id == dest) {
            return Err("Destination folder not found.".into());
        }
        let m = d.messages.iter_mut().find(|m| m.summary.id == id).ok_or("Message not found.")?;
        m.summary.folder_id = dest.into();
        Ok(id.to_string())
    }

    pub async fn set_read(&self, id: &str, read: bool) -> Res<()> {
        let mut d = self.lock();
        let m = d.messages.iter_mut().find(|m| m.summary.id == id).ok_or("Message not found.")?;
        m.summary.is_read = read;
        Ok(())
    }

    pub async fn delete_message(&self, id: &str, permanent: bool) -> Res<()> {
        if permanent {
            self.lock().messages.retain(|m| m.summary.id != id);
            Ok(())
        } else {
            self.move_message(id, "deleted").await.map(|_| ())
        }
    }

    pub async fn rules(&self) -> Res<Vec<Rule>> {
        Ok(self.lock().rules.clone())
    }

    pub async fn save_rule(&self, mut rule: Rule) -> Res<Rule> {
        let mut d = self.lock();
        if rule.id.is_empty() {
            d.seq += 1;
            rule.id = format!("rule-{}", d.seq);
            d.rules.push(rule.clone());
        } else {
            let slot = d.rules.iter_mut().find(|r| r.id == rule.id).ok_or("Rule not found.")?;
            *slot = rule.clone();
        }
        Ok(rule)
    }

    pub async fn delete_rule(&self, id: &str) -> Res<()> {
        self.lock().rules.retain(|r| r.id != id);
        Ok(())
    }

    pub fn inbox_id(&self) -> Res<String> {
        Ok("inbox".into())
    }

    pub async fn search(&self, folder: &str, query: &str) -> Res<Vec<MessageSummary>> {
        let q = query.to_lowercase();
        let d = self.lock();
        let mut list: Vec<MessageSummary> = d
            .messages
            .iter()
            .filter(|m| m.summary.folder_id == folder)
            .filter(|m| {
                let s = &m.summary;
                [&s.subject, &s.from.name, &s.from.address, &s.preview, &m.body_html].iter().any(|t| t.to_lowercase().contains(&q))
            })
            .map(|m| m.summary.clone())
            .collect();
        list.sort_by(|a, b| b.received.cmp(&a.received));
        Ok(list)
    }

    pub async fn set_flag(&self, id: &str, on: bool) -> Res<()> {
        let mut d = self.lock();
        let m = d.messages.iter_mut().find(|m| m.summary.id == id).ok_or("Message not found.")?;
        m.summary.flagged = on;
        Ok(())
    }

    pub async fn attachment(&self, id: &str, attachment: &str) -> Res<(String, Vec<u8>)> {
        let d = self.lock();
        let m = d.messages.iter().find(|m| m.summary.id == id).ok_or("Message not found.")?;
        let a = m.attachments.iter().find(|a| a.id == attachment).ok_or("Attachment not found.")?;
        let bytes = if a.id == "sample-file" { SAMPLE_FILE.as_bytes().to_vec() } else { std::fs::read(&a.id).map_err(err)? };
        Ok((a.name.clone(), bytes))
    }

    pub async fn events(&self, start: &str, end: &str) -> Res<Vec<CalendarEvent>> {
        let mut list: Vec<CalendarEvent> = self.lock().events.iter().filter(|e| e.end.as_str() >= start && e.start.as_str() <= end).cloned().collect();
        list.sort_by(|a, b| a.start.cmp(&b.start));
        Ok(list)
    }

    pub async fn create_event(&self, e: &NewEvent) -> Res<()> {
        let mut d = self.lock();
        d.seq += 1;
        let id = format!("event-{}", d.seq);
        d.events.push(CalendarEvent {
            id,
            subject: e.subject.clone(),
            start: e.start.clone(),
            end: e.end.clone(),
            all_day: false,
            location: e.location.clone(),
            organizer: ME.0.into(),
            notes: e.notes.clone(),
            attendees: e.attendees.clone(),
            my_response: String::new(),
            join_url: meeting_link(&[], &[&e.location, &e.notes]),
        });
        Ok(())
    }

    pub async fn update_event(&self, id: &str, e: &NewEvent) -> Res<()> {
        let mut d = self.lock();
        let event = d.events.iter_mut().find(|x| x.id == id).ok_or("Event not found.")?;
        event.subject = e.subject.clone();
        event.start = e.start.clone();
        event.end = e.end.clone();
        event.location = e.location.clone();
        event.notes = e.notes.clone();
        event.attendees = e.attendees.clone();
        Ok(())
    }

    pub async fn delete_event(&self, id: &str) -> Res<()> {
        self.lock().events.retain(|x| x.id != id);
        Ok(())
    }

    pub async fn respond_event(&self, id: &str, response: &str) -> Res<()> {
        let mut d = self.lock();
        let event = d.events.iter_mut().find(|x| x.id == id).ok_or("Event not found.")?;
        event.my_response = response.to_string();
        Ok(())
    }

    pub async fn auto_reply(&self) -> Res<AutoReply> {
        Ok(self.lock().auto_reply.clone())
    }

    pub async fn set_auto_reply(&self, reply: &AutoReply) -> Res<()> {
        self.lock().auto_reply = reply.clone();
        Ok(())
    }

    pub async fn poll(&self, _rules: &[Rule]) -> Vec<MessageSummary> {
        vec![]
    }

    /// Deliver one sample message, running the rules as a mail server would.
    pub fn incoming(&self) -> MessageSummary {
        let mut d = self.lock();
        d.seq += 1;
        let (name, addr, subject, text) = INCOMING[d.seq as usize % INCOMING.len()];
        let mut m = make(d.seq, "inbox", (name, addr), subject, text, 0, false);
        let outcome = rules::evaluate(&d.rules, &m.summary);
        if let Some(dest) = outcome.move_to.filter(|f| d.folders.iter().any(|x| &x.id == f)) {
            m.summary.folder_id = dest;
        }
        if outcome.mark_read {
            m.summary.is_read = true;
        }
        if outcome.flag {
            m.summary.flagged = true;
        }
        if outcome.delete {
            m.summary.folder_id = "deleted".into();
        }
        let s = m.summary.clone();
        d.messages.push(m);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::async_runtime::block_on;

    #[test]
    fn incoming_mail_follows_rules() {
        let demo = Demo::new();
        block_on(demo.save_rule(Rule {
            name: "Alerts".into(),
            enabled: true,
            sender_contains: vec!["monitoring.example".into()],
            move_to_folder: Some("alerts".into()),
            ..Default::default()
        }))
        .unwrap();
        let mut seen_alert = false;
        for _ in 0..INCOMING.len() {
            let m = demo.incoming();
            if m.from.address == "alerts@monitoring.example" {
                assert_eq!(m.folder_id, "alerts");
                seen_alert = true;
            } else {
                assert_eq!(m.folder_id, "inbox");
            }
        }
        assert!(seen_alert);
    }

    #[test]
    fn deleting_a_folder_keeps_its_mail_in_deleted_items() {
        let demo = Demo::new();
        block_on(demo.delete_folder("alerts")).unwrap();
        assert!(block_on(demo.folders()).unwrap().iter().all(|f| f.id != "alerts"));
        assert_eq!(block_on(demo.message("demo-7")).unwrap().summary.folder_id, "deleted");
        assert!(block_on(demo.delete_folder("inbox")).is_err());
    }

    #[test]
    fn child_folders_sit_under_their_parent() {
        let demo = Demo::new();
        block_on(demo.create_folder("Build", Some("alerts"))).unwrap();
        let folders = block_on(demo.folders()).unwrap();
        let parent = folders.iter().position(|f| f.id == "alerts").unwrap();
        assert_eq!(folders[parent + 1].name, "Build");
        assert_eq!(folders[parent + 1].depth, 1);
    }

    #[test]
    fn search_flag_and_attachment_work() {
        let demo = Demo::new();
        let hits = block_on(demo.search("inbox", "BOILER")).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "demo-5");
        block_on(demo.set_flag("demo-5", true)).unwrap();
        assert!(block_on(demo.message("demo-5")).unwrap().summary.flagged);
        let (name, bytes) = block_on(demo.attachment("demo-2", "sample-file")).unwrap();
        assert_eq!(name, "january-schedule.txt");
        assert!(bytes.starts_with(b"January schedule"));
    }

    #[test]
    fn calendar_returns_events_in_range_in_order() {
        let demo = Demo::new();
        let all = block_on(demo.events(&ago(0), &ago(-60 * 24 * 30))).unwrap();
        assert_eq!(all.len(), 4);
        assert!(all.windows(2).all(|w| w[0].start <= w[1].start));
        let soon = block_on(demo.events(&ago(0), &ago(-60 * 3))).unwrap();
        assert_eq!(soon.len(), 1);
    }
}
