//! A message, and its words. What every try of it sends is made from the
//! `Message` kept with the delivery, so each try says the same.

use super::model::{Facts, Kind};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

/// One line of a message: everything told of one review, or one other thing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub kinds: Vec<Kind>,
    pub facts: Facts,
    /// How many like it (drafts of one review).
    pub times: u32,
    /// Our page about it, else the pull request's.
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub at: DateTime<Utc>,
    pub test: bool,
    pub items: Vec<Item>,
    /// Told of only by their number.
    pub more: u32,
    /// Where the rest is: our own page.
    pub all: Option<String>,
}

/// The most things one message names; the rest are counted.
pub const MAX_ITEMS: usize = 20;

/// Which notices make one line: those of one review, by what they need.
fn same(a: &Item, kind: Kind, f: &Facts) -> bool {
    let waiting = |k: Kind| k == Kind::Waiting;
    f.review_id.is_some() && a.facts.review_id == f.review_id && a.kinds.iter().all(|k| waiting(*k) == waiting(kind)) && (!waiting(kind) || a.facts.word == f.word)
}

impl Message {
    pub fn test(origin: Option<&str>) -> Message {
        Message { at: Utc::now(), test: true, items: Vec::new(), more: 0, all: page(origin, "/notifications") }
    }

    pub fn of(notices: &[(Kind, Facts)], origin: Option<&str>) -> Message {
        let mut items: Vec<Item> = Vec::new();
        for (kind, facts) in notices {
            if let Some(item) = items.iter_mut().find(|i| same(i, *kind, facts)) {
                if *kind == Kind::Waiting {
                    item.times += 1;
                    continue;
                }
                if !item.kinds.contains(kind) {
                    item.kinds.push(*kind);
                }
                if !facts.titles.is_empty() {
                    item.facts.titles.clone_from(&facts.titles);
                }
                // The later notice was worked out later: its counts stand.
                item.facts.counts = facts.counts.or(item.facts.counts);
                item.facts.until = facts.until.or(item.facts.until);
                // `cut` and the check's state are of two kinds: both kept.
                item.facts.word = match (item.facts.word.take(), &facts.word) {
                    (Some(a), Some(b)) if a != *b => Some(format!("{a} {b}")),
                    (a, b) => a.or_else(|| b.clone()),
                };
                continue;
            }
            let own = match (kind, facts.review_id) {
                (Kind::Budget, _) => page(origin, "/costs"),
                (Kind::Held, _) => page(origin, "/reviews"),
                (_, Some(id)) => page(origin, &format!("/reviews/{id}")),
                (_, None) => None,
            };
            items.push(Item { kinds: vec![*kind], url: own.or_else(|| facts.pull_url.clone()), facts: facts.clone(), times: 1 });
        }
        let more = items.len().saturating_sub(MAX_ITEMS) as u32;
        items.truncate(MAX_ITEMS);
        Message { at: Utc::now(), test: false, items, more, all: page(origin, "/notifications") }
    }
}

fn page(origin: Option<&str>, path: &str) -> Option<String> {
    origin.map(|o| format!("{o}{path}"))
}

const NAMES: [&str; 5] = ["critical", "major", "minor", "trivial", "info"];

/// `1 critical, 2 major findings`; `None`: no finding.
fn counted(counts: &[u32; 5]) -> Option<String> {
    let parts: Vec<String> = counts.iter().zip(NAMES).filter(|(n, _)| **n > 0).map(|(n, name)| format!("{n} {name}")).collect();
    let total: u32 = counts.iter().sum();
    (total > 0).then(|| format!("{} finding{}", parts.join(", "), if total == 1 { "" } else { "s" }))
}

fn has(f: &Facts, word: &str) -> bool {
    f.word.as_deref().is_some_and(|w| w.split(' ').any(|w| w == word))
}

impl Item {
    /// `ann/shop #12`.
    fn place(&self) -> String {
        let repository = self.facts.repository.as_deref().unwrap_or("A repository");
        self.facts.number.map_or_else(|| repository.to_string(), |n| format!("{repository} #{n}"))
    }

