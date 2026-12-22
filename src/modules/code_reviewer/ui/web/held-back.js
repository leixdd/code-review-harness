// Findings held back from posting (`review.held_back`: below the minimum
// severity, decision 0034, or dismissed before, decision 0035), and what
// was compared with the repository's learnings (`review.learnings`): the
// labels on a card, with the chance and a link to the learning, and the line
// that says what else to know. The link is made only when the learnings
// module is on and the id has the server's form.

import { h } from "../../shell/dom.js";

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function matchOf(review, f) {
  return review.learnings ? review.learnings.matches.find((m) => m.finding_id === f.id) : undefined;
}

function heldOf(review, id) {
  return (review.held_back || []).find((x) => x.finding_id === id);
}

// Held back, and not posted by hand since.
export function heldBack(review, f) {
  const held = heldOf(review, f.id);
  return Boolean(held && !held.posted_by_hand);
}

// Held back as the same kind as one dismissed before, posted by hand or not:
// the reason stored, as the server reads it (`Review::dismissed`).
export function dismissed(review, f) {
  const held = heldOf(review, f.id);
  return Boolean(held && held.reason.kind === "dismissed");
}

function plural(n, one, many) {
  return `${n} ${n === 1 ? one : many}`;
}

// The same facts as the server's report says (shared::learnings::LearningsApplied::line).
export function learningsLine(review) {
  const l = review.learnings;
  if (!l) return null;
  const labelled = l.matches.filter((m) => !dismissed(review, { id: m.finding_id })).length;
  const failed = l.failed || 0;
  const said = [];
  if (labelled) said.push(`${plural(labelled, "finding is", "findings are")} the same kind as one dismissed before and reported all the same: a critical finding is never held back.`);
  if (l.by === "same_title") said.push("Without a decision model, only findings with the same title as a dismissed one were compared.");
  if (l.error) {
    said.push(failed
      ? `${plural(failed, "finding", "findings")} could not be compared with what was dismissed before (${l.error}), so ${failed === 1 ? "it was" : "they were"} not held back for that.`
      : `What this repository dismissed before could not be read (${l.error}), so nothing was held back for that.`);
  }
  return said.length ? h("p", { class: (l.error ? "notice" : "muted") + " learnings-line" }, said.join(" ")) : null;
}

// Says on a finding's card that it was held back, and why. `reasons`: the
// server's `held_back`, with the reason in words.
export function labelHeld(card, f, reasons) {
  const held = (reasons || []).find((x) => x.finding_id === f.id);
  if (!held) return card;
  const header = card.querySelector("header");
  if (header) header.append(h("span", { class: "badge label-held" }, held.posted_by_hand ? "posted by hand" : "held back"));
  card.append(h("p", { class: "muted small" }, held.posted_by_hand ? `Held back (${held.why}); posted by hand.` : `Not posted to the pull request: ${held.why}.`));
  return card;
}

// Says which learning a finding is like, and how that was found; one that
// is not held back (critical) also gets the badge. `linked`: the Learnings
// page is there.
export function learningLabel(card, f, review, linked) {
  const m = matchOf(review, f);
  if (!m) return card;
  const held = dismissed(review, f);
  const header = card.querySelector("header");
  if (header && !held) header.append(h("span", { class: "badge label-dismissed" }, "Dismissed before in this repository"));
  const how = typeof m.chance === "number" ? `${Math.floor(m.chance * 100 + 1e-6)}% the same kind · decision model` : "the same title";
  const what = linked && UUID.test(m.learning) ? h("a", { href: `/learnings/${m.learning}` }, "the learning") : "a learning";
  card.append(h("p", { class: "muted small" }, `${how}, as `, what,
    m.compared > 1 ? ` (the closest of ${m.compared} compared)` : "",
    held ? "." : "; posted all the same, because a critical finding is never held back."));
  return card;
}
