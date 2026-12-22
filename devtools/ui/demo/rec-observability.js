// Records a dismissed finding as an outcome of its own on a real server: a
// finding of a pull request's review turned down with "Don't flag this
// here", its badge changing to Dismissed without a reload, the Insights page
// counting it beside the other outcomes, the dismissal taken back and the
// earlier outcome there again; then the metrics as Prometheus reads them.
// Same style as rec-insights.js (visible cursor, paced clicks).
//
//   node rec-observability.js <base> <outdir> [review id]
//
// No model is called. The server needs a finished review of a pull request
// (the last 7 days) with a finding nobody has dismissed. The learning made
// here is removed at the end, also when the recording fails part-way.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-observability", given] = process.argv.slice(2);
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

  const json = async (path) => {
    const r = await p.request.get(base + "/api" + path);
    // A review that is not there is passed over; anything else ends the
    // recording with what was asked and what came back.
    if (r.status() === 404) return null;
    if (!r.ok()) throw new Error(`GET /api${path} answered ${r.status()}: is this account allowed to, and are the insights and learnings modules on?`);
    return r.json();
  };
  const need = async (path) => {
    const v = await json(path);
    if (!v) throw new Error(`GET /api${path} is not there: is its module on?`);
    return v;
  };
  const learnings = async (id) => (await need(`/learnings?review_id=${id}`)).learnings;
  // A finding of a review of a pull request that can be dismissed and is not.
  let review = null;
  let finding = null;
  const list = given ? [{ id: given }] : (await need("/insights/reviews?days=7")).reviews.filter((r) => r.status === "done" && r.source === "pull");
  for (const { id } of list) {
    const [r, o] = [await json(`/reviews/${id}`), await json(`/insights/reviews/${id}/outcomes`)];
    if (!r || !r.review || !o) continue;
    const open = new Set(o.outcomes.filter((x) => x.outcome !== "dismissed").map((x) => x.finding_id));
    const taken = new Set((await learnings(id)).map((l) => l.finding_id));
    const f = r.review.findings.find((x) => x.source === "review-changes" && x.severity !== "critical" && !x.held_back && open.has(x.id) && !taken.has(x.id));
    if (f) {
      [review, finding] = [id, f.id];
      break;
    }
  }
  if (!review) throw new Error("no review of a pull request with a finding to dismiss: run one first");
  const takeBack = async () => {
    for (const l of await learnings(review)) {
      if (l.finding_id !== finding) continue;
      const r = await p.request.delete(`${base}/api/learnings/${l.id}`, { headers: { origin: new URL(base).origin } });
      if (!r.ok()) throw new Error(`taking the learning ${l.id} back answered ${r.status()}`);
    }
  };
  try {
    const card = p.locator(".finding", { has: p.locator(`[aria-label="Your mark on finding ${finding}"]`) });
    const badge = card.locator(".oc-badge");
    await p.goto(`${base}/reviews/${review}`);
    await p.locator("#live.on").waitFor();
    await badge.waitFor();
    const before = await badge.innerText();
    await scrollTo(card);
    await hover(badge);
    await pause(1800);
    mark(`the outcome before: ${before}`);
    await click(card.getByRole("button", { name: "Don't flag this here" }));
    await pause(700);
    await click(card.getByRole("button", { name: "Don't flag this kind here" }));
    await card.locator(".oc-dismissed").waitFor();
    await hover(badge);
    await pause(2500);
    mark("dismissed: who and when, without a reload");

    await p.goto(base + "/insights?days=7");
    await p.waitForSelector(".oc-table");
    await scrollTo(p.locator("h2", { hasText: "What happened afterwards" }));
    await hover(p.locator('.oc-table td[data-label="Dismissed"]').first());
    await pause(3000);
    mark("counted beside the other outcomes");

    await takeBack();
    await p.goto(`${base}/reviews/${review}`);
    await badge.waitFor();
    await scrollTo(card);
    await hover(badge);
    if ((await badge.innerText()) !== before) throw new Error("taking the dismissal back did not restore the outcome");
    await pause(1800);
    mark("taken back: the outcome before is there again");

    await p.goto(base + "/api/metrics/prometheus");
    await pause(2500);
    await p.evaluate(() => scrollTo({ top: 900, behavior: "smooth" }));
    await pause(2500);
    mark("GET /api/metrics/prometheus");
  } finally {
    await takeBack().catch((e) => {
      console.error("NOT restored:", e.message);
      process.exitCode = 1;
    });
  }
  console.log("page errors:", errors);
  await ctx.close();
  await browser.close();
  if (errors.length) process.exit(1);
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
