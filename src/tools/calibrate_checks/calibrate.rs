//! The calibration maths: counts, the whole-percent curve, the
//! recommendation and the outcome of one pair of lines.
//!
//! A point is confirmed by a confirm line `c` when its chance `p >= c`,
//! rejected by a reject line `r` when `p <= r`, unsure in between: the same
//! comparisons `check_finding` makes, so what this tool says a pair of
//! lines would do is what a review with those lines does.

use crate::shared::types::{CalibrationPoint as Point, PointLabel as Label};
use serde::{Deserialize, Serialize};

/// Fewer false points than this and the recommendation says the evidence
/// is thin.
pub const THIN_BELOW: u32 = 5;

/// The smallest gap between the recommended reject and confirm lines, in
/// whole percent.
const GAP: u32 = 5;

/// How many points of each label.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub real: u32,
    #[serde(rename = "false")]
    pub false_alarms: u32,
    pub unlabelled: u32,
}

impl Counts {
    fn add(&mut self, label: Label) {
        match label {
            Label::Real => self.real += 1,
            Label::False => self.false_alarms += 1,
            Label::Unlabelled => self.unlabelled += 1,
        }
    }

    pub fn total(&self) -> u32 {
        self.real + self.false_alarms + self.unlabelled
    }

    fn of(points: &[Point], keep: impl Fn(f64) -> bool) -> Counts {
        let mut c = Counts::default();
        for p in points.iter().filter(|p| keep(p.probability)) {
            c.add(p.label);
        }
        c
    }
}

/// One whole percent of the curve: what a confirm line at `at`% confirms
/// (points at or above it) and what a reject line at `at`% rejects (points
/// at or below it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub at: u32,
    pub confirmed: Counts,
    pub rejected: Counts,
}

/// The lines to use, and why, in a sentence or two.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Recommendation {
    /// Fractions, on whole percents.
    pub confirm_at: f64,
    pub reject_at: f64,
    pub why: String,
    /// Fewer than `THIN_BELOW` false points: said in `why` too.
    pub thin: bool,
}

/// What a run's points say about the lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub counts: Counts,
    /// 101 steps, 0% to 100%.
    pub curve: Vec<Step>,
    /// None when there are no points.
    pub recommendation: Option<Recommendation>,
}

/// How one label's points fall under a pair of lines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Split {
    pub confirmed: u32,
    pub unsure: u32,
    pub rejected: u32,
}

impl Split {
    fn total(&self) -> u32 {
        self.confirmed + self.unsure + self.rejected
    }
}

/// What a pair of lines does to each label's points.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub real: Split,
    #[serde(rename = "false")]
    pub false_alarms: Split,
    pub unlabelled: Split,
}

/// What lines at `confirm_at` and `reject_at` (fractions) would do to the
/// points. Between the two lines a point is unsure; a reject line at or
/// above the confirm line rejects nothing the confirm line confirms.
pub fn outcome(points: &[Point], confirm_at: f64, reject_at: f64) -> Outcome {
    let mut o = Outcome::default();
    for p in points {
        let split = match p.label {
            Label::Real => &mut o.real,
            Label::False => &mut o.false_alarms,
            Label::Unlabelled => &mut o.unlabelled,
        };
        if p.probability >= confirm_at {
            split.confirmed += 1;
        } else if p.probability <= reject_at {
            split.rejected += 1;
        } else {
            split.unsure += 1;
        }
    }
    o
}

fn line(at: u32) -> f64 {
    f64::from(at) / 100.0
}

