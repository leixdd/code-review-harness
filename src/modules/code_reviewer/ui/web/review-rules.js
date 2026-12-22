// A repository's review rules (decision 0034): the card on its page. A
// form saved whole with its button, drawn once: a change made elsewhere
// fills the fields only while nothing here is unsaved, and never takes
// what is being typed. The checks and their sentences are the server's.

import { put } from "../../shell/api.js";
import { needs } from "../../shell/session.js";
import { h } from "../../shell/dom.js";
import { field } from "./parts.js";
import { typed } from "./ceiling-value.js";

const SEVERITIES = ["critical", "major", "minor", "trivial", "info"];
const minimum = (r) => (r.min_severity === "info" ? null : r.min_severity);
const kept = (r) => ({ base_branches: r.base_branches, skip_drafts: r.skip_drafts, skip_bots: r.skip_bots, ignore_paths: r.ignore_paths, min_severity: minimum(r), fail_check_at: r.fail_check_at ?? null, summary: Boolean(r.summary), one_click_fixes: r.one_click_fixes !== false, answer_replies: Boolean(r.answer_replies), max_cost: r.max_cost ?? null, max_input_tokens: r.max_input_tokens ?? null });
// The rules as text to compare: the API's routes do not all give the keys
// in the same order.
export const rulesText = (r) => JSON.stringify(kept(r));

// Of the open pull requests the rules keep from automatic review now
// (`before`, as the server listed them), those the rules `next` would let
// through: each is reviewed on the next look. `sure` and `maybe`, their
// numbers: a changed base branch is compared here only with patterns that
// have no * or ?; what the others match is the server's to say.
export function letThrough(before, next, pulls) {
  const sameBranches = JSON.stringify(before.base_branches) === JSON.stringify(next.base_branches);
  const sure = [];
  const maybe = [];
  for (const p of pulls) {
    const skipped = p.auto_skipped || [];
    if (!skipped.length || (next.skip_drafts && p.draft) || (next.skip_bots && p.author_is_bot)) continue;
    const branch = sameBranches ? !skipped.some((s) => s.rule === "base_branch") : !next.base_branches.length || next.base_branches.includes(p.base_ref);
    if (branch) sure.push(p.number);
    else if (!sameBranches && next.base_branches.some((b) => /[*?]/.test(b))) maybe.push(p.number);
  }
  return { sure, maybe };
}

// What saving would start, in words; empty when nothing.
export function costText({ sure, maybe }, paused) {
  const n = sure.length + maybe.length;
  if (!n) return "";
  const what = `${maybe.length ? "up to " : ""}${n} open pull request${n === 1 ? "" : "s"} skipped until now (${sure.concat(maybe).map((x) => "#" + x).join(", ")})`;
  return `Saving starts an automatic review of ${what}${paused ? ", once automatic review is no longer paused" : ""}. Each review costs as usual.`;
}

const lines = (text) => text.split("\n").map((l) => l.trim()).filter(Boolean);