    pub fn sentence(&self) -> String {
        let f = &self.facts;
        let kind = self.kinds.first().copied().unwrap_or(Kind::Findings);
        match kind {
            Kind::Budget if has(f, "over") => format!("The monthly budget for reviews is used up. {}", if f.paused { "Automatic reviews are paused." } else { "Reviews go on." }),
            Kind::Budget => match f.percent {
                Some(p) => format!("This month's reviews have cost {p}% of the monthly budget or more."),
                None => "This month's reviews have reached the warning line of the monthly budget.".into(),
            },
            Kind::Held if has(f, "free") => "Automatic reviews go on again: the wait for the Claude subscription's limit is over.".into(),
            Kind::Held => match f.until {
                Some(t) => format!("Automatic reviews wait for the Claude subscription's limit, until {} UTC.", t.format("%Y-%m-%d %H:%M")),
                None => "Automatic reviews wait for the Claude subscription's limit.".into(),
            },
            Kind::Waiting => {
                let (n, one) = (self.times, self.times == 1);
                let what = if has(f, "withdrawal") {
                    format!("{n} finding{} withdrawn after a reply; the merge check counts {} until an admin confirms it.", if one { " was" } else { "s were" }, if one { "it" } else { "them" })
                } else {
                    format!("{n} answer{} to a reply {} for a person to send it.", if one { "" } else { "s" }, if one { "waits" } else { "wait" })
                };
                format!("{}: {what}", self.place())
            }
            Kind::Findings | Kind::Failed | Kind::Incomplete | Kind::Check => {
                let mut parts = Vec::new();
                if self.kinds.contains(&Kind::Failed) {
                    parts.push("the review failed.".to_string());
                }
                if let Some(found) = f.counts.as_ref().and_then(counted) {
                    parts.push(format!("{found}."));
                }
                if self.kinds.contains(&Kind::Incomplete) {
                    parts.push(match (has(f, "limit"), f.until) {
                        (true, Some(t)) => format!("Not all of it was reviewed: the Claude subscription's limit was reached. It resets at {} UTC.", t.format("%Y-%m-%d %H:%M")),
                        (true, None) => "Not all of it was reviewed: the Claude subscription's limit was reached. When it resets was not reported.".into(),
                        _ if has(f, "cut") => "Not all of it was reviewed: the ceiling was reached.".into(),
                        _ => "Not all of it could be reviewed.".into(),
                    });
                }
                if self.kinds.contains(&Kind::Check) {
                    parts.push(if has(f, "failure") { "The merge check fails." } else { "The merge check does not pass: the review is not whole." }.into());
                }
                format!("{}: {}", self.place(), parts.join(" "))
            }
        }
    }

    fn lines(&self) -> String {
        let mut out = self.sentence();
        for t in &self.facts.titles {
            out.push_str("\n- ");
            out.push_str(t);
        }
        if let Some(url) = &self.url {
            out.push('\n');
            out.push_str(url);
        }
        out
    }
}

const TEST: &str = "This is a test from the reviewer: notifications reach this place.";

/// The first line of a mail: only our own words, a checked name, numbers.
pub fn subject(m: &Message) -> String {
    match (m.test, m.items.as_slice()) {
        (true, _) => "Reviewer: a test".into(),
        (_, [one]) if m.more == 0 => format!("Reviewer: {}", one.sentence().trim_end_matches('.')),
        (_, items) => format!("Reviewer: {} notifications", items.len() as u32 + m.more),
    }
}

fn rest(more: usize, all: Option<&str>) -> String {
    format!("And {more} more{}", all.map_or_else(|| ".".into(), |u| format!(": {u}")))
}

