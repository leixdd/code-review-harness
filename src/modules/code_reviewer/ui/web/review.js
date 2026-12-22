// One review: its progress while it runs, then its findings. Everything a
// model or a repository wrote is put in as text. While it runs, its stage
// and progress events update the running card in place; its start and end
// refetch it once. It asks every two seconds only while the live
// connection is down. An open post preview is never redrawn by an event.
// When the insights module is on, each finding of a done review gets its
// mark buttons from the registry's "insights.feedback" hook; when the
// learnings module is on, "Don't flag this here" from "learnings.dismiss".

import { get } from "../../shell/api.js";
import { hook } from "../../shell/registry.js";
import { h, clear } from "../../shell/dom.js";
import { may, needs } from "../../shell/session.js";
import { money, pullLabel, statusBadge } from "./parts.js";
import { postPanel } from "./post-preview.js";
import { followsCard, labelFinding, linesChangedSection } from "./follow-up.js";
import { ceilingCard, rankedFiles } from "./ceiling.js";
import { changeSummary } from "./change-summary.js";
import { labelFix } from "./exact-fix.js";
import { checkCard } from "./merge-check.js";
import { repliesFor } from "./replies.js";
import { dismissed, heldBack, labelHeld, learningLabel, learningsLine } from "./held-back.js";
import { waitingWords } from "./limits.js";
import { REVIEW_STATUS, debounced, fallback, listen } from "./live.js";

const SEVERITIES = ["critical", "major", "minor", "trivial", "info"];

// The OWASP Top 10, 2025 edition: the stored ids a finding may carry
// (checked by the server; `OWASP_TOP_10` in src/shared/types.rs) and our
// names for them. A tag of any other form is not shown.
const OWASP = {
  "A01:2025": "Broken Access Control",
  "A02:2025": "Security Misconfiguration",
  "A03:2025": "Software Supply Chain Failures",
  "A04:2025": "Cryptographic Failures",
  "A05:2025": "Injection",
  "A06:2025": "Insecure Design",
  "A07:2025": "Authentication Failures",
  "A08:2025": "Software or Data Integrity Failures",
  "A09:2025": "Security Logging and Alerting Failures",
  "A10:2025": "Mishandling of Exceptional Conditions",
};

function owaspOf(f) {
  return f.owasp && Object.hasOwn(OWASP, f.owasp) ? f.owasp : null;
}

// "OWASP A03 Injection · CWE-89" as badges, or nothing.
function securityTag(f) {
  const id = owaspOf(f);
  const cwe = typeof f.cwe === "string" && /^CWE-\d{1,5}$/.test(f.cwe) ? f.cwe : null;
  if (!id && !cwe) return null;
  return h("span", { class: "security-tag" },
    id ? h("span", { class: "badge owasp" }, `OWASP ${id} ${OWASP[id]}`) : null,
    cwe ? h("span", { class: "badge cwe" }, cwe) : null);
}

// The findings tagged with an OWASP category, counted per category.
function byOwasp(findings) {
  return Object.keys(OWASP)
    .map((id) => [id, findings.filter((f) => owaspOf(f) === id).length])
    .filter(([, n]) => n > 0);
}

function rejected(f) {
  return f.check && f.check.verdict === "rejected";
}

// How sure the check was: the decision model's chance that the finding is
// real ("91% likely real · decision model"), else the chat model's own
// confidence ("80% sure"); checks stored before have no probability.
function howSure(c) {
  if (c.probability != null) return ` ${Math.round(c.probability * 100)}% likely real · decision model. `;
  if (c.confidence != null) return ` ${Math.round(c.confidence * 100)}% sure. `;
  return " ";
}

