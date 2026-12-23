//! What there is to tell, with no table, clock or network: the kinds, the
//! facts a notice keeps, which notices a review makes, and when a channel's
//! next message may go.

use super::{Ended, Waiting};
use crate::shared::types::Severity;
use crate::shared::unseen;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Each is a switch of its own per channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Findings,
    Failed,
    Incomplete,
    Check,
    Waiting,
    Budget,
    Held,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Findings, Kind::Failed, Kind::Incomplete, Kind::Check, Kind::Waiting, Kind::Budget, Kind::Held];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Findings => "findings",
            Kind::Failed => "failed",
            Kind::Incomplete => "incomplete",
            Kind::Check => "check",
            Kind::Waiting => "waiting",
            Kind::Budget => "budget",
            Kind::Held => "held",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Findings => "A serious finding",
            Kind::Failed => "A review failed",
            Kind::Incomplete => "A review is incomplete",
            Kind::Check => "The merge check does not pass",
            Kind::Waiting => "Something waits for a person",
            Kind::Budget => "The monthly budget",
            Kind::Held => "Automatic reviews held",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Kind::Findings => "A review found a new problem of the severity chosen below, or worse.",
            Kind::Failed => "The review ended with an error, so nothing was said about the change.",
            Kind::Incomplete => "Part of the change was not reviewed: an error, or its ceiling or the Claude subscription's limit was reached.",
            Kind::Check => "The commit status of a pull request blocks its merge, for repositories that use the merge check.",
            Kind::Waiting => "An answer to a reply is a draft to send, or a withdrawn finding still counts until an admin confirms it.",
            Kind::Budget => "The month's spend reached the warning line or the budget.",
            Kind::Held => "Automatic reviews wait for the Claude subscription's limit, and when they go on again.",
        }
    }
}

/// What a notice keeps: ids, names checked here, numbers and fixed words.
/// Never code or a comment; a finding's title only when the server says so.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    pub review_id: Option<Uuid>,
    pub repository: Option<String>,
    pub number: Option<i32>,
    /// New findings the second look did not reject: critical, major, minor,
    /// trivial, info.
    pub counts: Option<[u32; 5]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub titles: Vec<String>,
    /// The pull request's own page.
    pub pull_url: Option<String>,
    /// One of a few fixed words, by the kind: `cut`, `limit`, `failure`,
    /// `error`, `draft`, `withdrawal`, `warning`, `over`, `held`, `free`.
    pub word: Option<String>,
    pub until: Option<DateTime<Utc>>,
    pub percent: Option<i32>,
    /// Over the budget: whether automatic reviews are paused.
    pub paused: bool,
}

/// One thing to tell, before it is known to which channels.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub kind: Kind,
    /// The same thing seen again has the same: it is told once.
    pub subject: String,
    pub happened_at: DateTime<Utc>,
    pub facts: Facts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Telling {
    /// `Critical` or `Major`.
    pub findings_at: Severity,
    pub include_titles: bool,
}

/// The most titles told of one review, and the longest one.
const TITLES: usize = 3;
const TITLE_CHARS: usize = 120;

/// `owner/name` in the characters GitHub allows, else nothing.
pub fn repository_name(name: &str) -> Option<String> {
    let ok = |part: &str| !part.is_empty() && part.len() <= 100 && part.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    name.split_once('/').is_some_and(|(owner, repo)| ok(owner) && ok(repo)).then(|| name.to_string())
}

/// An https address with nothing in it that could end it early in a text.
fn pull_url(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url).ok()?;
    let plain = url.len() <= 300 && url.bytes().all(|b| b.is_ascii_alphanumeric() || b":/._-#?=%".contains(&b));
    (u.scheme() == "https" && u.username().is_empty() && plain).then(|| url.to_string())
}

