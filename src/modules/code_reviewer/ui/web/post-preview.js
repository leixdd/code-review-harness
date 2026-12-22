// Preview and edit before posting: the summary and each line comment the
// reviewer drafted, as text fields; a comment can be left out, and one held
// back is offered unticked. The summary of the change, when there is one,
// has its own field and can be left out, and so has a comment's one-click
// fix (`exact-fix.js`). Posting
// sends the text as written (the person's own words); the server takes
// each comment's file and line from the stored review, never from here.

import { get, post } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { fixField } from "./exact-fix.js";

// The panel for review `id`. `done(review)` is called once it is posted;
// `cancel()` when the person closes it.
export function postPanel(id, done, cancel) {
  const panel = h("section", { class: "card post-panel", "aria-label": "Preview the post to the pull request" },
    h("h2", {}, "Preview the post to the pull request"),
    h("p", { class: "muted" }, "Loading the draft…"));
  load();
  return panel;

  async function load() {
    let draft;
    try {
      draft = await get(`/reviews/${id}/post-preview`);
    } catch (err) {
      clear(panel).append(h("h2", {}, "Preview the post to the pull request"), h("p", { class: "error", role: "alert" }, err.message),
        h("div", { class: "actions" }, h("button", { type: "button", class: "secondary", onclick: cancel }, "Close")));
      return;
    }
    const summaryId = `post-${id}-summary`;
    const summary = h("textarea", { id: summaryId, rows: "10", spellcheck: "true", value: draft.body });
    const cs = draft.change_summary || null;
    const csId = `post-${id}-change-summary`;
    const csText = cs ? h("textarea", { id: csId, rows: "8", spellcheck: "true", value: cs.text }) : null;
    const csOut = cs ? h("input", { id: csId + "-out", type: "checkbox" }) : null;
    if (cs) csOut.addEventListener("change", () => (csText.disabled = csOut.checked));
    const count = h("p", { class: "muted", role: "status" });
    const note = h("div", { class: "note", role: "alert" });
    const rows = draft.comments.map((c, i) => {
      const textId = `post-${id}-comment-${i}`;
      const text = h("textarea", { id: textId, rows: "6", spellcheck: "true", value: c.body });
      const out = h("input", { id: textId + "-out", type: "checkbox", "aria-label": `Leave out the comment on ${c.path}:${c.line} (${c.finding_id})` });
      const fix = fixField(textId, c, () => counted());
      const card = h("article", { class: "finding post-comment" },
        h("header", {}, h("code", {}, `${c.path}:${c.line}`), h("span", { class: "muted small" }, c.finding_id)),
        h("label", { for: textId }, `Comment on ${c.path}:${c.line}`),
        text,
        fix.el,
        h("label", { class: "check", for: textId + "-out" }, out, " Leave this one out"));
      out.addEventListener("change", () => {
        text.disabled = out.checked;
        fix.enable(!out.checked);
        card.classList.toggle("left-out", out.checked);
        counted();
      });
      return { c, text, out, card, fix };
    });
    // Held back: posted only when ticked here.
    const held = (draft.held_back || []).map((c, i) => {
      const textId = `post-${id}-held-${i}`;
      const text = h("textarea", { id: textId, rows: "6", spellcheck: "true", value: c.body, disabled: true });
      const add = h("input", { id: textId + "-in", type: "checkbox", "aria-label": `Post the held-back comment on ${c.path}:${c.line} too (${c.finding_id})` });
      const fix = fixField(textId, c, () => counted());
      fix.enable(false);
      const card = h("article", { class: "finding post-comment post-held left-out" },
        h("header", {}, h("code", {}, `${c.path}:${c.line}`), h("span", { class: "badge" }, c.severity), h("span", { class: "muted small" }, c.finding_id)),
        h("p", { class: "muted small" }, `Held back: ${c.why}.`),
        h("label", { class: "check", for: textId + "-in" }, add, " Post this one too"),
        h("label", { for: textId }, `Comment on ${c.path}:${c.line}`),
        text,
        fix.el);
      add.addEventListener("change", () => {
        text.disabled = !add.checked;
        fix.enable(add.checked);
        card.classList.toggle("left-out", !add.checked);
        counted();
      });
      return { c, text, add, card, fix };
    });
    // Those that will be posted, as they stand.
    const going = () => [...rows.filter((r) => !r.out.checked), ...held.filter((r) => r.add.checked)];
    function counted() {
      sayCount();
      const n = going().filter((r) => r.fix.one_click()).length;
      if (n) count.textContent += ` ${n} with a fix the author can apply with one click.`;
    }
    function sayCount() {
      const ticked = held.filter((r) => r.add.checked).length;
      if (ticked || (held.length && !rows.length)) {
        const n = rows.filter((r) => !r.out.checked).length + ticked;
        count.textContent = n ? `${n} comment${n === 1 ? "" : "s"} will be posted on lines, ${ticked} of them held back until now.` : "No comments on lines: only the summary will be posted.";
        return;
      }
      const n = rows.filter((r) => !r.out.checked).length;
      count.textContent = rows.length
        ? `${n} of ${rows.length} comment${rows.length === 1 ? "" : "s"} will be posted on lines.`
        : "No comments on lines: only the summary will be posted.";
    }
    counted();

    const send = h("button", { type: "button", class: "primary" }, "Post to pull request");
    send.addEventListener("click", async () => {
      send.disabled = true;
      clear(note).append(h("p", {}, "Posting…"));
      try {
        const body = {
          body: summary.value,
          comments: going().map((r) => ({ finding_id: r.c.finding_id, body: r.text.value, fix: r.fix.value() })),
        };
        if (cs) body.change_summary = csOut.checked ? null : csText.value;
        const review = await post(`/reviews/${id}/post`, body);
        done(review);
      } catch (err) {
        clear(note).append(h("p", { class: "error" }, err.message));
        send.disabled = false;
      }
    });

    clear(panel).append(h("div", {},
      h("h2", {}, "Preview the post to the pull request"),
      h("p", { class: "muted" }, "This is what will be posted: one review that only comments. Edit anything; your text is posted as you write it."),
      h("div", { class: "field" }, h("label", { for: summaryId }, "Summary (Markdown, as GitHub will show it)"), summary),
      cs ? h("div", { class: "field" },
        h("label", { for: csId }, `${cs.title} (a folded section of the same review)`),
        csText,
        h("label", { class: "check", for: csId + "-out" }, csOut, " Leave the summary of the change out")) : null,
      draft.listed_in_body.length
        ? h("p", { class: "muted" }, `${draft.listed_in_body.length} more finding${draft.listed_in_body.length === 1 ? " is" : "s are"} in the summary: only ${draft.comments.length} go on lines.`)
        : null,
      rows.length ? h("h3", {}, "Comments on lines") : null,
      rows.map((r) => r.card),
      held.length ? h("h3", {}, `Held back (${held.length})`) : null,
      held.length ? h("p", { class: "muted" }, "Not posted unless you tick them. When you post, the summary's sentence \"Held back, not posted here\" is corrected to count only those left out, also if you changed its number.") : null,
      held.map((r) => r.card),
      count,
      h("div", { class: "actions" }, send, h("button", { type: "button", class: "secondary", onclick: cancel }, "Cancel")),
      note));
    summary.focus();
  }
}
