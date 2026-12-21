// Follow-up reviews of a pull request (the commits since an earlier review):
// the line that says what a follow-up covered, the new / already reported
// label on each finding, the earlier findings whose lines were changed, and
// a pull request's reviews in order. What the server says is put in as text;
// a link is made only from an id of the form the server gives.

import { h } from "../../shell/dom.js";
import { statusBadge, when } from "./parts.js";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

function short(sha) {
  return typeof sha === "string" ? sha.slice(0, 7) : "";
}

function plural(n, one, many) {
  return `${n} ${n === 1 ? one : many}`;
}

function rejected(f) {
  return f.check && f.check.verdict === "rejected";
}

function already(follow, f) {
  return follow.already_reported.some((s) => s.finding_id === f.id);
}

function reviewLink(id, text) {
  return typeof id === "string" && UUID.test(id) ? h("a", { href: "/reviews/" + id }, text) : text;
}

// The follow-up in one line, as the server's report says it
// (shared::types::FollowUp::line).
export function followUpLine(follow, findings) {
  const kept = findings.filter((f) => !rejected(f));
  const before = kept.filter((f) => already(follow, f)).length;
  const what = follow.whole
    ? `Follow-up of ${short(follow.head)}, reviewed whole: ${follow.whole}`
    : `Follow-up of the commits since ${short(follow.since)} (now ${short(follow.head)})`;
  const changed = follow.whole ? "which earlier lines changed is not known" : `${plural(follow.lines_changed.length, "earlier finding", "earlier findings")} whose lines were changed`;
  return `${what}: ${plural(kept.length - before, "new finding", "new findings")}, ${before} already reported (not repeated), ${changed}.`;
}

// For the review page: which review this one follows and what it covered.
export function followsCard(r) {
  const follow = r.review && r.review.follow_up;
  if (!r.follows && !follow) return null;
  const lines = [h("p", {}, "Follow-up of ", reviewLink(r.follows, "the earlier review"),
    r.since_sha ? `: the commits since ${short(r.since_sha)}` : "", ".")];
  if (follow) {
    lines.push(h("p", { class: follow.whole ? "notice" : "muted" }, followUpLine(follow, r.review.findings)));
    lines.push(h("p", { class: "muted small" }, "Findings an earlier review already reported are labelled and not posted again; only new ones are."));
  }
  return h("section", { class: "card follow-up" }, lines);
}

// A finding's card with its follow-up label in its header: "new", or
// "already reported" with a link to the review that first reported it.
export function labelFinding(card, f, follow) {
  if (!follow) return card;
  const first = follow.already_reported.find((s) => s.finding_id === f.id);
  const header = card.querySelector("header");
  const badge = h("span", { class: "badge " + (first ? "label-already" : "label-new") }, first ? "already reported" : "new");
  if (header) header.append(badge);
  if (first) card.append(h("p", { class: "muted small" }, "First reported in ", reviewLink(first.review_id, "an earlier review"), ` (${first.earlier_id}); not posted again.`));
  return card;
}

// The earlier findings whose lines the new commits changed: "addressed?".
export function linesChangedSection(follow) {
  if (!follow || !follow.lines_changed.length) return null;
  return h("section", { class: "lines-changed" },
    h("h2", {}, `Addressed? Earlier findings whose lines were changed (${follow.lines_changed.length})`),
    h("p", { class: "muted" }, "The new commits changed or removed the lines these point at. Whether the problem is gone was not checked."),
    h("ul", {}, follow.lines_changed.map((c) => h("li", {},
      h("span", { class: "badge sev" }, c.finding.severity), " ",
      h("code", {}, `${c.finding.file}:${c.finding.line}`), " ", c.finding.title, " · ",
      reviewLink(c.review_id, "earlier review")))));
}

// For the repository page: a pull request's reviews in order, the first
// and then each follow-up with the range of commits it covered.
export function reviewHistory(reviews) {
  if (!reviews || !reviews.length) return null;
  return h("ol", { class: "review-history" }, reviews.map((v, i) => {
    const at = v.head_sha ? ` at ${short(v.head_sha)}` : "";
    const range = v.follows
      ? (v.follow_up && v.follow_up.whole ? `follow-up, whole again${at}` : `follow-up ${short(v.since_sha)}..${short(v.head_sha)}`)
      : i === 0 ? `first review${at}` : `whole review again${at}`;
    const counts = v.follow_up
      ? `${v.follow_up.new} new, ${v.follow_up.already_reported} already reported, ${v.follow_up.lines_changed} with lines changed`
      : null;
    return h("li", {},
      h("a", { href: "/reviews/" + v.id }, range), " ", statusBadge(v.status),
      v.trigger === "auto" ? [" ", h("span", { class: "badge" }, "auto")] : null,
      v.posted_url ? [" ", h("a", { href: v.posted_url, target: "_blank", rel: "noopener" }, "posted")] : null,
      h("span", { class: "muted small block" }, when(v.created_at), counts ? ` · ${counts}` : ""));
  }));
}
