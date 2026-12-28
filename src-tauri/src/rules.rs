use crate::model::{MessageSummary, Prefs, Res, Rule};

fn terms(list: &[String]) -> Vec<String> {
    list.iter()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect()
}

/// A rule needs at least one condition and one action. A rule with no
/// conditions would otherwise apply to every message.
pub fn validate(rule: &Rule) -> Res<()> {
    if rule.name.trim().is_empty() {
        return Err("Give the rule a name.".into());
    }
    if terms(&rule.sender_contains).is_empty() && terms(&rule.subject_contains).is_empty() && terms(&rule.recipient_contains).is_empty() && !rule.has_attachment {
        return Err("Add at least one condition (sender, recipient, subject or attachments).".into());
    }
    if rule.move_to_folder.as_deref().unwrap_or("").is_empty() && !rule.mark_read && !rule.flag && !rule.delete {
        return Err("Choose at least one action (move, mark as read, flag or delete).".into());
    }
    Ok(())
}

/// Condition groups are ANDed; terms inside a group are ORed. Case-insensitive.
pub fn conditions_match(rule: &Rule, m: &MessageSummary) -> bool {
    let sender = terms(&rule.sender_contains);
    let subject = terms(&rule.subject_contains);
    let recipient = terms(&rule.recipient_contains);
    if sender.is_empty() && subject.is_empty() && recipient.is_empty() && !rule.has_attachment {
        return false;
    }
    let from = format!("{} {}", m.from.name, m.from.address).to_lowercase();
    let subj = m.subject.to_lowercase();
    let to = m.to.iter().map(|a| format!("{} {}", a.name, a.address).to_lowercase()).collect::<Vec<_>>().join(" ");
    if rule.match_any {
        return sender.iter().any(|t| from.contains(t))
            || subject.iter().any(|t| subj.contains(t))
            || recipient.iter().any(|t| to.contains(t))
            || (rule.has_attachment && m.has_attachments);
    }
    (sender.is_empty() || sender.iter().any(|t| from.contains(t)))
        && (subject.is_empty() || subject.iter().any(|t| subj.contains(t)))
        && (recipient.is_empty() || recipient.iter().any(|t| to.contains(t)))
        && (!rule.has_attachment || m.has_attachments)
}

#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub move_to: Option<String>,
    pub mark_read: bool,
    pub flag: bool,
    pub delete: bool,
}

/// Run enabled rules in order against one message.
pub fn evaluate(rules: &[Rule], m: &MessageSummary) -> Outcome {
    let mut out = Outcome::default();
    for r in rules.iter().filter(|r| r.enabled) {
        if !conditions_match(r, m) {
            continue;
        }
        if out.move_to.is_none() {
            out.move_to = r.move_to_folder.clone().filter(|f| !f.is_empty());
        }
        out.mark_read |= r.mark_read;
        out.flag |= r.flag;
        out.delete |= r.delete;
        if r.stop_processing {
            break;
        }
    }
    out
}

