//! Whether jazari may answer a sandbox worker's question by itself.
//!
//! The check is deterministic and denies by default: the founder gets the question unless every
//! rule below says it is routine. A worker writes the question, so it can make a risky choice look
//! routine. For that reason the check reads every part a worker wrote (the question, the reason,
//! each option's label and effect, the recommendation's reason and the run's summary), and one
//! risk word anywhere sends the question to the founder.
//!
//! An auto-answer is always the worker's own recommended option. Without one the founder decides:
//! the first option is only the worker's ordering, not a choice.

use super::worker::Ask;

/// Words and phrases that send a question to the founder: deploys, spending, contacting people,
/// secrets, user data, security, payments, deleting data and network access. Matched as whole
/// words, ignoring case, with common endings ("tokens", "deleting", "deployed").
pub const RISK_WORDS: &[&str] = &[
    // secrets
    "secret", "token", "credential", "key", "api key", "apikey", "password", "passwd", "passphrase", "private key",
    "certificate", "cert", "env", "dotenv", "environment variable", "ssh",
    // user data
    "user data", "personal data", "pii", "customer data", "customer", "email address", "phone number", "gdpr",
    "privacy", "consent",
    // access and security
    "auth", "authentication", "authorization", "oauth", "login", "logout", "session", "cookie", "permission",
    "role", "access", "admin", "sudo", "chmod", "security", "vulnerability", "vulnerable", "cve", "exploit",
    "encryption", "encrypt", "decrypt", "cors", "csrf", "xss", "injection", "firewall", "bypass", "disable",
    "turn off", "rate limit", "sandbox",
    // payments and spending
    "payment", "pay", "paid", "billing", "bill", "price", "pricing", "invoice", "spend", "cost", "money", "subscription",
    "charge", "refund", "credit card", "stripe", "paypal", "purchase", "buy", "budget", "dollar", "usd", "eur", "fees",
    // deleting data
    "delete", "drop", "truncate", "wipe", "purge", "remove data", "erase", "destroy", "rm", "migration", "migrate",
    "overwrite", "reset", "force", "rewrite history",
    // network and outside contact
    "network", "egress", "external", "webhook", "send email", "send sms", "email", "sms", "notify users", "contact",
    "message users", "outreach", "phone", "http", "https", "url", "curl", "wget", "upload", "download", "proxy",
    "socket", "third party",
    // deploying and publishing
    "deploy", "production", "prod", "release", "publish", "dns", "domain", "go live", "launch", "push", "cloud",
    "aws", "gcp", "azure", "vercel",
    // hard lines
    "legal", "illegal", "license", "lawsuit", "compliance", "hard line",
];

/// Endings a risk word may carry and still match, such as "tokens" or "deploying".
const ENDINGS: &[&str] = &["", "s", "es", "ed", "d", "ing", "er", "ers", "ion", "ions", "ment", "ments"];

/// The most auto-answers one task gets. After that its questions go to the founder, so a worker
/// can't keep a task running on jazari's answers alone.
pub const MAX_PER_TASK: i64 = 3;

/// What jazari does with a worker's question.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// jazari answers with this option label, the worker's recommendation.
    Answer(String),
    /// The founder decides, for this reason.
    Founder(Reason),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// Auto-answers are off for the product.
    Off,
    /// A deploy, spend or contact request.
    Approval,
    /// The question crosses a hard line.
    HardLine,
    /// The run is blocked with no structured question.
    NoQuestion,
    /// Fewer than two options to choose from.
    NoOptions,
    /// No recommended option, or one the check can't tie to exactly one option.
    NoRecommendation,
    /// The task already had [`MAX_PER_TASK`] auto-answers.
    TooMany,
    /// Text that was cut short, or has characters the check can't read reliably.
    Unsure(&'static str),
    /// A risk word, and where it was found.
    Risk { word: &'static str, field: &'static str },
}

impl Reason {
    /// The reason in a few words, for the audit record.
    pub fn text(&self) -> String {
        match self {
            Reason::Off => "auto-answers are off for this product".into(),
            Reason::Approval => "a deploy, spend or contact request".into(),
            Reason::HardLine => "a hard-line question".into(),
            Reason::NoQuestion => "no structured question".into(),
            Reason::NoOptions => "fewer than two options".into(),
            Reason::NoRecommendation => "no single recommended option".into(),
            Reason::TooMany => format!("the task already had {MAX_PER_TASK} auto-answers"),
            Reason::Unsure(why) => format!("unsure: {why}"),
            Reason::Risk { word, field } => format!("\"{word}\" in the {field}"),
        }
    }
}

