// Records a large pull request's review on a real server: the ceiling in
// Settings, a repository's own under its Review rules, then a review its
// ceiling cut: what was reviewed, what was not and why, and the button that
// reviews the rest. Same style as rec-change-summary.js (visible cursor,
// paced clicks).
//
//   node rec-large-pull-request.js <base> <outdir> [repository id] [cut review id] [rest]
//
// Without "rest" no model is called and nothing is posted. With it "Review
// the rest" is pressed: one review on the server's provider, posted when the
// repository posts its reviews. The repository's ceiling is as it was again
// at the end, also when it fails part-way; no other rule is touched, and the
// server's ceiling is only shown. The review is the newest one with files a
// ceiling left out that can still be reviewed (none: that part is left out).
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-large-pull-request", givenRepo, givenReview, rest] = process.argv.slice(2);
const CURSOR = () => {
  addEventListener("DOMContentLoaded", () => {
    const d = document.createElement("div");
    d.style.cssText = "position:fixed;z-index:2147483647;left:-40px;top:-40px;width:18px;height:18px;margin:-9px 0 0 -9px;border-radius:50%;background:rgba(36,86,214,.35);border:2px solid rgba(36,86,214,.9);pointer-events:none;transition:left .05s linear,top .05s linear";
    document.body.appendChild(d);
    addEventListener("mousemove", (e) => { d.style.left = e.clientX + "px"; d.style.top = e.clientY + "px"; }, true);
  });
};
(async () => {
  const browser = await chromium.launch({ args: ["--no-proxy-server"] });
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
  const api = async (method, path, data) => {
    const r = await p.request.fetch(`${base}/api${path}`, { method, data });
    if (!r.ok()) throw new Error(`${method} ${path}: ${r.status()} ${await r.text()}`);
    return r.json();
  };
  const click = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
    await pause(350);
    await loc.click();
  };
  let repo, review, failed = null;
  try {
    const first = givenRepo ? { id: givenRepo } : (await api("GET", "/repositories")).repositories[0];
    if (!first) throw new Error("No repository is connected.");
    // Read just before anything changes: its ceiling is put back.
    repo = await api("GET", `/repositories/${first.id}`);
    if (!repo.rules || !("max_cost" in repo.rules)) throw new Error("The server gives no ceiling for a repository: nothing could be put back.");
    const cut = (r) => r.ceiling && r.ceiling.not_reviewed.length;
    if (givenReview) {
      review = await api("GET", `/reviews/${givenReview}`);
      if (review.repository_id !== repo.id) throw new Error(`That review is not of ${repo.full_name}.`);
      if (!cut(review)) throw new Error("That review left no file out.");
      if (rest === "rest" && !review.ceiling.can_review_rest) throw new Error(`Its rest cannot be reviewed: ${review.ceiling.why_not}`);
    } else {
      for (const r of (await api("GET", "/reviews")).reviews.filter((r) => r.repository_id === repo.id && r.status === "done")) {
        const whole = await api("GET", `/reviews/${r.id}`);
        if (cut(whole) && whole.ceiling.can_review_rest) {
          review = whole;
          break;
        }
      }
    }
  } catch (e) {
    await ctx.close();
    await browser.close();
    throw e;
  }

  try {
    mark("the server's ceiling");
    await p.goto(`${base}/settings`);
    await p.locator("#max-cost").waitFor();
    await p.locator(".ceiling-form").scrollIntoViewIfNeeded();
    await pause(3500);

    mark("a repository's own");
    await p.goto(`${base}/repositories/${repo.id}`);
    const own = p.locator("#rules-max-cost");
    await own.waitFor();
    await pause(800);
    await click(own);
    await p.keyboard.press("Control+A");
    await p.keyboard.type(repo.rules.max_cost === 0.25 ? "0.30" : "0.25", { delay: 120 });
    await pause(1200);
    await click(p.locator("button", { hasText: "Save rules" }));
    await p.waitForFunction(() => document.querySelector(".rules-status").textContent === "Saved.");
    await pause(1800);

    // Put back before anything is reviewed: the rest runs under the ceiling
    // the repository really has.
    await api("PUT", `/repositories/${repo.id}`, { rules: { max_cost: repo.rules.max_cost } });

    if (review) {
      mark("a review its ceiling cut");
      await p.goto(`${base}/reviews/${review.id}`);
      const card = p.locator(".ceiling-card");
      await card.waitFor();
      await pause(2500);
      await card.scrollIntoViewIfNeeded();
      await pause(2500);
      const more = card.locator("summary");
      if (await more.count()) {
        await click(more);
        await pause(2500);
      }
      if (rest === "rest") {
        mark("the rest");
        await click(card.locator("button", { hasText: "Review the rest" }));
        await p.waitForFunction((was) => location.pathname.split("/").pop() !== String(was), review.id);
        await p.waitForSelector("h1 .status-done, h1 .status-failed", { timeout: 600000 });
        if (await p.locator("h1 .status-failed").count()) throw new Error("The review of the rest failed: " + (await p.locator("main .error").first().textContent().catch(() => "no reason shown")));
        await pause(4500);
      }
    }
    mark(errors.length ? `console errors: ${errors.join(" | ")}` : "no console errors");
  } catch (e) {
    failed = e;
  }
  // Both are said when both go wrong.
  try {
    // Only this value was changed here: the others may be somebody's since.
    const now = await api("GET", `/repositories/${repo.id}`);
    if (now.rules.max_cost !== repo.rules.max_cost) await api("PUT", `/repositories/${repo.id}`, { rules: { max_cost: repo.rules.max_cost } });
  } catch (e) {
    console.error(`The repository's ceiling was NOT put back (${e.message}). It was: ${repo.rules.max_cost}`);
    failed = failed || e;
  }
  await ctx.close();
  await browser.close();
  if (failed) throw failed;
  if (errors.length) process.exit(1);
})();