// `marks`: the insights module's mark buttons for this review, if it is on;
// `dismiss`: the learnings module's button, for a pull request's review.
function finding(f, marks, dismiss, replies) {
  const check = f.check
    ? h("p", { class: "check-line" },
        h("span", { class: "badge verdict-" + f.check.verdict }, f.check.verdict.replace("_", " ")),
        howSure(f.check),
        f.check.reason)
    : null;
  return h("article", { class: "finding sev-" + f.severity },
    h("header", {}, h("span", { class: "badge sev" }, f.severity), h("code", {}, `${f.file}:${f.line}`), securityTag(f)),
    h("h3", {}, f.title),
    h("p", {}, f.comment),
    f.suggestion ? h("div", { class: "suggestion" }, h("span", { class: "muted" }, "Suggested fix"), h("pre", {}, f.suggestion)) : null,
    check,
    h("p", { class: "muted small" }, `${f.id} · ${f.source}`),
    marks ? marks.node(f.id) : null,
    dismiss ? dismiss.node(f) : null,
    replies ? replies.node(f.id) : null);
}

function running(r) {
  const p = r.progress || {};
  const waiting = r.waiting
    ? [waitingWords(r.waiting), ` It then starts by itself.${may("reviewer") ? " To run it now, press Review now on its repository's page." : ""}`]
    : r.queued_ahead === undefined || r.queued_ahead === null
    ? "Waiting for a free slot…"
    : `Waiting for a free slot (${r.queued_ahead} ahead).`;
  const working = r.stage === "dependencies" ? "Checking dependencies for known vulnerabilities…"
    : r.stage === "learnings" ? "Comparing the findings with what this repository dismissed before…"
    : r.stage === "summary" ? "The review is done; waiting for the summary of the change…"
    : r.stage === "indexing" ? "Reading the repository for context beyond the diff…"
    : `Working: ${r.stage || "starting"}…`;
  const lines = [h("p", {}, r.status === "queued" ? waiting : working)];
  if (p.guidelines && p.guidelines.notice) lines.push(h("p", { class: "notice" }, p.guidelines.notice));
  if (p.batches_total) lines.push(h("p", {}, `${p.batches_done} of ${p.batches_total} part${p.batches_total === 1 ? "" : "s"} reviewed.`));
  if (p.checks_total) lines.push(h("p", {}, `${p.checks_done} of ${p.checks_total} finding${p.checks_total === 1 ? "" : "s"} checked.`));
  return h("section", { class: "card", role: "status" }, lines);
}

// Which pull request the review was of, and whether it was posted there.
function pullCard(r, reload) {
  if (!r.pull) return null;
  const p = r.pull;
  const area = h("div", {});
  const lines = [
    h("p", {}, "Pull request: ", p.html_url ? h("a", { href: p.html_url, target: "_blank", rel: "noopener" }, pullLabel(r)) : pullLabel(r),
      r.trigger === "auto" ? [" ", h("span", { class: "badge" }, "auto")] : null,
      p.head_sha ? h("span", { class: "muted" }, ` at ${p.head_sha.slice(0, 7)}`) : null),
  ];
  if (r.posted_url) {
    lines.push(h("p", {}, "Posted to the pull request: ", h("a", { href: r.posted_url, target: "_blank", rel: "noopener" }, r.posted_url)));
    if (r.post_note) lines.push(h("p", { class: "notice post-note" }, r.post_note));
  } else if (r.status === "done") {
    if (r.post_error) lines.push(h("p", { class: "error" }, r.post_error));
    else lines.push(h("p", { class: "muted" }, "Not posted: this repository's reviews wait to be posted with the Post button."));
    const open = h("button", { type: "button", class: "primary" }, "Post to pull request");
    open.addEventListener("click", () => {
      open.hidden = true;
      clear(area).append(postPanel(r.id, () => reload(), () => {
        clear(area);
        open.hidden = false;
        open.focus();
      }));
    });
    lines.push(needs("reviewer", h("div", { class: "actions" }, open)));
  } else if (r.status === "failed") {
    lines.push(h("p", { class: "muted" }, "Not posted: the review failed."));
  } else {
    lines.push(h("p", { class: "muted" }, r.post ? "It is posted to the pull request when it finishes." : "It waits to be posted when it finishes."));
  }
  return h("section", { class: "card pull-card" }, lines, area);
}