/// Whether new mail landing in this folder should raise a desktop notification.
pub fn should_notify(prefs: &Prefs, folder_id: &str, well_known: Option<&str>) -> bool {
    if !prefs.notifications_enabled {
        return false;
    }
    if matches!(
        well_known,
        Some("sentitems" | "drafts" | "deleteditems" | "junkemail")
    ) {
        return false;
    }
    !prefs.muted_folders.iter().any(|f| f == folder_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Address;

    #[test]
    fn any_condition_is_enough_when_asked() {
        let mut rule = Rule { enabled: true, sender_contains: vec!["aws".into()], subject_contains: vec!["aws".into()], ..Default::default() };
        let by_subject = msg("Ops", "ops@example.com", "AWS bill");
        assert!(!conditions_match(&rule, &by_subject));
        rule.match_any = true;
        assert!(conditions_match(&rule, &by_subject));
        assert!(conditions_match(&rule, &msg("AWS", "no-reply@example.com", "Hello")));
        assert!(!conditions_match(&rule, &msg("Ops", "ops@example.com", "Hello")));
    }

    fn msg(name: &str, addr: &str, subject: &str) -> MessageSummary {
        MessageSummary {
            from: Address { name: name.into(), address: addr.into() },
            subject: subject.into(),
            ..Default::default()
        }
    }

    fn rule(sender: &[&str], subject: &[&str], folder: Option<&str>) -> Rule {
        Rule {
            id: "r".into(),
            name: "r".into(),
            enabled: true,
            sender_contains: sender.iter().map(|s| s.to_string()).collect(),
            subject_contains: subject.iter().map(|s| s.to_string()).collect(),
            move_to_folder: folder.map(String::from),
            ..Default::default()
        }
    }

    #[test]
    fn matches_sender_case_insensitively_on_name_or_address() {
        let m = msg("Pager Robot", "alerts@monitoring.example", "Disk full");
        assert!(conditions_match(&rule(&["MONITORING.example"], &[], Some("f")), &m));
        assert!(conditions_match(&rule(&["pager"], &[], Some("f")), &m));
        assert!(!conditions_match(&rule(&["billing"], &[], Some("f")), &m));
    }

    #[test]
    fn groups_are_anded_and_terms_are_ored() {
        let m = msg("Pager Robot", "alerts@monitoring.example", "[ALERT] Disk full");
        assert!(conditions_match(&rule(&["nope", "pager"], &["alert"], Some("f")), &m));
        assert!(!conditions_match(&rule(&["pager"], &["invoice"], Some("f")), &m));
    }

    #[test]
    fn empty_conditions_never_match() {
        let m = msg("A", "a@x.example", "hello");
        assert!(!conditions_match(&rule(&[], &[], Some("f")), &m));
        assert!(!conditions_match(&rule(&["  "], &[""], Some("f")), &m));
    }

    #[test]
    fn evaluate_skips_disabled_and_honours_stop() {
        let m = msg("Pager Robot", "alerts@monitoring.example", "[ALERT] Disk full");
        let mut off = rule(&["pager"], &[], Some("off"));
        off.enabled = false;
        let mut first = rule(&["pager"], &[], Some("alerts"));
        first.stop_processing = true;
        let mut second = rule(&[], &["alert"], Some("other"));
        second.mark_read = true;
        let out = evaluate(&[off, first.clone(), second.clone()], &m);
        assert_eq!(out, Outcome { move_to: Some("alerts".into()), mark_read: false, ..Default::default() });

        first.stop_processing = false;
        let out = evaluate(&[first, second], &m);
        assert_eq!(out, Outcome { move_to: Some("alerts".into()), mark_read: true, ..Default::default() });
    }

    #[test]
    fn validate_requires_condition_and_action() {
        assert!(validate(&rule(&["a"], &[], Some("f"))).is_ok());
        assert!(validate(&rule(&[], &[], Some("f"))).is_err());
        assert!(validate(&rule(&["a"], &[], None)).is_err());
        let mut r = rule(&["a"], &[], None);
        r.mark_read = true;
        assert!(validate(&r).is_ok());
    }

    #[test]
    fn muted_and_system_folders_do_not_notify() {
        let mut p = Prefs::default();
        p.muted_folders = vec!["quiet".into()];
        assert!(should_notify(&p, "inbox-id", Some("inbox")));
        assert!(should_notify(&p, "loud", None));
        assert!(!should_notify(&p, "quiet", None));
        assert!(!should_notify(&p, "sent", Some("sentitems")));
        p.notifications_enabled = false;
        assert!(!should_notify(&p, "loud", None));
    }

    #[test]
    fn recipient_and_attachment_conditions_narrow_a_rule() {
        let rule = Rule { name: "r".into(), enabled: true, recipient_contains: vec!["Billing@".into()], has_attachment: true, delete: true, ..Default::default() };
        assert!(validate(&rule).is_ok());
        let mut m = MessageSummary { to: vec![crate::model::Address { name: String::new(), address: "billing@example.com".into() }], ..Default::default() };
        assert!(!conditions_match(&rule, &m), "no attachment yet");
        m.has_attachments = true;
        assert!(conditions_match(&rule, &m));
        let out = evaluate(&[rule], &m);
        assert!(out.delete && !out.flag && out.move_to.is_none());
    }

    #[test]
    fn a_rule_needs_some_action() {
        let rule = Rule { name: "r".into(), sender_contains: vec!["a".into()], ..Default::default() };
        assert!(validate(&rule).is_err());
        assert!(validate(&Rule { flag: true, ..rule }).is_ok());
    }
}
