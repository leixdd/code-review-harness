// Records the Costs page on a real server: this month against the budget,
// the last 12 months (bars hovered, the table view, a month chosen and its
// repositories and most expensive reviews), then a budget set below this
// month's spend with "Pause automatic review": the header's notice on every
// page and the repository page saying why automatic review is paused; last,
// the budget's settings put back as they were and GET /api/costs/budget.
// Same style as rec-insights.js (visible cursor, paced clicks).
//
//   node rec-costs.js <base> <outdir> [repository id]
//
// No model is called. The server needs some finished reviews with a billed
// cost this month (the budget is set to half of it); the repository shown is
// the one given, else the first connected one with automatic review on. The
// budget's settings are put back at the end, also when the recording fails
// part-way; while the recording runs, automatic review on that server is
// paused (that is what it shows).
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8095", out = "rec-costs", given] = process.argv.slice(2);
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
  const typeSlowly = async (loc, text) => {
    await click(loc);
    await loc.fill("");
    await loc.pressSequentially(text, { delay: 120 });
  };

  const before = await (await p.request.get(base + "/api/costs/budget")).json();
  if (!(before.spent_usd > 0)) throw new Error("nothing was billed this month on this server: run some reviews on the API first");
  const repos = (await (await p.request.get(base + "/api/repositories")).json()).repositories;
  const repo = given ? repos.find((r) => String(r.id) === given) : repos.find((r) => r.auto_review);
  if (!repo) throw new Error(given ? `no repository ${given}` : "no connected repository with automatic review on");
  // Put back as it was; a refused restore is an error, never passed over
  // (it would leave automatic review paused on that server).
  const putBack = async () => {
    const r = await p.request.put(base + "/api/costs/budget", { data: { budget_usd: before.budget_usd, warn_at_percent: before.warn_at_percent, on_exceed: before.on_exceed } });
    if (!r.ok()) throw new Error(`could not put the budget back (${r.status()} ${await r.text()}): set it by hand to ${JSON.stringify({ budget_usd: before.budget_usd, warn_at_percent: before.warn_at_percent, on_exceed: before.on_exceed })}`);
  };
  try {
    // Start from no budget, so the warning appears during the recording.
    await p.request.put(base + "/api/costs/budget", { data: { budget_usd: null, on_exceed: "warn", warn_at_percent: 80 } });
    await p.goto(base + "/costs");
    await p.locator("#live.on").waitFor();
    await p.waitForSelector(".cost-now");
    mark("this month, no budget");
    await pause(1500);

    await scrollTo(p.locator(".cost-months"));
    mark("the last 12 months");
    const cols = p.locator(".cost-col");
    const n = await cols.count();
    for (const i of [n - 4, n - 3, n - 2, n - 1].filter((i) => i >= 0)) await hover(cols.nth(i));
    await click(p.locator(".cost-months summary"));
    mark("the table view");
    await pause(1500);
    await click(p.locator(".cost-months summary"));
    if (n >= 2) {
      await click(cols.nth(n - 2));
      await p.waitForFunction(() => /month=/.test(location.search));
      mark("last month chosen");
      await scrollTo(p.locator(".cost-month"), 1500);
      await scrollTo(p.locator(".cost-top"), 1500);
      await scrollTo(p.locator(".cost-months"), 800);
      await click(cols.nth(n - 1));
      await pause(800);
    }
    await scrollTo(p.locator(".cost-month"), 1500);
    await scrollTo(p.locator(".cost-top"), 2000);
    mark("this month's repositories and most expensive reviews");

    // A budget at half this month's spend, pausing automatic review.
    await scrollTo(p.locator(".cost-form"), 1000);
    const half = Math.max(0.01, Math.floor(before.spent_usd * 50) / 100);
    await typeSlowly(p.locator("#cost-budget"), String(half));
    await click(p.locator("input[name=cost-exceed][value=pause_auto]"));
    await click(p.locator(".cost-form button[type=submit]"));
    await p.locator(".cost-notice-over").waitFor();
    mark(`budget $${half}, pause automatic review: over, the header says so`);
    await scrollTo(p.locator(".cost-now"), 2500);

    await click(p.locator("nav a", { hasText: "Repositories" }));
    await pause(1500);
    await p.goto(base + "/repositories/" + repo.id);
    await p.locator("p.notice", { hasText: "Automatic review is paused" }).waitFor();
    // The page draws its line again when the pull requests arrive.
    await p.waitForSelector("table.pulls, .pulls-empty, p.error", { timeout: 15000 }).catch(() => {});
    await pause(1200);
    await hover(p.locator("p.notice", { hasText: "Automatic review is paused" }));
    mark("the repository page says why automatic review is paused");
    await pause(2500);
    await click(p.locator(".cost-notice"));
    await p.waitForSelector(".cost-now");
    mark("back to Costs from the header's notice");
    await pause(1500);
  } finally {
    await putBack();
  }
  await p.reload();
  await p.waitForSelector(".cost-now");
  mark("the settings put back");
  await pause(1200);
  await p.goto(base + "/api/costs/budget");
  mark("GET /api/costs/budget");
  await pause(2000);
  await ctx.close();
  await browser.close();
  if (errors.length) {
    console.error("console errors:", errors);
    process.exit(1);
  }
  console.log("video in", out);
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