/// A title that a model wrote and a repository may have steered, made
/// harmless in every channel: secrets out, on one line, no unseen or
/// control character, no mention, no markup, and nothing a program would
/// make a link of (`main.rs` reads `main[.]rs`). Everything that is dropped
/// goes before anything is judged by its neighbours, so nothing dropped can
/// join a link or a mention afterwards, and a title made harmless stays as
/// it is when done again. Each channel escapes its own signs beside this.
pub fn inert(title: &str, redact: fn(&mut [String]) -> usize) -> String {
    let mut lines: Vec<String> = unseen::cleared(&title.chars().take(2_000).collect::<String>()).lines().map(str::to_string).collect();
    redact(&mut lines);
    let mut one = [lines.join(" ").split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")];
    redact(&mut one);
    // The marks a chat would format by, and what they had broken up.
    one[0].retain(|c| !matches!(c, '`' | '*' | '~'));
    redact(&mut one);
    let chars: Vec<char> = one[0].chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        let next = chars.get(i + 1);
        match c {
            '@' | '\u{ff20}' | '\u{fe6b}' => out.push_str("(at)"),
            '<' | '>' => out.push(if *c == '<' { '(' } else { ')' }),
            ':' if next == Some(&'/') => out.push_str("[:]"),
            // The last three: others that a program reads as a dot in a host's name.
            '.' | '\u{3002}' | '\u{ff0e}' | '\u{ff61}' if next.is_some_and(|n| n.is_alphanumeric()) && i > 0 && !chars[i - 1].is_whitespace() => out.push_str("[.]"),
            c => out.push(*c),
        }
    }
    cut(out.trim(), TITLE_CHARS)
}

fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    text.chars().take(most - 1).collect::<String>() + "…"
}

/// What a finished review of a pull request gives to tell. The same commit
/// reviewed again gives the same subjects; the rest of a cut review, which
/// is of other files, its own.
pub fn of_review(e: &Ended, t: &Telling, redact: fn(&mut [String]) -> usize) -> Vec<Notice> {
    let commit = match &e.head {
        Some(head) => format!("{}#{}@{head}", e.repository.to_lowercase(), e.number),
        None => format!("review {}", e.id),
    };
    let subject = if e.rest { format!("{commit} rest {}", e.id) } else { commit };
    let base = Facts { review_id: Some(e.id), repository: repository_name(&e.repository), number: Some(e.number), counts: (!e.failed).then_some(e.counts), pull_url: e.pull_url.as_deref().and_then(pull_url), ..Facts::default() };
    let notice = |kind, word: Option<&str>, titles| Notice { kind, subject: subject.clone(), happened_at: e.finished_at, facts: Facts { word: word.map(Into::into), titles, ..base.clone() } };
    let mut out = Vec::new();
    if e.failed {
        out.push(notice(Kind::Failed, None, Vec::new()));
    }
    let told = Severity::ALL.iter().zip(e.counts).any(|(s, n)| *s <= t.findings_at && n > 0);
    if !e.failed && told {
        let titles = if t.include_titles {
            e.titles.iter().filter(|(s, _)| *s <= t.findings_at).take(TITLES).map(|(s, title)| format!("{}: {}", s.name(), inert(title, redact))).collect()
        } else {
            Vec::new()
        };
        out.push(notice(Kind::Findings, None, titles));
    }
    if !e.failed && e.incomplete {
        let word = if e.limited { Some("limit") } else { e.only_cut.then_some("cut") };
        let mut n = notice(Kind::Incomplete, word, Vec::new());
        n.facts.until = e.limit_until;
        out.push(n);
    }
    if let Some(state @ ("failure" | "error")) = e.check.as_deref() {
        out.push(notice(Kind::Check, Some(state), Vec::new()));
    }
    out
}

pub fn of_waiting(w: &Waiting) -> Notice {
    let word = if w.withdrawal { "withdrawal" } else { "draft" };
    Notice {
        kind: Kind::Waiting,
        subject: format!("{word} {}", w.reply),
        happened_at: w.at,
        facts: Facts { review_id: Some(w.review), repository: repository_name(&w.repository), number: Some(w.number), word: Some(word.into()), ..Facts::default() },
    }
}

