//! The fast matcher: code only, no model. It takes the details out of a request ("task 12",
//! "2h", a product, a session, a folder, "this"), then scores the words that are left against
//! the phrases of each action. It reads only tables in memory, so it runs on the main thread.

use super::registry::{ACTIONS, ActionSpec, Slot};
use super::{Args, Known, Place};

/// The best action scores at least this much to be taken.
pub const TAKE: f64 = 0.85;
/// ... and at least this much more than the next one.
pub const MARGIN: f64 = 0.15;
/// Two actions at or above this that are close: jazari asks which one.
pub const CLOSE: f64 = 0.6;
/// The open window's own actions get this bonus.
pub const VIEW_BONUS: f64 = 0.1;
/// A detail that the action can't take lowers its score by this much.
const MISFIT: f64 = 0.15;

/// Words that start a question. Such a text never becomes an action by the fuzzy step.
const QUESTION: &[&str] = &["how", "what", "why", "where", "when", "can", "does", "is", "are", "which", "who", "should", "could", "do", "will", "would"];

/// Words that carry no meaning for the match.
const FILLER: &[&str] = &[
    "the", "a", "an", "my", "please", "pls", "to", "of", "for", "now", "just", "i", "want", "you", "jazari", "kindly", "some", "turn", "switch", "set", "go", "and", "let's", "lets", "me", "up",
];

/// Words that point at the selected thing in the open window.
const THIS: &[&str] = &["this", "it", "that", "selected", "here", "this one", "current"];

/// Pairs of words that mean the same here. A synonym scores 0.9.
const SYNONYMS: &[(&str, &[&str])] = &[
    ("stop", &["end", "kill", "halt", "terminate"]),
    ("show", &["open", "view", "display", "see", "list"]),
    ("tell", &["message", "send", "say"]),
    ("cancel", &["abort", "drop"]),
    ("new", &["create", "make", "start"]),
    ("delete", &["remove"]),
    ("quit", &["exit", "leave"]),
    ("approve", &["allow", "ok"]),
    ("deny", &["reject", "refuse", "decline"]),
    ("resume", &["continue", "unpause"]),
    ("pause", &["hold", "suspend"]),
    ("free", &["clean", "clear"]),
    ("answer", &["reply", "respond"]),
    ("help", &["docs", "guide", "manual"]),
    ("product", &["app"]),
    ("interrupt", &["break"]),
    ("details", &["info", "information"]),
    ("sort", &["order"]),
    ("settings", &["options"]),
];

/// Words that drop an open draft.
pub const DROP: &[&str] = &["cancel", "stop", "no", "nevermind", "never mind", "forget it", "abort", "nope"];

/// One word of the request: as typed, and in lower case without the marks around it.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub raw: String,
    pub norm: String,
    /// The text from this word to the end, as typed, marks and all.
    pub tail: String,
}

pub fn tokens(text: &str) -> Vec<Token> {
    text.split_whitespace()
        .map(|w| {
            let at = w.as_ptr() as usize - text.as_ptr() as usize;
            let raw = w.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')')).to_string();
            let raw = raw.trim_end_matches(['.', ',', '!', '?', ';', ':']).to_string();
            Token { norm: raw.to_lowercase(), raw, tail: text[at..].trim_end().to_string() }
        })
        .filter(|t| !t.raw.is_empty())
        .collect()
}

/// The words of a text, lower case, without filler.
pub fn words(text: &str) -> Vec<String> {
    tokens(text).into_iter().map(|t| t.norm).filter(|w| !FILLER.contains(&w.as_str())).collect()
}

/// Whether a text starts with a question word.
pub fn is_question(text: &str) -> bool {
    tokens(text).first().is_some_and(|t| QUESTION.contains(&t.norm.as_str())) || text.trim_end().ends_with('?')
}

/// Whether a text only drops an open draft.
pub fn drops(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    DROP.contains(&t.trim_end_matches(['.', '!']).trim())
}

