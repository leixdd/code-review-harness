// Follow-up reviews of a pull request (the commits since an earlier review):
// the line that says what a follow-up covered, the new / already reported
// label on each finding, the earlier findings whose lines were changed, and
// a pull request's reviews in order. What the server says is put in as text;
// a link is made only from an id of the form the server gives.

import { h } from "../../shell/dom.js";
import { statusBadge, when } from "./parts.js";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

// A posted review's address: only a GitHub https address is made a link.
function postedLink(url) {
  return typeof url === "string" && /^https:\/\/[^\s"<>]+$/.test(url) ? h("a", { href: url, target: "_blank", rel: "noopener" }, "posted") : null;
}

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
  if (follow.rest) return `${plural(kept.length - before, "new finding", "new findings")}, ${before} already reported (not repeated).`;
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
  const lines = [r.rest ? h("p", {}, "The rest of ", reviewLink(r.follows, "the earlier review"), `, at the same commit (${short(r.since_sha)}): the files its ceiling left out.`) : h("p", {}, "Follow-up of ", reviewLink(r.follows, "the earlier review"),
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
// and then each follow-up with the range of commits it covered. Each item
// is the API's PullReview: `follow_up_counts` holds numbers
// ({new, already_reported, lines_changed, whole}), never the arrays a
// review's own `follow_up` has.
export function reviewHistory(reviews) {
  if (!reviews || !reviews.length) return null;
  const count = (n) => (Number.isInteger(n) && n >= 0 ? n : 0);
  return h("ol", { class: "review-history" }, reviews.map((v, i) => {
    const c = v.follow_up_counts && typeof v.follow_up_counts === "object" ? v.follow_up_counts : null;
    const at = v.head_sha ? ` at ${short(v.head_sha)}` : "";
    const left = count(v.not_reviewed);
    const range = v.rest
      ? `the rest of it${at}`
      : v.follows
      ? (c && c.whole ? `follow-up, whole again${at}` : `follow-up ${short(v.since_sha)}..${short(v.head_sha)}`)
      : i === 0 ? `first review${at}` : `whole review again${at}`;
    const counts = c ? `${count(c.new)} new, ${count(c.already_reported)} already reported, ${count(c.lines_changed)} with lines changed` : null;
    const posted = postedLink(v.posted_url);
    return h("li", {},
      reviewLink(v.id, range), " ", statusBadge(v.status),
      v.trigger === "auto" ? [" ", h("span", { class: "badge" }, "auto")] : null,
      posted ? [" ", posted] : null,
      h("span", { class: "muted small block" }, when(v.created_at), counts ? ` · ${counts}` : "", left ? ` · ${plural(left, "file", "files")} not reviewed` : ""));
  }));
}
