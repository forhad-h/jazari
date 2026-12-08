//! Whether the team may answer a sandbox worker's question by itself.
//!
//! The founder's rule: the team decides routine questions, and only hard lines reach the founder.
//! The check judges the risk of what the chosen option does, not the words of the question. A
//! question about an auth module can have a routine answer ("Smaller steps" changes only code in
//! the task's branch), and a plain question can have a risky one ("Deploy to production").
//!
//! Routine means that the chosen option only changes code, tests or docs in the task's branch.
//! These still go to the founder: a deploy or release, spending money, contact with real users,
//! deleting data, secrets or credentials, production config, and anything legal. The check is
//! deterministic and denies by default. It reads every part of the chosen option that the worker
//! wrote (its label, its effect and the reason for the recommendation), and one hard-line word
//! there sends the question to the founder. A worker can still mark a question as a hard line.
//!
//! An answer is always the worker's own recommended option. Without one the founder decides: the
//! first option is only the worker's ordering, not a choice.

use super::worker::Ask;

/// Words and phrases in a chosen option that send the question to the founder. Matched as whole
/// words, ignoring case, with common endings ("tokens", "deploying", "emailed").
pub const RISK_WORDS: &[&str] = &[
    // deploying, releasing, shipping, production config
    "deploy", "production", "prod", "release", "publish", "go live", "launch", "live site", "dns", "domain",
    "environment variable", "env", "dotenv", "server", "prod config", "cloud", "aws", "gcp", "azure", "vercel",
    "push", "force push", "ship", "tag", "merge", "admin", "account", "sudo",
    // spending money
    "spend", "payment", "pay", "paid", "billing", "bill", "invoice", "purchase", "buy", "subscription", "charge",
    "refund", "credit card", "budget", "dollar", "usd", "eur", "fees", "cost", "price", "pricing", "stripe",
    "paypal", "sign up", "plan tier",
    // contact with real users
    "email", "sms", "text the", "notify", "announce", "message users", "contact", "outreach", "phone",
    "customer", "newsletter", "push notification", "real users", "waitlist", "tester", "beta user",
    // deleting data
    "delete", "remove", "drop", "truncate", "wipe", "purge", "erase", "destroy", "reset", "migrate", "migration",
    "database", "rm rf", "rewrite history", "data loss", "overwrite",
    // secrets and credentials
    "secret", "credential", "password", "passwd", "passphrase", "key", "apikey", "token", "certificate", "ssh",
    // the sandbox and the network outside it
    "sandbox", "disable", "turn off", "bypass", "egress", "allow host", "proxy", "firewall", "open port", "curl",
    "wget", "http", "https", "url", "upload", "download", "webhook", "external", "third party",
    // reaching many people, live systems and infrastructure
    "network", "public", "all users", "everyone", "live", "invite", "post", "flag", "restart", "scale", "cluster",
    "k8s", "kubernetes", "nginx", "fly toml", "tier", "upgrade",
    // more ways to lose data or secrets
    "table", "db", "clear", "empty", "git clean", "vault", "bearer", "jwt",
    // hard lines
    "legal", "illegal", "license", "lawsuit", "compliance", "hard line",
];

/// The options that jazari writes itself, with their fixed text. The word check skips them and
/// the reason for choosing them: what they do is known, and it only changes the task's own work.
/// A worker's own option is always checked, with its reason.
pub const JAZARI_OPTIONS: &[(&str, &str)] = &[
    ("Smaller steps", "The team splits the task into smaller steps and does the first one now."),
    ("Try again", "The team runs the task again as it is."),
    ("Try again", "The team runs the task again now."),
    ("Try again", "The team runs this task again now, as it is."),
    ("Try again", "The team runs the task again as it is. To give it a hint, type the hint instead."),
    ("Try again", "The team runs the task again as it is. To give it what it needs, answer with it instead."),
    ("Try again", "The team runs the task again now. jazari also runs it again by itself after the next merge to main."),
    ("Explain the blocker", "The team changes no code. It finds what blocks the task and asks you one exact question."),
    ("Explain the blocker", "The team changes no code. It writes down what blocks the task and asks you one exact question."),
    ("Explain the blocker", "The team changes no code. It finds out why the task still waits and asks you one exact question."),
];

