// The header's budget notice, on every page: "Budget 85% used" from the
// warning threshold, "Over budget" when over (and "automatic review paused"
// when it is), "Budget not checked" when this month's spend could not be
// read, linking to the Costs page; nothing otherwise. It asks the
// API when it starts and when an event says the month may have changed
// ("costs.budget", "costs.changed", a review finished or failed, a resync).

import { get } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { on } from "../../shell/registry.js";

export function budgetNotice() {
  const node = h("div", { class: "cost-notice-box" });
  let seq = 0;
  async function load() {
    const mine = ++seq;
    let b;
    try {
      b = await get("/costs/budget");
    } catch {
      return; // Left as it was; the next event tries again.
    }
    if (mine !== seq) return;
    clear(node);
    // The spend could not be read: the budget was not checked, which is said.
    if (b.state === "unknown") {
      node.append(h("a", { href: "/costs", class: "cost-notice cost-notice-warning", title: b.problem || "" }, "Budget not checked"));
      return;
    }
    if (b.state !== "warning" && b.state !== "over") return;
    const pct = b.percent_used === null ? null : Math.round(b.percent_used);
    const atLeast = b.complete ? "" : "at least ";
    const text = b.state === "over"
      ? "Over budget" + (pct === null ? "" : ` (${atLeast}${pct}%)`) + (b.auto_paused ? " · automatic review paused" : "")
      : pct === null ? "Budget warning" : `Budget ${atLeast}${pct}% used`;
    node.append(h("a", { href: "/costs", class: "cost-notice cost-notice-" + b.state, title: b.paused_reason || b.problem || "This month's spend against the monthly budget." }, text));
  }
  let t = null;
  const soon = () => {
    clearTimeout(t);
    t = setTimeout(load, 300);
  };
  for (const kind of ["costs.budget", "costs.changed", "review.finished", "review.failed", "live.resync"]) on(kind, soon);
  load();
  return node;
}
