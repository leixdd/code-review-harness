// Preview and edit before posting: the summary and each line comment the
// reviewer drafted, as text fields; a comment can be left out, and one held
// back is offered unticked. Posting
// sends the text as written (the person's own words); the server takes
// each comment's file and line from the stored review, never from here.

import { get, post } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";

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
    const count = h("p", { class: "muted", role: "status" });
    const note = h("div", { class: "note", role: "alert" });
    const held = draft.held_back || [];
    const rows = draft.comments.concat(held).map((c, i) => {
      // By where it came from, never by what it says.
      if (i >= draft.comments.length) return heldRow(c, i);
      const textId = `post-${id}-comment-${i}`;
      const text = h("textarea", { id: textId, rows: "6", spellcheck: "true", value: c.body });
      const out = h("input", { id: textId + "-out", type: "checkbox", "aria-label": `Leave out the comment on ${c.path}:${c.line} (${c.finding_id})` });
      const card = h("article", { class: "finding post-comment" },
        h("header", {}, h("code", {}, `${c.path}:${c.line}`), h("span", { class: "muted small" }, c.finding_id)),
        h("label", { for: textId }, `Comment on ${c.path}:${c.line}`),
        text,
        h("label", { class: "check", for: textId + "-out" }, out, " Leave this one out"));
      out.addEventListener("change", () => {
        text.disabled = out.checked;
        card.classList.toggle("left-out", out.checked);
        counted();
      });
      return { c, held: false, text, card, posted: () => !out.checked };
    });
    // One held back (dismissed before in this repository): posted only when ticked.
    function heldRow(c, i) {
      const textId = `post-${id}-comment-${i}`;
      const text = h("textarea", { id: textId, rows: "6", spellcheck: "true", value: c.body, disabled: true });
      const tick = h("input", { id: textId + "-in", type: "checkbox" });
      const card = h("article", { class: "finding post-comment left-out" },
        h("header", {}, h("code", {}, `${c.path}:${c.line}`), h("span", { class: "muted small" }, c.finding_id), h("span", { class: "badge label-dismissed" }, `Held back: ${c.why}`)),
        h("label", { for: textId }, `Comment on ${c.path}:${c.line}`),
        text,
        h("label", { class: "check", for: textId + "-in" }, tick, ` Post this one all the same (${c.finding_id})`));
      tick.addEventListener("change", () => {
        text.disabled = !tick.checked;
        card.classList.toggle("left-out", !tick.checked);
        counted();
      });
      return { c, held: true, text, card, posted: () => tick.checked };
    }
    function counted() {
      const n = rows.filter((r) => r.posted()).length;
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
          comments: rows.filter((r) => r.posted()).map((r) => ({ finding_id: r.c.finding_id, body: r.text.value })),
        };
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
      draft.listed_in_body.length
        ? h("p", { class: "muted" }, `${draft.listed_in_body.length} more finding${draft.listed_in_body.length === 1 ? " is" : "s are"} in the summary: only ${draft.comments.length} go on lines.`)
        : null,
      draft.comments.length ? h("h3", {}, "Comments on lines") : null,
      rows.filter((r) => !r.held).map((r) => r.card),
      held.length ? h("h3", {}, "Held back") : null,
      held.length ? h("p", { class: "muted" }, "These are not posted unless you tick them. The summary's count follows what you tick.") : null,
      rows.filter((r) => r.held).map((r) => r.card),
      count,
      h("div", { class: "actions" }, send, h("button", { type: "button", class: "secondary", onclick: cancel }, "Cancel")),
      note));
    summary.focus();
  }
}