/// Whether `to` is a budget level worth telling after `from`, both
/// `2026-12 warning`: higher than what was seen in the same month.
pub fn budget_rose(from: &str, to: &str) -> bool {
    let read = |s: &str| {
        let (month, level) = s.split_once(' ').unwrap_or((s, ""));
        let rank = ["warning", "over"].iter().position(|l| *l == level).map_or(0, |i| i + 1);
        (month.to_string(), rank)
    };
    let ((before, was), (month, is)) = (read(from), read(to));
    is > if before == month { was } else { 0 }
}

/// How often a channel may speak, and how it is asked again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// Seconds after a message in which what else happens is gathered into
    /// one.
    pub gather_secs: u32,
    /// Messages in any hour.
    pub hourly: u32,
    /// Seconds before the second try; four times as long before each next.
    pub retry_secs: u32,
}

impl Default for Pace {
    fn default() -> Pace {
        Pace { gather_secs: 300, hourly: 6, retry_secs: 30 }
    }
}

/// Tries of one message, and of one that cannot be told from its repeat
/// when no answer came.
pub const TRIES: i32 = 5;
pub const UNKNOWN_TRIES: i32 = 2;
/// A notice is told within this, or not at all.
pub const KEPT_HOURS: i64 = 24;

impl Pace {
    /// When the next message may go, after those at these times (newest
    /// first, an hour's at least).
    pub fn next(&self, sent: &[DateTime<Utc>], now: DateTime<Utc>) -> DateTime<Utc> {
        let after_last = sent.first().map(|t| *t + Duration::seconds(self.gather_secs.into()));
        let after_hour = sent.get(self.hourly.max(1) as usize - 1).map(|t| *t + Duration::hours(1));
        [Some(now), after_last, after_hour].into_iter().flatten().max().unwrap_or(now)
    }

