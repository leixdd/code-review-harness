//! The decision check's lines, from `prompts/settings.md` (modelled on the
//! marketing harness's `parse_check_settings`). The prompt engine calls
//! `validate` when it loads the file, so a file this refuses is replaced by
//! the committed one and the problem is reported with the run.

use super::instructions::{DECLARATION, SETTINGS};
use crate::platform::prompts::{chance, on_off, settings_items, Prompts};

/// Where the decision model's chance that a finding is real puts it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecisionSettings {
    /// Confirmed when the chance is at or above this.
    pub confirm_at: f64,
    /// Rejected when the chance is at or below this.
    pub reject_at: f64,
    /// Let the model reason when its answer is in the band, and keep its
    /// reasoning as the check's reason.
    pub reasoning: bool,
    /// The band where it reasons: its lower and upper chance of yes. The
    /// endpoint takes one line on the more likely answer (`upper`), so the
    /// band is the same distance either side of 50%.
    pub reason_low: f64,
    pub reason_high: f64,
}

const NAMES: [&str; 4] = ["Confirmed at", "Rejected at", "Reasoning when unsure", "Reason between"];

/// Reads the file's text (comments already left out).
pub fn parse(text: &str) -> Result<DecisionSettings, String> {
    let (mut confirm, mut reject, mut reasoning, mut band) = (None, None, None, None);
    for (key, value) in settings_items(text)? {
        match key.to_lowercase().as_str() {
            "confirmed at" => confirm = Some(chance(&value, &key)?),
            "rejected at" => reject = Some(chance(&value, &key)?),
            "reasoning when unsure" => reasoning = Some(on_off(&value, &key)?),
            "reason between" => {
                let lower = value.to_lowercase();
                let Some((a, b)) = lower.split_once(" and ") else {
                    return Err(format!("\"{key}: {value}\" should be two percentages, such as \"30% and 70%\""));
                };
                band = Some((chance(a, &key)?, chance(b, &key)?));
            }
            _ => return Err(format!("\"{key}\" under \"## Settings\" is not a setting (they are {})", NAMES.join(", "))),
        }
    }
    let missing = |what: &str| format!("\"{what}\" is missing under \"## Settings\"");
    let confirm_at = confirm.ok_or_else(|| missing(NAMES[0]))?;
    let reject_at = reject.ok_or_else(|| missing(NAMES[1]))?;
    let reasoning = reasoning.ok_or_else(|| missing(NAMES[2]))?;
    let (reason_low, reason_high) = band.ok_or_else(|| missing(NAMES[3]))?;
    let pct = |p: f64| format!("{}%", (p * 1000.0).round() / 10.0);
    if let Some(why) = lines_problem(confirm_at, reject_at, "\"Rejected at\"", "\"Confirmed at\"") {
        return Err(why);
    }
    if !(reason_low < 0.5 && reason_high > 0.5) {
        return Err(format!("\"Reason between\" ({} and {}) must have 50% inside it", pct(reason_low), pct(reason_high)));
    }
    if (reason_low + reason_high - 1.0).abs() > 1e-9 {
        return Err(format!(
            "\"Reason between\" ({} and {}) must be the same distance either side of 50% (such as 30% and 70%): the decision endpoint takes one line on the more likely answer",
            pct(reason_low),
            pct(reason_high)
        ));
    }
    Ok(DecisionSettings { confirm_at, reject_at, reasoning, reason_low, reason_high })
}

fn pct(p: f64) -> String {
    format!("{}%", (p * 1000.0).round() / 10.0)
}

/// Why a pair of lines cannot be used, named as the caller names them
/// (`reject`, `confirm`): each a chance from 0 to 1, the reject line below
/// the confirm line. `None` when they can.
pub fn lines_problem(confirm_at: f64, reject_at: f64, reject: &str, confirm: &str) -> Option<String> {
    let chance = |p: f64| p.is_finite() && (0.0..=1.0).contains(&p);
    if !chance(confirm_at) || !chance(reject_at) {
        return Some(format!("{reject} and {confirm} must each be from 0% to 100%"));
    }
    (reject_at >= confirm_at).then(|| format!("{reject} ({}) must be lower than {confirm} ({})", pct(reject_at), pct(confirm_at)))
}

/// The lines given in place of the file's (a flag, or the decision
/// model's profile): `confirm_at` and `reject_at` replace the file's, and
/// `reason_below`, when given, moves the band where the model reasons to
/// between `1 - reason_below` and `reason_below` (above 50%). The file's
/// other settings are kept.
pub fn with_lines(base: DecisionSettings, confirm_at: f64, reject_at: f64, reason_below: Option<f64>) -> Result<DecisionSettings, String> {
    if let Some(why) = lines_problem(confirm_at, reject_at, "the reject line", "the confirm line") {
        return Err(why);
    }
    let (reason_low, reason_high) = match reason_below {
        Some(b) if b.is_finite() && b > 0.5 && b <= 1.0 => (1.0 - b, b),
        Some(b) => return Err(format!("the reasoning band's upper line ({}) must be above 50% and at most 100%", pct(b))),
        None => (base.reason_low, base.reason_high),
    };
    Ok(DecisionSettings { confirm_at, reject_at, reason_low, reason_high, ..base })
}

/// The prompt engine's check of the file.
pub fn validate(text: &str) -> Result<(), String> {
    parse(text).map(|_| ())
}

/// The settings the run uses: its file, else the committed one (the
/// engine has already replaced a file `validate` refused).
pub fn settings(prompts: &Prompts) -> DecisionSettings {
    parse(prompts.text(&DECLARATION, &SETTINGS)).unwrap_or_else(|_| built_in())
}

