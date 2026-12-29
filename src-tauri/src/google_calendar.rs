//! Google Calendar for accounts that signed in with Google.

use crate::model::*;
use chrono::{DateTime, SecondsFormat, Utc};
use reqwest::Client;
use serde_json::{json, Value};

const EVENTS: &str = "https://www.googleapis.com/calendar/v3/calendars/primary/events";

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// A timed event carries `dateTime` with an offset; an all-day event carries
/// only a `date`, which is passed on without a zone so it shows on that day.
fn when(v: &Value) -> (String, bool) {
    if let Some(dt) = v["dateTime"].as_str() {
        let utc = DateTime::parse_from_rfc3339(dt)
            .map(|d| d.with_timezone(&Utc).to_rfc3339_opts(SecondsFormat::Secs, true))
            .unwrap_or_else(|_| dt.to_string());
        return (utc, false);
    }
    (format!("{}T00:00:00", v["date"].as_str().unwrap_or("")), true)
}

pub fn parse_events(v: &Value) -> Vec<CalendarEvent> {
    v["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|e| e["status"].as_str() != Some("cancelled"))
                .map(|e| {
                    let (start, all_day) = when(&e["start"]);
                    let (end, _) = when(&e["end"]);
                    let organizer = &e["organizer"];
                    let people = e["attendees"].as_array().cloned().unwrap_or_default();
                    let mine = people.iter().find(|a| a["self"].as_bool() == Some(true));
                    let my_response = match mine.and_then(|a| a["responseStatus"].as_str()) {
                        // You organised it yourself: there is nothing to answer.
                        _ if organizer["self"].as_bool() == Some(true) => "",
                        Some("accepted") => "accepted",
                        Some("declined") => "declined",
                        Some("tentative") => "tentative",
                        Some(_) => "waiting",
                        None => "",
                    };
                    CalendarEvent {
                        id: text(&e["id"]),
                        subject: text(&e["summary"]),
                        start,
                        end,
                        all_day,
                        location: text(&e["location"]),
                        organizer: organizer["displayName"].as_str().or(organizer["email"].as_str()).unwrap_or("").to_string(),
                        notes: text(&e["description"]),
                        attendees: people.iter().filter(|a| a["self"].as_bool() != Some(true)).map(|a| text(&a["email"])).filter(|a| !a.is_empty()).collect(),
                        my_response: my_response.to_string(),
                        join_url: {
                            let video = e["conferenceData"]["entryPoints"].as_array().and_then(|p| p.iter().find(|p| p["entryPointType"].as_str() == Some("video"))).and_then(|p| p["uri"].as_str()).unwrap_or("");
                            meeting_link(&[video, e["hangoutLink"].as_str().unwrap_or("")], &[e["location"].as_str().unwrap_or(""), e["description"].as_str().unwrap_or("")])
                        },
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn event_body(e: &NewEvent) -> Value {
    json!({
        "summary": e.subject,
        "location": e.location,
        "description": e.notes,
        "start": { "dateTime": e.start },
        "end": { "dateTime": e.end },
        "attendees": e.attendees.iter().map(|a| json!({ "email": a })).collect::<Vec<_>>(),
    })
}

/// What to tell the user after a 403. Two different causes need two different
/// fixes: the Calendar API being off in the Google Cloud project (nothing to do
/// with the account), or a sign-in from before calendar access was requested.
fn denied(message: &str) -> String {
    if message.contains("has not been used in project") || message.contains("is disabled") {
        return "The Google Calendar API is switched off in the Google Cloud project this app signs in with. Open console.cloud.google.com, choose that project, go to APIs & Services > Library, find Google Calendar API and press Enable. Wait a minute or two, then open the calendar again. You do not need to sign in again.".into();
    }
    format!("Google didn't allow calendar access ({message}). Sign in with Google again using the same address (Settings > Accounts > Add account); your rules and settings are kept.")
}

async fn finish(resp: reqwest::Response) -> Res<Value> {
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        return Ok(v);
    }
    let message = v["error"]["message"].as_str().unwrap_or("");
    if status.as_u16() == 403 {
        return Err(denied(message));
    }
    Err(format!("Google Calendar returned {}: {message}", status.as_u16()))
}

pub async fn events(http: &Client, token: &str, start: &str, end: &str) -> Res<Vec<CalendarEvent>> {
    let resp = http
        .get(EVENTS)
        .bearer_auth(token)
        .query(&[("timeMin", start), ("timeMax", end), ("singleEvents", "true"), ("orderBy", "startTime"), ("maxResults", "250")])
        .send()
        .await
        .map_err(err)?;
    Ok(parse_events(&finish(resp).await?))
}

pub async fn create(http: &Client, token: &str, event: &NewEvent) -> Res<()> {
    // sendUpdates=all emails the invitation to the people invited.
    let resp = http.post(EVENTS).bearer_auth(token).query(&[("sendUpdates", "all")]).json(&event_body(event)).send().await.map_err(err)?;
    finish(resp).await.map(|_| ())
}

pub async fn update(http: &Client, token: &str, id: &str, event: &NewEvent) -> Res<()> {
    let url = format!("{EVENTS}/{}", urlencoding::encode(id));
    let resp = http.patch(url).bearer_auth(token).query(&[("sendUpdates", "all")]).json(&event_body(event)).send().await.map_err(err)?;
    finish(resp).await.map(|_| ())
}

pub async fn delete(http: &Client, token: &str, id: &str) -> Res<()> {
    let url = format!("{EVENTS}/{}", urlencoding::encode(id));
    let resp = http.delete(url).bearer_auth(token).query(&[("sendUpdates", "all")]).send().await.map_err(err)?;
    if resp.status().is_success() || resp.status().as_u16() == 410 {
        return Ok(());
    }
    finish(resp).await.map(|_| ())
}

/// Answer an invitation. `response` is accepted | declined | tentative.
pub async fn respond(http: &Client, token: &str, id: &str, response: &str) -> Res<()> {
    let url = format!("{EVENTS}/{}", urlencoding::encode(id));
    let current = finish(http.get(&url).bearer_auth(token).send().await.map_err(err)?).await?;
    let mut people = current["attendees"].as_array().cloned().unwrap_or_default();
    let Some(me) = people.iter_mut().find(|a| a["self"].as_bool() == Some(true)) else {
        return Err("You aren't on the guest list of this event, so there is nothing to answer.".into());
    };
    me["responseStatus"] = json!(response);
    let resp = http.patch(&url).bearer_auth(token).query(&[("sendUpdates", "all")]).json(&json!({ "attendees": people })).send().await.map_err(err)?;
    finish(resp).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_read_in_utc_and_cancelled_ones_dropped() {
        let v = json!({ "items": [
            { "id": "a", "summary": "Stand-up", "location": "Room 2",
              "start": { "dateTime": "2026-12-24T09:30:00+10:00" }, "end": { "dateTime": "2026-12-24T10:00:00+10:00" },
              "organizer": { "email": "priya@team.example" } },
            { "id": "b", "summary": "Holiday", "start": { "date": "2026-12-25" }, "end": { "date": "2026-12-26" },
              "organizer": { "displayName": "Team calendar", "email": "x@team.example" } },
            { "id": "c", "status": "cancelled", "start": { "date": "2026-12-27" }, "end": { "date": "2026-12-28" } }
        ]});
        let list = parse_events(&v);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].start, "2026-12-23T23:30:00Z");
        assert_eq!(list[0].end, "2026-12-24T00:00:00Z");
        assert_eq!(list[0].organizer, "priya@team.example");
        assert_eq!(list[0].my_response, "");
        assert!(!list[0].all_day);
        assert_eq!(list[1].start, "2026-12-25T00:00:00");
        assert!(list[1].all_day);
        assert_eq!(list[1].organizer, "Team calendar");
        assert!(parse_events(&json!({})).is_empty());
    }

    #[test]
    fn new_event_has_the_shape_google_expects() {
        let e = NewEvent {
            subject: "Review".into(),
            start: "2026-12-24T01:00:00Z".into(),
            end: "2026-12-24T01:30:00Z".into(),
            attendees: vec!["tomas@team.example".into()],
            ..Default::default()
        };
        let b = event_body(&e);
        assert_eq!(b["summary"], "Review");
        assert_eq!(b["start"]["dateTime"], "2026-12-24T01:00:00Z");
        assert_eq!(b["attendees"][0]["email"], "tomas@team.example");
    }

    #[test]
    fn an_invitation_shows_your_answer_and_the_other_guests() {
        let v = json!({ "items": [
            { "id": "a", "summary": "Planning", "description": "Bring numbers",
              "start": { "dateTime": "2026-12-24T09:30:00Z" }, "end": { "dateTime": "2026-12-24T10:00:00Z" },
              "organizer": { "email": "priya@team.example" },
              "attendees": [ { "email": "me@team.example", "self": true, "responseStatus": "needsAction" }, { "email": "tomas@team.example", "responseStatus": "accepted" } ] },
            { "id": "b", "summary": "Mine",
              "start": { "dateTime": "2026-12-24T11:00:00Z" }, "end": { "dateTime": "2026-12-24T11:30:00Z" },
              "organizer": { "email": "me@team.example", "self": true },
              "attendees": [ { "email": "me@team.example", "self": true, "responseStatus": "accepted" } ] }
        ]});
        let list = parse_events(&v);
        assert_eq!(list[0].my_response, "waiting");
        assert_eq!(list[0].attendees, vec!["tomas@team.example"]);
        assert_eq!(list[0].notes, "Bring numbers");
        assert_eq!(list[1].my_response, "");
    }
}