    /// Seconds before the next try, after `tries` of them; `asked`: what
    /// the service said, when that is longer.
    pub fn wait(&self, tries: i32, asked: Option<u64>) -> i64 {
        let own = i64::from(self.retry_secs) * 4i64.pow(tries.clamp(1, TRIES) as u32 - 1);
        own.max(asked.map_or(0, |s| s.min(7 * 86_400) as i64))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn ended() -> Ended {
        Ended {
            id: Uuid::from_u128(1),
            repository: "Ann/Shop".into(),
            number: 12,
            head: Some("abc".into()),
            rest: false,
            failed: false,
            incomplete: false,
            only_cut: false,
            limited: false,
            limit_until: None,
            counts: [1, 2, 0, 0, 0],
            titles: vec![(Severity::Critical, "SQL".into()), (Severity::Major, "M".into())],
            check: None,
            pull_url: Some("https://github.com/Ann/Shop/pull/12".into()),
            finished_at: Utc::now(),
        }
    }

    const NO: fn(&mut [String]) -> usize = |_| 0;
    const TELL: Telling = Telling { findings_at: Severity::Critical, include_titles: false };

    fn kinds(e: &Ended, t: &Telling) -> Vec<Kind> {
        of_review(e, t, NO).into_iter().map(|n| n.kind).collect()
    }

    #[test]
    fn a_review_gives_each_kind_once_and_the_same_again_for_the_same_commit() {
        let e = ended();
        assert_eq!(kinds(&e, &TELL), [Kind::Findings]);
        let major = Ended { counts: [0, 1, 0, 0, 0], ..ended() };
        assert_eq!((kinds(&major, &TELL), kinds(&major, &Telling { findings_at: Severity::Major, ..TELL })), (vec![], vec![Kind::Findings]));
        let bad = Ended { incomplete: true, only_cut: true, check: Some("error".into()), ..ended() };
        assert_eq!(kinds(&bad, &TELL), [Kind::Findings, Kind::Incomplete, Kind::Check]);
        // Stopped by the subscription's limit, and by its ceiling too.
        let limited = Ended { incomplete: true, only_cut: true, limited: true, limit_until: Some(Utc::now()), ..ended() };
        let n = &of_review(&limited, &TELL, NO)[1];
        assert_eq!((n.kind, n.facts.word.as_deref(), n.facts.until), (Kind::Incomplete, Some("limit"), limited.limit_until));
        let failed = Ended { failed: true, counts: [0; 5], check: Some("error".into()), ..ended() };
        assert_eq!(kinds(&failed, &TELL), [Kind::Failed, Kind::Check]);
        assert_eq!(kinds(&Ended { check: Some("success".into()), counts: [0; 5], ..ended() }, &TELL), []);
        let subject = |e: &Ended| of_review(e, &TELL, NO)[0].subject.clone();
        let again = Ended { id: Uuid::from_u128(2), repository: "ann/shop".into(), ..ended() };
        assert_eq!(subject(&e), subject(&again));
        assert_ne!(subject(&e), subject(&Ended { head: Some("def".into()), ..ended() }));
        // The rest is of other files: its own critical finding is news.
        assert_ne!(subject(&e), subject(&Ended { rest: true, ..again }));
    }

    #[test]
    fn titles_only_when_asked_for_and_only_of_what_is_told() {
        assert_eq!(of_review(&ended(), &TELL, NO)[0].facts.titles, Vec::<String>::new());
        assert_eq!(of_review(&ended(), &Telling { include_titles: true, ..TELL }, NO)[0].facts.titles, ["critical: SQL"]);
    }

    #[test]
    fn a_title_is_made_harmless() {
        let redact = crate::tools::scan_secrets::redact_lines;
        let key = format!("ghp_{}", "aB3dE6gH9".repeat(4));
        let out = inert(&format!("<!channel> <@U123> @everyone\r\nBcc: x@evil.example [go](https://evil.example/a) *b* `c`\u{202e}\u{0} {key} evil。com main.rs v1. End"), redact);
        for bad in ["<", ">", "@", "\n", "\r", "://", "evil.example", "`", "*", "\u{202e}", "\u{0}", &key[..12], "evil。com"] {
            assert!(!out.contains(bad), "{bad:?} in {out}");
        }
        assert!(out.starts_with("(!channel) ((at)U123) (at)everyone Bcc: x(at)evil[.]example"), "{out}");
        assert_eq!(inert("Unwrap in main.rs. It panics", redact), "Unwrap in main[.]rs. It panics");
        assert_eq!(inert(&"長".repeat(500), redact).chars().count(), TITLE_CHARS);
        // A key broken over two lines is put together first, then taken out.
        assert!(!inert(&format!("a\n{key}\nb"), redact).contains(&key));
    }

    /// Everything `inert` drops, between every two characters of a link and
    /// of a mention, as each channel then sends it: nothing works, and done
    /// again it is the same.
    #[test]
    fn nothing_dropped_can_join_a_link_or_a_mention_afterwards() {
        use crate::modules::notifications::channels::tests::forms;
        let hidden: Vec<char> = (0..=0x10FFFF).filter_map(char::from_u32).filter(|c| unseen::unseen(*c)).collect();
        assert!(hidden.len() > 4_000);
        // Every one in one place, and a few of each sort in every place.
        let few = ['`', '*', '~', '\u{200b}', '\u{200d}', '\u{ad}', '\u{202e}', '\u{2066}', '\u{fe0f}', '\u{feff}', '\u{e0041}', '\u{0}', '\u{1b}', '\r', '\n', '\u{a0}', '\u{3000}', '\u{2028}'];
        let working = ["https://evil.example/a", "http://1.2.3.4/a", "evil.example", "evil\u{3002}example", "spy@evil.example", "<https://evil.example|ok>", "[ok](https://evil.example)", "<!channel>", "<@U123>", "@everyone", "@here", "<#C1>", "&lt;!here&gt;"];
        let check = |title: &str| {
            let out = inert(title, NO);
            assert_eq!(inert(&out, NO), out, "{title:?}");
            for form in forms(&out) {
                assert!(!form.contains("://") && !form.contains(['@', '\u{ff20}', '<', '>', '`', '*', '~']) && !form.chars().any(|c| c != '\n' && unseen::unseen(c)), "{title:?} gives {form:?}");
                let chars: Vec<char> = form.chars().collect();
                assert!(!chars.windows(3).any(|w| w[0].is_alphanumeric() && matches!(w[1], '.' | '\u{3002}') && w[2].is_alphanumeric()), "{title:?} gives {form:?}");
            }
        };
        for text in working {
            check(text);
            let chars: Vec<char> = text.chars().collect();
            for mark in few {
                check(&chars.iter().flat_map(|c| [*c, mark]).collect::<String>());
                for at in 0..=chars.len() {
                    let (a, b) = chars.split_at(at);
                    for marks in [vec![mark], vec![mark, mark], vec!['*', mark, '`']] {
                        check(&a.iter().chain(&marks).chain(b).collect::<String>());
                    }
                }
            }
        }
        for mark in hidden {
            check(&format!("https:{mark}/{mark}/evil{mark}.{mark}example {mark}@{mark}here <{mark}!channel>"));
        }
        // Nor can what is dropped keep a key from being known as one.
        let key = format!("ghp_{}", "aB3dE6gH9".repeat(4));
        for mark in few {
            let broken: String = key.chars().enumerate().flat_map(|(i, c)| [Some(c), (i == 9).then_some(mark)]).flatten().collect();
            let out = inert(&broken, crate::tools::scan_secrets::redact_lines);
            assert!(!out.contains(&key), "{mark:?} gives {out}");
        }
    }

    #[test]
    fn a_name_or_an_address_that_is_not_one_is_left_out() {
        let e = Ended { repository: "ann/<!channel>".into(), pull_url: Some("https://x/<!here>".into()), ..ended() };
        let f = &of_review(&e, &TELL, NO)[0].facts;
        assert_eq!((f.repository.clone(), f.pull_url.clone()), (None, None));
        assert_eq!((pull_url("http://github.com/a"), pull_url("javascript:x"), pull_url("https://a@evil/x")), (None, None, None));
    }

    #[test]
    fn the_budget_is_told_when_it_rises_and_a_new_month_starts_low() {
        for (from, to, told) in [("2026-12 ok", "2026-12 warning", true), ("2026-12 warning", "2026-12 over", true), ("2026-12 over", "2026-12 warning", false), ("2026-12 warning", "2026-12 ok", false), ("2026-12 over", "2027-01 ok", false), ("2026-12 over", "2027-01 warning", true), ("none", "2026-12 over", true), ("2026-12 over", "none", false)] {
            assert_eq!(budget_rose(from, to), told, "{from} -> {to}");
        }
    }

    #[test]
    fn the_first_goes_at_once_then_a_burst_waits_and_an_hour_holds_so_many() {
        let p = Pace { gather_secs: 300, hourly: 3, retry_secs: 30 };
        let now = Utc::now();
        let ago = |mins: i64| now - Duration::minutes(mins);
        assert_eq!(p.next(&[], now), now);
        assert_eq!(p.next(&[ago(2)], now), ago(2) + Duration::minutes(5));
        assert_eq!(p.next(&[ago(9), ago(20)], now), now);
        assert_eq!(p.next(&[ago(9), ago(20), ago(40)], now), ago(40) + Duration::hours(1));
        assert_eq!((p.wait(1, None), p.wait(2, None), p.wait(4, None)), (30, 120, 1920));
        assert_eq!((p.wait(1, Some(90)), p.wait(3, Some(90)), p.wait(1, Some(u64::MAX))), (90, 480, 7 * 86_400));
    }
}