// The card for repository `id`. `saved(repository)` is called with the
// server's answer. `show(rules)` follows the server; `dirty()` says
// whether something is unsaved. `listed(pulls, paused)`: the open pull
// requests as last listed, to say how many a change would have reviewed.
export function rulesCard(id, first, saved) {
  let server = first;
  let saving = false;
  let open = [];
  let paused = null;
  const area = (name, rows) => h("textarea", { id: name, rows, spellcheck: "false", autocapitalize: "off", "aria-describedby": name + "-help" });
  const branches = area("rules-branches", "3");
  const paths = area("rules-paths", "4");
  const drafts = h("input", { id: "rules-drafts", type: "checkbox" });
  const bots = h("input", { id: "rules-bots", type: "checkbox", "aria-describedby": "rules-bots-help" });
  const summary = h("input", { id: "rules-summary", type: "checkbox", "aria-describedby": "rules-summary-help" });
  const fixes = h("input", { id: "rules-fixes", type: "checkbox", "aria-describedby": "rules-fixes-help" });
  const replies = h("input", { id: "rules-replies", type: "checkbox", "aria-describedby": "rules-replies-help" });
  const severity = h("select", { id: "rules-severity", "aria-describedby": "rules-severity-help" },
    h("option", { value: "" }, "Post every finding"),
    // "Info" is the least: the same as every finding.
    SEVERITIES.slice(0, 4).map((s) => h("option", { value: s }, s === "critical" ? "critical only" : `${s} and above`)));
  const check_at = h("select", { id: "rules-check", "aria-describedby": "rules-check-help" },
    h("option", { value: "" }, "Off"),
    SEVERITIES.slice(0, 3).map((s) => h("option", { value: s }, s === "critical" ? "Fail at critical" : `Fail at ${s} and above`)));
  const limit = (name, step) => h("input", { id: name, type: "number", min: "0", step, inputmode: "decimal", placeholder: "the server's", "aria-describedby": name + "-help" });
  const cost_limit = limit("rules-max-cost", "any");
  const token_limit = limit("rules-max-input-tokens", "1");
  // What is no number differs from anything saved, and is refused on saving.
  const number = (input) => {
    try {
      return typed(input, "");
    } catch {
      return "no number";
    }
  };
  // Never disabled: that would take the keyboard focus away.
  const save = h("button", { type: "submit", class: "primary" }, "Save rules");
  const undo = h("button", { type: "button", class: "secondary", hidden: true }, "Undo changes");
  const status = h("p", { class: "muted small rules-status", role: "status" });
  const error = h("p", { class: "error", role: "alert" });
  const elsewhere = h("p", { class: "notice small", hidden: true }, "These rules were changed elsewhere meanwhile. Saving replaces them; undo your changes to see them.");

  const here = () => ({
    base_branches: lines(branches.value),
    skip_drafts: drafts.checked,
    skip_bots: bots.checked,
    ignore_paths: lines(paths.value),
    min_severity: severity.value || null,
    fail_check_at: check_at.value || null,
    summary: summary.checked,
    one_click_fixes: fixes.checked,
    answer_replies: replies.checked,
    max_cost: number(cost_limit),
    max_input_tokens: number(token_limit),
  });
  // A check stricter than what is posted fails for findings the author
  // does not see on the pull request.
  const stricter = h("p", { class: "notice small", role: "status", hidden: true });
  function sayStricter() {
    const { min_severity: posted, fail_check_at: line } = here();
    const on = Boolean(posted && line) && SEVERITIES.indexOf(line) > SEVERITIES.indexOf(posted);
    const text = on ? `The check is stricter than what is posted: a finding below ${posted} fails it and is held back from the pull request. The posted summary says so, and the review here lists it.` : "";
    if (stricter.textContent !== text) stricter.textContent = text;
    stricter.hidden = !on;
  }
  // Says what saving would start; the same words are not said twice.
  const cost = h("p", { class: "notice small rules-cost", role: "status", hidden: true });
  function sayCost() {
    const text = dirty() ? costText(letThrough(server, here(), open), paused) : "";
    if (cost.textContent !== text) cost.textContent = text;
    cost.hidden = !text;
  }
  const same = (a, b) => rulesText(a) === rulesText(b);
  const dirty = () => !same(here(), server);

  function fill() {
    branches.value = server.base_branches.join("\n");
    paths.value = server.ignore_paths.join("\n");
    drafts.checked = server.skip_drafts;
    bots.checked = server.skip_bots;
    summary.checked = Boolean(server.summary);
    fixes.checked = server.one_click_fixes !== false;
    replies.checked = Boolean(server.answer_replies);
    cost_limit.value = server.max_cost ?? "";
    token_limit.value = server.max_input_tokens ?? "";
    severity.value = minimum(server) || "";
    check_at.value = server.fail_check_at || "";
    elsewhere.hidden = true;
    changed();
  }
  function changed() {
    const unsaved = dirty();
    sayStricter();
    sayCost();
    undo.hidden = !unsaved || saving;
    if (unsaved) status.textContent = saving ? "Saving…" : "Not saved.";
    else if (status.textContent !== "Saved.") status.textContent = "";
  }

  async function submit(event) {
    event.preventDefault();
    if (saving) return;
    if (!dirty()) {
      error.textContent = "";
      status.textContent = "Nothing to save.";
      return;
    }
    try {
      typed(cost_limit, "Ceiling per review, in US dollars");
      typed(token_limit, "Ceiling per review, in input tokens");
    } catch (err) {
      error.textContent = err.message;
      return;
    }
    saving = true;
    error.textContent = "";
    changed();
    const sent = here();
    try {
      const repository = await put("/repositories/" + id, { rules: sent });
      const untouched = same(here(), sent);
      server = repository.rules;
      saving = false;
      // Typed on while it was saving: that stays, unsaved.
      if (untouched) {
        status.textContent = "Saved.";
        fill();
      } else {
        changed();
      }
      saved(repository);
    } catch (err) {
      saving = false;
      error.textContent = err.message;
      changed();
    }
  }
  undo.addEventListener("click", () => {
    error.textContent = "";
    fill();
    branches.focus();
  });

  const check = (input, label, help) => h("div", { class: "toggle" },
    h("label", { class: "switch", for: input.id }, input, h("span", {}, label)),
    help ? h("p", { class: "help", id: input.id + "-help" }, help) : null);
  const text = (control, label, help) => h("div", { class: "field" }, h("label", { for: control.id }, label), control, h("p", { class: "help", id: control.id + "-help" }, help));

  const form = h("form", { class: "card rules-card", novalidate: true, onsubmit: submit, "aria-label": "Review rules" },
    h("h2", {}, "Review rules"),
    needs("admin", h("fieldset", { class: "plain" },
      h("legend", { class: "rules-legend" }, "Automatic reviews"),
      h("p", { class: "help" }, "Which pull requests the server reviews by itself, first reviews and follow-ups. A review you start is never held to these."),
      text(branches, "Base branches to review", "One per line; empty means all. The whole name of the branch the pull request merges into: main, release/*."),
      check(drafts, "Skip drafts", null),
      check(bots, "Skip pull requests opened by bots", "GitHub's own mark for a bot account, such as Dependabot's.")),
    h("fieldset", { class: "plain" },
      h("legend", { class: "rules-legend" }, "Every review"),
      text(paths, "Paths to ignore", "One per line: dist/** for a folder, *.snap for a file name anywhere. Ignored files are listed as not reviewed; secrets and known vulnerabilities in them are still reported."),
      h("div", { class: "rules-severity" }, field("rules-severity", "Findings to post", severity)),
      h("p", { class: "help", id: "rules-severity-help" }, "Findings below this stay in the review and are held back from the pull request. Secrets and known vulnerabilities are always posted."),
      check(fixes, "Offer one-click fixes", "A small, exact fix of a confirmed finding is posted as a block the author commits with one click; every other fix stays in words. Never in files that decide what runs, who may approve or what is installed. Read one before you commit it: a model wrote it."),
      check(summary, "Add a summary of the change", "A few sentences on what the pull request does and a line per file, at the top of the review and folded in its post. One more model call per review; it changes no finding. A follow-up summarises only its new commits, and none under 10 changed lines. Its model is chosen on the Settings page."),
      h("div", { class: "fields" },
        text(cost_limit, "Ceiling per review, in US dollars", "For a model priced per call. Empty: the server's, from Settings. 0: none."),
        text(token_limit, "Ceiling per review, in input tokens", "For a Claude Code or OpenCode login. Empty: the server's. 0: none.")),
      h("p", { class: "help" }, "When a change does not fit, the riskiest files are reviewed and the others listed as not reviewed.")),
    h("fieldset", { class: "plain" },
      h("legend", { class: "rules-legend" }, "Replies"),
      check(replies, "Answer replies to review comments", "When one of the people of the repository (its owner, a member of the organisation, a collaborator), or the pull request's author, replies to a comment posted from here, a model reads the reply with the code and answers in the thread, or withdraws the finding when the code or the thread shows that it does not hold. One model call per reply, at most three answers in a thread. Replies written before this is switched on are not answered. With automatic posting off, an answer waits as a draft on the review's page. A withdrawn finding still counts for the merge check until an admin confirms it there.")),
    h("fieldset", { class: "plain" },
      h("legend", { class: "rules-legend" }, "Merge check"),
      h("div", { class: "rules-severity" }, field("rules-check", "Set a status on the reviewed commit", check_at)),
      stricter,
      h("p", { class: "help", id: "rules-check-help" }, "A commit status named \"reviewer\" that GitHub's branch protection can require. It fails on a finding at that severity, also one held back for its severity or still open from earlier commits, but not one of a kind dismissed here (critical ones, secrets and known vulnerabilities always count), and is an error when a review failed or was incomplete. The token needs to write commit statuses. A commit nobody reviews (a skipped draft or bot, another base branch, automatic review off or paused) gets no status, so a required check keeps waiting there until you press Review.")),
    elsewhere,
    cost,
    error,
    h("div", { class: "actions" }, save, undo, status)));
  form.addEventListener("input", changed);
  form.addEventListener("change", changed);
  fill();

  return {
    el: form,
    dirty,
    listed(pulls, pausedNow) {
      open = pulls;
      paused = pausedNow;
      sayCost();
    },
    show(rules) {
      if (same(rules, server)) return;
      const unsaved = dirty();
      server = rules;
      // The fields may already say what was changed elsewhere.
      if (unsaved && dirty()) {
        elsewhere.hidden = false;
        changed();
      } else {
        status.textContent = "";
        fill();
      }
    },
  };
}
