// The merge check (decision 0037): the status set on the reviewed commit,
// on the review's page. What it says, why GitHub did not take it, the
// earlier findings that still count, and passing it by hand with a reason.
// The words are the server's or ours; a finding's title is put in as text.

import { post } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";
import { when } from "./parts.js";

const WORDS = { pending: "waiting", success: "passes", failure: "fails", error: "error" };
const COLOUR = { pending: "status-queued", success: "status-done", failure: "status-failed", error: "status-failed" };

export function checkBadge(check) {
  return h("span", { class: "badge " + (COLOUR[check.state] || "") }, check.passed ? "passed by hand" : WORDS[check.state] || "not set");
}

// One line for the pull requests' table, or nothing.
export function checkInShort(check) {
  if (!check) return null;
  return h("span", { class: "small block check-short" }, "Merge check: ", checkBadge(check),
    h("span", { class: "muted block" }, check.description),
    check.send_error ? h("span", { class: "error block" }, "Not set on GitHub: " + check.send_error) : null);
}

function sent(c, pull) {
  if (c.send_error) return h("p", { class: "error" }, "Not set on GitHub: " + c.send_error);
  if (!c.state) return null;
  const at = `Commit ${c.sha.slice(0, 7)}, check "${c.context}"`;
  if (c.later_review) return h("p", { class: "muted" }, `${at}: a later review of this commit decides it now.`);
  if (!c.set_at) return h("p", { class: "muted" }, `${at}: not on GitHub yet.`);
  if (c.shown_for && c.shown_for !== pull.number) {
    return h("p", { class: "notice" }, `${at}: GitHub shows the check of pull request #${c.shown_for}, which has the same commit and a worse result.`);
  }
  return h("p", { class: "muted" }, `${at}: set on GitHub ${when(c.set_at)}.`);
}

// The form that passes the check: opened by its button, never redrawn by
// an event (`.pass-panel`).
function passPanel(r, reload, close) {
  const reason = h("input", { id: "pass-reason", type: "text", maxlength: "300", required: true, autocomplete: "off", "aria-describedby": "pass-reason-help" });
  const error = h("p", { class: "error", role: "alert" });
  const go = h("button", { type: "submit", class: "primary" }, "Pass this check");
  let busy = false;
  const form = h("form", { class: "pass-panel" },
    h("div", { class: "field" }, h("label", { for: "pass-reason" }, "Why is it passed?"), reason,
      h("p", { class: "help", id: "pass-reason-help" }, "Kept here with the time, and not sent to GitHub, where the check says it was passed by hand. It is for this commit only: new commits are judged again.")),
    error,
    h("div", { class: "actions" }, go, h("button", { type: "button", class: "secondary", onclick: close }, "Cancel")));
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (busy) return;
    busy = true;
    error.textContent = "";
    try {
      await post(`/reviews/${r.id}/check/pass`, { reason: reason.value });
      reload();
    } catch (err) {
      busy = false;
      error.textContent = err.message;
    }
  });
  return { form, reason };
}

// The card, or nothing when the review has no check. `reload()` draws the
// review again.
export function checkCard(r, reload) {
  const c = r.check;
  if (!c || !r.pull) return null;
  const ended = r.status === "done" || r.status === "failed";
  const area = h("div", {});
  const error = h("p", { class: "error", role: "alert" });
  const lines = [h("h2", {}, "Merge check ", checkBadge(c))];
  if (c.state) {
    lines.push(h("p", {}, c.description + (/[.?!]$/.test(c.description) ? "" : ".")));
    if (c.passed) lines.push(h("p", {}, `Passed by hand ${when(c.passed.at)} by ${c.passed.by || "somebody not recorded"}: `, h("q", {}, c.passed.reason)));
  } else {
    lines.push(h("p", {}, "This review finished before the merge check was switched on, so its commit has none."));
  }
  lines.push(h("p", { class: "muted" }, `It fails when a finding is at or above ${c.fail_at}. Findings the second look rejected, and kinds dismissed before in this repository, do not count; findings held back for their severity do.`));
  if (c.dismissed) {
    lines.push(h("p", { class: "notice" }, `${c.dismissed} finding${c.dismissed === 1 ? "" : "s"} at or above ${c.fail_at} not counted: dismissed before in this repository. See "Held back" below.`));
  }
  if (c.earlier && c.earlier.length) {
    lines.push(h("p", {}, "Still open from earlier commits, and counted (their lines have not changed since):"),
      h("ul", {}, c.earlier.map((f) => h("li", {}, h("span", { class: "muted" }, f.severity + " "), h("code", {}, `${f.file}:${f.line}`), " ", f.title, " (", h("a", { href: "/reviews/" + f.review_id }, "its review"), ")"))));
  }
  lines.push(sent(c, r.pull));
  const actions = [];
  if (ended && !c.later_review && (c.send_error || !c.state)) {
    const again = h("button", { type: "button", class: "secondary" }, c.state ? "Try again" : "Set the check now");
    let busy = false;
    again.addEventListener("click", async () => {
      if (busy) return;
      busy = true;
      error.textContent = "";
      try {
        await post(`/reviews/${r.id}/check`, {});
        reload();
      } catch (err) {
        busy = false;
        error.textContent = err.message;
      }
    });
    actions.push(needs("reviewer", again));
  }
  if (c.can_pass) {
    const open = h("button", { type: "button", class: "secondary" }, "Pass this check…");
    open.addEventListener("click", () => {
      open.hidden = true;
      const panel = passPanel(r, reload, () => {
        clear(area);
        open.hidden = false;
        open.focus();
      });
      clear(area).append(panel.form);
      panel.reason.focus();
    });
    actions.push(needs("admin", open));
  }
  if (c.can_pass && c.state === "failure") {
    lines.push(h("p", { class: "muted small" }, "Dismissing a finding that is already posted does not pass this check: it counts until the check is passed here or the whole pull request is reviewed again."));
  }
  if (actions.length) lines.push(h("div", { class: "actions" }, actions));
  return h("section", { class: "card check-card", "aria-label": "Merge check" }, lines, error, area);
}