// The context beyond the diff in one line, as the report says it
// (shared::types::ContextUsed::line). The error is the server's text, shown as text.
function contextLine(c) {
  if (c.error) return `Context: none (the repository could not be indexed: ${c.error}); the diff was reviewed without it.`;
  let line = `Context: ${c.pieces} piece${c.pieces === 1 ? "" : "s"} from ${c.files_indexed} indexed file${c.files_indexed === 1 ? "" : "s"}`;
  if (c.left_out > 0) line += `, ${c.left_out} piece${c.left_out === 1 ? "" : "s"} left out for the size budget`;
  if (c.files_left_out > 0) line += `, ${c.files_left_out} file${c.files_left_out === 1 ? "" : "s"} not indexed`;
  if (c.truncated_tree) line += ", the host listed only part of the repository";
  return line + ".";
}

// Where the guidelines came from; the default files edited on the server
// (the guidelines page) are named (decision 0031).
function guidelinesSource(g) {
  const edited = g.overridden || [];
  if (g.source === "default") return edited.length ? `the defaults (${g.defaults.join(", ")}), with ${edited.join(", ")} as edited on this server` : `the built-in defaults (${g.defaults.join(", ")})`;
  if (g.source === "repository") return "the repository's own";
  if (g.source === "repository_override") return "stored on this server for the repository, which has no .reviewer/guidelines.md";
  return "given with the request";
}

function done(r, marks, dismiss, replies, go) {
  const review = r.review;
  const listed = review.findings.filter((f) => !rejected(f)).sort((a, b) => SEVERITIES.indexOf(a.severity) - SEVERITIES.indexOf(b.severity));
  const held = listed.filter((f) => heldBack(review, f));
  const kept = listed.filter((f) => !heldBack(review, f));
  const doubtful = review.findings.filter(rejected);
  const g = review.guidelines;
  const source = guidelinesSource(g);
  // What the change does comes first: where to start reading.
  const summary = changeSummary(r);
  const out = [
    ...(summary ? [summary] : []),
    h("section", { class: "card " + (review.status === "complete" ? "" : "warn") },
      h("p", { class: "headline" }, r.headline),
      h("p", { class: "muted" }, `Compared: ${review.scope}. Guidelines: ${source}.` + (g.stacks.length ? ` Stack detected: ${g.stacks.join(", ")}.` : "")),
      g.texts && g.texts.length ? h("p", { class: "muted small guideline-texts" }, "Guideline texts: " + g.texts.map((t) => `${t.name} ${t.fingerprint}`).join(", ") + ".") : null,
      g.notice ? h("p", { class: "notice" }, g.notice) : null,
      review.context ? h("p", { class: review.context.error ? "notice" : "muted" }, contextLine(review.context)) : null,
      learningsLine(review),
      // The repository's review rules in force when it started, unless they were the defaults.
      r.rules ? h("p", { class: "muted rules-used" }, r.rules) : null,
      // The models each job used, and where each value came from.
      modelsLine(r),
      // Which decision model labelled the findings, at which lines, and where they came from.
      r.second_look ? h("p", { class: "muted second-look" }, r.second_look + ". ", h("a", { href: "/calibration" }, "Calibration")) : null,
      h("p", { class: "muted" }, r.usage_note ? `${r.usage_note} ` : r.actual_usd === null ? "" : `Cost: ${money(r.actual_usd)}. `, r.given_up_note ? `${r.given_up_note} ` : "", h("a", { href: `/api/reviews/${r.id}/report`, target: "_blank" }, "Report as Markdown"))),
  ];
  // The files a ceiling left out, whole, and the button that reviews them.
  const cut = ceilingCard(r, go);
  if (cut) out.push(cut);
  // A follow-up: what it follows, its labels, the earlier lines changed.
  const follow = review.follow_up || null;
  const card = followsCard(r);
  if (card) out.push(card);
  // One turned down already is not offered again.
  const findingOf = (f) => learningLabel(labelHeld(labelFinding(labelFix(finding(f, marks, r.pull && !dismissed(review, f) ? dismiss : null, replies), f, r.exact_fixes), f, follow), f, r.held_back), f, review, Boolean(dismiss));
  // One held back is counted too, and said to be (shared::types::owasp_counts).
  const security = byOwasp(listed);
  if (security.length) {
    out.push(h("section", { class: "card" }, h("h2", {}, "Security findings by OWASP category" + (held.some(owaspOf) ? ", those held back included" : "")),
      h("ul", {}, security.map(([id, n]) => h("li", {}, `${id} ${OWASP[id]}: ${n}`)))));
  }
  if (kept.length) out.push(h("section", {}, h("h2", {}, `Findings (${kept.length})`), kept.map(findingOf)));
  if (held.length) {
    out.push(h("section", { class: "held-back" }, h("h2", {}, `Held back (${held.length})`),
      h("p", { class: "muted" }, "Not posted by themselves. They are kept so you can judge; tick one in the post's preview to post it."), held.map(findingOf)));
  }
  if (doubtful.length) {
    out.push(h("section", {}, h("h2", {}, `Likely false positives (${doubtful.length})`),
      h("p", { class: "muted" }, "The check disagreed with these. They are kept so you can judge."), doubtful.map(findingOf)));
  }
  const changed = linesChangedSection(follow);
  if (changed) out.push(changed);
  if (replies) out.push(replies.earlier());
  if (review.skipped.length) {
    out.push(h("section", {}, h("h2", {}, r.ceiling && r.ceiling.not_reviewed.length ? "Not reviewed for another reason" : "Not reviewed"),
      h("ul", {}, review.skipped.map((s) => h("li", { class: s.by_design ? "" : "error" }, h("code", {}, s.file), ": " + s.reason)))));
  }
  if (review.cut && review.cut.taken.length) {
    // In order of risk, each with why it came where it did.
    out.push(h("section", {}, h("h2", {}, `Reviewed (${review.cut.taken.length})`), rankedFiles(review.cut.taken)));
  } else if (review.files_reviewed.length) {
    out.push(h("section", {}, h("h2", {}, "Reviewed"), h("ul", {}, review.files_reviewed.map((f) => h("li", {}, h("code", {}, f))))));
  }
  return out;
}