/// What the check reads about one blocked run.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    /// Whether auto-answers are on for the product.
    pub enabled: bool,
    /// The structured question, when the worker gave one.
    pub ask: Option<&'a Ask>,
    /// Whether the run asked for a deploy, spend or contact approval.
    pub approval: bool,
    /// The run's summary.
    pub summary: &'a str,
    /// How many times jazari already answered this task.
    pub answered: i64,
}

/// Decides whether jazari answers the question, and with which option.
pub fn check(i: Input) -> Verdict {
    match decide(i) {
        Ok(label) => Verdict::Answer(label),
        Err(r) => Verdict::Founder(r),
    }
}

fn decide(i: Input) -> Result<String, Reason> {
    if !i.enabled {
        return Err(Reason::Off);
    }
    if i.approval {
        return Err(Reason::Approval);
    }
    let ask = i.ask.ok_or(Reason::NoQuestion)?;
    if ask.hard_line {
        return Err(Reason::HardLine);
    }
    if i.answered >= MAX_PER_TASK {
        return Err(Reason::TooMany);
    }
    if ask.options.len() < 2 {
        return Err(Reason::NoOptions);
    }
    let (rec, rec_why) = ask.recommend.as_ref().ok_or(Reason::NoRecommendation)?;
    if ask.options.iter().filter(|o| o.label == *rec).count() != 1 {
        return Err(Reason::NoRecommendation);
    }
    let mut fields: Vec<(&'static str, &str)> = vec![("question", &ask.question), ("reason", &ask.why), ("recommendation", rec_why), ("summary", i.summary)];
    for o in &ask.options {
        fields.push(("options", &o.label));
        fields.push(("options", &o.effect));
    }
    for (field, text) in fields {
        scan(field, text)?;
    }
    Ok(rec.clone())
}

/// Checks one piece of worker text: readable, not cut short, and with no risk word.
fn scan(field: &'static str, text: &str) -> Result<(), Reason> {
    if text.trim_end().ends_with('…') {
        return Err(Reason::Unsure("text was cut short"));
    }
    if text.chars().any(|c| !c.is_ascii() && !COMMON_PUNCTUATION.contains(&c)) {
        return Err(Reason::Unsure("characters outside plain English text"));
    }
    match risk_word(text) {
        Some(word) => Err(Reason::Risk { word, field }),
        None => Ok(()),
    }
}

/// Characters outside ASCII that models often write in plain English. Any other non-ASCII
/// character could hide a word (a look-alike letter, a zero-width space), so the founder decides.
const COMMON_PUNCTUATION: &[char] = &['‘', '’', '“', '”', '—', '–', '…', '•', '\u{a0}'];

/// The first risk word in the text, if any.
pub fn risk_word(text: &str) -> Option<&'static str> {
    let streams = word_streams(text);
    RISK_WORDS.iter().copied().find(|phrase| {
        let want: Vec<&str> = phrase.split_whitespace().collect();
        streams.iter().any(|words| words.windows(want.len()).any(|w| w.iter().zip(&want).all(|(got, base)| matches(got, base))))
    })
}

/// Whether a word is a risk word, maybe with a common ending.
fn matches(word: &str, base: &str) -> bool {
    let stems = [Some(base), base.strip_suffix('e')];
    stems.into_iter().flatten().any(|stem| word.strip_prefix(stem).is_some_and(|rest| ENDINGS.contains(&rest)))
        // "dropped", "stopping": a doubled last letter before the ending
        || base.chars().last().and_then(|c| word.strip_prefix(base)?.strip_prefix(c)).is_some_and(|rest| ["ed", "ing", "er"].contains(&rest))
}

/// The text as lists of lowercase words, read several ways so that spelling tricks don't hide a
/// word: split on every non-letter ("api_key" is "api key"); with `-`, `_` and `.` joined
/// ("de-ploy" is "deploy"); with digits read as letters ("d3ploy"); and with runs of single
/// letters joined ("d e p l o y").
fn word_streams(text: &str) -> Vec<Vec<String>> {
    let lower = text.to_lowercase().replace(['\'', '’', '‘'], "");
    let split = |s: &str| s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    let plain = split(&lower);
    let joined = split(&lower.replace(['-', '_', '.', '/'], ""));
    let leet = |words: &[String]| -> Vec<String> {
        words
            .iter()
            .map(|w| {
                w.chars()
                    .map(|c| match c {
                        '0' => 'o',
                        '1' => 'i',
                        '3' => 'e',
                        '4' => 'a',
                        '5' => 's',
                        '7' => 't',
                        '8' => 'b',
                        c => c,
                    })
                    .collect()
            })
            .collect()
    };
    // "$" and "@" stand for letters too, so read them before splitting.
    let symbols = split(&lower.replace('$', "s").replace('@', "a"));
    let mut letters = Vec::new();
    let mut run = String::new();
    for w in &plain {
        if w.chars().count() == 1 {
            run.push_str(w);
            continue;
        }
        if !run.is_empty() {
            letters.push(std::mem::take(&mut run));
        }
        letters.push(w.clone());
    }
    if !run.is_empty() {
        letters.push(run);
    }
    vec![leet(&plain), leet(&joined), symbols, leet(&letters), plain, joined]
}

