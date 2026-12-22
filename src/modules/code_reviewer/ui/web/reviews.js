// The Reviews page: ask for a review, and the recent ones. The checks on
// the request are the server's; this page only shows what it answers.
// The list follows the server's events (any review's change refetches it,
// once per burst); it asks every few seconds only while the live
// connection is down and a review is under way. The form is never redrawn.

import { get, post } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { may } from "../../shell/session.js";
import { ceilingEstimate } from "./ceiling.js";
import { money, pullLabel, statusBadge, when } from "./parts.js";
import { debounced, fallback, listen } from "./live.js";
import { limitsLine, waitingWords } from "./limits.js";

export function drawList(main, go) {
  let source = "repo";
  const repo = h("select", { id: "repo" });
  const base = h("input", { id: "base", value: "main", spellcheck: "false" });
  const head = h("input", { id: "head", placeholder: "the working tree", spellcheck: "false" });
  const diff = h("textarea", { id: "diff", rows: "8", spellcheck: "false", placeholder: "diff --git a/… b/…" });
  const guidelines = h("textarea", { id: "guidelines", rows: "4", placeholder: "Leave empty to use the repository's own, or the defaults for its stack." });
  const checks = h("input", { id: "checks", type: "checkbox", checked: true });
  const note = h("div", { class: "note", role: "status" });
  const repoFields = h("div", { class: "fields" },
    field("repo", "Repository", repo, "A checkout in the server's repos folder."),
    field("base", "Compare against", base),
    field("head", "Branch or commit to review", head, "Empty reviews the working tree."));
  const diffFields = h("div", { class: "fields", hidden: true }, field("diff", "Unified diff", diff));

  const tabs = ["repo", "diff"].map((kind) =>
    h("button", { type: "button", class: kind === source ? "tab current" : "tab", "aria-pressed": String(kind === source), onclick: () => pick(kind) },
      kind === "repo" ? "A repository" : "Paste a diff"));
  function pick(kind) {
    source = kind;
    tabs.forEach((t, i) => {
      const on = ["repo", "diff"][i] === kind;
      t.className = on ? "tab current" : "tab";
      t.setAttribute("aria-pressed", String(on));
    });
    repoFields.hidden = kind !== "repo";
    diffFields.hidden = kind !== "diff";
  }

  function body() {
    const b = source === "repo" ? { repo: repo.value, base: base.value, head: head.value } : { diff: diff.value };
    if (guidelines.value.trim()) b.guidelines = guidelines.value;
    b.checks = checks.checked;
    return b;
  }

  async function estimate() {
    clear(note).append("Working it out…");
    try {
      const { estimate: e, guidelines: g } = await post("/estimates", body());
      clear(note);
      if (g.notice) note.append(h("p", { class: "notice" }, g.notice));
      else note.append(h("p", {}, g.source === "repository" ? "The repository's own guidelines will be used." : "Your guidelines will be used."));
      note.append(h("p", {}, e.batches === 0
        ? "Nothing in this change would be sent for review."
        : e.priced === false
          ? `${e.no_price || "No per-call price."} ${e.batches} request${e.batches === 1 ? "" : "s"}, about ${e.review_input_tokens} input tokens.`
          : `About ${money(e.total_usd)} for ${e.batches} request${e.batches === 1 ? "" : "s"}; up to ${money(e.up_to_usd)} if every request has to be asked again.`));
      note.append(...ceilingEstimate(e.ceiling));
    } catch (err) {
      clear(note).append(h("p", { class: "error" }, err.message));
    }
  }

  async function start() {
    try {
      const review = await post("/reviews", body());
      go("/reviews/" + review.id);
    } catch (err) {
      clear(note).append(h("p", { class: "error" }, err.message));
    }
  }

  const limits = limitsLine();
  const list = h("div", { class: "list" }, h("p", { class: "muted" }, "Loading…"));
  main.append(
    h("h1", {}, "Reviews"),
    !may("reviewer") ? h("p", { class: "muted" }, "A viewer reads reviews; a reviewer or an admin starts them.") : h("section", { class: "card" },
      h("h2", {}, "New review"),
      h("div", { class: "tabs", role: "group", "aria-label": "What to review" }, tabs),
      repoFields,
      diffFields,
      field("guidelines", "Review guidelines (optional)", guidelines, "These win over the repository's .reviewer/guidelines.md and the built-in defaults."),
      h("label", { class: "check" }, checks, " Check each finding a second time"),
      h("div", { class: "actions" },
        h("button", { type: "button", class: "secondary", onclick: estimate }, "Check cost and guidelines"),
        h("button", { type: "button", class: "primary", onclick: start }, "Start review")),
      note),
    h("section", {}, h("h2", {}, "Recent"), limits.el, list));

  get("/repos").then(({ repos }) => {
    if (!repos.length) {
      repo.append(h("option", { value: "" }, "No checkouts found"));
      pick("diff");
    }
    for (const name of repos) repo.append(h("option", { value: name }, name));
  }).catch(() => {});

  let busy = false;
  let stopped = false;
  const poll = fallback(() => load(), 3000, () => busy);
  async function load() {
    try {
      const { reviews, limits: known } = await get("/reviews");
      if (stopped) return;
      limits.show(known);
      clear(list);
      if (!reviews.length) list.append(h("p", { class: "muted" }, "No reviews yet."));
      for (const r of reviews) {
        const what = pullLabel(r) || (r.request.pasted_diff ? "A pasted diff" : `${r.request.repo}: ${r.request.head || "working tree"} against ${r.request.base}`);
        list.append(h("a", { class: "row", href: "/reviews/" + r.id },
          statusBadge(r.status),
          h("span", { class: "grow" }, h("strong", {}, what), r.trigger === "auto" ? [" ", h("span", { class: "badge" }, "auto")] : null,
            r.posted_url ? [" ", h("span", { class: "badge status-done" }, "posted")] : null,
            h("span", { class: "muted block" }, r.headline || r.error || (r.waiting ? waitingWords(r.waiting) : r.stage === "dependencies" ? "checking dependencies…" : r.stage ? r.stage + "…" : ""))),
          h("span", { class: "muted" }, r.ran_on ? r.ran_on : r.actual_usd === null ? "" : money(r.actual_usd)),
          h("span", { class: "muted" }, when(r.created_at))));
      }
      busy = reviews.some((r) => r.status === "queued" || r.status === "running");
    } catch (err) {
      if (!stopped) clear(list).append(h("p", { class: "error" }, err.message));
    }
    if (!stopped) poll.arm();
  }
  const refresh = debounced(load);
  // The list shows each review's status and stage, not its progress.
  const unlisten = listen([
    [["review.queued", "review.started", "review.stage", "review.finished", "review.failed", "review.posted", "review.post_failed", "limits.changed", "live.resync"], refresh],
    ["live.state", poll.state],
  ]);
  load();
  return () => {
    stopped = true;
    limits.stop();
    poll.stop();
    refresh.cancel();
    unlisten();
  };
}

function field(id, label, control, help) {
  return h("div", { class: "field" }, h("label", { for: id }, label), control, help ? h("p", { class: "help" }, help) : null);
}
