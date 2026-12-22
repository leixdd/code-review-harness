// What one review may use (decision 0041): the files a ceiling left out on
// a review's page, with the button that reviews them; the same said by the
// estimate; the server's ceilings on the Settings page. The words are the
// server's; a file's name is put in as text.

import { post, put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";
import { estimated, fixed as fixedIn, kept, shown, typed } from "./ceiling-value.js";

// Files shown before the rest is folded.
const SHOWN = 20;

const item = (f) => h("li", {}, h("code", {}, f.file), f.why ? h("span", { class: "muted" }, ": " + f.why) : null);

// Every file with why it comes where it does; a long list is folded, whole.
export function rankedFiles(files) {
  const rest = files.slice(SHOWN);
  return h("div", { class: "ranked-files" },
    h("ul", {}, files.slice(0, SHOWN).map(item)),
    rest.length ? h("details", {}, h("summary", {}, `and ${rest.length} more`), h("ul", {}, rest.map(item))) : null);
}

// The card of review `r`: what its ceiling cut, or what an earlier one left
// out and nothing has reviewed since. Nothing when every file was reviewed.
// `go(path)` opens the review the button starts.
export function ceilingCard(r, go) {
  const c = r.ceiling;
  if (!c) return null;
  const files = c.not_reviewed || [];
  const lines = [];
  if (!files.length) {
    // Only second looks did not fit.
    return h("section", { class: "card warn ceiling-card", "aria-label": "Ceiling" }, h("p", {}, c.line), h("p", { class: "muted small" }, c.detail));
  }
  lines.push(h("h2", {}, `Not reviewed: ${files.length} file${files.length === 1 ? "" : "s"}`));
  lines.push(c.line
    ? h("p", {}, c.line)
    : h("p", {}, "An earlier review of this pull request reached its ceiling, and nothing has reviewed these files since."));
  if (c.detail) lines.push(h("p", { class: "muted small" }, c.detail));
  if (c.can_review_rest) {
    const error = h("p", { class: "error", role: "alert" });
    // Never disabled: that would take the keyboard focus away.
    const button = h("button", { type: "button", class: "primary" }, "Review the rest");
    let busy = false;
    button.addEventListener("click", async () => {
      if (busy) return;
      busy = true;
      button.setAttribute("aria-busy", "true");
      clear(error);
      try {
        const started = await post(`/reviews/${r.id}/rest`, {});
        go("/reviews/" + started.id);
      } catch (err) {
        error.append(err.message);
        busy = false;
        button.removeAttribute("aria-busy");
      }
    });
    lines.push(needs("reviewer",
      h("div", { class: "actions" }, button),
      h("p", { class: "help" }, "Reviews only these files, under a new ceiling; nothing already reviewed is paid for again."),
      error));
  } else if (c.why_not) {
    lines.push(h("p", { class: "muted" }, c.why_not));
  }
  lines.push(rankedFiles(files));
  return h("section", { class: "card warn ceiling-card", "aria-label": "Files not reviewed" }, lines);
}

// What an estimate says of the ceiling, as nodes.
export function ceilingEstimate(c) {
  if (!c) return [];
  const { sure, title } = estimated(c);
  return [
    h("p", { class: sure ? "muted" : "notice" }, c.line),
    ...(title ? [h("p", {}, title), rankedFiles(c.last)] : []),
  ];
}

// The server's ceilings: a form saved with its button. An empty field goes
// back to the default, 0 switches the ceiling off. `saved(settings)` is
// called with the server's answer.
const FIELDS = [
  { key: "max_cost", id: "max-cost", label: "Ceiling in US dollars", step: "any", help: "For a review whose model has a price per call.", env: "REVIEWER_MAX_COST" },
  { key: "max_input_tokens", id: "max-input-tokens", label: "Ceiling in input tokens", step: "1", help: "For a review on a Claude Code or OpenCode login, which has no price per call.", env: "REVIEWER_MAX_INPUT_TOKENS" },
];

export function ceilingForm(saved) {
  let server = null;
  const line = h("p", { class: "muted", id: "ceiling-line" }, "Loading…");
  const status = h("span", { class: "muted", role: "status" });
  const error = h("p", { class: "error", role: "alert" });
  const fields = FIELDS.map((f) => ({
    ...f,
    input: h("input", { id: f.id, type: "number", min: "0", step: f.step, inputmode: "decimal", disabled: true, "aria-describedby": f.id + "-help" }),
    note: h("p", { class: "help", id: f.id + "-help" }, f.help),
  }));
  const fixed = (f) => Boolean(server) && fixedIn(server, f.key);
  const text = (f) => shown(server, f.key);
  const changed = (f) => !fixed(f) && (f.input.validity.badInput || f.input.value !== text(f));
  const edited = () => server !== null && fields.some(changed);

  // A field typed in and not saved stays, unless it was `just` saved; the
  // other one shows what is saved now, or the next save would put its old
  // value back. What the environment sets is always the one in force.
  function show(next, just = false) {
    const typing = just || !server ? [] : kept(fields.filter(changed).map((f) => f.key), next);
    server = next;
    clear(line).append(server.line);
    for (const f of fields) {
      f.input.disabled = fixed(f);
      f.input.placeholder = String(server.default[f.key]);
      if (!typing.includes(f.key)) f.input.value = text(f);
      clear(f.note).append(f.help + (fixed(f)
        ? ` Set in the server's environment (${f.env}), so it cannot be changed here.`
        : ` Empty takes the default (${server.default[f.key].toLocaleString("en")}); 0 is no ceiling.`));
    }
  }

  async function submit(event) {
    event.preventDefault();
    if (!server) return;
    clear(error);
    clear(status);
    const change = {};
    try {
      for (const f of fields) if (changed(f)) change[f.key] = typed(f.input, f.label);
    } catch (err) {
      error.append(err.message);
      return;
    }
    if (!Object.keys(change).length) {
      status.append("Nothing to save.");
      return;
    }
    try {
      const s = await put("/settings", change);
      show(s.ceiling, true);
      saved(s);
      status.append("Saved.");
    } catch (err) {
      error.append(err.message);
    }
  }

  const el = h("form", { class: "card ceiling-form", novalidate: true, onsubmit: submit, "aria-label": "Ceiling per review" },
    h("h2", {}, "Ceiling per review"),
    h("p", { class: "help" }, "The most one review may use, every model call counted. The riskiest files are reviewed first, as long as what is used leaves room for the next request; what did not fit at the end is listed as not reviewed, and the review never reads as clean. A repository can have its own under its review rules."),
    line,
    needs("admin",
      h("div", { class: "fields" }, fields.map((f) => h("div", { class: "field" }, h("label", { for: f.id }, f.label), f.input, f.note))),
      error,
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Save"), status)));
  el.addEventListener("input", () => {
    clear(status);
    if (edited()) status.append("Not saved.");
  });
  return { el, show };
}
