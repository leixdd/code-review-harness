// The Calibration page: the decision model's lines (where a finding's
// chance of being real makes it confirmed or rejected), tried on the last
// calibration run's points with two sliders, and saved as the decision
// model's profile (GET /api/calibration, PUT|DELETE /api/calibration/lines).
//
// Moving a slider asks the server nothing: the table, the sentence and the
// chart are read from the curve the server sent (for every whole percent,
// how many real, false and unlabelled points a confirm line there confirms
// and a reject line there rejects). A person can label a point
// (PUT /api/calibration/runs/{id}/points/{key}), start a run of the
// evaluation set (POST /api/calibration/runs; it uses model calls, said
// before it starts) or bring in a stored eval.json
// (POST /api/calibration/runs/import). It follows "calibration.changed" and
// "live.resync", asking on a timer only while the live connection is down.
// The sliders are never moved by the server once the person has moved them,
// until they save or go back to the default. Model and repository text is
// set as text only.

import { get, post, put, del } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { may, needs, why } from "../../shell/session.js";
import { debounced, fallback, listen } from "./live.js";
import { when } from "./parts.js";

const SVG = "http://www.w3.org/2000/svg";
const LABELS = { real: "Real", false: "False alarm", unlabelled: "Not labelled" };
const KINDS = ["real", "false", "unlabelled"];

function pct(fraction) {
  return Math.round(fraction * 1000) / 10 + "%";
}

function whole(fraction) {
  return Math.max(0, Math.min(100, Math.round(fraction * 100)));
}

function plural(n, one, many) {
  return `${n} ${n === 1 ? one : many}`;
}

// What lines at `confirm` and `reject` (whole percents) do, read from the curve.
export function outcomeAt(curve, counts, confirm, reject) {
  const out = {};
  for (const k of KINDS) {
    const confirmed = curve[confirm].confirmed[k];
    const rejected = Math.min(curve[reject].rejected[k], counts[k] - confirmed);
    out[k] = { confirmed, rejected, unsure: counts[k] - confirmed - rejected };
  }
  return out;
}

// The same plain sentence the command line prints (calibrate_checks::sentence).
export function sentence(o) {
  const r = o.real;
  const n = r.confirmed + r.unsure + r.rejected;
  let real;
  if (n === 0) real = "There is no real finding among the points";
  else if (n === 1 && r.confirmed === 1) real = "The 1 real finding stays confirmed";
  else if (r.confirmed === n) real = `All ${n} real findings stay confirmed`;
  else {
    const parts = [`${r.confirmed} of ${n} real findings stay confirmed`];
    if (r.unsure) parts.push(`${r.unsure} ${r.unsure === 1 ? "becomes" : "become"} unsure`);
    if (r.rejected) parts.push(`${r.rejected} ${r.rejected === 1 ? "is" : "are"} rejected`);
    real = parts.length === 1 ? parts[0] : parts.length === 2 ? parts.join(" and ") : parts.slice(0, -1).join(", ") + ", and " + parts[parts.length - 1];
  }
  const f = o.false;
  const m = f.confirmed + f.unsure + f.rejected;
  let fals;
  if (m === 0) fals = "there is no false alarm among the points";
  else if (m === 1) fals = "the 1 false alarm " + (f.confirmed ? "is confirmed" : f.unsure ? "becomes unsure" : "is rejected");
  else if (f.confirmed === m) fals = `all ${m} false alarms are confirmed`;
  else if (f.unsure === m) fals = `all ${m} false alarms become unsure`;
  else if (f.rejected === m) fals = `all ${m} false alarms are rejected`;
  else fals = `of the ${m} false alarms, ${f.confirmed} confirmed, ${f.unsure} unsure and ${f.rejected} rejected`;
  let out = `${real}; ${fals}.`;
  const u = o.unlabelled;
  const k = u.confirmed + u.unsure + u.rejected;
  if (k) out += ` Of the ${k} not labelled, ${u.confirmed} confirmed, ${u.unsure} unsure and ${u.rejected} rejected.`;
  return out;
}

function svg(tag, attrs, ...children) {
  const el = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs || {})) if (v !== null && v !== undefined) el.setAttribute(k, String(v));
  for (const c of children) if (c !== null && c !== undefined) el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return el;
}

