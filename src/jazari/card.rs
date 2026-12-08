//! Every message jazari sends the founder has one shape, so it can be read at a glance:
//! - an icon and a short title;
//! - one line that says what happened or what is needed;
//! - the reason, the options with what each one changes, and the recommendation;
//! - how to reply.
//!
//! Options become buttons. The text follows the Easy English rules: short sentences, common
//! words, one idea each.

/// One option the founder can choose: its label, and what changes when they choose it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: String,
    pub effect: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub icon: &'static str,
    pub title: String,
    /// What happened, or what is needed, in one or two short sentences.
    pub lead: String,
    pub why: Option<String>,
    pub choices: Vec<Choice>,
    /// The label of the option jazari recommends, and why.
    pub recommend: Option<(String, String)>,
    /// Extra lines, such as a summary or a link.
    pub details: Vec<String>,
    /// How to reply when there are no buttons, or more to say.
    pub reply: Option<String>,
    /// The task the card is about; buttons answer it.
    pub task: Option<i64>,
    /// Buttons with their own commands, instead of one per option.
    pub actions: Vec<(String, String)>,
    /// The task's question as stored, when the card asks it. A later card compares its own
    /// question with it, to see whether the founder's answer changed anything.
    pub question: Option<String>,
}

/// Telegram's limit for a button's data.
const MAX_BUTTON_DATA: usize = 64;

impl Card {
    pub fn new(icon: &'static str, title: impl Into<String>, lead: impl Into<String>) -> Self {
        Card { icon, title: title.into(), lead: lead.into(), ..Default::default() }
    }

    pub fn why(mut self, why: impl Into<String>) -> Self {
        self.why = Some(why.into()).filter(|w: &String| !w.trim().is_empty());
        self
    }

    pub fn detail(mut self, line: impl Into<String>) -> Self {
        let line = line.into();
        if !line.trim().is_empty() {
            self.details.push(line);
        }
        self
    }

    pub fn reply(mut self, how: impl Into<String>) -> Self {
        self.reply = Some(how.into());
        self
    }

    pub fn task(mut self, id: i64) -> Self {
        self.task = Some(id);
        self
    }

    pub fn question(mut self, stored: impl Into<String>) -> Self {
        self.question = Some(stored.into());
        self
    }

    pub fn actions(mut self, actions: Vec<(String, String)>) -> Self {
        self.actions = actions;
        self
    }

    pub fn choices(mut self, choices: Vec<Choice>, recommend: Option<(String, String)>) -> Self {
        self.choices = choices;
        self.recommend = recommend;
        self
    }

    /// The text of the message.
    pub fn text(&self) -> String {
        let mut out = format!("{} {}\n{}", self.icon, self.title.trim(), self.lead.trim());
        if let Some(why) = &self.why {
            out += &format!("\n\nWhy: {}", why.trim());
        }
        // The recommended option is marked in the list; the reason follows the list.
        let listed = self.recommend.as_ref().filter(|(label, _)| self.choices.iter().any(|c| c.label == *label));
        if !self.choices.is_empty() {
            out += "\n\nOptions:";
            for (i, c) in self.choices.iter().enumerate() {
                let effect = if c.effect.trim().is_empty() { String::new() } else { format!(": {}", c.effect.trim()) };
                let mark = if listed.is_some_and(|(label, _)| *label == c.label) { " (recommended)" } else { "" };
                out += &format!("\n  {}. {}{mark}{effect}", i + 1, c.label.trim());
            }
        }
        match (&self.recommend, listed) {
            (Some((_, because)), Some(_)) if !because.trim().is_empty() => out += &format!("\nWhy recommended: {}", because.trim()),
            (Some((label, because)), None) => {
                let because = if because.trim().is_empty() { String::new() } else { format!(" ({})", because.trim()) };
                out += &format!("\nRecommended: {}{because}", label.trim());
            }
            _ => {}
        }
        for d in &self.details {
            out += &format!("\n{}", d.trim());
        }
        if let Some(r) = &self.reply {
            out += &format!("\n\nReply: {}", r.trim());
        }
        if self.asks() {
            out += if self.reply.is_some() { "\n" } else { "\n\n" };
            out += "To answer in your own words, reply to this message with plain text.";
        }
        out
    }

    /// Whether the card asks a task's question, which a typed reply to the card answers. An
    /// approval card has its own buttons and is decided only with them.
    fn asks(&self) -> bool {
        self.task.is_some() && self.actions.is_empty()
    }

    /// One button per option, each answering the card's task with that option. A card about a
    /// task also gets a button that opens a discussion about it; a discussion never answers or
    /// decides by itself.
    pub fn buttons(&self) -> Vec<(String, String)> {
        let mut out = self.answer_buttons();
        if let Some(task) = self.task {
            out.push(("💬 Discuss".into(), format!("/discuss #{task}")));
        }
        out
    }

