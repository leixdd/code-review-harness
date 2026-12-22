// The Costs page: this month against the monthly budget (spent, budget, a
// bar, the straight-line projection), the budget's settings, the last 12
// months as an inline-SVG bar chart with a table view, and for the chosen
// month the totals, a table per repository and the most expensive reviews.
// Billed figures are what was charged (the chat model and the decision
// model); reviews on a login are counted apart with the tool's own figure,
// labelled as not a charge; reviews whose cost is not known are counted and
// said, never shown as $0. It refetches on "review.finished",
// "review.failed", "costs.budget", "costs.changed" and "live.resync", and
// asks every 30 s only while the live connection is down. Repository names
// are set as text only.

import { get, put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";
import { on, off } from "../../shell/registry.js";
import { connected } from "../../shell/live.js";

const SVG = "http://www.w3.org/2000/svg";
const REPORTED = "reported by the tool, not a charge";

function money(usd) {
  if (usd === null || usd === undefined) return "—";
  const n = Number(usd);
  return "$" + n.toFixed(n !== 0 && Math.abs(n) < 0.1 ? 4 : 2);
}

function plural(n, one, many) {
  return `${n} ${n === 1 ? one : many}`;
}

function svg(tag, attrs, ...children) {
  const el = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs || {})) el.setAttribute(k, String(v));
  for (const c of children) el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return el;
}

// YYYY-MM with a real month, in the years the server accepts.
function validMonth(m) {
  const found = /^(\d{4})-(\d{2})$/.exec(m);
  if (!found) return false;
  const [y, mo] = [Number(found[1]), Number(found[2])];
  return y >= 2000 && y <= 2100 && mo >= 1 && mo <= 12;
}

function monthName(m) {
  const [y, mo] = m.split("-").map(Number);
  return new Date(Date.UTC(y, mo - 1, 1)).toLocaleDateString(undefined, { month: "long", year: "numeric", timeZone: "UTC" });
}

function shortMonth(m) {
  const [y, mo] = m.split("-").map(Number);
  return new Date(Date.UTC(y, mo - 1, 1)).toLocaleDateString(undefined, { month: "short", timeZone: "UTC" });
}

// What a sum leaves out, said in words: unknown costs and login reviews,
// and the same of the replies answered.
function apart(s) {
  const parts = [];
  if (s.unknown) parts.push(`${plural(s.unknown, "review", "reviews")} with an unknown cost, not in this sum`);
  if (s.login) parts.push(`${plural(s.login, "review", "reviews")} on a login (no charge for the chat model)` + (s.reported ? `; ${money(s.reported_usd)} ${REPORTED}` : ""));
  if (s.replies) parts.push(...repliesApart(s));
  return parts;
}

function repliesApart(s) {
  const of = (n, words) => (n ? `${plural(n, "reply", "replies")} ${words}` : null);
  return [
    of(s.replies_unknown, "with an unknown cost, not in this sum"),
    of(s.replies_at_least, "gave up a call that may have been billed, so in the sum with the least it was"),
    of(s.replies_reported, `on a login: ${money(s.replies_reported_usd)} ${REPORTED}`),
  ].filter(Boolean);
}