/// The committed file's values.
pub fn built_in() -> DecisionSettings {
    let text = crate::platform::prompts::clean(SETTINGS.built_in).expect("the committed settings file is usable");
    parse(&text).expect("the committed settings file is valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::prompts::Prompts;

    const OK: &str = "## Settings\n\n- Confirmed at: 70%\n- Rejected at: 30%\n- Reasoning when unsure: on\n- Reason between: 30% and 70%\n";

    #[test]
    fn the_committed_file_says_70_and_30_with_reasoning_between() {
        let s = built_in();
        assert_eq!(s, DecisionSettings { confirm_at: 0.7, reject_at: 0.3, reasoning: true, reason_low: 0.3, reason_high: 0.7 });
        assert_eq!(parse(OK).unwrap(), s);
        let s = parse(&OK.replace("70%\n- Rej", "0.8\n- Rej").replace("on\n", "off\n").replace("30% and 70%", "20 % AND 80%")).unwrap();
        assert_eq!((s.confirm_at, s.reasoning, s.reason_low, s.reason_high), (0.8, false, 0.2, 0.8));
    }

    #[test]
    fn a_file_that_is_wrong_is_refused_with_a_reason() {
        let refused = |text: String| parse(&text).unwrap_err();
        assert!(refused(OK.replace("- Rejected at: 30%\n", "")).contains("\"Rejected at\" is missing"));
        assert!(refused(OK.replace("Confirmed at", "Accepted at")).contains("is not a setting"));
        assert!(refused(OK.replace("70%\n- Rej", "170%\n- Rej")).contains("from 0% to 100%"));
        assert!(refused(OK.replace("Rejected at: 30%", "Rejected at: 75%")).contains("must be lower"));
        assert!(refused(OK.replace("30% and 70%", "30% to 70%")).contains("two percentages"));
        assert!(refused(OK.replace("30% and 70%", "60% and 70%")).contains("50% inside it"));
        assert!(refused(OK.replace("30% and 70%", "20% and 70%")).contains("same distance"));
        assert!(refused(OK.replace("## Settings", "## Lines")).contains("not one the reviewer reads"));
        // A setting given twice makes the file unusable, never last-one-wins.
        assert!(refused(format!("{OK}- Confirmed at: 90%\n")).contains("\"Confirmed at\" is given twice"));
        // A bare number could be a fraction or a percentage: refused.
        assert!(refused(OK.replace("Confirmed at: 70%", "Confirmed at: 70")).contains("not a chance"));
        assert!(refused(OK.replace("Rejected at: 30%", "Rejected at: 1")).contains("not a chance"));
    }

    #[test]
    fn a_run_whose_file_is_refused_uses_the_committed_values_and_says_so() {
        let dir = std::env::temp_dir().join(format!("reviewer-check-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tools/check-finding")).unwrap();
        for f in DECLARATION.files {
            std::fs::write(dir.join("tools/check-finding").join(f.name), f.built_in).unwrap();
        }
        std::fs::write(dir.join("tools/check-finding/settings.md"), OK.replace("70%\n- Rej", "80%\n- Rej")).unwrap();
        let p = Prompts::load(&dir, &[&DECLARATION]);
        assert!(p.used.problems.is_empty(), "{:?}", p.used.problems);
        assert_eq!(settings(&p).confirm_at, 0.8);
        std::fs::write(dir.join("tools/check-finding/settings.md"), OK.replace("Rejected at: 30%", "Rejected at: lots")).unwrap();
        let p = Prompts::load(&dir, &[&DECLARATION]);
        assert_eq!(p.used.problems.len(), 1);
        assert!(p.used.problems[0].contains("tools/check-finding/settings.md could not be used") && p.used.problems[0].contains("Rejected at: lots"), "{:?}", p.used.problems);
        assert_eq!(settings(&p), built_in());
        std::fs::write(dir.join("tools/check-finding/settings.md"), format!("{OK}- Rejected at: 20%\n")).unwrap();
        let p = Prompts::load(&dir, &[&DECLARATION]);
        assert!(p.used.problems[0].contains("given twice"), "{:?}", p.used.problems);
        assert_eq!(settings(&p), built_in());
        std::fs::remove_file(dir.join("tools/check-finding/settings.md")).unwrap();
        let p = Prompts::load(&dir, &[&DECLARATION]);
        assert!(p.used.problems[0].contains("settings.md is missing"), "{:?}", p.used.problems);
        assert_eq!(settings(&p), built_in());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lines_given_in_place_of_the_files_replace_its_lines_and_keep_the_rest() {
        let base = built_in();
        let s = with_lines(base, 0.95, 0.3, None).unwrap();
        assert_eq!(s, DecisionSettings { confirm_at: 0.95, reject_at: 0.3, ..base });
        let s = with_lines(base, 0.95, 0.3, Some(0.8)).unwrap();
        assert!((s.reason_low - 0.2).abs() < 1e-12 && s.reason_high == 0.8 && s.reasoning);
        assert_eq!(with_lines(base, 0.3, 0.3, None).unwrap_err(), "the reject line (30%) must be lower than the confirm line (30%)");
        assert!(with_lines(base, 1.2, 0.3, None).unwrap_err().contains("from 0% to 100%"));
        assert!(with_lines(base, 0.9, f64::NAN, None).unwrap_err().contains("from 0% to 100%"));
        assert!(with_lines(base, 0.9, 0.3, Some(0.4)).unwrap_err().contains("above 50%"));
        assert!(lines_problem(1.0, 0.0, "a", "b").is_none());
    }
}
