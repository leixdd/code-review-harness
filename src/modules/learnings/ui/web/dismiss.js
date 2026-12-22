// "Don't flag this here" on a finding's card: a person turns this kind of
// finding down for the repository, with a reason and the paths it applies
// to if they like, and later reviews hold the same kind back. Offered to
// other modules' pages as "learnings.dismiss".
//
//   const d = dismissFor(reviewId);  // on opening the review
//   card.append(d.node(finding));    // for each finding, on each redraw
//   d.stop();                        // when the review is left
//
// A finding keeps its one node, so a redraw loses nothing being typed.

import { get, post } from "../../shell/api.js";
import { clear, h } from "../../shell/dom.js";
import { on, off } from "../../shell/registry.js";
import { may } from "../../shell/session.js";
import { reasonAndScope } from "./fields.js";

export function dismissFor(reviewId) {
  const views = new Map(); // finding id -> {box, paint}
  let made = new Map(); // finding id -> the learning made from it
  let asked = 0;

  async function load() {
    const mine = ++asked;
    try {
      const r = await get(`/learnings?review_id=${encodeURIComponent(reviewId)}`);
      if (mine !== asked) return;
      made = new Map(r.learnings.map((l) => [l.finding_id, l]));
      for (const v of views.values()) v.paint();
    } catch {
      // The buttons stay; pressing one says what is wrong.
    }
  }
  on("learnings.changed", load);
  on("live.resync", load);
  load();

  function view(f) {
    const box = h("div", { class: "lrn-dismiss" });
    let open = false;
    function paint() {
      const l = made.get(f.id);
      if (l) {
        open = false;
        clear(box).append(
          h("span", { class: "muted small" }, l.enabled
            ? `Not flagged in ${l.repository}${l.scope ? ` under ${l.scope}` : ""} from the next review on. `
            : `Dismissed in ${l.repository}, but switched off: it is flagged as usual. `,
          h("a", { href: `/learnings/${encodeURIComponent(l.id)}` }, "See or change it")));
        return;
      }
      if (open) return;
      if (!may("reviewer")) return void clear(box);
      const button = h("button", { type: "button", class: "lrn-button", "aria-expanded": "false" }, "Don't flag this here");
      button.addEventListener("click", form);
      clear(box).append(button);
    }
    function form() {
      open = true;
      const fields = reasonAndScope(`lrn-${f.id}`);
      const error = h("p", { class: "error", role: "alert" });
      const save = h("button", { type: "submit", class: "primary" }, "Don't flag this kind here");
      const cancel = h("button", { type: "button", class: "secondary" }, "Cancel");
      cancel.addEventListener("click", () => {
        open = false;
        paint();
        box.querySelector("button").focus();
      });
      const node = h("form", { class: "lrn-form", "aria-label": `Dismiss the kind of finding ${f.id} is` },
        h("p", { class: "small" }, "Later reviews of this repository hold back findings of the same kind: they stay in the review, labelled, and are not posted."),
        f.severity === "critical" ? h("p", { class: "notice small" }, "This finding is critical. A critical finding is never held back: this applies to less serious ones of the same kind.") : null,
        fields.node, error, h("div", { class: "actions" }, save, cancel));
      node.addEventListener("submit", async (e) => {
        e.preventDefault();
        save.disabled = true;
        error.textContent = "";
        try {
          const l = await post("/learnings", { review_id: reviewId, finding_id: f.id, ...fields.read() });
          asked += 1; // a list asked for before this one was made does not have it
          made.set(f.id, l);
          paint();
          box.querySelector("a").focus();
        } catch (err) {
          error.textContent = err.message;
          save.disabled = false;
        }
      });
      clear(box).append(node);
      fields.focus();
    }
    paint();
    return { box, paint };
  }

  return {
    // null for a finding that is never held back: a secret, a known vulnerability.
    node(f) {
      if (f.source !== "review-changes") return null;
      if (!views.has(f.id)) views.set(f.id, view(f));
      return views.get(f.id).box;
    },
    stop() {
      off("learnings.changed", load);
      off("live.resync", load);
      views.clear();
    },
  };
}