// One dot: a circle for a real finding, a triangle for a false alarm, a
// square for one not labelled; the colour says the same.
function mark(kind, x, y, r) {
  const cls = "cal-mark cal-" + kind;
  if (kind === "real") return svg("circle", { class: cls, cx: x, cy: y, r });
  if (kind === "false") return svg("path", { class: cls, d: `M ${x} ${y - r * 1.2} L ${x + r * 1.15} ${y + r * 0.9} L ${x - r * 1.15} ${y + r * 0.9} Z` });
  return svg("rect", { class: cls, x: x - r * 0.9, y: y - r * 0.9, width: r * 1.8, height: r * 1.8 });
}

function legendMark(kind) {
  return svg("svg", { width: 14, height: 14, viewBox: "0 0 14 14", "aria-hidden": "true", class: "cal-legend-mark" }, mark(kind, 7, 7.5, 5));
}

// The strip chart: one lane per label, each point placed on a 0-100% axis
// (stacked where they would touch, at most a few rows), the reject and
// confirm lines as markers that move with the sliders.
function chart(points, width) {
  // Drawn at the box's own width (300 to 760), so its text stays readable on a phone.
  const W = Math.max(300, Math.min(760, Math.round(width) || 600)), left = 12, right = 12, R = 5.5, ROWS = 4, laneH = ROWS * R * 2 + 14, top = 22;
  const x = (p) => left + p * (W - left - right);
  const lanes = KINDS.filter((k) => points.some((p) => p.label === k));
  const H = top + Math.max(1, lanes.length) * laneH + 26;
  const root = svg("svg", { viewBox: `0 0 ${W} ${H}`, class: "cal-chart", role: "img", "aria-labelledby": "cal-chart-title cal-chart-desc", preserveAspectRatio: "xMidYMid meet" });
  const title = svg("title", { id: "cal-chart-title" }, "The decision model's chance for each finding of the last run");
  const desc = svg("desc", { id: "cal-chart-desc" }, "");
  root.append(title, desc);
  const unsureBand = svg("rect", { class: "cal-band-unsure", y: top - 6, height: H - top - 20 });
  const rejectBand = svg("rect", { class: "cal-band-reject", x: left, y: top - 6, height: H - top - 20 });
  root.append(rejectBand, unsureBand);
  // The axis.
  const axisY = H - 20;
  root.append(svg("line", { class: "cal-axis", x1: left, x2: W - right, y1: axisY, y2: axisY }));
  for (const t of [0, 25, 50, 75, 100]) {
    root.append(svg("line", { class: "cal-axis", x1: x(t / 100), x2: x(t / 100), y1: axisY, y2: axisY + 4 }));
    root.append(svg("text", { class: "cal-tick", x: x(t / 100), y: axisY + 16, "text-anchor": t === 0 ? "start" : t === 100 ? "end" : "middle" }, t + "%"));
  }
  lanes.forEach((kind, i) => {
    const base = top + i * laneH + laneH / 2;
    root.append(svg("text", { class: "cal-lane", x: left, y: top + i * laneH + 2 }, LABELS[kind]));
    const mine = points.filter((p) => p.label === kind).sort((a, b) => a.probability - b.probability);
    const placed = [];
    for (const p of mine) {
      const px = x(p.probability);
      let row = 0;
      while (row < ROWS && placed.some((q) => q.row === row && Math.abs(q.x - px) < R * 2.1)) row++;
      if (row === ROWS) row = placed.length % ROWS; // full: overlap, translucent
      placed.push({ x: px, row });
      const y = base + (row - (ROWS - 1) / 2) * R * 2;
      const m = mark(kind, px, y + 4, R);
      m.append(svg("title", {}, `${LABELS[kind]}: ${pct(p.probability)}, ${p.case}, ${p.title}`));
      root.append(m);
    }
  });
  const rejectLine = svg("line", { class: "cal-line cal-line-reject", y1: top - 8, y2: axisY });
  const confirmLine = svg("line", { class: "cal-line cal-line-confirm", y1: top - 8, y2: axisY });
  const rejectText = svg("text", { class: "cal-line-text cal-line-reject-text", y: 12 });
  const confirmText = svg("text", { class: "cal-line-text cal-line-confirm-text", y: 12 });
  root.append(rejectLine, confirmLine, rejectText, confirmText);
  function move(confirm, reject) {
    const cx = x(confirm / 100), rx = x(reject / 100);
    for (const [line, at] of [[confirmLine, cx], [rejectLine, rx]]) {
      line.setAttribute("x1", at);
      line.setAttribute("x2", at);
    }
    rejectBand.setAttribute("width", Math.max(0, rx - left));
    unsureBand.setAttribute("x", rx);
    unsureBand.setAttribute("width", Math.max(0, cx - rx));
    confirmText.setAttribute("x", Math.min(cx + 4, W - 4));
    confirmText.setAttribute("text-anchor", cx > W - 90 ? "end" : "start");
    confirmText.textContent = `confirm ${confirm}%`;
    rejectText.setAttribute("x", Math.max(rx - 4, 4));
    rejectText.setAttribute("text-anchor", rx < 90 ? "start" : "end");
    rejectText.textContent = `reject ${reject}%`;
    // Keep the two labels apart when the lines are close.
    rejectText.setAttribute("y", cx - rx < 110 ? 24 : 12);
  }
  return { node: root, move, desc };
}