export function drawReview(main, id, go) {
  const title = h("h1", {}, "Review");
  const body = h("div", {});
  main.append(h("p", {}, h("a", { href: "/reviews" }, "← All reviews")), title, body);
  let stopped = false;
  let r = null;
  const feedbackFor = hook("insights.feedback");
  const marks = feedbackFor ? feedbackFor(id) : null;
  const dismissFor = hook("learnings.dismiss");
  const dismiss = dismissFor ? dismissFor(id) : null;
  // Only a pull request's review has any; made once it is known to be one.
  let replies = null;
  let card = null;
  const under = () => r && (r.status === "queued" || r.status === "running");
  // The post preview, the merge check's reason or an answer is open: what the person
  // is writing stays.
  const editing = () => body.querySelector(".post-panel, .pass-panel") !== null || Boolean(replies && replies.editing());
  // The fallback keeps an open preview too: it waits and asks again.
  const poll = fallback(() => (editing() ? poll.arm() : load()), 2000, under);
  async function load() {
    try {
      r = await get("/reviews/" + id);
      if (stopped) return;
      if (r.pull && !replies) replies = repliesFor(id, refresh);
      card = null;
      clear(title).append("Review ", statusBadge(r.status));
      clear(body);
      const pull = pullCard(r, load);
      if (pull) body.append(pull);
      const check = checkCard(r, load);
      if (check) body.append(check);
      if (r.status === "done") body.append(...done(r, marks, dismiss, replies, go));
      else if (r.status === "failed") {
        body.append(h("section", { class: "card warn" }, h("p", { class: "headline" }, "The review failed. This is not a clean result."), h("p", { class: "error" }, r.error || ""),
          r.usage_note ? h("p", { class: "muted" }, r.usage_note)
            : r.actual_usd === null ? null : h("p", { class: "muted" }, `It had spent ${money(r.actual_usd)}.`),
          r.given_up_note ? h("p", { class: "muted" }, r.given_up_note) : null));
      } else {
        card = running(r);
        body.append(card);
      }
    } catch (err) {
      if (!stopped) clear(body).append(h("p", { class: "error" }, err.message));
    }
    if (!stopped) poll.arm();
  }
  const refresh = debounced(() => {
    if (!editing()) load();
  });
  const mine = (fn) => (data) => {
    if (data && data.id === id) fn(data);
  };
  // Stage and progress come with what the card shows: patched in place.
  function patch(fields) {
    if (!r || !card || r.status === "done" || r.status === "failed") return;
    if (r.status === "queued") {
      r.status = "running";
      clear(title).append("Review ", statusBadge(r.status));
    }
    Object.assign(r, fields);
    const next = running(r);
    card.replaceWith(next);
    card = next;
  }
  const unlisten = listen([
    ["review.stage", mine((d) => patch({ stage: d.stage }))],
    ["review.progress", mine((d) => patch({ progress: { ...(r && r.progress), ...d } }))],
    [REVIEW_STATUS, mine(refresh)],
    // A queued review says how many are ahead of it.
    [["queue.changed", "limits.changed"], () => r && r.status === "queued" && refresh()],
    // The merge check of its commit was set, or refused.
    ["pulls.changed", (d) => r && r.check && d.repository_id === r.repository_id && refresh()],
    ["live.resync", refresh],
    ["live.state", poll.state],
  ]);
  load();
  // A changed answer that is not saved: asked before leaving, by the shell
  // (stay) or the browser.
  const unsaved = () => Boolean(replies && replies.unsaved());
  const onUnload = (event) => {
    if (unsaved()) {
      event.preventDefault();
      event.returnValue = "";
    }
  };
  window.addEventListener("beforeunload", onUnload);
  const leave = () => {
    stopped = true;
    poll.stop();
    refresh.cancel();
    unlisten();
    window.removeEventListener("beforeunload", onUnload);
    if (marks) marks.stop();
    if (dismiss) dismiss.stop();
    if (replies) replies.stop();
  };
  leave.stay = () => unsaved() && !window.confirm("Leave without saving? What you wrote in a draft answer is lost.");
  return leave;
}