// This month against the budget.
function thisMonth(b) {
  const box = h("section", { class: "card cost-now" + (["over", "warning", "unknown"].includes(b.state) ? " warn" : "") });
  box.append(h("h2", {}, `This month · ${monthName(b.month)} (UTC)`));
  const spent = h("p", { class: "cost-big" }, b.spent_usd === null ? "Not known" : money(b.spent_usd), b.budget_usd !== null ? h("span", { class: "cost-of" }, ` of ${money(b.budget_usd)}`) : null);
  box.append(spent);
  // The spend could not be read: said plainly, never shown as $0 or as under budget.
  if (b.spent_usd === null) {
    box.append(h("p", { class: "notice" }, b.problem || "This month's spend could not be read, so the budget could not be checked."));
    return box;
  }
  if (b.budget_usd !== null) {
    const pct = Math.max(0, b.percent_used || 0);
    const bar = h("div", { class: "cost-bar cost-bar-" + b.state, role: "meter", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": String(Math.round(Math.min(pct, 100))), "aria-label": "Share of the monthly budget spent" },
      h("div", { class: "cost-bar-fill", style: `width:${Math.min(pct, 100)}%` }),
      h("div", { class: "cost-bar-mark", style: `left:${b.warn_at_percent}%`, title: `Warning at ${b.warn_at_percent}%` }));
    box.append(bar);
    const words = { ok: "Under the warning threshold.", warning: `At or above the warning threshold (${b.warn_at_percent}%).`, over: "Over the monthly budget." }[b.state];
    box.append(h("p", { class: "cost-state" }, b.complete ? "" : "At least ", `${Math.round(pct)}% used · `, b.remaining_usd >= 0 ? `${money(b.remaining_usd)} left. ` : `${money(-b.remaining_usd)} over. `, words));
  } else {
    box.append(h("p", { class: "muted" }, "No monthly budget is set: nothing warns."));
  }
  if (b.projection_usd !== null) {
    box.append(h("p", {}, h("strong", {}, `Projected for the month: ${money(b.projection_usd)}`), h("span", { class: "muted small block" }, b.projection_note)));
  } else {
    box.append(h("p", { class: "muted small" }, "No projection in the first 3 days of the month: too little to go on."));
  }
  if (b.unknown_reviews) box.append(h("p", { class: "small" }, `${plural(b.unknown_reviews, "review", "reviews")} this month with an unknown cost ${b.unknown_reviews === 1 ? "is" : "are"} not in the spend.`));
  if (b.paused_reason) box.append(h("p", { class: "notice" }, b.paused_reason));
  else if (b.state === "over") box.append(h("p", { class: "small" }, "Reviews go on: the setting below is to warn only."));
  if (!b.complete && b.problem) box.append(h("p", { class: "notice" }, b.problem));
  return box;
}

// The budget's settings: amount, threshold, what happens when over.
function budgetForm(b, saved, message) {
  const amount = h("input", { id: "cost-budget", type: "number", min: "0.01", step: "0.01", inputmode: "decimal", value: b.budget_usd === null ? "" : String(b.budget_usd), placeholder: "No budget" });
  const warn = h("input", { id: "cost-warn", type: "number", min: "1", max: "99", step: "1", value: String(b.warn_at_percent) });
  const choice = (value, label, help) => h("label", { class: "cost-choice" },
    h("input", { type: "radio", name: "cost-exceed", value, checked: b.on_exceed === value }), " ", h("span", {}, h("strong", {}, label), h("span", { class: "help block" }, help)));
  const note = h("div", { class: "note", role: "status" }, message ? h("p", { class: "muted" }, message) : null);
  const say = (cls, text) => clear(note).append(h("p", { class: cls }, text));
  async function save(body) {
    try {
      saved(await put("/costs/budget", body));
    } catch (e) {
      say("error", e.message);
    }
  }
  const form = h("form", { class: "card cost-form", onsubmit: (ev) => {
    ev.preventDefault();
    const text = amount.value.trim();
    const exceed = form.querySelector("input[name=cost-exceed]:checked");
    save({ budget_usd: text === "" ? null : Number(text), warn_at_percent: Number(warn.value), on_exceed: exceed ? exceed.value : "warn" });
  } },
    h("h2", {}, "Monthly budget"),
    needs("admin", h("div", { class: "fields" },
      h("div", { class: "field" }, h("label", { for: "cost-budget" }, "Budget (US dollars a month)"), amount, h("p", { class: "help" }, "Empty: no budget. Months are calendar months in UTC.")),
      h("div", { class: "field" }, h("label", { for: "cost-warn" }, "Warn at (% of the budget)"), warn, h("p", { class: "help" }, "A notice here and in the page header, and one event per crossing."))),
    h("fieldset", { class: "plain" }, h("legend", { class: "cost-legend" }, "When the budget is exceeded"),
      choice("warn", "Warn only", "Reviews go on; the warning is shown."),
      choice("pause_auto", "Pause automatic review", "Automatic reviews and follow-ups are not queued while over; pull requests opened meanwhile are reviewed once the budget allows. Manual reviews still run.")),
    h("div", { class: "actions" },
      h("button", { type: "submit", class: "primary" }, "Save"),
      b.budget_usd !== null ? h("button", { type: "button", class: "secondary", onclick: () => save({ budget_usd: null }) }, "Remove the budget") : null)),
    note);
  return form;
}

// The last 12 months: one bar each (billed), the budget as a dashed line.
function monthChart(rows, budget, chosen, choose) {
  const W = innerWidth < 600 ? 340 : 640, H = 170, left = 56, right = 8, top = 12, bottom = 26;
  const max = Math.max(0, budget || 0, ...rows.map((r) => r.billed_usd));
  const n = rows.length;
  const step = (W - left - right) / n;
  const bw = Math.max(4, Math.min(28, step * 0.62));
  const y = (v) => (max > 0 ? top + (H - top - bottom) * (1 - v / max) : H - bottom);
  const root = svg("svg", { viewBox: `0 0 ${W} ${H}`, class: "cost-chart", role: "img", "aria-labelledby": "cost-chart-t", preserveAspectRatio: "xMidYMid meet" });
  root.append(svg("title", { id: "cost-chart-t" }, "Billed per month, the last 12 months" + (budget ? `, with the monthly budget of ${money(budget)}` : "")));
  root.append(svg("line", { class: "cost-axis", x1: left, x2: W - right, y1: H - bottom, y2: H - bottom }));
  root.append(svg("text", { class: "cost-tick", x: left - 6, y: top + 4, "text-anchor": "end" }, max ? money(max) : "$0"));
  root.append(svg("text", { class: "cost-tick", x: left - 6, y: H - bottom, "text-anchor": "end" }, "$0"));
  rows.forEach((r, i) => {
    const x = left + step * i + (step - bw) / 2;
    const g = svg("g", { class: "cost-col" + (r.month === chosen ? " chosen" : "") });
    g.append(svg("rect", { class: "cost-hit", x: left + step * i, y: top, width: step, height: H - top - bottom }));
    if (r.billed_usd > 0) {
      const yy = y(r.billed_usd);
      g.append(svg("rect", { class: "cost-col-bar", x, y: yy, width: bw, height: Math.max(1, H - bottom - yy), rx: 2 }));
    }
    g.append(svg("title", {}, `${monthName(r.month)}: ${r.truncated ? "at least " : ""}${money(r.billed_usd)} billed over ${plural(r.known, "review", "reviews")}` + (r.truncated ? " (not read whole)" : "") + (r.unknown ? `; ${r.unknown} with an unknown cost` : "") + (r.login ? `; ${r.login} on a login` : "")));
    g.addEventListener("click", () => choose(r.month));
    root.append(g);
    // Every month's name when there is room, else every other one, ending with the last.
    if (step >= 34 || i % 2 === (n - 1) % 2) {
      root.append(svg("text", { class: "cost-tick", x: left + step * i + step / 2, y: H - 8, "text-anchor": "middle" }, shortMonth(r.month)));
    }
  });
  if (budget && budget <= max) {
    const yy = y(budget);
    root.append(svg("line", { class: "cost-budget-line", x1: left, x2: W - right, y1: yy, y2: yy }));
    root.append(svg("text", { class: "cost-budget-text", x: W - right, y: yy - 4, "text-anchor": "end" }, `budget ${money(budget)}`));
  }
  return root;
}

function monthsSection(list, budget, chosen, choose) {
  const rows = list.months;
  const table = h("div", { class: "cost-table-box" }, h("table", { class: "cost-table" },
    h("caption", { class: "sr-only" }, "Billed per month"),
    h("thead", {}, h("tr", {}, ["Month", "Billed", "Chat model", "Decision model", "Reviews", "Unknown cost", "On a login"].map((t) => h("th", { scope: "col" }, t)))),
    h("tbody", {}, rows.slice().reverse().map((r) => h("tr", {},
      h("th", { scope: "row" }, h("a", { href: `/costs?month=${r.month}`, onclick: (ev) => { ev.preventDefault(); ev.stopPropagation(); choose(r.month); } }, monthName(r.month))),
      h("td", { "data-label": "Billed" }, money(r.billed_usd), r.truncated ? h("span", { class: "muted block" }, "at least: not read whole") : null),
      h("td", { "data-label": "Chat model" }, money(r.chat_usd)),
      h("td", { "data-label": "Decision model" }, money(r.decision_usd)),
      h("td", { "data-label": "Reviews" }, String(r.reviews)),
      h("td", { "data-label": "Unknown cost" }, String(r.unknown)),
      h("td", { "data-label": "On a login" }, r.login ? `${r.login}` + (r.reported ? ` (${money(r.reported_usd)} ${REPORTED})` : "") : "0"))))));
  return h("section", { class: "card cost-months" },
    h("h2", {}, "The last 12 months"),
    h("p", { class: "muted small" }, "Billed per calendar month (UTC). Choose a month to see it below."),
    monthChart(rows, budget, chosen, choose),
    h("details", {}, h("summary", {}, "As a table"), table));
}

function totals(m) {
  const s = m.totals;
  const tile = (label, value, sub) => h("div", { class: "cost-tile" }, h("p", { class: "cost-tile-label" }, label), h("p", { class: "cost-tile-value" }, value), sub ? h("p", { class: "cost-tile-sub" }, sub) : null);
  return h("div", { class: "cost-tiles" },
    tile("Billed", money(s.billed_usd), `over ${plural(s.known, "review", "reviews")} with a known cost` + (s.replies ? ` and ${plural(s.replies - s.replies_unknown, "reply", "replies")}` : "") + (s.at_least ? `; at least that: ${plural(s.at_least, "review", "reviews")} gave up a call that may have been billed` : "")),
    tile("Chat model", money(s.chat_usd), `${plural(s.api, "review", "reviews")} on the API` + (s.summary_usd ? `; of it, summaries of changes ${money(s.summary_usd)}` : "")),
    tile("Decision model", money(s.decision_usd), "the second look, billed per call"),
    tile("Reviews", String(s.reviews), s.unknown ? `${s.unknown} with an unknown cost, not in the sums` : "every cost known"),
    s.replies ? tile("Answers to replies", money(s.replies_usd), `${plural(s.replies, "reply", "replies")} read by a model; what they cost is in the sums` + repliesApart(s).map((t) => `; ${t}`).join("")) : null,
    tile("On a login", String(s.login), s.reported ? `${money(s.reported_usd)} ${REPORTED}` : "no charge for the chat model"));
}

function repoTable(m) {
  if (!m.by_repository.length) return h("p", { class: "muted" }, "No review finished in this month.");
  const head = ["Repository", "Billed", "Chat model", "Decision model", "Reviews", "Unknown cost", "On a login", "Reported, not a charge"];
  return h("div", { class: "cost-table-box", role: "region", tabindex: "0", "aria-label": "Per repository, scrolls sideways on a narrow screen" }, h("table", { class: "cost-table cost-wide" },
    h("caption", { class: "sr-only" }, "Per repository"),
    h("thead", {}, h("tr", {}, head.map((t) => h("th", { scope: "col" }, t)))),
    h("tbody", {}, m.by_repository.map((r) => h("tr", {},
      h("th", { scope: "row", class: "cost-key" }, r.repository === null ? "(pasted diffs)" : r.repository),
      h("td", {}, money(r.billed_usd)),
      h("td", {}, money(r.chat_usd)),
      h("td", {}, money(r.decision_usd)),
      h("td", {}, String(r.reviews)),
      h("td", {}, String(r.unknown)),
      h("td", {}, String(r.login)),
      h("td", {}, r.reported ? money(r.reported_usd) : "—"))))));
}

function topList(m) {
  if (!m.top.length) return h("p", { class: "muted" }, "No review was billed in this month.");
  return h("ol", { class: "cost-top" }, m.top.map((r) => {
    const what = r.repository ? r.repository + (r.pull_number ? ` #${r.pull_number}` : "") : "a pasted diff";
    const when = r.finished_at ? new Date(r.finished_at).toLocaleString() : "";
    return h("li", {},
      h("a", { href: "/reviews/" + r.id, class: "cost-top-what" }, what),
      h("span", { class: "cost-top-money" }, money(r.billed_usd)),
      h("span", { class: "muted small cost-top-sub" },
        `chat ${money(r.chat_usd)}${r.summary_usd ? ` (its summary ${money(r.summary_usd)})` : ""}, decision ${money(r.decision_usd)}`,
        r.given_up ? ` · at least that: ${plural(r.given_up, "call", "calls")} given up, the cost not known` : r.summary_usd === null ? " · the cost of its summary is not known" : "",
        r.billing === "login" ? " · on a login" : "",
        r.reported_usd !== null ? ` · ${money(r.reported_usd)} ${REPORTED}` : "",
        ` · ${r.trigger}${r.status === "failed" ? " · failed" : ""} · ${when}`));
  }));
}

function monthDetail(m) {
  const box = h("section", { class: "cost-month" });
  box.append(h("h2", {}, monthName(m.month)));
  if (m.truncated) box.append(h("p", { class: "notice" }, "This month has more reviews than are read at once: the sums below are a lower bound."));
  box.append(totals(m));
  const notes = apart(m.totals);
  if (notes.length) box.append(h("ul", { class: "small cost-apart" }, notes.map((t) => h("li", {}, t))));
  box.append(h("h3", {}, "Per repository"), repoTable(m), h("h3", {}, "The most expensive reviews"), topList(m));
  return box;
}

export function drawCosts(main) {
  const asked = new URLSearchParams(location.search).get("month");
  let chosen = asked && validMonth(asked) ? asked : null;
  // A month in the address the page cannot show: this month instead, said once.
  let fellBack = asked !== null && !chosen ? asked : null;
  if (fellBack) history.replaceState(null, "", "/costs");
  let stopped = false;
  let formShown = null;
  const top = h("div", {});
  const form = h("div", {});
  const body = h("div", { "aria-live": "polite" });
  main.append(h("h1", {}, "Costs"),
    h("p", { class: "muted" }, "What the reviews cost: billed per review, repository and month, split into the chat model and the decision model, and a monthly budget that warns. Reviews on a Claude Code or OpenCode login are counted apart: their chat calls are not charged."),
    top, form, body);

  function choose(month) {
    chosen = month;
    history.replaceState(null, "", `/costs?month=${month}`);
    load();
  }

  function drawForm(b, message) {
    formShown = JSON.stringify([b.budget_usd, b.warn_at_percent, b.on_exceed]);
    clear(form).append(budgetForm(b, (saved) => {
      drawForm(saved, "Saved.");
      const button = form.querySelector("button[type=submit]");
      if (button) button.focus();
      load();
    }, message));
  }

  let seq = 0;
  async function load() {
    const mine = ++seq;
    try {
      const b = await get("/costs/budget");
      const list = await get("/costs/months");
      let month = chosen || b.month;
      let m;
      try {
        m = await get(`/costs?month=${month}`);
      } catch {
        // The month asked could not be shown: this month instead, with a notice.
        fellBack = month;
        chosen = null;
        month = b.month;
        history.replaceState(null, "", "/costs");
        m = await get(`/costs?month=${month}`);
      }
      if (stopped || mine !== seq) return;
      clear(top).append(thisMonth(b));
      // The form is drawn again only when what it shows changed, so typing is never lost to an event.
      const key = JSON.stringify([b.budget_usd, b.warn_at_percent, b.on_exceed]);
      if (formShown !== key && !form.contains(document.activeElement)) drawForm(b);
      clear(body);
      if (fellBack) {
        body.append(h("p", { class: "notice" }, `The month "${fellBack.slice(0, 20)}" in the address could not be shown (a month is written YYYY-MM): this month is shown instead.`));
        fellBack = null;
      }
      if (!list.reviews_available) {
        body.append(h("p", { class: "notice" }, "The code reviewer is switched off on this server, so there are no reviews to add up. The budget can still be set."));
        return;
      }
      const any = list.months.some((r) => r.reviews > 0);
      if (!any) {
        body.append(h("section", { class: "card cost-empty" },
          h("p", { class: "headline" }, "No review finished in the last 12 months."),
          h("p", { class: "muted" }, "Costs show here as reviews finish. Set a budget above to be warned before spending more than you mean to."),
          h("p", {}, h("a", { href: "/reviews" }, "Go to Reviews"))));
        return;
      }
      const cut = list.months.filter((r) => r.truncated).map((r) => monthName(r.month));
      if (cut.length) body.append(h("p", { class: "notice" }, `Not read whole (more reviews than are read at once), so their sums are a lower bound: ${cut.join(", ")}.`));
      body.append(monthsSection(list, b.budget_usd, month, choose), monthDetail(m));
    } catch (e) {
      if (!stopped && mine === seq) clear(body).append(h("p", { class: "error" }, e.message));
    }
  }

  let t = null;
  const soon = () => {
    clearTimeout(t);
    t = setTimeout(load, 400);
  };
  const state = ({ connected: up }) => up && soon();
  const kinds = ["review.finished", "review.failed", "costs.budget", "costs.changed", "live.resync"];
  kinds.forEach((k) => on(k, soon));
  on("live.state", state);
  const poll = setInterval(() => {
    if (!connected()) load();
  }, 30000);
  load();
  return () => {
    stopped = true;
    clearTimeout(t);
    clearInterval(poll);
    kinds.forEach((k) => off(k, soon));
    off("live.state", state);
  };
}