/// The details that code found in a request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub task: Option<String>,
    /// A number with no word that says what it is: a task, a proposal or an option.
    pub number: Option<String>,
    pub duration: Option<String>,
    pub product: Option<String>,
    pub session: Option<String>,
    pub path: Option<String>,
    /// The request says "this", "it" or "that".
    pub this: bool,
    /// The positions of the tokens that the details used.
    used: Vec<usize>,
}

fn is_duration(w: &str) -> bool {
    let Some(unit) = w.chars().last() else { return false };
    matches!(unit, 'm' | 'h' | 'd') && w.len() > 1 && w[..w.len() - 1].chars().all(|c| c.is_ascii_digit())
}

/// Whether a word names an end time after "until": a clock time (`18:00`, `6pm`, `6:30pm`), a day
/// (`friday`, `fri`, `tomorrow`) or the reset.
fn is_end_time(w: &str) -> bool {
    let clock = |s: &str| s.split_once(':').is_some_and(|(h, m)| !h.is_empty() && h.len() <= 2 && m.len() == 2 && h.chars().chain(m.chars()).all(|c| c.is_ascii_digit()));
    let ampm = w.strip_suffix("am").or_else(|| w.strip_suffix("pm")).is_some_and(|d| !d.is_empty() && (d.chars().all(|c| c.is_ascii_digit()) || clock(d)));
    clock(w) || ampm || w == "tomorrow" || w == "reset" || super::settings::WEEKDAYS.iter().any(|(full, short)| w == *full || w == *short)
}

/// The end time that "until" starts at token `i`, as text for `parse_until`, and how many tokens it
/// takes: "until friday", "until 6pm", "until the reset".
fn until_at(toks: &[Token], i: usize) -> Option<(String, usize)> {
    if toks.get(i)?.norm != "until" {
        return None;
    }
    let skip = usize::from(toks.get(i + 1).is_some_and(|t| t.norm == "the"));
    let word = &toks.get(i + 1 + skip)?.norm;
    let word = word.strip_suffix("s").filter(|w| *w == "reset").unwrap_or(word);
    is_end_time(word).then(|| (format!("until {word}"), 2 + skip))
}

fn is_path(w: &str) -> bool {
    w == "~" || w.starts_with("~/") || w.starts_with("./") || (w.starts_with('/') && w[1..].contains('/'))
}

/// A session id or its first 8 characters: hex digits and dashes, with at least one digit.
fn looks_like_id(w: &str) -> bool {
    w.len() >= 8 && w.chars().all(|c| c.is_ascii_hexdigit() || c == '-') && w.chars().any(|c| c.is_ascii_digit())
}

/// Takes out the details: "#12" and "task 12" are a task, "2h" a time, a product's or a
/// session's name names it, a folder is a path, and "this" points at the selection.
pub fn details(toks: &[Token], products: &[String], sessions: &[Known]) -> Details {
    let mut d = Details::default();
    let mut used = vec![false; toks.len()];
    // A session's whole name, the longest first.
    let mut named: Vec<&Known> = sessions.iter().filter(|s| s.name.split_whitespace().count() >= 2).collect();
    named.sort_by_key(|s| std::cmp::Reverse(s.name.len()));
    'names: for s in named {
        let name: Vec<String> = tokens(&s.name).into_iter().map(|t| t.norm).collect();
        if name.len() > toks.len() {
            continue;
        }
        for start in 0..=toks.len() - name.len() {
            if (0..name.len()).all(|i| !used[start + i] && toks[start + i].norm == name[i]) {
                (start..start + name.len()).for_each(|i| used[i] = true);
                d.session = Some(s.id.clone());
                break 'names;
            }
        }
    }
    for (i, t) in toks.iter().enumerate() {
        if used[i] {
            continue;
        }
        let w = t.norm.as_str();
        let number = w.trim_start_matches('#');
        if d.duration.is_none()
            && let Some((until, len)) = until_at(toks, i)
        {
            d.duration = Some(until);
            (i..i + len).for_each(|j| used[j] = true);
        } else if w.starts_with('#') && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
            d.task = Some(number.to_string());
            used[i] = true;
        } else if !w.trim_end_matches('%').is_empty() && w.trim_end_matches('%').chars().all(|c| c.is_ascii_digit()) {
            // A percent, such as 90%, is a number too: a setting's value.
            let w = w.trim_end_matches('%');
            let after_task = i > 0 && toks[i - 1].norm == "task";
            if after_task && d.task.is_none() {
                d.task = Some(w.to_string());
            } else if d.number.is_none() {
                d.number = Some(w.to_string());
            }
            used[i] = true;
        } else if is_duration(w) && d.duration.is_none() {
            d.duration = Some(w.to_string());
            used[i] = true;
        } else if is_path(&t.raw) && d.path.is_none() {
            d.path = Some(t.raw.clone());
            used[i] = true;
        } else if THIS.contains(&w) {
            d.this = true;
            used[i] = true;
        } else if d.product.is_none()
            && let Some(p) = products.iter().find(|p| p.eq_ignore_ascii_case(w))
        {
            d.product = Some(p.clone());
            used[i] = true;
        } else if d.session.is_none()
            && w.len() >= 4
            && w.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
            && let [one] = sessions.iter().filter(|s| s.id.starts_with(w)).collect::<Vec<_>>().as_slice()
        {
            d.session = Some(one.id.clone());
            used[i] = true;
        } else if d.session.is_none() && looks_like_id(w) {
            // An id that names no session here still says that the request is about a session.
            d.session = Some(w.to_string());
            used[i] = true;
        }
    }
    d.used = used.iter().enumerate().filter(|(_, u)| **u).map(|(i, _)| i).collect();
    d
}