// "Models: review: api m (effort low) at api.novita.ai, all default;
// check: decision d (provider from the environment)." From usage.jobs.
const FROM_WORDS = { env: "environment", saved: "saved", default: "default" };
function modelsLine(r) {
  const jobs = r.usage && r.usage.jobs;
  if (!jobs || !Object.keys(jobs).length) return r.models ? h("p", { class: "muted models-used" }, `Models: ${r.models}.`) : null;
  const names = ["review", "check", "summary"].filter((n) => jobs[n]).concat(Object.keys(jobs).filter((n) => !["review", "check", "summary"].includes(n)));
  const parts = names.map((name) => {
    const u = jobs[name];
    const from = Object.entries(u.from || {});
    const same = from.length && from.every(([, f]) => f === from[0][1]);
    const order = ["provider", "model", "effort", "base_url"];
    from.sort((a, b) => order.indexOf(a[0]) - order.indexOf(b[0]));
    const said = same ? `all ${FROM_WORDS[from[0][1]] || from[0][1]}` : from.map(([k, f]) => `${k.replace("_", " ")}: ${FROM_WORDS[f] || f}`).join(", ");
    const asked = u.asked ? `, asked as ${u.asked}` : "";
    const what = `${u.provider} ${u.model || "(its default model)"}${u.effort ? ` (effort ${u.effort})` : ""}${u.base_url ? ` at ${u.base_url.replace(/^[a-z]+:\/\//, "").split("/")[0]}` : ""}`;
    return `${name}: ${what} (${said}${asked})`;
  });
  return h("p", { class: "muted models-used" }, `Models: ${parts.join("; ")}.`);
}