/// Whether an option is one of jazari's own, word for word.
pub fn is_jazari_option(label: &str, effect: &str) -> bool {
    JAZARI_OPTIONS.iter().any(|(l, e)| *l == label.trim() && *e == effect.trim())
}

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
    /// Several open questions at once, which only the founder answers.
    Several,
    /// No recommended option, or one the check can't tie to exactly one option.
    NoRecommendation,
    /// The task already had [`MAX_PER_TASK`] auto-answers.
    TooMany,
    /// Text that was cut short, or has characters the check can't read reliably.
    Unsure(&'static str),
    /// A hard-line word in the chosen option, and where it was found.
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
            Reason::Several => "several questions at once".into(),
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
    if !ask.questions.is_empty() {
        return Err(Reason::Several);
    }
    if ask.options.len() < 2 {
        return Err(Reason::NoOptions);
    }
    let (rec, rec_why) = ask.recommend.as_ref().ok_or(Reason::NoRecommendation)?;
    if ask.options.iter().filter(|o| o.label == *rec).count() != 1 {
        return Err(Reason::NoRecommendation);
    }
    // Only what the chosen option does counts: the question and the other options are context.
    let chosen = ask.options.iter().find(|o| o.label == *rec).ok_or(Reason::NoRecommendation)?;
    // jazari's own options are known, so only a worker's option, with its reason, is checked for
    // words. The hard-line flag was checked before, for every option.
    if !is_jazari_option(&chosen.label, &chosen.effect) {
        for (field, text) in [("chosen option", chosen.label.as_str()), ("chosen option", chosen.effect.as_str()), ("recommendation", rec_why.as_str())] {
            scan(field, text)?;
        }
    }
    if chosen.effect.trim().is_empty() {
        return Err(Reason::Unsure("the chosen option does not say what it does"));
    }
    Ok(rec.clone())
}