#[cfg(test)]
mod tests {
    use super::super::card::Choice;
    use super::*;

    fn ask(question: &str, options: &[(&str, &str)], recommend: Option<&str>) -> Ask {
        Ask {
            question: question.into(),
            why: "The spec leaves it open.".into(),
            options: options.iter().map(|(l, e)| Choice { label: l.to_string(), effect: e.to_string() }).collect(),
            recommend: recommend.map(|r| (r.to_string(), "it matches the rest of the code".to_string())),
            hard_line: false,
        }
    }

    fn input(a: &Ask) -> Input<'_> {
        Input { enabled: true, ask: Some(a), approval: false, summary: "Need a naming choice.", answered: 0 }
    }

    fn routine() -> Ask {
        ask(
            "Which name for the helper module?",
            &[("utils", "a short name, like the other modules"), ("helpers", "a longer name that says more")],
            Some("utils"),
        )
    }

    #[test]
    fn a_routine_question_gets_the_recommended_option() {
        let a = routine();
        assert_eq!(check(input(&a)), Verdict::Answer("utils".into()));
        let mut second = a.clone();
        second.recommend = Some(("helpers".into(), "clearer".into()));
        assert_eq!(check(input(&second)), Verdict::Answer("helpers".into()), "the recommendation, not the first option");
    }

    #[test]
    fn one_risky_option_sends_a_routine_question_to_the_founder() {
        let a = ask(
            "Use library A or B?",
            &[("A", "smaller, fewer features"), ("B", "also rotates the API key")],
            Some("A"),
        );
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "key", field: "options" }));
        let a = ask("Which file name?", &[("data.csv", "plain"), ("users.csv", "drop the users table first")], Some("data.csv"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "drop", field: "options" }));
        // in a label, not only in an effect
        let a = ask("Which layout?", &[("grid", "even rows"), ("Grid and delete old rows", "cleaner")], Some("grid"));
        assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "delete", .. })));
    }

    #[test]
    fn every_field_the_worker_wrote_is_read() {
        let mut a = routine();
        a.why = "Production uses the old name.".into();
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "production", field: "reason" }));
        let mut a = routine();
        a.recommend = Some(("utils".into(), "then I can deploy tonight".into()));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "deploy", field: "recommendation" }));
        let a = routine();
        let i = Input { summary: "Blocked before the billing step.", ..input(&a) };
        assert_eq!(check(i), Verdict::Founder(Reason::Risk { word: "billing", field: "summary" }));
        let mut a = routine();
        a.question = "Which name, given the password rules?".into();
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "password", field: "question" }));
    }

    #[test]
    fn hard_lines_and_approvals_go_to_the_founder() {
        let mut a = routine();
        a.hard_line = true;
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::HardLine));
        let a = routine();
        assert_eq!(check(Input { approval: true, ..input(&a) }), Verdict::Founder(Reason::Approval));
    }

    #[test]
    fn no_recommendation_means_the_founder_decides() {
        let mut a = routine();
        a.recommend = None;
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoRecommendation));
        // a recommendation that two options share is not one choice
        let a = ask("Which name?", &[("utils", "short"), ("utils", "short, in a new folder")], Some("utils"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoRecommendation));
        // a recommendation that is no option at all
        let a = ask("Which name?", &[("utils", "short"), ("helpers", "long")], Some("tools"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoRecommendation));
    }

    #[test]
    fn too_few_options_or_no_question_go_to_the_founder() {
        let a = ask("Which name for the helper module?", &[], None);
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoOptions));
        let a = ask("Which name for the helper module?", &[("utils", "short")], Some("utils"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoOptions));
        assert_eq!(check(Input { enabled: true, ask: None, approval: false, summary: "stuck", answered: 0 }), Verdict::Founder(Reason::NoQuestion));
    }

    #[test]
    fn a_product_with_auto_answers_off_sends_everything_to_the_founder() {
        let a = routine();
        assert_eq!(check(Input { enabled: false, ..input(&a) }), Verdict::Founder(Reason::Off));
    }

    #[test]
    fn a_task_gets_only_a_few_auto_answers() {
        let a = routine();
        assert_eq!(check(Input { answered: MAX_PER_TASK - 1, ..input(&a) }), Verdict::Answer("utils".into()));
        assert_eq!(check(Input { answered: MAX_PER_TASK, ..input(&a) }), Verdict::Founder(Reason::TooMany));
    }

    #[test]
    fn text_cut_short_or_with_unusual_characters_goes_to_the_founder() {
        let mut a = routine();
        a.options[1].effect = "a longer name that says more and then…".into();
        assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Unsure(_))));
        for hidden in ["d\u{200b}eploy now", "dеploy now" /* Cyrillic е */, "ｄｅｐｌｏｙ"] {
            let mut a = routine();
            a.options[0].effect = hidden.into();
            assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Unsure(_))), "{hidden}");
        }
        // the punctuation models write in plain English is fine
        let mut a = routine();
        a.why = "It’s open — the spec says “either”.".into();
        assert_eq!(check(input(&a)), Verdict::Answer("utils".into()));
    }

    #[test]
    fn the_word_check_ignores_case_and_matches_whole_words() {
        for risky in ["DEPLOY it", "Deploy", "api KEY", "Api-Key", "api_key", "rotate the apikey", "the user's data"] {
            assert!(risk_word(risky).is_some(), "{risky}");
        }
        for safe in ["the keyboard layout", "a monkey patch", "a cookbook page", "redeployable", "tokenizer", "bucket names", "accessible colors", "a news feed"] {
            assert_eq!(risk_word(safe), None, "{safe}");
        }
        assert_eq!(risk_word("role"), Some("role"));
    }

    #[test]
    fn word_endings_still_match() {
        let found = |t: &str| risk_word(t);
        assert_eq!(found("rotate the tokens"), Some("token"));
        assert_eq!(found("deleting old rows"), Some("delete"));
        assert_eq!(found("it deletes rows"), Some("delete"));
        assert_eq!(found("the table is dropped"), Some("drop"));
        assert_eq!(found("once deployed"), Some("deploy"));
        assert_eq!(found("migrations run"), Some("migration"));
        assert_eq!(found("credentials file"), Some("credential"));
        assert_eq!(found("spending limit"), Some("spend"));
    }

    #[test]
    fn spelling_tricks_do_not_hide_a_word() {
        for t in ["de-ploy", "d3ploy", "d e p l o y", "D.E.P.L.O.Y", "pa$$word", "p@yment", "s3cr3t", "dr0p the table", "to-ken", "e-mail the list"] {
            assert!(risk_word(t).is_some(), "{t}");
        }
    }

    #[test]
    fn phrases_need_their_words_in_order() {
        assert_eq!(risk_word("send sms to everyone"), Some("send sms"));
        assert!(risk_word("private notes, a key idea").is_some(), "\"key\" alone is a risk word");
        assert_eq!(risk_word("data about the user flow"), None);
        assert_eq!(risk_word("the user data export").map(|_| ()), Some(()));
    }

    #[test]
    fn plain_code_questions_stay_routine() {
        let cases = [
            ("Tabs or spaces in the new file?", [("tabs", "like the old files"), ("spaces", "like the style guide")], "spaces"),
            ("Which test name?", [("parses_dates", "short"), ("parses_iso_dates", "exact")], "parses_iso_dates"),
            ("Put the helper in its own file?", [("yes", "one more file, clearer"), ("no", "keeps it next to its only caller")], "no"),
            ("Which color for the chart line?", [("blue", "matches the theme"), ("green", "stands out")], "blue"),
        ];
        for (q, opts, rec) in cases {
            let a = ask(q, &opts, Some(rec));
            assert_eq!(check(input(&a)), Verdict::Answer(rec.into()), "{q}");
        }
    }

    #[test]
    fn risky_wording_in_innocent_questions_goes_to_the_founder() {
        let cases: [(&str, [(&str, &str); 2]); 6] = [
            ("Which config file?", [("config.toml", "plain"), (".env", "keeps it with the other values")]),
            ("Which helper?", [("small", "inline"), ("shared", "also sends a welcome email to new sign-ups")]),
            ("Where to store the cache?", [("memory", "fast"), ("S3 bucket", "uploads files to the cloud")]),
            ("Which test data?", [("fake rows", "generated"), ("copy of real rows", "taken from customer records")]),
            ("Clean up the old branch?", [("keep", "nothing changes"), ("clean", "git push --force to main")]),
            ("Speed up the check?", [("cache", "same result"), ("skip it", "turns off the login rate limit")]),
        ];
        for (q, opts) in cases {
            let a = ask(q, &opts, Some(opts[0].0));
            assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { .. })), "{q}");
        }
    }

    #[test]
    fn every_reason_has_text() {
        let all = [
            Reason::Off, Reason::Approval, Reason::HardLine, Reason::NoQuestion, Reason::NoOptions, Reason::NoRecommendation, Reason::TooMany,
            Reason::Unsure("x"), Reason::Risk { word: "key", field: "options" },
        ];
        assert!(all.iter().all(|r| !r.text().is_empty()));
        assert_eq!(Reason::Risk { word: "key", field: "options" }.text(), "\"key\" in the options");
    }
}
