// The header's "now running" widget: the review running now, how far it
// is, and how many wait, linking to that review (or to the list when
// several run). Nothing while idle. It follows the server's events: the
// counts from "queue.changed", the stage and progress from the review's
// own events; it asks the API only when a review starts and on a resync.

import { get } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { listen, debounced } from "./live.js";
import { pullLabel } from "./parts.js";

export function nowWidget() {
  const node = h("div", { class: "now-widget" });
  const running = new Map(); // id -> {label, stage, progress}
  let counts = { running: 0, queued: 0 };

  function label(r) {
    return pullLabel(r) || (r.request.pasted_diff ? "a pasted diff" : r.request.repo || "a review");
  }

  function track(r) {
    running.set(r.id, { label: label(r), stage: r.stage, progress: r.progress || {} });
  }

  // While a load is waiting for its answers, what events change is also
  // kept here and done again on top of the answers, so a review tracked
  // (or ended) meanwhile is not lost when the snapshot replaces the map.
  let journal = null;
  let generation = 0;
  function change(op) {
    op();
    if (journal) journal.push(op);
  }

  function detail(one) {
    const p = one.progress || {};
    if (one.stage === "checking" && p.checks_total) return `checking ${p.checks_done} of ${p.checks_total}`;
    if (one.stage === "reviewing" && p.batches_total) return `part ${p.batches_done} of ${p.batches_total}`;
    if (one.stage === "dependencies") return "checking dependencies for known vulnerabilities";
    return one.stage || "starting";
  }

  function draw() {
    clear(node);
    const n = Math.max(counts.running, running.size);
    const waiting = counts.queued ? ` · ${counts.queued} waiting` : "";
    if (n === 1 && running.size === 1) {
      const [id, one] = [...running.entries()][0];
      node.append(h("a", { href: "/reviews/" + id, class: "running" }, `Reviewing ${one.label} · ${detail(one)}${waiting}`));
    } else if (n > 0) {
      node.append(h("a", { href: "/reviews", class: "running" }, `${n} review${n === 1 ? "" : "s"} running${waiting}`));
    } else if (counts.queued) {
      node.append(h("a", { href: "/reviews" }, `${counts.queued} waiting`));
    }
  }

  // Everything, from the API: on start and when the page may have missed
  // events.
  async function load() {
    const mine = ++generation;
    journal = [];
    try {
      const [{ reviews }, s] = await Promise.all([get("/reviews"), get("/settings")]);
      // A newer load replaces this one's answers.
      if (mine !== generation) return;
      running.clear();
      for (const r of reviews) if (r.status === "running") track(r);
      counts = { running: s.running, queued: s.queued };
      for (const op of journal) op();
    } catch {
      // Left as it was; the next event or resync tries again.
      if (mine !== generation) return;
    }
    journal = null;
    draw();
  }
  const reload = debounced(load);

  async function started({ id }) {
    try {
      const r = await get("/reviews/" + id);
      if (r.status === "running") change(() => track(r));
    } catch {
      return;
    }
    draw();
  }

  function patch(fn) {
    return (data) => {
      // During a load the review may be in the coming snapshot only.
      if (!running.has(data.id) && !journal) return;
      change(() => {
        const one = running.get(data.id);
        if (one) fn(one, data);
      });
      draw();
    };
  }

  function ended({ id }) {
    change(() => running.delete(id));
    draw();
  }

  listen([
    ["queue.changed", (d) => {
      change(() => (counts = { running: d.running, queued: d.queued }));
      draw();
    }],
    ["review.started", started],
    ["review.stage", patch((one, d) => (one.stage = d.stage))],
    ["review.progress", patch((one, d) => (one.progress = d))],
    [["review.finished", "review.failed"], ended],
    ["live.resync", reload],
  ]);
  load();
  return node;
}
