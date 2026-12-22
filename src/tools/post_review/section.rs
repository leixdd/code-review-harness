//! The summary of the change as a posted review carries it (decision
//! 0038): one collapsed section near its top. It is kept apart from the
//! drafted text until it is sent, so that a person can change it or leave
//! it out, and so that cutting a long review never leaves it open.

use super::draft::{code, neutralise};
use crate::shared::change_summary::{ChangeSummary, WRITTEN_BY};
use serde::{Deserialize, Serialize};

/// The longest section, drafted or written by a person: with the longest
/// text beside it, the review is still one GitHub takes.
pub const MAX_SECTION_CHARS: usize = 4_000;

/// The section: its title, which stays visible, and its text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Section {
    pub title: String,
    pub text: String,
}

/// The summary as posted, whatever a model wrote in it made inert as in
/// the rest of the review; `None` when there is none. One that is too long
/// loses whole lines at its end, and says so.
pub fn section(s: &ChangeSummary) -> Option<Section> {
    if s.none.is_some() {
        return None;
    }
    // Made inert, a text can be several times as long.
    let mut overview = s.overview.clone();
    while neutralise(&overview).chars().count() > MAX_SECTION_CHARS / 2 {
        overview = overview.chars().take(overview.chars().count() * 9 / 10).collect::<String>() + "…";
    }
    let head = format!("{}\n", neutralise(&overview));
    let lines = s.files.iter().map(|l| format!("- {}: {}\n", l.files.iter().map(|f| code(f)).collect::<Vec<_>>().join(", "), neutralise(&l.what)));
    let notes = s.notes().into_iter().map(|n| {
        let more = if n.more > 0 { format!(" and {} more", n.more) } else { String::new() };
        format!("\n{}: {}{more}.\n", neutralise(&n.text), n.files.iter().map(|f| code(f)).collect::<Vec<_>>().join(", "))
    });
    let end = format!("\n<sub>{WRITTEN_BY}</sub>");
    // What is left out is in no other part of the post, so it is counted.
    let parts: Vec<String> = lines.chain(notes).collect();
    let cut = |n: usize| format!("\n({n} more line{} of this summary left out: it is too long for the post.)\n", if n == 1 { "" } else { "s" });
    let mut text = head;
    if !s.files.is_empty() {
        text.push('\n');
    }
    let room = MAX_SECTION_CHARS - end.chars().count() - cut(parts.len()).chars().count();
    let mut left = room.saturating_sub(text.chars().count());
    for (i, part) in parts.iter().enumerate() {
        let n = part.chars().count();
        if n > left {
            text.push_str(&cut(parts.len() - i));
            break;
        }
        left -= n;
        text.push_str(part);
    }
    Some(Section { title: s.title(), text: text + &end })
}

/// The review's text with the section, folded, after its headline; at the
/// very top when a person took the headline out.
pub(super) fn with_section(body: &str, section: Option<&Section>) -> String {
    let Some(s) = section else { return body.to_string() };
    let folded = format!("<details>\n<summary>{}</summary>\n\n{}\n\n</details>\n", s.title, s.text.trim_end());
    match body.split_once('\n') {
        Some((first, rest)) if first.starts_with("**") && first.trim_end().ends_with("**") && first.len() < 1_000 => format!("{first}\n\n{folded}\n{}", rest.trim_start_matches('\n')),
        _ => format!("{folded}\n{body}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::change_summary::{NotSeen, SummaryLine};

    #[test]
    fn what_the_model_wrote_is_made_inert_and_stays_inside_the_fold() {
        let s = ChangeSummary {
            overview: "Asks @ann, see #12, [here](https://evil.test) and www.evil.test </details> <img src=x> ``` open".into(),
            files: vec![SummaryLine { files: vec!["a`b.ts".into(), "c.ts".into()], what: "![x](http://evil.test/p.png) <!-- hidden".into() }],
            not_seen: vec![NotSeen { file: "Cargo.lock".into(), why: "a lock file (generated)".into() }],
            ..ChangeSummary::default()
        };
        let out = with_section("**One finding.**\n\nCompared: x.\n", Some(&section(&s).unwrap()));
        assert!(out.starts_with("**One finding.**\n\n<details>\n<summary>Summary of the change</summary>\n\nAsks @\u{200B}ann, see #\u{200B}12, \\[here]\\(https:\u{200B}//evil.test) and www\u{200B}.evil.test &lt;/details> &lt;img src=x> \\`\\`\\` open\n\n- `a'b.ts`, `c.ts`: "), "{out}");
        assert!(out.contains("`Cargo.lock`.\n\n<sub>Written by a model") && out.ends_with("</sub>\n\n</details>\n\nCompared: x.\n"), "{out}");
        assert_eq!((out.matches("</details>").count(), out.matches("<!--").count(), out.matches("](").count()), (1, 0, 0), "{out}");
        // Without a headline it goes to the top; without one nothing changes.
        assert!(with_section("My words.", Some(&section(&s).unwrap())).starts_with("<details>"));
        assert_eq!(with_section("My words.", None), "My words.");
        assert_eq!(section(&ChangeSummary::none("x", None)), None);
    }

    #[test]
    fn a_long_one_is_cut_between_lines() {
        let line = |n: usize| SummaryLine { files: vec![format!("src/{}/{n}.rs", "d".repeat(120))], what: "@".repeat(200) + "a" };
        let s = ChangeSummary { overview: "x&".repeat(500), files: (0..30).map(line).collect(), ..ChangeSummary::default() };
        let t = section(&s).unwrap().text;
        // Every line is there or counted, and nobody is sent to look for it.
        let left = 30 - t.matches("\n- `src/").count();
        assert!(t.chars().count() <= MAX_SECTION_CHARS && left > 1 && t.contains(&format!("\n({left} more lines of this summary left out: it is too long for the post.)\n\n<sub>Written")), "{t}");
        let last = ChangeSummary { overview: "&".repeat(1_000), ..ChangeSummary::default() };
        assert!(section(&last).unwrap().text.chars().count() <= MAX_SECTION_CHARS);
    }
}