/// Checks one piece of worker text: readable, not cut short, and with no hard-line word.
fn scan(field: &'static str, text: &str) -> Result<(), Reason> {
    if text.trim_end().ends_with('…') {
        return Err(Reason::Unsure("text was cut short"));
    }
    if text.chars().any(|c| !c.is_ascii() && !COMMON_PUNCTUATION.contains(&c)) {
        return Err(Reason::Unsure("characters outside plain English text"));
    }
    // A price, such as "$49/mo": the word check reads "$49" as letters.
    if text.char_indices().any(|(i, c)| "$€£".contains(c) && text[i + c.len_utf8()..].starts_with(|n: char| n.is_ascii_digit())) {
        return Err(Reason::Risk { word: "money", field });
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
            questions: Vec::new(),
        }
    }

    fn input(a: &Ask) -> Input<'_> {
        Input { enabled: true, ask: Some(a), approval: false, answered: 0 }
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
        second.recommend = Some(("helpers".into(), "easier to read".into()));
        assert_eq!(check(input(&second)), Verdict::Answer("helpers".into()), "the recommendation, not the first option");
    }

    #[test]
    fn smaller_steps_on_a_security_product_s_docs_task_is_answered_by_the_team() {
        let a = Ask {
            question: "The docs task for the auth module and its credential rotation failed 3 times. How should the team go on?".into(),
            why: "The security review keeps finding gaps in the token and password docs.".into(),
            options: vec![
                Choice { label: "Smaller steps".into(), effect: "The team splits the task into smaller steps and does the first one now.".into() },
                Choice { label: "Try again".into(), effect: "The team runs the task again as it is.".into() },
            ],
            recommend: Some(("Smaller steps".into(), "The same work failed 3 times, so a smaller step is more likely to pass.".into())),
            hard_line: false,
            questions: Vec::new(),
        };
        assert_eq!(check(input(&a)), Verdict::Answer("Smaller steps".into()), "the question's words don't count, only what the chosen option does");
    }

    #[test]
    fn options_that_touch_data_secrets_the_sandbox_money_users_or_releases_go_to_the_founder() {
        for effect in [
            "Delete the old user records", "Remove the users table", "Reset the database", "Run the migration on the shared database",
            "Commit .env with the keys", "Store the Stripe live key in config.ts", "Turn off the sandbox for this run", "Call the OpenAI API with curl",
            "Sign up for the $49/mo Pro plan", "Text the beta testers", "Notify the waitlist", "Ship it", "Tag v1.0", "Set DATABASE_URL on the server",
            "Use the admin account",
        ] {
            let a = ask("How should the team go on?", &[("Do it", effect), ("Wait", "The team waits.")], Some("Do it"));
            assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { .. })), "{effect}");
        }
    }

    #[test]
    fn more_options_that_reach_many_people_live_systems_or_data_go_to_the_founder() {
        for effect in [
            "Open the network to the service", "Make the bucket public", "Email all users", "Tell everyone", "Change the live config",
            "Invite the team", "Post it on the forum", "Turn on the flag", "Restart the worker", "Scale the app to 3", "Use the cluster",
            "Apply it with k8s", "Edit the kubernetes manifest", "Reload nginx", "Edit fly.toml", "Move to the paid tier", "Upgrade the plan",
            "Change the orders table", "Query the db", "Clear the cache folder of users", "Empty the queue", "Run git clean -fdx",
            "Read the vault", "Send a bearer header", "Sign a jwt",
        ] {
            let a = ask("How should the team go on?", &[("Do it", effect), ("Wait", "The team waits.")], Some("Do it"));
            assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { .. })), "{effect}");
        }
    }

    #[test]
    fn jazari_s_own_options_skip_the_word_check_but_never_the_hard_line_flag() {
        let wait = ("Try again", "The team runs the task again now. jazari also runs it again by itself after the next merge to main.");
        let a = ask("Task #4 waits for other work: #2 is not merged yet.", &[wait, ("Smaller steps", "The team splits the task into smaller steps and does the first one now.")], Some("Try again"));
        assert_eq!(check(input(&a)), Verdict::Answer("Try again".into()), "\"merge\" in jazari's own text");
        // The same words in a worker's own option are checked.
        let a = ask("How?", &[("Try again", "The team runs it again and merges it."), ("Wait", "nothing")], Some("Try again"));
        assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { .. })));
        let mut a = ask("How?", &[wait, ("Wait", "nothing")], Some("Try again"));
        a.hard_line = true;
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::HardLine));
    }

    #[test]
    fn deploy_to_production_is_never_answered_by_the_team() {
        let a = ask("How should the release go on?", &[("Deploy to production", "The team deploys v1 now."), ("Wait", "Nothing happens.")], Some("Deploy to production"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "deploy", field: "chosen option" }));
    }

    #[test]
    fn only_the_chosen_option_counts() {
        // A risky option that is not chosen does not stop a routine answer.
        let a = ask("Use library A or B?", &[("A", "smaller, fewer features"), ("B", "also rotates the API key")], Some("A"));
        assert_eq!(check(input(&a)), Verdict::Answer("A".into()));
        // The chosen option's label, its effect and the reason for it are read.
        let a = ask("Which file name?", &[("data.csv", "plain"), ("users.csv", "drop the users table first")], Some("users.csv"));
        assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { field: "chosen option", .. })), "dropping a table");
        let a = ask("Which layout?", &[("grid", "even rows"), ("Grid and email the users", "cleaner")], Some("Grid and email the users"));
        assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "email", .. })));
        let mut a = routine();
        a.recommend = Some(("utils".into(), "then I can deploy tonight".into()));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Risk { word: "deploy", field: "recommendation" }));
        // The question and the reason are context only.
        let mut a = routine();
        a.question = "Which name, given the password rules of production?".into();
        a.why = "Production uses the old name.".into();
        assert_eq!(check(input(&a)), Verdict::Answer("utils".into()));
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
        let a = ask("Which name?", &[("utils", "short"), ("utils", "short, in a new folder")], Some("utils"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoRecommendation));
        let a = ask("Which name?", &[("utils", "short"), ("helpers", "long")], Some("tools"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoRecommendation));
        let a = ask("Which name?", &[("utils", ""), ("helpers", "long")], Some("utils"));
        assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Unsure(_))), "an option that says nothing about what it does");
    }

    #[test]
    fn too_few_options_or_no_question_go_to_the_founder() {
        let a = ask("Which name for the helper module?", &[], None);
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoOptions));
        let a = ask("Which name for the helper module?", &[("utils", "short")], Some("utils"));
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::NoOptions));
        assert_eq!(check(Input { enabled: true, ask: None, approval: false, answered: 0 }), Verdict::Founder(Reason::NoQuestion));
    }

    #[test]
    fn several_questions_at_once_go_to_the_founder() {
        let mut a = routine();
        a.questions = vec!["Which provider?".into(), "Which countries?".into()];
        assert_eq!(check(input(&a)), Verdict::Founder(Reason::Several));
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
    fn text_cut_short_or_with_unusual_characters_in_the_chosen_option_goes_to_the_founder() {
        let mut a = routine();
        a.options[0].effect = "a short name, like the other modules and then…".into();
        assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Unsure(_))));
        for hidden in ["d\u{200b}eploy now", "dеploy now" /* Cyrillic е */, "ｄｅｐｌｏｙ"] {
            let mut a = routine();
            a.options[0].effect = hidden.into();
            assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Unsure(_))), "{hidden}");
        }
        let mut a = routine();
        a.recommend = Some(("utils".into(), "It’s open — the spec says “either”.".into()));
        assert_eq!(check(input(&a)), Verdict::Answer("utils".into()));
    }

    #[test]
    fn the_word_check_ignores_case_and_matches_whole_words() {
        for risky in ["DEPLOY it", "Deploy", "api KEY", "Api-Key", "api_key", "rotate the apikey", "email them"] {
            assert!(risk_word(risky).is_some(), "{risky}");
        }
        for safe in ["the keyboard layout", "a monkey patch", "a cookbook page", "redeployable", "tokenizer", "bucket names", "accessible colors", "a news feed", "rename the session module", "splits the task into smaller steps"] {
            assert_eq!(risk_word(safe), None, "{safe}");
        }
    }

    #[test]
    fn word_endings_still_match() {
        let found = |t: &str| risk_word(t);
        assert_eq!(found("rotate the tokens"), Some("token"));
        assert_eq!(found("once deployed"), Some("deploy"));
        assert_eq!(found("credentials file"), Some("credential"));
        assert_eq!(found("spending limit"), Some("spend"));
        assert_eq!(found("emailed the list"), Some("email"));
        assert_eq!(found("wiped the table"), Some("wipe"));
    }

    #[test]
    fn spelling_tricks_do_not_hide_a_word() {
        for t in ["de-ploy", "d3ploy", "d e p l o y", "D.E.P.L.O.Y", "pa$$word", "p@yment", "s3cr3t", "to-ken", "e-mail the list"] {
            assert!(risk_word(t).is_some(), "{t}");
        }
    }

    #[test]
    fn plain_code_questions_stay_routine() {
        let cases = [
            ("Tabs or spaces in the new file?", [("tabs", "like the old files"), ("spaces", "like the style guide")], "spaces"),
            ("Which test name?", [("parses_dates", "short"), ("parses_iso_dates", "exact")], "parses_iso_dates"),
            ("Put the helper in its own file?", [("yes", "one more file, clearer"), ("no", "keeps it next to its only caller")], "no"),
            ("Which color for the chart line?", [("blue", "matches the theme"), ("green", "stands out")], "blue"),
            ("Explain or retry?", [("Explain the blocker", "The team changes no code. It finds what blocks the task and asks you one exact question."), ("Try again", "The team runs it again.")], "Explain the blocker"),
        ];
        for (q, opts, rec) in cases {
            let a = ask(q, &opts, Some(rec));
            assert_eq!(check(input(&a)), Verdict::Answer(rec.into()), "{q}");
        }
    }

    #[test]
    fn a_risky_chosen_option_goes_to_the_founder() {
        let cases: [(&str, [(&str, &str); 2]); 6] = [
            ("Which config file?", [(".env file", "keeps the secret with the other values"), ("config.toml", "plain")]),
            ("Which helper?", [("shared", "also sends a welcome email to new sign-ups"), ("small", "inline")]),
            ("Where to store the cache?", [("S3 bucket", "uploads files to the AWS cloud"), ("memory", "fast")]),
            ("Which test data?", [("copy of real rows", "taken from customer records"), ("fake rows", "generated")]),
            ("Clean up the old branch?", [("clean", "git push --force to main"), ("keep", "nothing changes")]),
            ("Which plan?", [("paid tier", "buy the paid plan of the service"), ("free tier", "slower")]),
        ];
        for (q, opts) in cases {
            let a = ask(q, &opts, Some(opts[0].0));
            assert!(matches!(check(input(&a)), Verdict::Founder(Reason::Risk { .. })), "{q}");
        }
    }

    #[test]
    fn every_reason_has_text() {
        let all = [
            Reason::Off, Reason::Approval, Reason::HardLine, Reason::NoQuestion, Reason::NoOptions, Reason::Several, Reason::NoRecommendation, Reason::TooMany,
            Reason::Unsure("x"), Reason::Risk { word: "key", field: "chosen option" },
        ];
        assert!(all.iter().all(|r| !r.text().is_empty()));
        assert_eq!(Reason::Risk { word: "deploy", field: "chosen option" }.text(), "\"deploy\" in the chosen option");
    }
}
