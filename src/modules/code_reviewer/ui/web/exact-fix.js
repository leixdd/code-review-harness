// An exact fix (decision 0042): the lines before and after on a finding's
// card, or why none is offered, and in the post's preview whether and how
// it is posted as a block the author applies with one click. The text is a
// model's: only ever put in as text, and a character that cannot be seen is
// written out. The server checks an edited one again when it is posted.

import { h, clear } from "../../shell/dom.js";

// What `check_fix` refuses as hidden; the lines there now may hold some.
const HIDDEN = /[\u0000-\u0008\u000b-\u001f\u007f-\u00a0\u00ad\u034f\u061c\u115f\u1160\u1680\u17b4\u17b5\u180b-\u180f\u2000-\u200f\u2028-\u202f\u205f-\u206f\u2800\u3000\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff0-\ufffb]|[\u{1bca0}-\u{1bca3}\u{1d173}-\u{1d17a}\u{e0000}-\u{e0fff}]/gu;
const seen = (text) => text.replace(HIDDEN, (c) => `[U+${c.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}]`);

// A text as the lines it puts in the file, as the server reads it
// (shared::exact_fix::lines_of).
const linesOf = (text) => (text === "" ? [] : text.replace(/\n$/, "").split("\n"));
const named = (first, last) => (first === last ? `line ${first}` : `lines ${first} to ${last}`);

// The change as a small diff. Each line says in words whether it goes or comes.
function change(first, before, after) {
  const line = (kind, mark, word, n, text) => h("div", { class: "fix-line " + kind },
    h("span", { class: "sr-only" }, word), h("span", { class: "fix-mark", "aria-hidden": "true" }, mark), h("span", { class: "fix-no" }, String(n)), h("code", {}, seen(text) || " "));
  return h("div", { class: "fix-diff", role: "group", "aria-label": "Before and after" },
    before.map((t, i) => line("gone", "-", "Removed line", first + i, t)),
    after.map((t, i) => line("new", "+", "New line", first + i, t)),
    after.length ? null : h("p", { class: "muted small" }, "These lines are deleted."));
}

// Adds to a finding's card what became of its exact fix. `fixes`: the
// server's `exact_fixes`.
export function labelFix(card, f, fixes) {
  const x = (fixes || []).find((one) => one.finding_id === f.id);
  if (!x) return card;
  const before = card.querySelector(".check-line") || card.querySelector("p.muted.small");
  const node = x.fix
    ? h("div", { class: "exact-fix" }, h("p", { class: "muted small" }, `Exact fix for ${named(x.fix.first, x.fix.last)}, offered with one click on the pull request`), change(x.fix.first, x.fix.before, x.fix.after))
    : h("p", { class: "muted small no-fix" }, `No one-click fix: ${x.not_offered}.`);
  card.insertBefore(node, before);
  return card;
}

// The block of a drafted comment `c` in the preview, or nothing when it has
// none. `value()`: what to send as the comment's `fix`; `enable(on)`
// follows whether the comment is posted at all; `changed` is called when
// the choice changes.
export function fixField(id, c, changed) {
  const fix = c.fix;
  if (!fix) return { el: null, one_click: () => false, value: () => undefined, enable() {} };
  const how = h("select", { id: id + "-fix" },
    h("option", { value: "one_click" }, "As a one-click block"),
    h("option", { value: "prose" }, "In words only"),
    h("option", { value: "leave_out" }, "Leave it out"));
  const text = h("textarea", { id: id + "-fix-text", class: "fix-text", rows: String(Math.min(12, Math.max(3, linesOf(fix.text).length + 1))), spellcheck: "false", autocapitalize: "off", autocomplete: "off", "aria-describedby": id + "-fix-help", value: fix.text });
  const shown = h("div", {});
  const edit = h("div", {},
    h("label", { for: text.id }, "New text of these lines"), text,
    h("p", { class: "help", id: id + "-fix-help" }, "Whole lines, as they will be in the file. Empty deletes them. The author can commit this with one click, so read it as you would code; what you change is checked again when you post."));
  const words = h("div", { class: "muted small" });
  const draw = () => {
    clear(shown).append(change(fix.first, fix.before, linesOf(text.value)));
    edit.hidden = shown.hidden = how.value !== "one_click";
    clear(words);
    if (how.value === "prose") {
      if (fix.prose) words.append(h("p", {}, "The comment will end with:"), h("pre", {}, fix.prose));
      else words.append(h("p", {}, "The comment above says the fix in words already."));
    } else if (how.value === "leave_out" && !fix.prose) {
      words.append(h("p", {}, "The comment above still says the fix in words; edit it to take that out too."));
    }
  };
  text.addEventListener("input", draw);
  how.addEventListener("change", () => {
    draw();
    changed();
  });
  draw();
  return {
    el: h("fieldset", { class: "plain post-fix" }, h("legend", {}, `Exact fix for ${named(fix.first, fix.last)}`),
      h("label", { for: how.id }, "Post the fix"), how, shown, edit, words),
    one_click: () => how.value === "one_click",
    // Untouched, it is posted as drafted.
    value: () => (how.value !== "one_click" ? { as: how.value } : text.value === fix.text ? { as: "one_click" } : { as: "one_click", text: text.value }),
    enable(on) {
      how.disabled = text.disabled = !on;
    },
  };
}