// What the chart shows, in words, for a screen reader.
function chartWords(points, confirm, reject) {
  const parts = KINDS.map((k) => {
    const ps = points.filter((p) => p.label === k).map((p) => p.probability).sort((a, b) => a - b);
    if (!ps.length) return null;
    const name = { real: ["real finding", "real findings"], false: ["false alarm", "false alarms"], unlabelled: ["finding not labelled", "findings not labelled"] }[k];
    return ps.length === 1 ? `${plural(1, ...name)} at ${pct(ps[0])}` : `${plural(ps.length, ...name)} from ${pct(ps[0])} to ${pct(ps[ps.length - 1])}`;
  }).filter(Boolean);
  return `${parts.join("; ")}. The reject line is at ${reject}% and the confirm line at ${confirm}%.`;
}

export function drawCalibration(main) {
  let stopped = false;
  let data = null; // GET /api/calibration
  let edited = false; // the sliders hold the person's lines, not the saved ones
  let confirm = 70, reject = 30;
  let drawnRun = null; // the run whose points are drawn
  let drawnChart = null;
  let seq = 0; // the newest read or save of /calibration whose answer may be shown
  let starting = false; // a start request is out
  const rows = new Map(); // point key -> {label, select}

  const intro = h("p", {}, "Loading…");
  const inForce = h("p", { class: "muted", role: "status" });
  const unsaved = h("span", { class: "help", role: "status" });
  const saved = h("span", { class: "muted", role: "status" });
  const linesError = h("p", { class: "error", role: "alert" });

  // The two sliders, each with a number box beside it.
  function slider(id, label, help) {
    const range = h("input", { id, type: "range", min: "0", max: "100", step: "1", "aria-describedby": id + "-help" });
    const number = h("input", { id: id + "-number", type: "number", min: "0", max: "100", step: "1", inputmode: "numeric", "aria-label": label + ", in percent", class: "cal-number" });
    const field = h("div", { class: "field cal-slider" },
      h("label", { for: id }, label),
      h("div", { class: "cal-slider-row" }, range, number, h("span", { "aria-hidden": "true" }, "%")),
      h("p", { id: id + "-help", class: "help" }, help));
    return { range, number, field };
  }
  const c = slider("cal-confirm", "Confirm line", "A finding whose chance of being real is at or above this is confirmed.");
  const r = slider("cal-reject", "Reject line", "At or below this it is rejected (labelled likely false, never removed). Between the two lines it is unsure.");
  function setLines(nc, nr, fromPerson) {
    nc = Math.max(1, Math.min(100, Math.round(Number(nc))));
    nr = Math.max(0, Math.min(100, Math.round(Number(nr))));
    if (nr > nc - 1) nr = nc - 1; // the reject line stays below the confirm line
    confirm = nc;
    reject = nr;
    // The reject slider's end first, so its new value is not clamped to the old one.
    r.range.max = String(confirm - 1);
    r.number.max = String(confirm - 1);
    for (const [s, v] of [[c, confirm], [r, reject]]) {
      s.range.value = v;
      if (document.activeElement !== s.number || Number(s.number.value) !== v) s.number.value = v;
      s.range.setAttribute("aria-valuetext", v + "%");
    }
    if (fromPerson) {
      edited = true;
      clear(saved);
      const l = data && data.lines;
      const same = l && whole(l.confirm_at) === confirm && whole(l.reject_at) === reject;
      clear(unsaved).append(same ? "" : l ? `Not saved (in force: confirm at ${pct(l.confirm_at)}, reject at ${pct(l.reject_at)}).` : "Not saved.");
    }
    showOutcome();
  }
  for (const [s, which] of [[c, "confirm"], [r, "reject"]]) {
    s.range.addEventListener("input", () => (which === "confirm" ? setLines(s.range.value, reject, true) : setLines(confirm, s.range.value, true)));
    s.number.addEventListener("change", () => {
      if (s.number.value === "") return setLines(confirm, reject, false);
      return which === "confirm" ? setLines(s.number.value, reject, true) : setLines(confirm, s.number.value, true);
    });
  }

  const table = h("div", {});
  const said = h("p", { class: "cal-sentence", role: "status", "aria-live": "polite" });
  const chartBox = h("div", { class: "cal-chart-box" });
  const chartWordsP = h("p", { class: "sr-only" });
  const legend = h("p", { class: "cal-legend muted small" },
    legendMark("real"), " real finding ", legendMark("false"), " false alarm ", legendMark("unlabelled"), " not labelled · shaded: rejected (left), unsure (between)");
  const recommendation = h("div", { class: "cal-recommendation" });

  function showOutcome() {
    const cal = data && data.calibration;
    clear(table);
    clear(said);
    if (!cal || !cal.points.length) {
      table.append(h("p", { class: "muted" }, "With no run yet, there is nothing to try the lines on."));
      return;
    }
    const o = outcomeAt(cal.curve, cal.counts, confirm, reject);
    table.append(h("table", { class: "cal-table" },
      h("caption", {}, "With these lines, on the last run"),
      h("thead", {}, h("tr", {}, h("th", { scope: "col" }, ""), h("th", { scope: "col" }, "Confirmed"), h("th", { scope: "col" }, "Unsure"), h("th", { scope: "col" }, "Rejected"))),
      h("tbody", {}, KINDS.map((k) => h("tr", { class: "cal-row-" + k },
        h("th", { scope: "row" }, { real: "Real findings", false: "False alarms", unlabelled: "Not labelled" }[k] + ` (${cal.counts[k]})`),
        h("td", {}, o[k].confirmed), h("td", {}, o[k].unsure), h("td", {}, o[k].rejected))))));
    said.append(sentence(o));
    if (drawnChart) {
      drawnChart.move(confirm, reject);
      const words = chartWords(cal.points, confirm, reject);
      drawnChart.desc.textContent = words;
      chartWordsP.textContent = words;
    }
  }

  async function saveLines(event) {
    event.preventDefault();
    clear(linesError);
    clear(saved);
    try {
      const d = await put("/calibration/lines", { confirm_at: confirm / 100, reject_at: reject / 100 });
      if (stopped) return;
      seq += 1; // an answer to an older read must not undo this one
      data = d;
      edited = false;
      clear(unsaved);
      showServer();
      saved.append("Saved: reviews started from now on use these lines.");
    } catch (err) {
      if (!stopped) linesError.append(err.message);
    }
  }
  async function backToDefault() {
    clear(linesError);
    clear(saved);
    try {
      const d = await del("/calibration/lines");
      if (stopped) return;
      seq += 1;
      data = d;
      edited = false;
      clear(unsaved);
      showServer();
      saved.append("Back to the instruction file's lines.");
    } catch (err) {
      if (!stopped) linesError.append(err.message);
    }
  }
  const useRecommended = h("button", { type: "button", class: "secondary", disabled: true }, "Use the recommended lines");
  useRecommended.addEventListener("click", () => {
    const rec = data && data.calibration && data.calibration.recommendation;
    if (rec) setLines(whole(rec.confirm_at), whole(rec.reject_at), true);
  });

  // The points, highest chance first, each with a control to relabel it.
  const pointsBox = h("div", { class: "cal-points" });
  const pointsTitle = h("h2", {}, "Points");
  function drawPoints(cal) {
    if (!cal) {
      clear(pointsBox);
      rows.clear();
      return;
    }
    const sameRun = drawnRun === cal.run_id && rows.size === cal.points.length && cal.points.every((p) => rows.has(p.key));
    clear(pointsTitle).append(`Points (${cal.points.length})`);
    if (sameRun) {
      // Labels change in place: a control being used is never redrawn.
      for (const p of cal.points) {
        const row = rows.get(p.key);
        if (document.activeElement !== row.select) row.select.value = p.label;
        clear(row.label).append(LABELS[p.label] + (p.relabelled ? " (by a person)" : ""));
        row.item.className = "cal-point cal-point-" + p.label;
      }
      return;
    }
    clear(pointsBox);
    rows.clear();
    if (!cal.points.length) {
      pointsBox.append(h("p", { class: "muted" }, "This run has no points."));
      return;
    }
    const list = h("ol", { class: "cal-point-list" });
    for (const p of cal.points) {
      const id = "cal-label-" + rows.size;
      const select = h("select", { id, disabled: !may("admin"), title: may("admin") ? null : why("admin"), "aria-label": `Label for ${p.case}: ${p.title}` },
        h("option", { value: "real" }, "Real"), h("option", { value: "false" }, "False alarm"), h("option", { value: "unlabelled" }, "Not labelled"));
      select.value = p.label;
      const error = h("span", { class: "error small", role: "alert" });
      select.addEventListener("change", async () => {
        clear(error);
        const shown = data.calibration && data.calibration.points.find((q) => q.key === p.key);
        const was = shown ? shown.label : p.label;
        try {
          await put(`/calibration/runs/${encodeURIComponent(cal.run_id)}/points/${encodeURIComponent(p.key)}`, { label: select.value });
          // The page is redrawn from one fresh read (load drops answers
          // older than the newest), never from this answer: two relabels in
          // quick succession could answer out of order.
          if (!stopped) await load();
        } catch (err) {
          if (stopped) return;
          select.value = was;
          error.append(err.message);
        }
      });
      const label = h("span", { class: "cal-point-label" }, LABELS[p.label] + (p.relabelled ? " (by a person)" : ""));
      const item = h("li", { class: "cal-point cal-point-" + p.label },
        h("span", { class: "cal-point-p" }, pct(p.probability)),
        h("span", { class: "grow" }, h("span", { class: "cal-point-title" }, p.title), h("span", { class: "muted small block" }, `${p.case} · ${p.file}:${p.line} · ${p.severity} · `, label)),
        h("span", { class: "cal-point-control" }, select, error));
      rows.set(p.key, { select, label, item });
      list.append(item);
    }
    pointsBox.append(list);
    drawnRun = cal.run_id;
  }

  function drawRecommendation(cal) {
    clear(recommendation);
    const rec = cal && cal.recommendation;
    useRecommended.disabled = !rec;
    if (!rec) return;
    recommendation.append(
      h("h3", {}, `Recommended: confirm at ${pct(rec.confirm_at)}, reject at ${pct(rec.reject_at)}`),
      h("p", { class: rec.thin ? "notice" : "muted" }, rec.why));
  }

  function drawCalibrationParts() {
    const cal = data.calibration;
    if (cal && cal.points.length) {
      if (!drawnChart || drawnChart.run !== cal.run_id || drawnChart.labels !== cal.points.map((p) => p.label).join()) {
        drawnChart = chart(cal.points, chartBox.clientWidth);
        drawnChart.run = cal.run_id;
        drawnChart.labels = cal.points.map((p) => p.label).join();
        clear(chartBox).append(drawnChart.node);
      }
    } else {
      drawnChart = null;
      clear(chartBox);
    }
    drawRecommendation(cal);
    drawPoints(cal);
    clear(evidenceNote);
    if (cal) {
      evidenceNote.append(`The last run with points: ${cal.source === "import" ? "imported" : "run here"} ${when(cal.created_at)}` + (cal.review_model ? `, reviews by ${cal.review_model}` : "") + ".");
    }
    showOutcome();
  }

  // The evidence: runs and imports.
  const runStatus = h("p", { role: "status", tabindex: "-1" });
  const runError = h("p", { class: "error", role: "alert" });
  const evidenceNote = h("p", { class: "muted" });
  const costNotice = h("p", { class: "notice", hidden: true });
  const runButton = h("button", { type: "button", class: "secondary" }, "Run the evaluation set now");
  const startButton = h("button", { type: "button", class: "primary", hidden: true }, "Start the run (uses model calls)");
  const cancelButton = h("button", { type: "button", class: "secondary", hidden: true }, "Cancel");
  function asking(on) {
    costNotice.hidden = !on;
    startButton.hidden = !on;
    cancelButton.hidden = !on;
    runButton.hidden = on;
  }
  runButton.addEventListener("click", () => {
    clear(runError);
    asking(true);
    startButton.focus();
  });
  cancelButton.addEventListener("click", () => {
    asking(false);
    runButton.focus();
  });
  // While the start request is out, Start ignores presses (it is not
  // disabled, which would drop the keyboard focus) and Run stays disabled,
  // so a second paid run cannot be asked for.
  startButton.addEventListener("click", async () => {
    if (starting) return;
    starting = true;
    clear(runError);
    runButton.disabled = true;
    startButton.setAttribute("aria-disabled", "true");
    clear(startButton).append("Starting…");
    let run = null;
    try {
      run = await post("/calibration/runs", {});
    } catch (err) {
      if (!stopped) runError.append(err.message);
    }
    starting = false;
    if (stopped) return;
    startButton.removeAttribute("aria-disabled");
    clear(startButton).append("Start the run (uses model calls)");
    asking(false);
    if (run) {
      showRun(run);
      runStatus.focus();
    } else {
      runButton.disabled = false;
      runButton.focus();
    }
  });
  const file = h("input", { id: "cal-import", type: "file", accept: ".json,application/json", "aria-describedby": "cal-import-help" });
  const importStatus = h("p", { role: "status" });
  file.addEventListener("change", async () => {
    clear(importStatus);
    clear(runError);
    const f = file.files && file.files[0];
    if (!f) return;
    let body;
    try {
      body = JSON.parse(await f.text());
    } catch {
      if (stopped) return;
      runError.append(`${f.name} is not JSON: choose the eval.json an evaluation run wrote.`);
      file.value = "";
      return;
    }
    try {
      const run = await post("/calibration/runs/import", body);
      if (stopped) return;
      importStatus.append(`Imported ${f.name}: ${run.calibration ? run.calibration.points.length : 0} points.`);
      await load();
    } catch (err) {
      if (!stopped) runError.append(err.message);
    }
    file.value = "";
  });

  function showRun(run) {
    clear(runStatus);
    if (!run) return;
    const active = run.status === "queued" || run.status === "running";
    runButton.disabled = active || starting;
    if (active) runStatus.append(h("span", { class: "badge status-" + run.status }, run.status), ` A run of the evaluation set started ${when(run.created_at)} is ${run.status === "queued" ? "waiting to start" : "running"}; the page updates when it ends.`);
    else if (run.status === "failed") runStatus.append(h("span", { class: "badge status-failed" }, "failed"), ` The last run (${when(run.created_at)}) failed: `, h("span", { class: "error" }, run.error || ""));
    else runStatus.append(h("span", { class: "badge status-done" }, "done"), ` The last run: ${run.source === "import" ? "imported" : "run here"} ${when(run.created_at)}.`);
  }

  const linesForm = h("form", { class: "card", onsubmit: saveLines },
    h("h2", {}, "The lines"),
    h("div", { class: "cal-sliders" }, c.field, r.field),
    unsaved,
    table,
    said,
    chartBox,
    chartWordsP,
    legend,
    recommendation,
    linesError,
    needs("admin", h("div", { class: "actions" },
      useRecommended,
      h("button", { type: "submit", class: "primary" }, "Save"),
      h("button", { type: "button", class: "secondary", onclick: backToDefault }, "Back to the default"),
      saved)));
  const evidence = h("section", { class: "card" },
    h("h2", {}, "Evidence"),
    evidenceNote,
    runStatus,
    h("p", { class: "help" }, "A run reviews every case of the evaluation set and records the chance the decision model gave each finding and whether the case says it is real."),
    costNotice,
    needs("admin", h("div", { class: "actions" }, runButton, startButton, cancelButton),
    h("div", { class: "field cal-import" },
      h("label", { for: "cal-import" }, "Import a stored run"),
      file,
      h("p", { id: "cal-import-help", class: "help" }, "The eval.json an evaluation run wrote with the decision model (reviewer --eval). No model is called."))),
    importStatus,
    runError);
  const pointsCard = h("section", { class: "card" }, pointsTitle,
    h("p", { class: "help" }, "Every finding of the last run the decision model checked, highest chance first. A finding the case says nothing about is not labelled: label it real or a false alarm to make it evidence."),
    pointsBox);
  const notDecision = h("section", { class: "card warn", hidden: true });
  const body = h("div", {}, linesForm, pointsCard, evidence);

  function showServer() {
    const d = data;
    clear(intro).append(`The second look checks each finding a reviewer reports: the decision model ${d.decision_model} gives the chance that it is a real problem, and two lines turn that chance into a label (confirmed, unsure or rejected). A label never removes a finding. Reviews use ${d.review_model}.`);
    const source = { flag: "the server's flags (--confirm-at, --reject-at); saving here takes effect once they are removed", env: "set when the server started (REVIEWER_CONFIRM_AT, REVIEWER_REJECT_AT); saving here takes effect once they are unset", profile: `this decision model's profile, saved here`, file: "the instruction file's default" }[d.lines.source] || d.lines.source;
    clear(inForce).append(`In force: confirmed at ${pct(d.lines.confirm_at)}, rejected at ${pct(d.lines.reject_at)}, from ${source}. The default is ${pct(d.default_lines.confirm_at)} and ${pct(d.default_lines.reject_at)}.`);
    clear(costNotice).append(d.cost_notice);
    if (d.check_with !== "decision") {
      notDecision.hidden = false;
      body.hidden = true;
      clear(notDecision).append(h("h2", {}, "Nothing to calibrate here"),
        h("p", {}, `The second look on this server is taken by the chat model (${d.check_source}), which gives no chance to set lines on.`),
        h("p", { class: "help" }, "Give the server a key for the decision model (REVIEWER_CLASSIFIER_KEY, or NOVITA_API_KEY) and start it with REVIEWER_CHECK_WITH=auto or decision."));
      return;
    }
    notDecision.hidden = true;
    body.hidden = false;
    if (!edited) setLines(whole(d.lines.confirm_at), whole(d.lines.reject_at), false);
    showRun(d.run);
    if (!d.calibration) {
      clear(evidenceNote).append("No calibration run yet: run the evaluation set or import a stored run to see what the lines do.");
      drawnChart = null;
      clear(chartBox);
      drawRecommendation(null);
      drawPoints(null);
      showOutcome();
    } else {
      drawCalibrationParts();
    }
  }

  const poll = fallback(() => load(), 5000, () => true);
  // Each read is numbered; an answer older than one already shown (or
  // than a save) is dropped, so the page never steps back.
  async function load() {
    const mine = ++seq;
    try {
      const d = await get("/calibration");
      if (stopped || mine !== seq) return;
      data = d;
      showServer();
    } catch (err) {
      if (!stopped) clear(intro).append(h("span", { class: "error" }, err.message));
    }
    if (!stopped) poll.arm();
  }
  const refresh = debounced(() => load());
  const unlisten = listen([
    ["calibration.changed", refresh],
    ["live.resync", refresh],
    ["live.state", poll.state],
  ]);

  main.append(
    h("h1", {}, "Calibration"),
    h("section", { class: "card" }, h("h2", {}, "The second look"), intro, inForce),
    notDecision,
    body);
  setLines(confirm, reject, false);
  load();
  return () => {
    stopped = true;
    poll.stop();
    refresh.cancel();
    unlisten();
  };
}