/// Damerau-Levenshtein distance, cut off above 1.
fn one_typo(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 || a.len() < 4 || b.len() < 4 {
        return false;
    }
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (ra, rb) = (&a[prefix..], &b[prefix..]);
    match (ra.len(), rb.len()) {
        (0, 0) => true,
        (x, y) if x == y => ra[1..] == rb[1..] || (x >= 2 && ra[0] == rb[1] && ra[1] == rb[0] && ra[2..] == rb[2..]),
        (x, y) if x > y => ra[1..] == *rb,
        _ => *ra == rb[1..],
    }
}

fn synonyms(a: &str, b: &str) -> bool {
    SYNONYMS.iter().any(|(k, list)| (*k == a && list.contains(&b)) || (*k == b && list.contains(&a)) || (list.contains(&a) && list.contains(&b)))
}

/// How well a typed word matches a phrase word: 1.0 the same, 0.9 a synonym, 0.8 one typing error.
pub fn similar(phrase: &str, typed: &str) -> f64 {
    if phrase == typed {
        1.0
    } else if synonyms(phrase, typed) {
        0.9
    } else if one_typo(phrase, typed) {
        0.8
    } else {
        0.0
    }
}

/// How one action matched.
#[derive(Clone, Debug)]
pub struct Scored {
    pub action: &'static ActionSpec,
    pub score: f64,
    /// Every word matched exactly, with no word left over.
    pub exact: bool,
    /// The details for the action's slots.
    pub args: Args,
}

/// What the matcher found.
#[derive(Clone, Debug)]
pub enum Match {
    One(Scored),
    /// Close actions: jazari asks which one.
    Choose(Vec<Scored>),
    /// The best action can't run on this path.
    Unreachable(Scored),
    None,
}

/// What the matcher needs to know.
pub struct Ctx<'a> {
    pub products: &'a [String],
    pub sessions: &'a [Known],
    pub place: &'a Place,
    /// Whether this path may run an action.
    pub allowed: &'a dyn Fn(&ActionSpec) -> bool,
    /// Texts that the founder confirmed before, by their normal form, and their action.
    pub aliases: &'a [(String, String)],
}

