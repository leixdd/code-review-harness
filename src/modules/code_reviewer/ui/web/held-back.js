// Findings of the same kind as one the repository's team dismissed before
// (decision 0035), from the review's own record (`review.learnings`): which
// are held back, the label on a card with the chance and a link to the
// learning, and the line that says what was compared. The link is made only
// when the learnings module is on and the id has the server's form.

import { h } from "../../shell/dom.js";

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function matchOf(review, f) {
  return review.learnings ? review.learnings.matches.find((m) => m.finding_id === f.id) : undefined;
}

export function heldBack(review, f) {
  const m = matchOf(review, f);
  return Boolean(m && m.held_back && !m.posted_by_hand);
}

function plural(n, one, many) {
  return `${n} ${n === 1 ? one : many}`;
}

// The same facts as the server's report says (shared::learnings::LearningsApplied::line).
export function learningsLine(review) {
  const l = review.learnings;
  if (!l) return null;
  const held = l.matches.filter((m) => m.held_back && !m.posted_by_hand).length;
  const labelled = l.matches.filter((m) => !m.held_back).length;
  const byHand = l.matches.filter((m) => m.posted_by_hand).length;
  const failed = l.failed || 0;
  const said = [];
  if (held) said.push(`${plural(held, "finding was", "findings were")} held back: the same kind was dismissed before in this repository.`);
  if (labelled) said.push(`${plural(labelled, "finding is", "findings are")} the same kind as one dismissed before and reported all the same: a critical finding is never held back.`);
  if (byHand) said.push(`${plural(byHand, "finding was", "findings were")} the same kind as one dismissed before and posted by hand.`);
  if (l.by === "same_title") said.push("Without a decision model, only findings with the same title as a dismissed one were compared.");
  if (l.error) {
    said.push(failed
      ? `${plural(failed, "finding", "findings")} could not be compared with what was dismissed before (${l.error}), so nothing was held back for ${failed === 1 ? "it" : "them"}.`
      : `What this repository dismissed before could not be read (${l.error}), so nothing was held back.`);
  }
  return said.length ? h("p", { class: (l.error ? "notice" : "muted") + " learnings-line" }, said.join(" ")) : null;
}

// Adds the label to a finding's card. `linked`: the Learnings page is there.
export function dismissedLabel(card, f, review, linked) {
  const m = matchOf(review, f);
  if (!m) return card;
  const header = card.querySelector("header");
  if (header) header.append(h("span", { class: "badge label-dismissed" }, "Dismissed before in this repository"));
  const how = typeof m.chance === "number" ? `${Math.floor(m.chance * 100 + 1e-6)}% the same kind · decision model` : "the same title";
  const what = linked && UUID.test(m.learning) ? h("a", { href: `/learnings/${m.learning}` }, "the learning") : "a learning";
  card.append(h("p", { class: "muted small" }, `${how}, as `, what,
    m.compared > 1 ? ` (the closest of ${m.compared} compared)` : "",
    m.posted_by_hand ? "; posted by hand." : m.held_back ? "; not posted by itself." : "; posted all the same, because a critical finding is never held back."));
  return card;
}