/// The message as plain text of at most `most`, as `size` measures it: what
/// does not fit is counted.
pub fn text(m: &Message, most: usize, size: impl Fn(&str) -> usize) -> String {
    if m.test {
        return [Some(TEST), m.all.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("\n");
    }
    let total = m.items.len() + m.more as usize;
    let head = if total == 1 { String::new() } else { format!("Reviewer: {total} notifications\n\n") };
    let blocks: Vec<String> = m.items.iter().map(Item::lines).collect();
    // All that fit with the line that counts the others.
    for kept in (0..=blocks.len()).rev() {
        let mut out = format!("{head}{}", blocks[..kept].join("\n\n"));
        if total > kept {
            out.push_str(if kept == 0 { "" } else { "\n\n" });
            out.push_str(&rest(total - kept, m.all.as_deref()));
        }
        if size(&out) <= most {
            return out;
        }
    }
    format!("Reviewer: {total} notifications.")
}

/// The message as the webhook's receiver gets it.
pub fn json(id: Uuid, m: &Message) -> Value {
    let notices: Vec<Value> = m
        .items
        .iter()
        .map(|i| {
            let f = &i.facts;
            json!({
                "kinds": i.kinds, "text": i.sentence(), "repository": f.repository, "pull_request": f.number, "review_id": f.review_id,
                "findings": f.counts.map(|c| NAMES.iter().zip(c).map(|(n, k)| (n.to_string(), json!(k))).collect::<serde_json::Map<_, _>>()),
                "titles": f.titles, "until": f.until, "times": i.times, "url": i.url,
            })
        })
        .collect();
    json!({ "id": id, "at": m.at, "test": m.test, "text": text(m, 4_000, |t| t.chars().count()), "notices": notices, "more": m.more })
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::model::{inert, of_review, tests::ended, Telling};
    use super::super::Ended;
    use super::*;
    use crate::shared::types::Severity;

    /// Findings whose titles try everything.
    pub fn hostile() -> Message {
        let evil = "<!channel> <@U1> @here\r\nBcc: a@evil.example\r\nX-Evil: 1 <https://evil.example|ok>";
        let e = Ended { titles: vec![(Severity::Critical, evil.into())], ..ended() };
        let notices: Vec<_> = of_review(&e, &Telling { findings_at: Severity::Major, include_titles: true }, |_| 0).into_iter().map(|n| (n.kind, n.facts)).collect();
        Message::of(&notices, Some("https://reviews.example"))
    }

    fn of(e: &Ended) -> Message {
        let t = Telling { findings_at: Severity::Critical, include_titles: false };
        Message::of(&of_review(e, &t, |_| 0).into_iter().map(|n| (n.kind, n.facts)).collect::<Vec<_>>(), Some("https://reviews.example"))
    }

    fn plain(m: &Message) -> String {
        text(m, 4_000, |t| t.chars().count())
    }

    #[test]
    fn one_review_is_one_line_with_its_counts_and_our_page() {
        let m = of(&Ended { incomplete: true, only_cut: true, check: Some("error".into()), ..ended() });
        assert_eq!(m.items.len(), 1);
        assert_eq!(plain(&m), "Ann/Shop #12: 1 critical, 2 major findings. Not all of it was reviewed: the ceiling was reached. The merge check does not pass: the review is not whole.\nhttps://reviews.example/reviews/00000000-0000-0000-0000-000000000001");
        assert_eq!(subject(&of(&ended())), "Reviewer: Ann/Shop #12: 1 critical, 2 major findings");
        let failed = Message::of(&[(Kind::Failed, Facts { pull_url: Some("https://github.com/a/b/pull/1".into()), repository: Some("a/b".into()), number: Some(1), ..Facts::default() })], None);
        assert_eq!(plain(&failed), "a/b #1: the review failed.\nhttps://github.com/a/b/pull/1");
    }

    /// The counts are those of the notice worked out last, whichever kinds
    /// come together and whether the first has any.
    #[test]
    fn notices_of_one_review_put_together_keep_the_counts_and_the_reset() {
        let f = |counts, word: Option<&str>, until| Facts { review_id: Some(Uuid::from_u128(1)), repository: Some("a/b".into()), number: Some(3), counts, word: word.map(Into::into), until, ..Facts::default() };
        let said = |n: &[(Kind, Facts)]| Message::of(n, None).items.iter().map(Item::sentence).collect::<Vec<_>>();
        let counts = Some([1, 0, 2, 0, 0]);
        assert_eq!(said(&[(Kind::Check, f(None, Some("failure"), None)), (Kind::Findings, f(counts, None, None))]), ["a/b #3: 1 critical, 2 minor findings. The merge check fails."]);
        assert_eq!(said(&[(Kind::Findings, f(counts, None, None)), (Kind::Check, f(None, Some("failure"), None))]), ["a/b #3: 1 critical, 2 minor findings. The merge check fails."]);
        assert_eq!(said(&[(Kind::Findings, f(Some([3, 0, 0, 0, 0]), None, None)), (Kind::Check, f(counts, Some("failure"), None))]), ["a/b #3: 1 critical, 2 minor findings. The merge check fails."]);
        // Not added up, and two reviews stay two.
        assert_eq!(said(&[(Kind::Findings, f(counts, None, None)), (Kind::Findings, f(counts, None, None))]).len(), 1);
        assert_eq!(said(&[(Kind::Findings, f(counts, None, None)), (Kind::Findings, Facts { review_id: Some(Uuid::from_u128(2)), ..f(counts, None, None) })]).len(), 2);
        let reset = DateTime::from_timestamp(1_797_931_800, 0);
        let check = (Kind::Check, f(Some([0; 5]), Some("error"), None));
        assert_eq!(said(&[check.clone(), (Kind::Incomplete, f(Some([0; 5]), Some("limit"), reset))]), ["a/b #3: Not all of it was reviewed: the Claude subscription's limit was reached. It resets at 2026-12-22 09:30 UTC. The merge check does not pass: the review is not whole."]);
        assert_eq!(said(&[(Kind::Incomplete, f(Some([0; 5]), Some("limit"), None)), check]), ["a/b #3: Not all of it was reviewed: the Claude subscription's limit was reached. When it resets was not reported. The merge check does not pass: the review is not whole."]);
    }

    #[test]
    fn what_does_not_fit_is_counted_and_each_channel_measures_its_own_way() {
        let many: Vec<_> = (0..50).map(|n| (Kind::Failed, Facts { review_id: Some(Uuid::from_u128(n)), repository: Some("a/b".into()), number: Some(n as i32), ..Facts::default() })).collect();
        let m = Message::of(&many, Some("https://reviews.example"));
        assert_eq!((m.items.len(), m.more, subject(&m).as_str()), (MAX_ITEMS, 30, "Reviewer: 50 notifications"));
        assert!(plain(&m).ends_with("And 30 more: https://reviews.example/notifications"), "{}", plain(&m));
        let short = text(&m, 300, |t| t.encode_utf16().count());
        assert!(short.encode_utf16().count() <= 300 && short.contains(" more: "), "{short}");
        assert_eq!(text(&m, 10, str::len), "Reviewer: 50 notifications.");
    }

    #[test]
    fn drafts_of_one_review_are_one_line_and_apart_from_its_withdrawals() {
        let f = |word: &str| (Kind::Waiting, Facts { review_id: Some(Uuid::from_u128(1)), repository: Some("a/b".into()), number: Some(3), word: Some(word.into()), ..Facts::default() });
        let m = Message::of(&[f("draft"), f("draft"), f("withdrawal")], None);
        assert_eq!(m.items.iter().map(Item::sentence).collect::<Vec<_>>(), ["a/b #3: 2 answers to a reply wait for a person to send it.", "a/b #3: 1 finding was withdrawn after a reply; the merge check counts it until an admin confirms it."]);
    }

    #[test]
    fn nothing_a_title_says_reaches_the_subject_or_works_anywhere() {
        let m = hostile();
        assert!(!subject(&m).contains("evil") && !subject(&m).contains(['\n', '\r']));
        let t = plain(&m);
        assert!(!t.contains(['<', '>', '@', '\r']) && !t.contains("evil.example"), "{t}");
        assert_eq!(t.lines().count(), 3, "{t}");
        assert!(t.contains(&inert("<!channel>", |_| 0)));
        let v = json(Uuid::from_u128(5), &m);
        assert_eq!((v["notices"][0]["findings"]["critical"].as_u64(), v["notices"][0]["kinds"][0].as_str()), (Some(1), Some("findings")));
    }
}