/// Puts the details into the action's slots, with the selection for "this".
fn fill(spec: &ActionSpec, d: &Details, place: &Place) -> (Args, usize) {
    let mut args = Args::new();
    let mut misfit = 0;
    let mut put = |slot: Slot, v: Option<String>| {
        if let Some(v) = v {
            if spec.takes(slot) {
                args.insert(slot.key().to_string(), v);
            } else {
                misfit += 1;
            }
        }
    };
    put(Slot::Duration, d.duration.clone());
    put(Slot::Path, d.path.clone());
    put(Slot::Session, d.session.clone());
    put(Slot::Product, d.product.clone());
    put(Slot::Task, d.task.clone());
    if let Some(n) = &d.number {
        let slot = [Slot::Task, Slot::Id, Slot::Reply, Slot::Value].into_iter().find(|s| spec.takes(*s) && !args.contains_key(s.key()));
        match slot {
            Some(s) => {
                args.insert(s.key().to_string(), n.clone());
            }
            None => misfit += 1,
        }
    }
    if d.this {
        if spec.takes(Slot::Session) && !args.contains_key("session") {
            if let Some(s) = &place.session {
                args.insert("session".into(), s.clone());
            }
        } else if spec.takes(Slot::Task) && !args.contains_key("task") {
            if let Some(t) = place.task {
                args.insert("task".into(), t.to_string());
            }
        } else if spec.takes(Slot::Product)
            && !args.contains_key("product")
            && let Some(p) = &place.product
        {
            args.insert("product".into(), p.clone());
        }
    }
    (args, misfit)
}

/// The text after a phrase that the request starts with, for an action that takes free text:
/// "tell it run the tests" gives "run the tests". Words that name the target right after the
/// phrase ("it", a product) are skipped.
fn rest_after(toks: &[Token], phrase: &[String], d: &Details) -> Option<String> {
    // The phrase may skip filler words of the text.
    let mut i = 0;
    for p in phrase {
        while i < toks.len() && FILLER.contains(&toks[i].norm.as_str()) && toks[i].norm != *p {
            i += 1;
        }
        if i >= toks.len() || toks[i].norm != *p {
            return None;
        }
        i += 1;
    }
    // Skip what names the target ("it", a product) and "called" before a name.
    while i < toks.len() && ((d.used.contains(&i) && !toks[i].norm.chars().all(|c| c.is_ascii_digit())) || matches!(toks[i].norm.as_str(), "called" | "named")) {
        i += 1;
    }
    toks.get(i).map(|t| t.tail.clone())
}

/// Scores one action against the words that are left.
fn score(spec: &'static ActionSpec, toks: &[Token], d: &Details, left: &[String], ctx: &Ctx) -> Scored {
    let (mut args, misfit) = fill(spec, d, ctx.place);
    // Words that fill a slot with fixed values ("off", "tokens") are details for this action.
    let mut left: Vec<String> = left.to_vec();
    for slot in spec.slots.iter().chain(spec.extra) {
        if let Some(i) = left.iter().position(|w| slot.choices().contains(&w.as_str())) {
            args.insert(slot.key().to_string(), left.remove(i));
        }
    }
    let mut best = (0.0_f64, false);
    let fixed: Vec<&str> = spec.slots.iter().chain(spec.extra).flat_map(|s| s.choices().iter().copied()).collect();
    for phrase in spec.phrases {
        // A phrase word that is a slot's value ("all" in "all time") is a detail, as in the text.
        let p: Vec<String> = words(phrase).into_iter().filter(|w| !fixed.contains(&w.as_str())).collect();
        if p.is_empty() {
            continue;
        }
        // A phrase at the start, then free text: "new task add rate limiting".
        if let Some(slot) = spec.slots.iter().chain(spec.extra).find(|s| s.takes_rest())
            && let Some(rest) = rest_after(toks, &p, d)
        {
            let key = slot.key();
            let mut a = args.clone();
            // `new` takes the first word as the name and the rest as the idea.
            if *slot == Slot::Idea && spec.takes(Slot::Name) && !a.contains_key("name") {
                let (name, idea) = rest.split_once(' ').unwrap_or((rest.as_str(), ""));
                a.insert("name".into(), name.trim_end_matches([':', ',', '.']).to_string());
                if !idea.trim().is_empty() {
                    a.insert(key.into(), idea.trim().to_string());
                }
            } else {
                a.insert(key.into(), rest);
            }
            if best.0 < 1.0 {
                best = (1.0, true);
                args = a;
            }
            continue;
        }
        let matched: f64 = p.iter().map(|pw| left.iter().map(|w| similar(pw, w)).fold(0.0, f64::max)).sum();
        let s = matched / p.len().max(left.len()) as f64;
        let exact = p.len() == left.len() && p.iter().all(|pw| left.contains(pw));
        if s > best.0 || (s == best.0 && exact) {
            best = (s, exact);
        }
    }
    let bonus = if ctx.place.view.is_some_and(|v| spec.views.contains(&v)) { VIEW_BONUS } else { 0.0 };
    let score = if best.0 > 0.0 { best.0 + bonus - MISFIT * misfit as f64 } else { 0.0 };
    Scored { action: spec, score, exact: best.1 && misfit == 0, args }
}

