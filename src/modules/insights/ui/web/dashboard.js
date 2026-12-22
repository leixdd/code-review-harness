// The Insights page: how the reviewer is doing over a period (7, 30 or 90
// days), from GET /api/insights: the totals, reviews and cost per day as two
// small bar charts (inline SVG, each with a table view), and the same figures
// per repository, stack, severity, tool, model and instructions. Every rate
// is shown with its two counts ("50% (1 of 2)"), so a small sample is plain.
// What happened to findings afterwards (addressed: their lines changed;
// still there; left as is; unknown) is shown with its counts, in total, per
// second-look verdict and in every breakdown; reactions read from GitHub are
// shown apart from the page's marks.
// It refetches on "review.finished", "review.failed", "insights.feedback",
// "insights.reactions", "insights.outcomes", "learnings.changed" and "live.resync", and when the
// live connection comes back. Names from GitHub
// or a checkout are set as text only.

import { get } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { on, off } from "../../shell/registry.js";
import { connected } from "../../shell/live.js";

const SVG = "http://www.w3.org/2000/svg";
const PERIODS = [7, 30, 90];
const DIMENSIONS = [
  ["repository", "Repository", "(pasted diff)"],
  ["stack", "Stack", "(none detected)"],
  ["severity", "Severity", "(none)"],
  ["tool", "Tool", "(none)"],
  ["model", "Provider and model", "(nothing used)"],
  ["instructions", "Instructions", "(not recorded)"],
];

function money(usd) {
  if (usd === null || usd === undefined) return "—";
  return "$" + Number(usd).toFixed(usd < 0.1 ? 4 : 2);
}

// "50% (1 of 2)"; with nothing to divide by, "— (0 of 0)". Never a rate alone.
export function rate(n, of) {
  if (!of) return `— (${n} of ${of})`;
  return `${Math.round((100 * n) / of)}% (${n} of ${of})`;
}