    fn answer_buttons(&self) -> Vec<(String, String)> {
        if !self.actions.is_empty() {
            return self.actions.clone();
        }
        let Some(task) = self.task else { return Vec::new() };
        self.choices
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut data = format!("/answer {task} {}", c.label.trim());
                if data.len() > MAX_BUTTON_DATA {
                    // The full label is in the text; the number is enough to answer.
                    data = format!("/answer {task} option {}", i + 1);
                }
                (format!("{}. {}", i + 1, crate::hook::truncate(&c.label, 30)), data)
            })
            .collect()
    }
}

/// The command on a confirm card's Confirm button, for the request `M<message>`.
pub const CONFIRM_REQUEST: &str = "/confirm-request";
/// The command on a confirm card's Refuse button.
pub const REFUSE_REQUEST: &str = "/refuse-request";

/// The card that asks the founder to confirm a tier 2 request from a session on the Mac. It names
/// only the builder action, never the session, because Telegram may not control a session that
/// the founder started by hand. `until` is the time the request expires, as the founder reads it.
pub fn confirm_request(message: i64, what: &str, until: &str) -> Card {
    Card::new("🔐", format!("Confirm M{message}"), format!("A session on your Mac asks to {what}."))
        .reply(format!("tap Confirm, then type the current 6-digit code from your authenticator app. Nothing happens without the code. It expires at {until}."))
        .actions(vec![("✅ Confirm".into(), format!("{CONFIRM_REQUEST} {message}")), ("❌ Refuse".into(), format!("{REFUSE_REQUEST} {message}"))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirm_card_names_the_action_and_asks_for_the_code() {
        let card = confirm_request(54, "approve #14: deploy: staging", "14:25");
        assert_eq!(
            card.text(),
            "🔐 Confirm M54\nA session on your Mac asks to approve #14: deploy: staging.\n\nReply: tap Confirm, then type the current 6-digit code from your authenticator app. Nothing happens without the code. It expires at 14:25."
        );
        assert_eq!(card.buttons(), vec![("✅ Confirm".to_string(), "/confirm-request 54".to_string()), ("❌ Refuse".to_string(), "/refuse-request 54".to_string())]);
    }

    #[test]
    fn a_question_reads_top_down_and_each_option_is_a_button() {
        let card = Card::new("❓", "Login: which SMS provider?", "The login task needs your choice.")
            .why("Users get a one-time code by SMS.")
            .choices(
                vec![
                    Choice { label: "Twilio".into(), effect: "costs more, and is reliable worldwide".into() },
                    Choice { label: "MessageBird".into(), effect: "costs less, and is good in Europe".into() },
                ],
                Some(("Twilio".into(), "most users are in Asia".into())),
            )
            .reply("tap a button, or /answer 12 <text>")
            .task(12);
        assert_eq!(
            card.text(),
            "❓ Login: which SMS provider?\nThe login task needs your choice.\n\nWhy: Users get a one-time code by SMS.\n\nOptions:\n  1. Twilio (recommended): costs more, and is reliable worldwide\n  2. MessageBird: costs less, and is good in Europe\nWhy recommended: most users are in Asia\n\nReply: tap a button, or /answer 12 <text>\nTo answer in your own words, reply to this message with plain text."
        );
        assert_eq!(
            card.buttons(),
            vec![("1. Twilio".into(), "/answer 12 Twilio".into()), ("2. MessageBird".into(), "/answer 12 MessageBird".into()), ("💬 Discuss".into(), "/discuss #12".into())]
        );
    }

    #[test]
    fn an_approval_card_can_be_discussed_but_only_its_own_buttons_decide() {
        let card = Card::new("🔐", "#7 needs your approval", "It wants to deploy.").task(7).actions(vec![("✅ Approve".into(), "/approve 7".into()), ("❌ Deny".into(), "/deny 7".into())]);
        assert_eq!(card.buttons().iter().map(|b| b.1.as_str()).collect::<Vec<_>>(), ["/approve 7", "/deny 7", "/discuss #7"]);
        assert!(!card.text().contains("reply to this message"), "a typed reply never approves");
        // A question with no options still gets the Discuss button and the reply hint.
        let open = Card::new("⚠️", "#7 is still blocked", "It asks again.").task(7);
        assert_eq!(open.buttons(), vec![("💬 Discuss".to_string(), "/discuss #7".to_string())]);
        assert!(open.text().ends_with("\n\nTo answer in your own words, reply to this message with plain text."), "{}", open.text());
    }

    #[test]
    fn long_labels_answer_by_number_and_a_card_without_a_task_has_no_buttons() {
        let long = "Use the managed Postgres service from the cloud provider with automatic backups";
        let card = Card::new("❓", "Database", "Pick one.").choices(vec![Choice { label: long.into(), effect: String::new() }], None).task(7);
        assert_eq!(card.buttons()[0].1, "/answer 7 option 1");
        assert_eq!(card.buttons()[1].1, "/discuss #7");
        assert!(card.buttons()[0].1.len() <= MAX_BUTTON_DATA);
        assert!(Card::new("🚀", "Merged", "Login is on main.").buttons().is_empty());
        assert_eq!(Card::new("🚀", "Merged", "Login is on main.").detail(" ").text(), "🚀 Merged\nLogin is on main.");
    }
}
