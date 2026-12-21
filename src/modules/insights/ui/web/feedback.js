// A person's mark on a finding: "Useful" and "Wrong" buttons for each
// finding card of a review (offered to other modules' pages through the
// registry as "insights.feedback"). Pressing the pressed one again takes the
// mark back. One request loads a review's marks; marks given on another page
// arrive as "insights.feedback" events and update the buttons in place.
//
//   const fb = feedbackFor(reviewId);   // on opening the review
//   card.append(fb.node(findingId));    // for each finding, on each redraw
//   fb.stop();                          // when the review is left

import { get, put, del } from "../../shell/api.js";
import { h } from "../../shell/dom.js";
import { on, off } from "../../shell/registry.js";

const SAID = {
  useful: "Marked useful. Press it again to take the mark back.",
  wrong: "Marked wrong. Press it again to take the mark back.",
};

export function feedbackFor(reviewId) {
  const marks = new Map();
  // Each finding's drawn buttons: [{box, update}], pruned once off the page.
  const views = new Map();
  let failed = null;

  // `fresh`: a newer mark arrived, so an earlier error under it no longer holds.
  function paint(findingId, fresh = false) {
    const live = (views.get(findingId) || []).filter((v) => v.box.isConnected);
    views.set(findingId, live);
    live.forEach((v) => v.update(fresh));
  }
  function paintAll() {
    for (const id of views.keys()) paint(id);
  }

  async function load() {
    try {
      const r = await get(`/insights/reviews/${encodeURIComponent(reviewId)}/feedback`);
      marks.clear();
      for (const f of r.feedback) marks.set(f.finding_id, f.mark);
      failed = null;
    } catch (e) {
      failed = "Your marks could not be loaded: " + e.message;
    }
    paintAll();
  }

  function heard(d) {
    if (!d || d.review_id !== reviewId) return;
    if (d.mark) marks.set(d.finding_id, d.mark);
    else marks.delete(d.finding_id);
    paint(d.finding_id, true);
  }

  on("insights.feedback", heard);
  on("live.resync", load);
  load();

  function node(findingId) {
    const useful = h("button", { type: "button", class: "fb-button fb-useful", "aria-pressed": "false" }, "Useful");
    const wrong = h("button", { type: "button", class: "fb-button fb-wrong", "aria-pressed": "false" }, "Wrong");
    const note = h("span", { class: "muted small fb-note", role: "status" });
    const box = h("div", { class: "feedback", role: "group", "aria-label": `Your mark on finding ${findingId}` },
      h("span", { class: "muted small" }, "Was this finding right?"), useful, wrong, note);
    let busy = false;
    let error = "";

    function update(fresh = false) {
      if (fresh) error = "";
      const m = marks.get(findingId);
      useful.setAttribute("aria-pressed", String(m === "useful"));
      wrong.setAttribute("aria-pressed", String(m === "wrong"));
      note.className = error || failed ? "error small fb-note" : "muted small fb-note";
      note.textContent = error || failed || (m ? SAID[m] : "");
    }

    async function press(mark) {
      if (busy) return;
      busy = true;
      box.setAttribute("aria-busy", "true");
      error = "";
      const path = `/insights/reviews/${encodeURIComponent(reviewId)}/findings/${encodeURIComponent(findingId)}/feedback`;
      try {
        if (marks.get(findingId) === mark) {
          await del(path);
          marks.delete(findingId);
        } else {
          const r = await put(path, { mark });
          marks.set(findingId, r.mark);
        }
        // The server answered: an earlier failure to load no longer holds.
        failed = null;
      } catch (e) {
        error = e.message;
      }
      busy = false;
      box.removeAttribute("aria-busy");
      paint(findingId, !error);
      update();
    }

    useful.addEventListener("click", () => press("useful"));
    wrong.addEventListener("click", () => press("wrong"));
    if (!views.has(findingId)) views.set(findingId, []);
    views.get(findingId).push({ box, update });
    update();
    return box;
  }

  return {
    node,
    stop() {
      off("insights.feedback", heard);
      off("live.resync", load);
      views.clear();
    },
  };
}