fn plural(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The counts, the curve and the recommendation for these points.
pub fn calibrate(points: &[Point]) -> Calibration {
    let counts = Counts::of(points, |_| true);
    let curve: Vec<Step> = (0..=100).map(|at| Step { at, confirmed: Counts::of(points, |p| p >= line(at)), rejected: Counts::of(points, |p| p <= line(at)) }).collect();
    let recommendation = (counts.total() > 0).then(|| recommend(&counts, &curve));
    Calibration { counts, curve, recommendation }
}

/// The rule (the implementer's, decision 0026):
/// - confirm: the lowest whole percent at which no false point is
///   confirmed; if that leaves fewer than half the real points confirmed,
///   the highest line that keeps 90% of them, saying how many false ones it
///   still confirms. With no false point at all: the highest line that
///   keeps every real point confirmed.
/// - reject: the highest whole percent at which no real point is rejected,
///   never above the confirm line minus 5 points.
/// - With fewer than `THIN_BELOW` false points the reason says the
///   evidence is thin.
fn recommend(counts: &Counts, curve: &[Step]) -> Recommendation {
    let real = counts.real;
    let mut why = Vec::new();
    let confirm = if counts.false_alarms == 0 {
        let at = curve.iter().rev().find(|s| s.confirmed.real == real).map_or(100, |s| s.at);
        why.push(if real == 0 {
            "There is neither a real finding nor a false alarm among the points, so the lines cannot be chosen from them; this keeps the confirm line at 100%.".to_string()
        } else {
            format!("There is no false alarm among the points, so the confirm line is the highest that keeps all {} confirmed: {at}%.", plural(real, "real finding", "real findings"))
        });
        at
    } else {
        let clean = curve.iter().find(|s| s.confirmed.false_alarms == 0);
        match clean {
            Some(s) if 2 * s.confirmed.real >= real => {
                let kept = if real == 0 { String::new() } else { format!("; it keeps {} of {} confirmed", s.confirmed.real, plural(real, "real finding", "real findings")) };
                why.push(format!("{}% is the lowest confirm line that confirms no false alarm ({} among the points){kept}.", s.at, counts.false_alarms));
                s.at
            }
            _ => {
                let keep = (real * 9).div_ceil(10);
                let s = curve.iter().rev().find(|s| s.confirmed.real >= keep).unwrap_or(&curve[0]);
                let reason = match clean {
                    Some(c) => format!("Confirming none of the false alarms would need {}%, which keeps only {} of {} confirmed", c.at, c.confirmed.real, plural(real, "real finding", "real findings")),
                    None => "No confirm line confirms none of the false alarms (one is at 100%)".to_string(),
                };
                why.push(format!(
                    "{reason}. {}% is the highest line that keeps 90% of the real findings confirmed ({} of {}); it still confirms {} of {}.",
                    s.at,
                    s.confirmed.real,
                    real,
                    s.confirmed.false_alarms,
                    plural(counts.false_alarms, "false alarm", "false alarms")
                ));
                s.at
            }
        }
    };
    let confirm = confirm.max(1);
    let ceiling = confirm.saturating_sub(GAP).min(confirm - 1);
    let reject = match (0..=ceiling).rev().find(|&at| curve[at as usize].rejected.real == 0) {
        Some(at) => {
            if real == 0 && confirm > GAP {
                why.push(format!("There is no real finding among the points to protect, so the reject line is {at}%, {GAP} points below the confirm line."));
            } else if real == 0 {
                why.push(format!("There is no real finding among the points to protect, so the reject line is {at}%, the highest it can be this close to the confirm line."));
            } else if at == ceiling && confirm > GAP {
                why.push(format!("The reject line is {at}%, {GAP} points below the confirm line; no real finding is at or below it."));
            } else {
                why.push(format!("{at}% is the highest reject line that rejects none of the real findings."));
            }
            at
        }
        None => {
            why.push(format!("Even a reject line at 0% rejects {} (the decision model gave them no chance at all).", plural(curve[0].rejected.real, "real finding", "real findings")));
            0
        }
    };
    let thin = counts.false_alarms < THIN_BELOW;
    if thin {
        why.push(format!(
            "The evidence is thin: only {} among the points. Label more points or add cases with known false alarms before trusting these lines.",
            plural(counts.false_alarms, "false alarm is", "false alarms are")
        ));
    }
    Recommendation { confirm_at: line(confirm), reject_at: line(reject), why: why.join(" "), thin }
}

/// What a pair of lines does, in one plain sentence: "All 21 real findings
/// stay confirmed; the 1 false alarm becomes unsure."
pub fn sentence(o: &Outcome) -> String {
    let r = &o.real;
    let real = match (r.total(), r.confirmed) {
        (0, _) => "There is no real finding among the points".to_string(),
        (1, 1) => "The 1 real finding stays confirmed".to_string(),
        (n, c) if c == n => format!("All {n} real findings stay confirmed"),
        (n, c) => {
            let mut parts = vec![format!("{c} of {n} real findings stay confirmed")];
            if r.unsure > 0 {
                parts.push(format!("{} {} unsure", r.unsure, if r.unsure == 1 { "becomes" } else { "become" }));
            }
            if r.rejected > 0 {
                parts.push(format!("{} {} rejected", r.rejected, if r.rejected == 1 { "is" } else { "are" }));
            }
            join(&parts)
        }
    };
    let f = &o.false_alarms;
    let false_part = match f.total() {
        0 => "there is no false alarm among the points".to_string(),
        1 => format!("the 1 false alarm {}", if f.confirmed == 1 { "is confirmed" } else if f.unsure == 1 { "becomes unsure" } else { "is rejected" }),
        n if f.confirmed == n => format!("all {n} false alarms are confirmed"),
        n if f.unsure == n => format!("all {n} false alarms become unsure"),
        n if f.rejected == n => format!("all {n} false alarms are rejected"),
        n => format!("of the {n} false alarms, {} confirmed, {} unsure and {} rejected", f.confirmed, f.unsure, f.rejected),
    };
    let mut out = format!("{real}; {false_part}.");
    let u = &o.unlabelled;
    if u.total() > 0 {
        out.push_str(&format!(" Of the {} not labelled, {} confirmed, {} unsure and {} rejected.", u.total(), u.confirmed, u.unsure, u.rejected));
    }
    out
}

fn join(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

fn pct(p: f64) -> String {
    format!("{}%", (p * 1000.0).round() / 10.0)
}

/// The calibration in plain lines for the command line: the counts, where
/// the real and false points sit, the recommendation and, when given, what
/// the lines in force do (`(confirm_at, reject_at, where they came from)`).
pub fn summary(points: &[Point], cal: &Calibration, in_force: Option<(f64, f64, &str)>) -> String {
    let c = &cal.counts;
    let mut out = format!(
        "Calibration: {} from the decision model's chances ({} real, {}, {} not labelled).\n",
        plural(c.total(), "point", "points"),
        c.real,
        plural(c.false_alarms, "false alarm", "false alarms"),
        c.unlabelled
    );
    let chances = |label: Label| {
        let mut v: Vec<f64> = points.iter().filter(|p| p.label == label).map(|p| p.probability).collect();
        v.sort_by(f64::total_cmp);
        v
    };
    let (real, fals) = (chances(Label::Real), chances(Label::False));
    if let (Some(lo), Some(hi)) = (real.first(), real.last()) {
        out.push_str(&format!("Real findings: from {} to {}.\n", pct(*lo), pct(*hi)));
    }
    if let (Some(lo), Some(hi)) = (fals.first(), fals.last()) {
        out.push_str(&format!("False alarms: from {} to {}.\n", pct(*lo), pct(*hi)));
    }
    match &cal.recommendation {
        Some(r) => out.push_str(&format!("Recommended: confirm at {}, reject at {}. {}\n", pct(r.confirm_at), pct(r.reject_at), r.why)),
        None => out.push_str("No recommendation: there are no points.\n"),
    }
    if let Some((confirm, reject, source)) = in_force {
        out.push_str(&format!("At the lines in force (confirmed at {}, rejected at {}; {source}): {}\n", pct(confirm), pct(reject), sentence(&outcome(points, confirm, reject))));
        if let Some(r) = &cal.recommendation {
            out.push_str(&format!("At the recommended lines: {}\n", sentence(&outcome(points, r.confirm_at, r.reject_at))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::types::Severity;

    fn pt(n: usize, p: f64, label: Label) -> Point {
        Point { case: "c".into(), finding_id: format!("f-{n}"), file: "a.rs".into(), line: 1, severity: Severity::Minor, title: "t".into(), probability: p, label, relabelled: false }
    }

    fn points(spec: &[(f64, Label)]) -> Vec<Point> {
        spec.iter().enumerate().map(|(i, (p, l))| pt(i + 1, *p, *l)).collect()
    }

    use Label::{False as F, Real as R, Unlabelled as U};

    #[test]
    fn a_point_on_a_line_is_confirmed_by_it_and_rejected_by_it() {
        let ps = points(&[(0.95, R), (0.30, F), (0.5, U)]);
        let o = outcome(&ps, 0.95, 0.30);
        assert_eq!((o.real.confirmed, o.false_alarms.rejected, o.unlabelled.unsure), (1, 1, 1));
        let o = outcome(&ps, 0.951, 0.299);
        assert_eq!((o.real.unsure, o.false_alarms.unsure), (1, 1));
        // The curve agrees with `outcome` at every whole percent.
        let cal = calibrate(&ps);
        assert_eq!(cal.curve.len(), 101);
        assert_eq!((cal.curve[95].confirmed.real, cal.curve[96].confirmed.real), (1, 0));
        assert_eq!((cal.curve[30].rejected.false_alarms, cal.curve[29].rejected.false_alarms), (1, 0));
        for c in 0..=100u32 {
            for r in 0..c {
                let o = outcome(&ps, line(c), line(r));
                let (conf, rej) = (cal.curve[c as usize].confirmed, cal.curve[r as usize].rejected);
                assert_eq!((o.real.confirmed, o.real.rejected, o.false_alarms.confirmed, o.false_alarms.rejected, o.unlabelled.confirmed, o.unlabelled.rejected), (conf.real, rej.real, conf.false_alarms, rej.false_alarms, conf.unlabelled, rej.unlabelled), "{c} {r}");
            }
        }
    }

    #[test]
    fn no_points_no_recommendation() {
        let cal = calibrate(&[]);
        assert_eq!((cal.counts.total(), cal.recommendation.clone(), cal.curve.len()), (0, None, 101));
        assert!(cal.curve.iter().all(|s| s.confirmed.total() == 0 && s.rejected.total() == 0));
        assert_eq!(sentence(&outcome(&[], 0.7, 0.3)), "There is no real finding among the points; there is no false alarm among the points.");
        assert!(summary(&[], &cal, Some((0.7, 0.3, "file"))).contains("No recommendation"));
    }

    #[test]
    fn the_confirm_line_is_the_lowest_that_confirms_no_false_alarm() {
        // The stored real run's shape: real near 100%, one false alarm at 94.7%.
        let mut spec: Vec<(f64, Label)> = (0..20).map(|i| (0.97 + f64::from(i) / 1000.0, R)).collect();
        spec.extend([(0.739, R), (0.947, F), (0.80, U), (0.91, U)]);
        let cal = calibrate(&points(&spec));
        let r = cal.recommendation.unwrap();
        assert_eq!((r.confirm_at, r.reject_at, r.thin), (0.95, 0.73, true));
        assert!(r.why.starts_with("95% is the lowest confirm line that confirms no false alarm (1 among the points); it keeps 20 of 21 real findings confirmed."), "{}", r.why);
        assert!(r.why.contains("73% is the highest reject line that rejects none of the real findings."), "{}", r.why);
        assert!(r.why.contains("The evidence is thin: only 1 false alarm is among the points."), "{}", r.why);
        let o = outcome(&points(&spec), r.confirm_at, r.reject_at);
        assert_eq!(sentence(&o), "20 of 21 real findings stay confirmed and 1 becomes unsure; the 1 false alarm becomes unsure. Of the 2 not labelled, 0 confirmed, 2 unsure and 0 rejected.");
    }

    #[test]
    fn the_reject_line_stays_five_points_below_the_confirm_line() {
        let mut spec: Vec<(f64, Label)> = (0..6).map(|i| (0.99 - f64::from(i) / 1000.0, R)).collect();
        spec.extend((0..5).map(|i| (0.2 + f64::from(i) / 100.0, F)));
        let r = calibrate(&points(&spec)).recommendation.unwrap();
        assert_eq!((r.confirm_at, r.reject_at, r.thin), (0.25, 0.2, false));
        assert!(r.why.contains("The reject line is 20%, 5 points below the confirm line"), "{}", r.why);
        assert!(!r.why.contains("thin"));
    }

    #[test]
    fn when_separating_costs_half_the_real_findings_it_keeps_90_percent() {
        // Real spread from 50% to 99%; one false alarm at 98%.
        let mut spec: Vec<(f64, Label)> = (0..10).map(|i| (0.5 + f64::from(i) * 0.05, R)).collect();
        spec.push((0.98, F));
        let r = calibrate(&points(&spec)).recommendation.unwrap();
        // 9 of 10 real must stay: the 9th highest is 55%.
        assert_eq!(r.confirm_at, 0.55);
        assert!(r.why.starts_with("Confirming none of the false alarms would need 99%, which keeps only 0 of 10 real findings confirmed. 55% is the highest line that keeps 90% of the real findings confirmed (9 of 10); it still confirms 1 of 1 false alarm."), "{}", r.why);
        assert_eq!(r.reject_at, 0.49);
    }

    #[test]
    fn all_real_keeps_every_one_and_all_false_confirms_none() {
        let r = calibrate(&points(&[(0.9, R), (0.97, R)])).recommendation.unwrap();
        assert_eq!((r.confirm_at, r.reject_at), (0.9, 0.85));
        assert!(r.why.starts_with("There is no false alarm among the points, so the confirm line is the highest that keeps all 2 real findings confirmed: 90%."), "{}", r.why);
        assert!(r.thin);
        let r = calibrate(&points(&[(0.1, F), (0.62, F)])).recommendation.unwrap();
        assert_eq!((r.confirm_at, r.reject_at), (0.63, 0.58));
        assert!(r.why.contains("no real finding among the points to protect"), "{}", r.why);
        // False alarms only, at 1%: the confirm line is 2%, and the reason does not claim a 5-point gap.
        let r = calibrate(&points(&[(0.01, F)])).recommendation.unwrap();
        assert_eq!((r.confirm_at, r.reject_at), (0.02, 0.0));
        assert!(r.why.contains("the reject line is 0%, the highest it can be this close to the confirm line") && !r.why.contains("5 points below"), "{}", r.why);
        // A false alarm at 100%: no line confirms none; 90% of no real findings is any line.
        let r = calibrate(&points(&[(1.0, F)])).recommendation.unwrap();
        assert_eq!(r.confirm_at, 1.0);
        // A real finding at 0%: no reject line spares it.
        let r = calibrate(&points(&[(0.0, R), (0.99, R), (0.5, F)])).recommendation.unwrap();
        assert_eq!((r.confirm_at, r.reject_at), (0.51, 0.0));
        assert!(r.why.contains("Even a reject line at 0% rejects 1 real finding"), "{}", r.why);
        // Only unlabelled points: nothing to choose by.
        let r = calibrate(&points(&[(0.5, U)])).recommendation.unwrap();
        assert_eq!(r.confirm_at, 1.0);
    }

    #[test]
    fn the_sentence_reads_plainly() {
        let o = |real: (u32, u32, u32), f: (u32, u32, u32)| Outcome {
            real: Split { confirmed: real.0, unsure: real.1, rejected: real.2 },
            false_alarms: Split { confirmed: f.0, unsure: f.1, rejected: f.2 },
            unlabelled: Split::default(),
        };
        assert_eq!(sentence(&o((21, 0, 0), (0, 1, 0))), "All 21 real findings stay confirmed; the 1 false alarm becomes unsure.");
        assert_eq!(sentence(&o((1, 0, 0), (1, 0, 0))), "The 1 real finding stays confirmed; the 1 false alarm is confirmed.");
        assert_eq!(sentence(&o((18, 2, 1), (0, 0, 3))), "18 of 21 real findings stay confirmed, 2 become unsure, and 1 is rejected; all 3 false alarms are rejected.");
        assert_eq!(sentence(&o((3, 0, 0), (1, 2, 1))), "All 3 real findings stay confirmed; of the 4 false alarms, 1 confirmed, 2 unsure and 1 rejected.");
    }

    #[test]
    fn the_summary_names_the_lines_in_force_and_the_recommended_ones() {
        let ps = points(&[(0.99, R), (0.947, F)]);
        let s = summary(&ps, &calibrate(&ps), Some((0.7, 0.3, "file")));
        assert!(s.starts_with("Calibration: 2 points from the decision model's chances (1 real, 1 false alarm, 0 not labelled).\nReal findings: from 99% to 99%.\nFalse alarms: from 94.7% to 94.7%.\nRecommended: confirm at 95%"), "{s}");
        assert!(s.contains("At the lines in force (confirmed at 70%, rejected at 30%; file): The 1 real finding stays confirmed; the 1 false alarm is confirmed."), "{s}");
        assert!(s.contains("At the recommended lines: The 1 real finding stays confirmed; the 1 false alarm becomes unsure."), "{s}");
    }
}