/// The words of a request that are left after its details: the form that the alias memory keeps.
pub fn key(text: &str, products: &[String], sessions: &[Known]) -> String {
    let toks = tokens(text);
    let d = details(&toks, products, sessions);
    left_words(&toks, &d).join(" ")
}

fn left_words(toks: &[Token], d: &Details) -> Vec<String> {
    toks.iter().enumerate().filter(|(i, t)| !d.used.contains(i) && !FILLER.contains(&t.norm.as_str())).map(|(_, t)| t.norm.clone()).collect()
}

/// Finds the action for a request: an alias first, then whole phrases, then the fuzzy match.
pub fn find(text: &str, ctx: &Ctx) -> Match {
    let toks = tokens(text);
    let d = details(&toks, ctx.products, ctx.sessions);
    let left = left_words(&toks, &d);
    // The alias memory: a text that the founder confirmed before. It never counts as exact, so
    // it never skips a confirmation.
    let key = left.join(" ");
    if !key.is_empty()
        && let Some(spec) = ctx.aliases.iter().find(|(t, _)| *t == key).and_then(|(_, name)| super::registry::find(name))
    {
        let (args, _) = fill(spec, &d, ctx.place);
        let s = Scored { action: spec, score: 1.0, exact: false, args };
        return if (ctx.allowed)(spec) { Match::One(s) } else { Match::Unreachable(s) };
    }
    if left.is_empty() {
        return Match::None;
    }
    let question = is_question(text);
    let mut all: Vec<Scored> = ACTIONS.iter().map(|spec| score(spec, &toks, &d, &left, ctx)).filter(|s| s.score > 0.0).collect();
    // A question becomes an action only by a whole phrase.
    if question {
        all.retain(|s| s.exact);
    }
    all.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.exact.cmp(&a.exact)));
    let reachable: Vec<Scored> = all.iter().filter(|s| (ctx.allowed)(s.action)).cloned().collect();
    // An action that this path can't run wins only to say why: a session from Telegram or the
    // build shell, or an action at the computer from Telegram. A dashboard window from the build
    // shell does not: the sorting call may still find what was meant.
    if let Some(top) = all.first()
        && !(ctx.allowed)(top.action)
        && top.action.reach != super::registry::Reach::Window
        && top.score >= TAKE
        && reachable.first().is_none_or(|r| top.score - r.score >= MARGIN)
    {
        return Match::Unreachable(top.clone());
    }
    // Two actions with the same whole phrase: the open window's own action wins.
    if let [one, two, ..] = reachable.as_slice()
        && one.exact
        && two.exact
        && one.score > two.score
    {
        return Match::One(one.clone());
    }
    match reachable.as_slice() {
        [] => Match::None,
        [one, ..] if one.score >= TAKE && reachable.get(1).is_none_or(|next| one.score - next.score >= MARGIN) => Match::One(one.clone()),
        [one, two, ..] if two.score >= CLOSE && one.score - two.score < MARGIN => {
            let close: Vec<Scored> = reachable.iter().take_while(|s| s.score >= CLOSE && one.score - s.score < MARGIN).take(3).cloned().collect();
            Match::Choose(close)
        }
        _ => Match::None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::View;
    use super::*;

    fn sessions() -> Vec<Known> {
        vec![
            Known { id: "1fe6aa00-0000".into(), name: "Fix the flaky login test".into(), project: "jazari".into(), ..Default::default() },
            Known { id: "77bb0000-0000".into(), name: "Dark mode settings".into(), project: "web".into(), ..Default::default() },
        ]
    }

    fn found(text: &str, view: View, telegram: bool) -> Match {
        let products = vec!["shop".to_string(), "notes".to_string()];
        let sessions = sessions();
        let place = Place { view: Some(view), session: Some("1fe6aa00-0000".into()), product: Some("shop".into()), task: Some(4) };
        let allowed = |a: &ActionSpec| !telegram || a.reach == super::super::registry::Reach::All;
        let ctx = Ctx { products: &products, sessions: &sessions, place: &place, allowed: &allowed, aliases: &[("zap".to_string(), "session.stop".to_string())] };
        find(text, &ctx)
    }

    fn one(text: &str, view: View) -> (String, Args, bool) {
        match found(text, view, false) {
            Match::One(s) => (s.action.name.to_string(), s.args, s.exact),
            other => panic!("{text:?}: {other:?}"),
        }
    }

    fn arg(args: &Args, k: &str) -> String {
        args.get(k).cloned().unwrap_or_default()
    }

    #[test]
    fn a_table_of_requests_and_their_actions() {
        let cases: &[(&str, View, &str)] = &[
            ("stop this", View::List, "session.stop"),
            ("end it", View::List, "session.stop"),
            ("kill this session", View::List, "session.stop"),
            ("interrupt it", View::List, "session.interrupt"),
            ("usage", View::List, "view.usage"),
            ("show usage", View::Build, "view.usage"),
            ("settings", View::List, "view.settings"),
            ("please pause", View::Build, "pause"),
            ("pause 2h", View::List, "pause"),
            ("pause the build work for 2h", View::List, "pause"),
            ("resume the work", View::Build, "resume"),
            ("continue work", View::Build, "resume"),
            ("approve 14", View::Build, "approve"),
            ("retry task 12", View::Build, "retry"),
            ("status", View::Build, "status"),
            ("turn alerts off", View::Settings, "alerts.off"),
            ("mute", View::List, "alerts.off"),
            ("sort by tokens", View::List, "list.sort"),
            ("show ended", View::List, "list.ended"),
            ("last reply", View::List, "session.reply"),
            ("free disk space", View::List, "view.disk"),
            ("help", View::List, "help"),
            ("open build", View::List, "view.build"),
            ("last week", View::Usage, "usage.period"),
            ("all time", View::Usage, "usage.period"),
            ("resync", View::Usage, "usage.resync"),
            ("free the caches", View::Disk, "disk.caches"),
            ("turn auto-clean off", View::Disk, "disk.auto"),
            ("stop the supervisor", View::Build, "supervisor.stop"),
            ("pause task 4", View::Build, "pause_task"),
            ("resume task 4", View::Build, "resume_task"),
            ("close the product notes", View::Build, "close"),
            ("start the supervisor", View::Build, "supervisor.start"),
            ("turn alerts on", View::Settings, "alerts.on"),
            ("plan max20", View::Settings, "plan"),
        ];
        for (text, view, want) in cases {
            assert_eq!(one(text, *view).0, *want, "{text:?}");
        }
    }

    #[test]
    fn typing_errors_and_synonyms_still_match() {
        assert_eq!(one("setings", View::List).0, "view.settings");
        assert_eq!(one("interupt this", View::List).0, "session.interrupt");
        assert_eq!(one("halt it", View::List).0, "session.stop");
        assert!(!one("halt it", View::List).2, "a synonym is not an exact match");
        assert!(one("stop this", View::List).2, "the same words are");
        assert_eq!(one("reesume", View::Build).0, "resume");
    }

    #[test]
    fn details_come_from_code() {
        let (_, a, _) = one("approve #14", View::Build);
        assert_eq!(arg(&a, "task"), "14");
        let (_, a, _) = one("pause for 2h", View::Build);
        assert_eq!(arg(&a, "duration"), "2h");
        let (name, a, _) = one("stop Dark mode settings", View::List);
        assert_eq!((name.as_str(), arg(&a, "session").as_str()), ("session.stop", "77bb0000-0000"));
        let (_, a, _) = one("stop 77bb", View::List);
        assert_eq!(arg(&a, "session"), "77bb0000-0000", "an id prefix names a session");
        let (_, a, _) = one("stop this", View::List);
        assert_eq!(arg(&a, "session"), "1fe6aa00-0000", "this is the selected session");
        let (_, a, _) = one("cancel this task", View::Build);
        assert_eq!(arg(&a, "task"), "4", "this is the selected task in Build");
        let (name, a, _) = one("add project ~/code/shop", View::Build);
        assert_eq!((name.as_str(), arg(&a, "path").as_str()), ("add", "~/code/shop"));
        let (_, a, _) = one("sort by tokens", View::List);
        assert_eq!(arg(&a, "sort"), "tokens");
        let (_, a, _) = one("autoanswer notes off", View::Build);
        assert_eq!((arg(&a, "product").as_str(), arg(&a, "switch").as_str()), ("notes", "off"));
    }

    #[test]
    fn free_text_after_a_phrase_fills_the_text() {
        let (name, a, _) = one("tell it run the whole suite before you push", View::List);
        assert_eq!((name.as_str(), arg(&a, "text").as_str()), ("session.message", "run the whole suite before you push"));
        assert_eq!(arg(&a, "session"), "1fe6aa00-0000");
        let (name, a, _) = one("new task shop Add rate limiting", View::Build);
        assert_eq!((name.as_str(), arg(&a, "product").as_str(), arg(&a, "text").as_str()), ("task", "shop", "Add rate limiting"));
        let (name, a, _) = one("new product notes2 A private notes app", View::Build);
        assert_eq!((name.as_str(), arg(&a, "name").as_str(), arg(&a, "idea").as_str()), ("new", "notes2", "A private notes app"));
        let (name, a, _) = one("start a new product called notes3: a private, end-to-end encrypted notes app", View::List);
        assert_eq!((name.as_str(), arg(&a, "name").as_str(), arg(&a, "idea").as_str()), ("new", "notes3", "a private, end-to-end encrypted notes app"));
        let (_, a, _) = one("tell it: don't push yet, run the suite!", View::List);
        assert_eq!(arg(&a, "text"), "don't push yet, run the suite!", "the text keeps its marks");
    }

    #[test]
    fn close_races_ask_and_question_words_never_act() {
        // `answer` is a build command and a session action: in a window that offers neither, jazari asks.
        assert!(matches!(found("answer", View::Usage, false), Match::Choose(ref c) if c.len() >= 2), "{:?}", found("answer", View::Usage, false));
        assert!(matches!(found("answer", View::Details, false), Match::One(ref s) if s.action.name == "session.answer"));
        assert!(matches!(found("answer", View::Build, false), Match::One(ref s) if s.action.name == "answer"));
        assert!(matches!(found("how do I stop a session?", View::List, false), Match::None));
        assert!(matches!(found("what is the status", View::Build, false), Match::None));
        assert!(matches!(found("bake me a cake", View::List, false), Match::None));
    }

    #[test]
    fn telegram_gets_the_session_action_as_unreachable() {
        assert!(matches!(found("stop this session", View::List, true), Match::Unreachable(ref s) if s.action.name == "session.stop"));
        assert!(matches!(found("pause 2h", View::List, true), Match::One(ref s) if s.action.name == "pause"));
    }

    #[test]
    fn a_saved_alias_matches_but_is_never_exact() {
        let Match::One(s) = found("zap it", View::List, false) else { panic!() };
        assert_eq!(s.action.name, "session.stop");
        assert!(!s.exact);
    }

    #[test]
    fn one_typo_is_one_edit_or_one_swap() {
        assert!(one_typo("settings", "setings") && one_typo("resume", "resmue") && one_typo("pause", "pausr"));
        assert!(!one_typo("abc", "abd"), "short words need the same letters");
        assert!(!one_typo("usage", "image"));
    }
}
