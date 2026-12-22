// The replies to a review's posted comments, under their finding (decision
// 0043): what was written, the harness's answer or why there is none, a
// draft to send, change or drop, and a finding the model withdrew, with the
// button by which an admin confirms it for the merge check. Every text is
// somebody's, so it is put in as text.
//
//   const r = repliesFor(reviewId, () => changed);  // on opening the review
//   card.append(r.node(findingId));                 // on each redraw
//   r.stop();                                       // when it is left
//
// A finding keeps its one node, and a draft its one form while something in
// it is not saved, so nothing being typed is lost; what was typed into a draft
// that somebody else sent or dropped meanwhile stays, to copy.

import { get, post, put } from "../../shell/api.js";
import { clear, h } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";
import { debounced, fallback, listen } from "./live.js";
import { when } from "./parts.js";

// A link only to the host GitHub gave, over https (or a stand-in's http).
const link = (url, words) => (/^https?:\/\//.test(url || "") ? h("a", { href: url, target: "_blank", rel: "noopener" }, words) : words);

const STATUS = {
  waiting: "waiting to be read",
  working: "being read",
  posting: "being answered",
  answered: "answered",
  nothing: "needs no answer",
  skipped: "not answered",
  dropped: "draft dropped",
  failed: "not answered",
  draft: "draft answer",
};
const GOING = ["waiting", "working", "posting"];

export function repliesFor(reviewId, changed) {
  const boxes = new Map(); // finding id -> its node
  const forms = new Map(); // reply id -> {node, finding, answer, typed(), dirty()}
  const others = h("div", {});
  let data = null;
  let asked = 0;
  let stopped = false;
  const poll = fallback(() => load(), 5000, () => data && data.replies.some((r) => GOING.includes(r.status)));

  async function load() {
    const mine = ++asked;
    try {
      const got = await get(`/reviews/${reviewId}/replies`);
      if (stopped || mine !== asked) return;
      data = got;
      paint();
    } catch {
      // What is shown stays; the next event or press asks again.
    }
    if (!stopped) poll.arm();
  }

  function draft(r) {
    const kept = forms.get(r.id);
    if (kept && kept.left) return kept.node;
    // Saved or sent from here meanwhile: shown anew, as it is now.
    const stored = kept && kept.typed() !== null && !kept.busy() && kept.typed().trim() === r.answer;
    if (kept && !stored && (kept.dirty() || kept.answer === r.answer)) return kept.node;
    const id = "reply-" + r.id;
    const text = h("textarea", { id, rows: "5", maxlength: "10000", "aria-describedby": id + "-help" });
    text.value = r.answer || "";
    const withdraws = r.decision === "withdraw";
    const keep = withdraws ? h("input", { type: "checkbox", id: id + "-withdraw", checked: true }) : null;
    const error = h("p", { class: "error", role: "alert" });
    const said = h("span", { class: "muted small", role: "status" });
    const button = (cls, words, act) => {
      const b = h("button", { type: "button", class: cls }, words);
      b.addEventListener("click", act);
      return b;
    };
    let busy = false;
    // Nothing is typed while it is sent; the answer is the reply as it is
    // now, so what is shown is right also when it cannot be read again.
    const act = async (fn, words) => {
      if (busy) return;
      busy = true;
      text.readOnly = true;
      error.textContent = "";
      said.textContent = words;
      try {
        const now = await fn();
        forms.delete(r.id);
        seen.delete(r.finding_id);
        if (data) data.replies = data.replies.map((x) => (x.id === now.id ? now : x));
        paint();
        load();
      } catch (err) {
        error.textContent = err.message;
        // Refused, it may be with GitHub all the same, or no draft any more.
        load();
      }
      said.textContent = "";
      text.readOnly = false;
      busy = false;
    };
    const body = () => ({ text: text.value, ...(keep && !keep.checked ? { withdraw: false } : {}) });
    const node = h("div", { class: "reply-draft" },
      r.why ? h("p", { class: "muted small" }, r.why) : null,
      needs("reviewer",
        h("label", { for: id }, "Draft answer, not posted"), text,
        h("p", { class: "help", id: id + "-help" }, "Posted as a reply in the thread, as written here, with a line saying that a program answered."),
        keep ? h("label", { class: "switch", for: keep.id }, keep, h("span", {}, "Withdraw the finding when this is sent")) : null,
        h("div", { class: "actions" },
          button("primary", "Send answer", () => act(() => post(`/replies/${r.id}/send`, body()), "Sending…")),
          button("secondary", "Save draft", () => act(() => put(`/replies/${r.id}`, body()), "Saving…")),
          button("secondary", "Drop draft", () => act(() => post(`/replies/${r.id}/drop`, {}), "Dropping…")), said)),
      error);
    const typed = () => (text.value !== (r.answer || "") ? text.value : null);
    forms.set(r.id, { node, finding: r.finding_id, answer: r.answer, busy: () => busy, typed, dirty: () => busy || typed() !== null || Boolean(keep && !keep.checked) || document.activeElement === text });
    return node;
  }

  // The words typed into a form whose reply is no draft any more.
  function left(r) {
    const form = forms.get(r.id);
    if (!form) return null;
    if (form.left) return form.node;
    const words = form.typed();
    if (words === null || words.trim() === r.answer) {
      forms.delete(r.id);
      return null;
    }
    // On its way from here: it may come back as a draft.
    if (form.busy()) return null;
    const id = "reply-left-" + r.id;
    const text = h("textarea", { id, rows: "5" });
    text.value = words;
    const gone = h("button", { type: "button", class: "secondary" }, "Discard my text");
    const node = h("div", { class: "reply-draft" }, h("p", { class: "notice small" }, "This draft was sent, or dropped, meanwhile. What you had written was not posted; it is kept here to copy."),
      h("label", { for: id }, "Your text, not posted"), text, h("div", { class: "actions" }, gone));
    gone.addEventListener("click", () => {
      forms.delete(r.id);
      node.remove();
    });
    forms.set(r.id, { node, left: true, answer: null, typed: () => text.value, dirty: () => true });
    return node;
  }

  function reply(r) {
    const out = [
      h("p", { class: "reply-head" }, h("strong", {}, r.author), " ", link(r.url, when(r.written_at)), " ", h("span", { class: "badge" }, STATUS[r.status] || r.status)),
      h("p", { class: "reply-text" }, r.body),
    ];
    if (r.status === "draft") out.push(draft(r));
    else if (r.answer && ["posting", "answered"].includes(r.status)) {
      out.push(h("div", { class: "reply-answer" },
        h("p", { class: "reply-head" }, h("strong", {}, "Answer"), r.answered_at ? [" ", link(r.answer_url, when(r.answered_at))] : null, r.handled_by ? h("span", { class: "muted" }, ` sent by ${r.handled_by}`) : null),
        h("p", { class: "reply-text" }, r.answer)));
    }
    if (r.status !== "draft" && r.why) out.push(h("p", { class: r.status === "failed" ? "error small" : "muted small" }, r.why));
    if (r.status === "dropped" && r.handled_by) out.push(h("p", { class: "muted small" }, `Dropped by ${r.handled_by}.`));
    if (r.status !== "draft") out.push(left(r));
    if (r.status === "waiting" && data.held) out.push(h("p", { class: "muted small" }, data.held));
    return h("li", { class: "reply" }, out);
  }

  function withdrawn(w) {
    const out = [h("p", {}, h("span", { class: "badge label-withdrawn" }, "withdrawn by the model"), ` ${when(w.withdrawn_at)}, after a reply by ${w.after}`, w.sent_by ? ` (sent by ${w.sent_by})` : "", ". ", w.url ? link(w.url, "The answer") : null)];
    if (w.reason) out.push(h("p", { class: "reply-text" }, w.reason));
    if (w.evidence) out.push(h("p", { class: "muted small reply-text" }, "It stands on the ", w.evidence));
    if (w.confirmed_at) {
      out.push(h("p", { class: "muted small" }, `Confirmed ${when(w.confirmed_at)} by ${w.confirmed_by || "somebody not recorded"}: the merge check does not count it.`));
      return h("div", { class: "withdrawal" }, out);
    }
    out.push(h("p", { class: w.counts ? "notice small" : "muted small" }, w.counts
      ? "The merge check still counts it until an admin confirms the withdrawal here."
      : "The merge check does not turn on it now. Confirmed, it is not counted later either."));
    if (w.finding_id) {
      const error = h("p", { class: "error", role: "alert" });
      const go = h("button", { type: "button", class: "secondary" }, "Confirm the withdrawal");
      let busy = false;
      go.addEventListener("click", async () => {
        if (busy) return;
        busy = true;
        error.textContent = "";
        try {
          await post(`/reviews/${reviewId}/findings/${encodeURIComponent(w.finding_id)}/withdrawal/confirm`, {});
          await load();
          changed();
        } catch (err) {
          error.textContent = err.message;
        }
        busy = false;
      });
      out.push(needs("admin", h("div", { class: "actions" }, go)), error);
    }
    return h("div", { class: "withdrawal" }, out);
  }

  const seen = new Map(); // finding id -> what is drawn, as text
  function paint() {
    if (!data) return;
    for (const [id, box] of boxes) {
      const list = data.replies.filter((r) => r.finding_id === id);
      const w = data.withdrawn.find((x) => x.finding_id === id);
      const now = JSON.stringify([list, w, data.held]);
      if (seen.get(id) === now) continue;
      seen.set(id, now);
      clear(box);
      if (w) box.append(withdrawn(w));
      if (list.length) box.append(h("h4", {}, `Replies on GitHub (${list.length})`), h("ol", { class: "reply-list" }, list.map(reply)));
    }
    const earlier = data.withdrawn.filter((w) => !w.finding_id);
    clear(others);
    if (earlier.length) {
      others.append(h("section", {}, h("h2", {}, "Withdrawn in earlier reviews"),
        earlier.map((w) => h("article", { class: "finding" }, h("h3", {}, w.title), h("p", {}, h("code", {}, `${w.file}:${w.line}`), " · ", h("a", { href: "/reviews/" + w.first.review_id }, "its review")), withdrawn(w)))));
    }
  }

  const refresh = debounced(load, 150);
  const unlisten = listen([
    ["reply.changed", (d) => d && d.review_id === reviewId && refresh()],
    ["finding.withdrawn", refresh],
    ["live.resync", refresh],
    ["live.state", poll.state],
  ]);
  load();

  return {
    node(id) {
      if (!boxes.has(id)) boxes.set(id, h("div", { class: "replies" }));
      paint();
      return boxes.get(id);
    },
    earlier: () => others,
    // Somebody is writing an answer.
    editing: () => [...forms.values()].some((f) => f.node.isConnected && f.dirty()),
    // Somebody's words that leaving the page would lose.
    unsaved: () => [...forms.values()].some((f) => f.typed() !== null),
    stop() {
      stopped = true;
      poll.stop();
      refresh.cancel();
      unlisten();
    },
  };
}
