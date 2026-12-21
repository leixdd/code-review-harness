---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd) decided to tune the decision model in the harness with our own parameters, whichever provider serves it, on a new page with sliders; the implementer (Claude) chose the recommendation rule, the whole-percent curve and labelling points in the page, not yet reviewed by the owner
---

# The decision model's lines are a profile per model, calibrated on the evaluation set, with a page of sliders

## Context and Problem Statement

The second look (decision 0023) labels a finding from the decision model's chance that it is real, with two lines: confirmed at or above one, rejected at or below the other. The lines were provisional (70% and 30%) and lived in one instruction file for whatever model served the checks. On the first evaluation run with the decision model, it confirmed every finding, the false alarm included: the solid findings sat near 100%, while guesses and nitpicks sat between 74% and 94%, all above the 70% line. The owner saw too many false alarms and asked (2026-12-21, issue #45, backlog B-34) to tune the decision model on our harness with our own parameters, so that changing the provider or the model of the decision checks means setting its own lines, and to do it on a new page with sliders.

## Considered Options

- Keep one pair of lines in the instruction file and change it by hand after reading a run
- A profile per decision model with its lines, chosen on stored evaluation runs, on a page of sliders that shows what a pair of lines does before it is saved
- Retrain or fine-tune the decision model

## Decision Outcome

Chosen option: **a profile per decision model, calibrated on the evaluation set, set on a page of sliders**.

**The owner's decisions (2026-12-21):**

- The lines are ours, per decision model, whatever provider serves it. The model's weights are not ours to retrain; its lines (and later its question and what it is shown) are.
- A **new page of its own**, "Calibration", beside Reviews, Repositories and Settings, with sliders for the lines.

**How it is built:**

- **Where the lines come from**, in the order they win: the flags (`--confirm-at`, `--reject-at`) or else the environment (`REVIEWER_CONFIRM_AT`, `REVIEWER_REJECT_AT`), both lines from one or the other, on the CLI and the server; then the decision model's profile (the server's `decision_profiles` table, keyed by the model's name, read when each review starts), then the instruction file (`check_finding/prompts/settings.md`), which stays the built-in default. The pipeline hands the lines to `check_finding` as a value (`pipeline::Config.check_lines`); the tool reads no table. Every review records the lines it used and where they came from (`usage.decision_lines`: `flag`, `env`, `profile` or `file`). The reasoning band is always the instruction file's, shown on the review page and in the report ("Second look: decision model autotrust/jev-27b-vl, confirmed at 95%, rejected at 30% (profile)").
- **Points**: an evaluation run's `eval.json` keeps, for every finding the decision model checked, the chance it gave and whether the finding was real (`real`: it matched a `must_find`; `false`: it matched a `must_not_find`, or the case counts it as a false alarm; `unlabelled`: anything else). Labels follow the same matching `score_review` scores the run with. An older stored run is scored again without a model to make them.
- **A calibration run** on the server runs the evaluation set on the server's own review model and decision model, off the request, one at a time; or a stored `eval.json` is imported. Both say before they start that a run uses model calls; an import uses none.
- **The page** reads what any pair of lines would do from a curve the server sends once, so moving a slider makes no request; it saves the lines to the profile, or goes back to the default.

**The implementer's choices (not yet reviewed by the owner):**

- **The curve in whole percents**: for every whole percent from 0 to 100, how many real, false and unlabelled points a confirm line there confirms (at or above) and a reject line there rejects (at or below). 101 steps cover what a slider can choose, and the page needs nothing else.
- **The recommendation rule** (`calibrate_checks`): the confirm line is the lowest whole percent at which no false point is confirmed; if that would leave fewer than half the real points confirmed, it is the highest line that keeps 90% of them, and the reason says how many false ones it still confirms. With no false point at all, the highest line that keeps every real point confirmed. The reject line is the highest whole percent at which no real point is rejected, never above the confirm line minus 5 points. With fewer than 5 false points the reason says plainly that the evidence is thin. A recommendation is never applied by itself: "Use the recommended lines" moves the sliders, and a person saves.
- **Labelling points in the page**: a finding its case says nothing about is `unlabelled`; a person can label it real or a false alarm (or relabel any point) on the page, and the calibration is worked out again. The label is kept with the stored run (marked as set by a person), not written back to the case.

### Consequences

- Good: the lines are chosen on evidence and can differ per decision model; a review says which lines labelled it; trying lines costs nothing.
- Good: the evaluation set gained six traps built from false alarms seen on this repository's own pull requests, so there is something false to calibrate against.
- Bad: the evidence is thin. On the stored real run (Claude Code with Sonnet reviewing, the decision model checking, 2026-12-21) there were 52 points: 21 real, 1 false alarm, 30 unlabelled; the recommendation is 95% and 90% and says the evidence is thin. A line alone cannot separate a wrong finding the model puts at 97% from a right one; that needs context (B-02) or a better question.
- Bad: a reject line as high as 90% labels many unlabelled findings rejected; they are kept and shown apart, never removed, but a person should label more points before trusting it.

## More Information

Backlog B-34. Not built yet: profiles for the question and what the model is shown (`question.md`, `shown.md`), and comparing two decision models side by side on the same run. Revisit the rule once there are 20 or more labelled false alarms.
