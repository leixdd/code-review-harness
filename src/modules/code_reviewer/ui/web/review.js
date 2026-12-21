// One review: its progress while it runs, then its findings. Everything a
// model or a repository wrote is put in as text.

import { get } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { money, pullLabel, statusBadge } from "./parts.js";
import { postPanel } from "./post-preview.js";

const SEVERITIES = ["critical", "major", "minor", "trivial", "info"];

function rejected(f) {
  return f.check && f.check.verdict === "rejected";
}

function finding(f) {
  const check = f.check
    ? h("p", { class: "check-line" },
        h("span", { class: "badge verdict-" + f.check.verdict }, f.check.verdict.replace("_", " ")),
        f.check.confidence === null ? "" : ` ${Math.round(f.check.confidence * 100)}% sure. `,
        f.check.reason)
    : null;
  return h("article", { class: "finding sev-" + f.severity },
    h("header", {}, h("span", { class: "badge sev" }, f.severity), h("code", {}, `${f.file}:${f.line}`)),
    h("h3", {}, f.title),
    h("p", {}, f.comment),
    f.suggestion ? h("div", { class: "suggestion" }, h("span", { class: "muted" }, "Suggested fix"), h("pre", {}, f.suggestion)) : null,
    check,
    h("p", { class: "muted small" }, `${f.id} · ${f.source}`));
}

function running(r) {
  const p = r.progress || {};
  const waiting = r.queued_ahead === undefined || r.queued_ahead === null
    ? "Waiting for a free slot…"
    : `Waiting for a free slot (${r.queued_ahead} ahead).`;
  const lines = [h("p", {}, r.status === "queued" ? waiting : `Working: ${r.stage || "starting"}…`)];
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
    lines.push(h("div", { class: "actions" }, open));
  } else if (r.status === "failed") {
    lines.push(h("p", { class: "muted" }, "Not posted: the review failed."));
  } else {
    lines.push(h("p", { class: "muted" }, r.post ? "It is posted to the pull request when it finishes." : "It waits to be posted when it finishes."));
  }
  return h("section", { class: "card pull-card" }, lines, area);
}

function done(r) {
  const review = r.review;
  const kept = review.findings.filter((f) => !rejected(f)).sort((a, b) => SEVERITIES.indexOf(a.severity) - SEVERITIES.indexOf(b.severity));
  const doubtful = review.findings.filter(rejected);
  const g = review.guidelines;
  const source = g.source === "default" ? `the built-in defaults (${g.defaults.join(", ")})` : g.source === "repository" ? "the repository's own" : "given with the request";
  const out = [
    h("section", { class: "card " + (review.status === "complete" ? "" : "warn") },
      h("p", { class: "headline" }, r.headline),
      h("p", { class: "muted" }, `Compared: ${review.scope}. Guidelines: ${source}.` + (g.stacks.length ? ` Stack detected: ${g.stacks.join(", ")}.` : "")),
      g.notice ? h("p", { class: "notice" }, g.notice) : null,
      h("p", { class: "muted" }, r.usage_note ? `${r.usage_note} ` : r.actual_usd === null ? "" : `Cost: ${money(r.actual_usd)}. `, h("a", { href: `/api/reviews/${r.id}/report`, target: "_blank" }, "Report as Markdown"))),
  ];
  if (kept.length) out.push(h("section", {}, h("h2", {}, `Findings (${kept.length})`), kept.map(finding)));
  if (doubtful.length) {
    out.push(h("section", {}, h("h2", {}, `Likely false positives (${doubtful.length})`),
      h("p", { class: "muted" }, "The check disagreed with these. They are kept so you can judge."), doubtful.map(finding)));
  }
  if (review.skipped.length) {
    out.push(h("section", {}, h("h2", {}, "Not reviewed"),
      h("ul", {}, review.skipped.map((s) => h("li", { class: s.by_design ? "" : "error" }, h("code", {}, s.file), ": " + s.reason)))));
  }
  if (review.files_reviewed.length) {
    out.push(h("section", {}, h("h2", {}, "Reviewed"), h("ul", {}, review.files_reviewed.map((f) => h("li", {}, h("code", {}, f))))));
  }
  return out;
}

export function drawReview(main, id) {
  const title = h("h1", {}, "Review");
  const body = h("div", {});
  main.append(h("p", {}, h("a", { href: "/reviews" }, "← All reviews")), title, body);
  let timer = null;
  let stopped = false;
  async function load() {
    try {
      const r = await get("/reviews/" + id);
      if (stopped) return;
      clear(title).append("Review ", statusBadge(r.status));
      clear(body);
      const pull = pullCard(r, load);
      if (pull) body.append(pull);
      if (r.status === "done") body.append(...done(r));
      else if (r.status === "failed") {
        body.append(h("section", { class: "card warn" }, h("p", { class: "headline" }, "The review failed. This is not a clean result."), h("p", { class: "error" }, r.error || ""),
          r.usage_note ? h("p", { class: "muted" }, r.usage_note)
            : r.actual_usd === null ? null : h("p", { class: "muted" }, `It had spent ${money(r.actual_usd)}.`)));
      } else {
        body.append(running(r));
        timer = setTimeout(load, 2000);
      }
    } catch (err) {
      clear(body).append(h("p", { class: "error" }, err.message));
    }
  }
  load();
  return () => {
    stopped = true;
    clearTimeout(timer);
  };
}
