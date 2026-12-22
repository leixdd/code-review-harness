// Records the Insights page on a real server: the totals for 30 days (the
// acted-on rate, cost per addressed finding and +1 on GitHub among them),
// what happened to the findings afterwards in total and per second-look
// verdict, the period switched to 90 and 7 days, a bar of each per-day chart
// hovered, the breakdown by repository, stack, severity and provider and
// model scrolled to its outcome columns; then a review's page, where each
// finding's outcome badge is hovered (its tooltip says how it is known)
// beside the reactions read from GitHub, one finding is marked useful,
// changed to wrong and the mark taken back, and the dashboard again; last,
// GET /api/metrics. Same style as rec-calibration.js (visible cursor, paced
// clicks).
//
//   node rec-insights.js <base> <outdir> [review id]
//
// No model is called. The server needs some finished reviews (the newest
// done review of a pull request with outcomes and a finding nobody has
// marked is used when no id is given, else the newest with an unmarked
// finding). Only a finding with no mark is marked, and its mark is taken back
// at the end, also when the recording fails part-way, so the server's data
// is as it was.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-insights", given] = process.argv.slice(2);
const CURSOR = () => {
  addEventListener("DOMContentLoaded", () => {
    const d = document.createElement("div");
    d.style.cssText = "position:fixed;z-index:2147483647;left:-40px;top:-40px;width:18px;height:18px;margin:-9px 0 0 -9px;border-radius:50%;background:rgba(36,86,214,.35);border:2px solid rgba(36,86,214,.9);pointer-events:none;transition:left .05s linear,top .05s linear";
    document.body.appendChild(d);
    addEventListener("mousemove", (e) => { d.style.left = e.clientX + "px"; d.style.top = e.clientY + "px"; }, true);
  });
};
(async () => {
  const browser = await chromium.launch();
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light", recordVideo: { dir: out, size: { width: 1280, height: 800 } } });
  await signIn(ctx, base);
  await ctx.addInitScript(CURSOR);
  const p = await ctx.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  p.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  const t0 = Date.now();
  const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
  const pause = (ms) => p.waitForTimeout(ms);
  const hover = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
    await pause(350);
    return b;
  };
  const click = async (loc) => {
    await hover(loc);
    await loc.click();
  };
  const scrollTo = async (loc, ms = 1200) => {
    await loc.evaluate((el) => el.scrollIntoView({ behavior: "smooth", block: "start" }));
    await pause(ms);
  };

  // The finding to mark: one with no mark yet, of the review given or else
  // of the newest done review that has one.
  const unmarked = async (id) => {
    const one = await (await p.request.get(`${base}/api/reviews/${id}`)).json();
    if (one.status !== "done" || !one.review) return null;
    const fb = await (await p.request.get(`${base}/api/insights/reviews/${id}/feedback`)).json();
    const marked = new Set(fb.feedback.map((f) => f.finding_id));
    const f = one.review.findings.find((x) => !marked.has(x.id));
    return f ? f.id : null;
  };
  let review = null;
  let finding = null;
  const list = given ? [{ id: given }] : (await (await p.request.get(base + "/api/reviews")).json()).reviews.filter((x) => x.status === "done");
  // A review whose findings have outcomes first (a pull request's), then any.
  // A review that cannot answer (not finished, not there) is passed over.
  const outcomesOf = async (id) => {
    const r = await p.request.get(`${base}/api/insights/reviews/${id}/outcomes`);
    return r.ok() ? (await r.json()).outcomes || [] : [];
  };
  for (const wanted of [true, false]) {
    for (const r of list) {
      if (wanted && !(await outcomesOf(r.id)).some((o) => o.outcome !== "unknown")) continue;
      finding = await unmarked(r.id);
      if (finding) {
        review = r.id;
        break;
      }
    }
    if (review) break;
  }
  if (!review) throw new Error(given ? `review ${given} is not done or has no finding without a mark` : "no done review with a finding without a mark on this server: run a review first");
  const takeBack = () => p.request.delete(`${base}/api/insights/reviews/${review}/findings/${finding}/feedback`);
  try {

    await p.goto(base + "/insights?days=30");
    await p.locator("#live.on").waitFor();
    await p.waitForSelector(".ins-tiles, .ins-empty");
    if (await p.locator(".ins-empty").count()) throw new Error("the Insights page shows no review in the last 30 days: run some reviews first");
    mark("the totals for 30 days");
    await pause(3500);
    for (const tile of ["Incomplete", "Marked useful", "Cost per useful finding", "Acted on", "Cost per addressed finding", "+1 on GitHub", "Requests with no answer"]) {
      await hover(p.locator(".ins-tile", { hasText: tile }).first());
      await pause(900);
    }
    await scrollTo(p.locator("h2", { hasText: "What happened afterwards" }), 1500);
    await pause(2500);
    for (const row of ["All", "Second look: confirmed", "Second look: rejected"]) {
      await hover(p.locator(".oc-table th[scope=row]", { hasText: row }).first());
      await pause(1200);
    }
    mark("what happened afterwards, per verdict");

    await click(p.getByRole("button", { name: "90 days" }));
    await pause(2500);
    mark("90 days");
    await scrollTo(p.locator("h2", { hasText: "Per day" }), 1500);
    // Hover a few bars: each says its day and value.
    const bars = p.locator(".ins-chart").first().locator(".ins-bar-hit");
    const n = await bars.count();
    for (const i of n ? [Math.floor(n * 0.3), Math.floor(n * 0.6), n - 1] : []) {
      await hover(bars.nth(i));
      await pause(900);
    }
    await click(p.locator("summary", { hasText: "As a table" }));
    await pause(2000);
    await click(p.locator("summary", { hasText: "As a table" }));
    mark("the per-day charts");

    await scrollTo(p.locator("h2", { hasText: "Broken down" }), 1500);
    await pause(2500);
    for (const dim of ["Stack", "Severity", "Provider and model", "Repository"]) {
      await click(p.getByRole("button", { name: dim, exact: true }));
      await pause(2500);
    }
    // The outcome and reaction columns, at the right of the table.
    await p.locator(".ins-breakdown").evaluate((el) => el.scrollTo({ left: el.scrollWidth, behavior: "smooth" }));
    await pause(3000);
    await p.locator(".ins-breakdown").evaluate((el) => el.scrollTo({ left: 0, behavior: "smooth" }));
    mark("broken down");
    await p.evaluate(() => window.scrollTo({ top: 0, behavior: "smooth" }));
    await click(p.getByRole("button", { name: "7 days" }));
    await pause(2500);

    // A finding with no mark, marked on its review's page.
    await p.goto(`${base}/reviews/${review}`);
    await p.waitForSelector(".feedback");
    // Each finding's outcome: the badge's tooltip says how it is known.
    await p.waitForTimeout(800);
    const badges = p.locator(".oc-badge");
    for (let i = 0; i < Math.min(3, await badges.count()); i++) {
      await scrollTo(badges.nth(i).locator("xpath=ancestor::*[contains(@class,'finding')][1]"), 900);
      await hover(badges.nth(i));
      await pause(2800);
    }
    if (await badges.count()) mark("the outcome badges and the reactions on GitHub");
    await p.mouse.move(10, 10, { steps: 8 });
    const card = p.locator(".finding", { has: p.locator(`[aria-label="Your mark on finding ${finding}"]`) });
    await scrollTo(card, 1500);
    await click(card.getByRole("button", { name: "Useful" }));
    await card.locator(".fb-useful[aria-pressed=true]").waitFor();
    await pause(2500);
    await click(card.getByRole("button", { name: "Wrong" }));
    await card.locator(".fb-wrong[aria-pressed=true]").waitFor();
    await pause(2500);
    mark("marked a finding useful, then wrong");
    await click(p.locator("nav a", { hasText: "Insights" }));
    await p.waitForSelector(".ins-tiles");
    await hover(p.locator(".ins-tile", { hasText: "Marked wrong" }).first());
    await pause(3500);
    mark("the dashboard counts it");

    // Back to the review: the mark taken back (and the earlier one restored).
    await p.goBack();
    await p.waitForSelector(".feedback");
    const again = p.locator(".finding", { has: p.locator(`[aria-label="Your mark on finding ${finding}"]`) });
    await scrollTo(again, 1000);
    await click(again.getByRole("button", { name: "Wrong" }));
    await again.locator(".fb-wrong[aria-pressed=false]").waitFor();
    await pause(2000);
    mark("the mark taken back");

    await p.goto(base + "/api/metrics");
    await pause(4000);
    mark("GET /api/metrics");
  } finally {
    // Whatever happened, the finding is left with no mark, as it was.
    await takeBack().catch(() => {});
  }
  console.log("page errors:", errors);
  await ctx.close();
  await browser.close();
})().catch((e) => { console.error(e); process.exit(1); });
