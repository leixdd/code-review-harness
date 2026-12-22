// A person's mark on a finding: "Useful" and "Wrong" buttons for each
// finding card of a review (offered to other modules' pages through the
// registry as "insights.feedback"). Pressing the pressed one again takes the
// mark back. One request loads a review's marks; marks given on another page
// arrive as "insights.feedback" events and update the buttons in place.
// Beside them, apart: what happened to the finding afterwards (a badge whose
// tooltip says how it is known) and the +1/-1 reactions read from its posted
// comment on GitHub. Neither ever changes the page mark. They are loaded
// from GET /insights/reviews/{id}/outcomes and loaded again on
// "insights.outcomes", "insights.reactions", "learnings.changed" and a follow-up's
// "review.finished".
//
//   const fb = feedbackFor(reviewId);   // on opening the review
//   card.append(fb.node(findingId));    // for each finding, on each redraw
//   fb.stop();                          // when the review is left

import { get, put, del } from "../../shell/api.js";
import { h } from "../../shell/dom.js";
import { may, session, why } from "../../shell/session.js";
import { on, off } from "../../shell/registry.js";

const OUTCOME = {
  addressed: "Lines changed afterwards",
  still_there: "Still there",
  left_as_is: "Left as is",
  dismissed: "Dismissed",
  unknown: "Outcome unknown",
};

// "How it is known", for the badge's tooltip.
function outcomeText(o) {
  let text = o.why;
  if (o.first) text += ` This review found again ${o.first.finding_id} of an earlier review; this is that finding's outcome.`;
  return text;
}

// What the mark is and, where the server has accounts, whose.
function said(mark, by) {
  const who = by ? ` by ${by}` : session().sign_in && by === null ? " (by whom: not recorded)" : "";
  return `Marked ${mark}${who}.` + (may("reviewer") ? " Press it again to take the mark back." : "");
}

export function feedbackFor(reviewId) {
  const marks = new Map();
  const markers = new Map(); // finding id -> who marked it (null: not recorded)
  // Each finding's drawn buttons: [{box, update}], pruned once off the page.
  const views = new Map();
  let failed = null;
  // What happened afterwards and the reactions read, by finding; the pull
  // request ({repository, number}) for matching "insights.outcomes".
  const outcomes = new Map();
  const reactions = new Map();
  let pull = null;
  let found = false;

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
      for (const f of r.feedback) {
        marks.set(f.finding_id, f.mark);
        markers.set(f.finding_id, f.marked_by);
      }
      failed = null;
    } catch (e) {
      failed = "Your marks could not be loaded: " + e.message;
    }
    paintAll();
  }

  // Answers can arrive out of order: only the newest request's is used.
  let asked = 0;
  async function loadOutcomes() {
    const mine = ++asked;
    let r = null;
    try {
      r = await get(`/insights/reviews/${encodeURIComponent(reviewId)}/outcomes`);
    } catch {
      // Not finished yet, or not there: no badge (the marks say their own errors).
    }
    if (mine !== asked) return;
    outcomes.clear();
    reactions.clear();
    found = r !== null;
    if (r) {
      for (const o of r.outcomes) outcomes.set(o.finding_id, o);
      for (const x of r.reactions) reactions.set(x.finding_id, x);
      pull = r.pull;
    }
    paintAll();
  }

  const samePull = (repo, number) => pull && String(repo).toLowerCase() === String(pull.repository).toLowerCase() && number === pull.number;

  function heardReactions(d) {
    if (d && d.review_id === reviewId) loadOutcomes();
  }
  function heardOutcomes(d) {
    if (d && samePull(d.repository, d.pull_number)) loadOutcomes();
  }
  // A finding turned down, or that taken back, in this repository.
  function heardLearnings(d) {
    if (drawn && d && pull && String(d.repository).toLowerCase() === String(pull.repository).toLowerCase()) loadOutcomes();
  }
  // This review finishing (it was opened while it ran), or a follow-up of
  // its pull request finishing, which may change what is known of its findings.
  function heardFinished(d) {
    if (!d) return;
    if (d.id === reviewId) {
      if (drawn) loadOutcomes();
    }
    else if (d.follow_up_counts && d.pull && samePull(d.pull.repo, d.pull.number)) loadOutcomes();
  }

  function heard(d) {
    if (!d || d.review_id !== reviewId) return;
    if (d.mark) marks.set(d.finding_id, d.mark);
    else marks.delete(d.finding_id);
    markers.set(d.finding_id, d.marked_by);
    paint(d.finding_id, true);
  }

  function resync() {
    load();
    if (drawn) loadOutcomes();
  }

  on("insights.feedback", heard);
  on("insights.reactions", heardReactions);
  on("insights.outcomes", heardOutcomes);
  on("learnings.changed", heardLearnings);
  on("review.finished", heardFinished);
  on("live.resync", resync);
  load();
  // Outcomes are asked for once a finding is drawn (a review's findings are
  // drawn when it is done), so a running review's page asks nothing it
  // cannot answer.
  let drawn = false;

  function node(findingId) {
    if (!drawn) {
      drawn = true;
      loadOutcomes();
    }
    const useful = h("button", { type: "button", class: "fb-button fb-useful", disabled: !may("reviewer"), title: may("reviewer") ? null : why("reviewer"), "aria-pressed": "false" }, "Useful");
    const wrong = h("button", { type: "button", class: "fb-button fb-wrong", disabled: !may("reviewer"), title: may("reviewer") ? null : why("reviewer"), "aria-pressed": "false" }, "Wrong");
    const note = h("span", { class: "muted small fb-note", role: "status" });
    // Apart from the mark: the outcome badge and the reactions on GitHub.
    const after = h("span", { class: "fb-after" });
    const box = h("div", { class: "feedback", role: "group", "aria-label": `Your mark on finding ${findingId}` },
      h("span", { class: "muted small" }, "Was this finding right?"), useful, wrong, after, note);
    let busy = false;
    let error = "";

    function update(fresh = false) {
      if (fresh) error = "";
      const m = marks.get(findingId);
      useful.setAttribute("aria-pressed", String(m === "useful"));
      wrong.setAttribute("aria-pressed", String(m === "wrong"));
      note.className = error || failed ? "error small fb-note" : "muted small fb-note";
      note.textContent = error || failed || (m ? said(m, markers.get(findingId)) : "");
      after.replaceChildren();
      const o = found ? outcomes.get(findingId) : null;
      if (o) {
        const text = outcomeText(o);
        // The tooltip (on hover, and on focus for the keyboard and touch) is drawn from data-tip.
        after.append(h("span", { class: `badge oc-badge oc-${o.outcome}`, tabindex: "0", "data-tip": text, "aria-label": `${OUTCOME[o.outcome] || o.outcome}: ${text}` }, OUTCOME[o.outcome] || o.outcome));
      }
      const x = found ? reactions.get(findingId) : null;
      if (x) {
        const read = new Date(x.read_at);
        after.append(h("span", { class: "muted small fb-github", title: `Reactions on its comment on GitHub, read ${read.toLocaleString()}. Kept apart from the mark given here.` },
          `On GitHub: ${x.up} × +1, ${x.down} × −1`));
      }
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
          markers.set(findingId, r.marked_by);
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
      off("insights.reactions", heardReactions);
      off("insights.outcomes", heardOutcomes);
      off("learnings.changed", heardLearnings);
      off("review.finished", heardFinished);
      off("live.resync", resync);
      views.clear();
    },
  };
}