// Rounded once, so a value just under a boundary never reads "60 s".
export function duration(secs) {
  if (secs === null || secs === undefined) return "—";
  if (secs < 1) return `${Math.round(secs * 1000)} ms`;
  if (secs < 10) return `${secs.toFixed(1)} s`;
  const r = Math.round(secs);
  if (r < 60) return `${r} s`;
  const m = Math.floor(r / 60);
  return `${m} min ${r - m * 60} s`;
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

// A rate as a tile's value: the percentage, then its two counts beside it.
function rateValue(n, of) {
  return [of ? `${Math.round((100 * n) / of)}%` : "—", " ", h("span", { class: "ins-of" }, `${n} of ${of}`)];
}

function tile(label, value, sub) {
  return h("div", { class: "ins-tile" }, h("p", { class: "ins-tile-label" }, label), h("p", { class: "ins-tile-value" }, value), sub ? h("p", { class: "ins-tile-sub" }, sub) : null);
}

// Findings held back for one reason, with their marks when there are any.
function heldFor(c, why) {
  return `${c.findings} ${why}` + (c.useful + c.wrong ? ` (${c.useful} marked useful, ${c.wrong} wrong)` : "");
}

function tiles(t) {
  const asked = t.requests + t.no_answer;
  const v = t.verdicts;
  return h("div", { class: "ins-tiles" },
    tile("Reviews", String(t.reviews), `${t.done} done, ${t.failed} failed`),
    tile("Incomplete", rateValue(t.incomplete, t.done), "of the done reviews"),
    tile("Findings", String(t.findings), `${plural(t.dropped, "proposal", "proposals")} pointing at no line dropped`),
    tile("Marked useful", rateValue(t.feedback.useful, t.feedback.marked), `of the findings marked; ${t.feedback.marked} of the ${t.findings - t.held_back.findings} findings not held back have a mark`),
    tile("Marked wrong", rateValue(t.feedback.wrong, t.feedback.marked), "of the findings marked"),
    tile("Held back", rateValue(t.held_back.findings, t.findings), `not posted: ${heldFor(t.held_back.dismissed, "dismissed before")}; ${heldFor(t.held_back.below_severity, "below the minimum severity")}. These marks are counted only here`),
    t.withdrawn ? tile("Withdrawn", rateValue(t.withdrawn, t.findings), `by the model, after a reply on GitHub${t.withdrawn_dismissed ? `; ${t.withdrawn_dismissed} of them also dismissed by a person` : ""}. Not a mark or an outcome: each keeps its own below`) : null,
    tile("Second look", `${v.confirmed} confirmed`, `${v.unsure} unsure, ${v.rejected} rejected, ${v.not_checked} not checked, ${v.unchecked} not sent, of ${t.findings}`),
    tile("Cost", money(t.cost_usd), `of ${t.cost_known} of ${t.reviews} reviews with a known cost`),
    tile("Cost per useful finding", money(t.cost_per_useful_usd), `over ${plural(t.feedback.useful, "finding", "findings")} marked useful`),
    tile("Acted on", rateValue(t.outcomes.addressed, t.outcomes.known), `lines changed afterwards, of the findings with a known outcome; ${t.outcomes.unknown} of ${t.outcomes.known + t.outcomes.unknown} unknown`),
    tile("Cost per addressed finding", money(t.cost_per_addressed_usd), `over ${plural(t.outcomes.addressed, "finding", "findings")} whose lines were changed afterwards`),
    tile("+1 on GitHub", rateValue(t.reactions.useful, t.reactions.useful + t.reactions.wrong + t.reactions.even),
      `of the posted comments with a +1 or −1 (more +1 than −1); ${t.reactions.up} +1 and ${t.reactions.down} −1 on ${plural(t.reactions.read, "comment", "comments")} read. Apart from the marks given here`),
    tile("Median time", duration(t.median_secs), `of ${t.timed} done reviews`),
    tile("Requests with no answer", rateValue(t.no_answer, asked), `${t.out_of_tokens} out of tokens, ${t.unusable} unusable, ${t.retries} asked again`));
}

// A bar per day, one series, one axis. `value(day)` the bar, `text(day)` its tooltip.
function barChart(id, title, days, value, text, label) {
  // Drawn about as wide as it is shown, so its text stays readable.
  const W = innerWidth < 600 ? 340 : 640, H = 150, left = 56, right = 8, top = 10, bottom = 24;
  const max = Math.max(0, ...days.map(value));
  const n = days.length;
  const step = (W - left - right) / n;
  const bw = Math.max(2, Math.min(16, step * 0.7));
  const y = (v) => (max > 0 ? top + (H - top - bottom) * (1 - v / max) : H - bottom);
  const root = svg("svg", { viewBox: `0 0 ${W} ${H}`, class: "ins-chart", role: "img", "aria-labelledby": id + "-t", preserveAspectRatio: "xMidYMid meet" });
  root.append(svg("title", { id: id + "-t" }, title));
  root.append(svg("line", { class: "ins-axis", x1: left, x2: W - right, y1: H - bottom, y2: H - bottom }));
  root.append(svg("text", { class: "ins-tick", x: left - 6, y: top + 4, "text-anchor": "end" }, label(max)));
  root.append(svg("text", { class: "ins-tick", x: left - 6, y: H - bottom, "text-anchor": "end" }, label(0)));
  days.forEach((d, i) => {
    const v = value(d);
    const x = left + step * i + (step - bw) / 2;
    const g = svg("g", { class: "ins-bar-hit" });
    // The hover target is the whole column, wider than the bar.
    g.append(svg("rect", { class: "ins-hit", x: left + step * i, y: top, width: step, height: H - top - bottom }));
    if (v > 0) {
      const yy = y(v);
      g.append(svg("rect", { class: "ins-bar", x, y: yy, width: bw, height: Math.max(1, H - bottom - yy), rx: Math.min(2, bw / 2) }));
    }
    g.append(svg("title", {}, `${d.day}: ${text(d)}`));
    root.append(g);
  });
  const first = days[0], last = days[n - 1];
  if (first) root.append(svg("text", { class: "ins-tick", x: left, y: H - 6, "text-anchor": "start" }, first.day));
  if (last && n > 1) root.append(svg("text", { class: "ins-tick", x: W - right, y: H - 6, "text-anchor": "end" }, last.day));
  return root;
}

function charts(d) {
  const costText = (day) => (day.cost_known ? `${money(day.cost_usd)} over ${plural(day.cost_known, "review", "reviews")} with a known cost` : "no known cost");
  const table = h("div", { class: "ins-table-box ins-days" }, h("table", { class: "ins-table" },
    h("thead", {}, h("tr", {}, h("th", { scope: "col" }, "Day"), h("th", { scope: "col" }, "Reviews"), h("th", { scope: "col" }, "Cost"))),
    h("tbody", {}, d.daily.slice().reverse().map((day) => h("tr", {},
      h("td", { "data-label": "Day" }, day.day),
      h("td", { "data-label": "Reviews" }, String(day.reviews)),
      h("td", { "data-label": "Cost" }, day.cost_known ? `${money(day.cost_usd)} (${day.cost_known} of ${day.reviews} known)` : "—"))))));
  return h("section", { class: "card ins-charts" },
    h("h2", {}, "Per day"),
    h("div", { class: "ins-chart-grid" },
      h("figure", { class: "ins-figure" }, h("figcaption", {}, "Reviews finished"),
        barChart("ins-reviews", "Reviews finished per day", d.daily, (x) => x.reviews, (x) => plural(x.reviews, "review", "reviews"), (v) => String(v))),
      h("figure", { class: "ins-figure" }, h("figcaption", {}, "Cost"),
        barChart("ins-cost", "Cost per day, of the reviews with a known cost", d.daily, (x) => x.cost_usd || 0, costText, (v) => (v ? money(v) : "$0")))),
    h("details", {}, h("summary", {}, "As a table"), table));
}

const OUTCOMES = [
  ["addressed", "Addressed", "a later follow-up found its lines changed and did not find it again (whether the problem is gone was not checked)"],
  ["still_there", "Still there", "later follow-ups found it again or its lines unchanged, and the pull request was open when last read"],
  ["left_as_is", "Left as is", "the pull request was merged or closed at a head the last review covered, with the finding still there"],
  ["dismissed", "Dismissed", "a person turned it down (\"Don't flag this here\"), whatever became of its lines; it is counted here and in no other column"],
  ["unknown", "Unknown", "no later review, its lines could not be followed, or the pull request's state was not read"],
];
const VERDICTS = [["confirmed", "Confirmed"], ["unsure", "Unsure"], ["rejected", "Rejected"]];

// Beside the outcomes, not one of them: the model's word about its own
// finding, which keeps the outcome it has.
function withdrawn(g) {
  return g.withdrawn_dismissed ? `${g.withdrawn} (${g.withdrawn_dismissed} also dismissed)` : String(g.withdrawn);
}

function shares(o) {
  return OUTCOMES.slice(0, 4).map(([k]) => rate(o[k], o.known));
}

function readsNote(r) {
  if (!r) return null;
  const states = r.pull_states_mins ? `pull request states every ${r.pull_states_mins} min` : "pull request states not read (switched off)";
  const reacts = r.reactions_mins ? `reactions every ${r.reactions_mins} min, for reviews posted in the last ${r.reactions_days} days` : "reactions not read (switched off)";
  return h("p", { class: "muted small" }, `Read from GitHub: ${states}; ${reacts}.`);
}

// What happened to the findings afterwards: in total and per second-look
// verdict, so the decision model's labels can be judged by what people did.
function afterwards(d) {
  const t = d.totals;
  const name = (k, n) => (k === "addressed" ? "Addressed (acted on)" : n);
  const head = ["", "Findings", ...OUTCOMES.map(([k, n]) => name(k, n))];
  const row = (label, o) => h("tr", {},
    h("th", { scope: "row" }, label),
    h("td", { "data-label": "Findings" }, String(o.known + o.unknown)),
    ...OUTCOMES.map(([k, n]) => h("td", { "data-label": name(k, n) }, k === "unknown" ? String(o[k]) : rate(o[k], o.known))));
  return h("section", {},
    h("h2", {}, "What happened afterwards"),
    h("p", { class: "muted small" }, "Findings of pull request reviews, each counted once as first reported. Shares are of the findings with a known outcome; acted on is addressed of those. Nothing here is a model's guess."),
    h("ul", { class: "muted small oc-legend" }, OUTCOMES.map(([, n, what]) => h("li", {}, h("strong", {}, n), `: ${what}.`))),
    t.withdrawn ? h("p", { class: "muted small" }, `Withdrawn by the model after a reply on GitHub: ${withdrawn(t)}. Each is counted below once, under the outcome it has.`) : null,
    readsNote(d.github_reads),
    h("div", { class: "ins-table-box", role: "region", tabindex: "0", "aria-label": "Outcomes by the second look's verdict, scrolls sideways on a narrow screen" }, h("table", { class: "ins-table oc-table" },
      h("caption", { class: "sr-only" }, "Outcomes in total and by the second look's verdict"),
      h("thead", {}, h("tr", {}, head.map((x) => h("th", { scope: "col" }, x)))),
      h("tbody", {}, row("All", t.outcomes), VERDICTS.map(([k, n]) => row(`Second look: ${n.toLowerCase()}`, t.outcomes_by_verdict[k]))))));
}

function breakdown(d, dim, choose) {
  const [key, name, none] = DIMENSIONS.find(([k]) => k === dim);
  const groups = d.by[key] || [];
  const findingLevel = key === "severity" || key === "tool";
  const tabs = h("div", { class: "tabs ins-dims", role: "group", "aria-label": "Break down by" },
    DIMENSIONS.map(([k, label]) => h("button", { type: "button", class: "tab" + (k === dim ? " current" : ""), "aria-pressed": String(k === dim), onclick: () => choose(k) }, label)));
  const note = findingLevel
    ? "Counted per finding: a review shows under each of its findings' kinds. Cost and time belong to a whole review, so they are not split here."
    : key === "stack" ? "A review of two stacks counts under each." : null;
  const head = ["Name", "Reviews", "Incomplete", "Findings", "Marked useful", "Marked wrong", "+1 / −1 on GitHub", "Second look: confirmed / unsure / rejected",
    "Acted on", "Still there / left as is / dismissed", "Withdrawn by the model", "Acted on: confirmed / unsure / rejected", "Cost", "Per useful finding", "Per addressed finding", "Median time"];
  const rows = groups.map((g) => {
    const v = g.verdicts;
    const cells = [
      h("td", { "data-label": "" }, h("span", { class: key === "instructions" ? "ins-key mono" : "ins-key" }, g.key === null ? none : g.key)),
      String(g.reviews),
      rate(g.incomplete, g.done),
      String(g.findings),
      rate(g.feedback.useful, g.feedback.marked),
      rate(g.feedback.wrong, g.feedback.marked),
      `${g.reactions.up} / ${g.reactions.down} (${g.reactions.read} read)`,
      `${v.confirmed} / ${v.unsure} / ${v.rejected}`,
      rate(g.outcomes.addressed, g.outcomes.known),
      shares(g.outcomes).slice(1).join(" / "),
      withdrawn(g),
      VERDICTS.map(([k]) => `${g.outcomes_by_verdict[k].addressed} of ${g.outcomes_by_verdict[k].known}`).join(" / "),
      findingLevel ? "—" : g.cost_known ? `${money(g.cost_usd)} (${g.cost_known} of ${g.reviews})` : "—",
      findingLevel ? "—" : money(g.cost_per_useful_usd),
      findingLevel ? "—" : money(g.cost_per_addressed_usd),
      findingLevel ? "—" : g.timed ? `${duration(g.median_secs)} (${g.timed})` : "—",
    ];
    return h("tr", {}, cells.map((c, i) => (i === 0 ? c : h("td", { "data-label": head[i] }, c))));
  });
  return h("section", {},
    h("h2", {}, "Broken down"),
    tabs,
    note ? h("p", { class: "muted small" }, note) : null,
    groups.length
      ? h("div", { class: "ins-table-box ins-breakdown", role: "region", tabindex: "0", "aria-label": `By ${name.toLowerCase()}, scrolls sideways on a narrow screen` }, h("table", { class: "ins-table" },
          h("caption", { class: "sr-only" }, `By ${name.toLowerCase()}`),
          h("thead", {}, h("tr", {}, head.map((t) => h("th", { scope: "col" }, t)))),
          h("tbody", {}, rows)))
      : h("p", { class: "muted" }, "Nothing to break down."));
}

export function drawDashboard(main) {
  const asked = Number(new URLSearchParams(location.search).get("days"));
  let days = PERIODS.includes(asked) ? asked : 30;
  let dim = "repository";
  let data = null;
  let stopped = false;
  const periods = h("div", { class: "tabs", role: "group", "aria-label": "Period" });
  const body = h("div", { class: "ins-body", "aria-live": "polite" });
  main.append(h("h1", {}, "Insights"),
    h("p", { class: "muted" }, "How the reviewer is doing on real reviews: what they cost, how long they took, what the second look said, what people marked useful or wrong, and what happened to the findings afterwards. Mark a finding on its review's page."),
    periods, body);

  function drawPeriods() {
    clear(periods).append(...PERIODS.map((p) => h("button", { type: "button", class: "tab" + (p === days ? " current" : ""), "aria-pressed": String(p === days), onclick: () => {
      if (p === days) return;
      days = p;
      history.replaceState(history.state, "", `/insights?days=${p}`);
      drawPeriods();
      load();
    } }, `${p} days`)));
  }

  function draw() {
    const d = data;
    clear(body);
    if (!d.reviews_available) {
      body.append(h("p", { class: "notice" }, "The code reviewer is switched off on this server, so there are no reviews to add up."));
      return;
    }
    const t = d.totals;
    if (t.reviews === 0) {
      body.append(h("section", { class: "card ins-empty" },
        h("p", { class: "headline" }, `No review finished in the last ${d.days} days.`),
        h("p", { class: "muted" }, "Reviews show here as they finish. On a review's page, mark its findings useful or wrong to measure how often the reviewer is right."),
        h("p", {}, h("a", { href: "/reviews" }, "Go to Reviews"))));
      return;
    }
    if (d.truncated) body.append(h("p", { class: "notice" }, "More reviews finished in this period than are read at once: only the newest are counted."));
    body.append(tiles(t), afterwards(d), charts(d), breakdown(d, dim, (k) => {
      dim = k;
      draw();
      const pressed = body.querySelector(".ins-dims .current");
      if (pressed) pressed.focus();
    }));
  }

  let seq = 0;
  async function load() {
    const mine = ++seq;
    try {
      const d = await get(`/insights?days=${days}`);
      if (stopped || mine !== seq) return;
      data = d;
      draw();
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
  const kinds = ["review.finished", "review.failed", "insights.feedback", "insights.reactions", "insights.outcomes", "learnings.changed", "live.resync"];
  kinds.forEach((k) => on(k, soon));
  on("live.state", state);
  // While the live connection is down, ask every 30 s.
  const poll = setInterval(() => {
    if (!connected()) load();
  }, 30000);
  drawPeriods();
  load();
  return () => {
    stopped = true;
    clearTimeout(t);
    clearInterval(poll);
    kinds.forEach((k) => off(k, soon));
    off("live.state", state);
  };
}
