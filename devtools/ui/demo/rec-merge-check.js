// Records the merge check on a real server: the severity it fails at chosen
// under Review rules (and the warning when it is stricter than what is
// posted), saved, then a review whose check fails and the reason typed to
// pass it. Same style as rec-repository-rules.js (visible cursor, paced
// clicks).
//
//   node rec-merge-check.js <base> <outdir> [repository id] [review id] [pass]
//
// No model is called and nothing is posted. The rules are the repository's
// own again at the end, also when it fails part-way; a review that starts
// meanwhile takes the ones shown. Passing a check sets a real status on
// GitHub and cannot be taken back, so it is only done with `pass` as the
// fifth argument; without it the form is cancelled. The review is the
// repository's newest whose check can be passed (none: that part is left
// out).
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-merge-check", givenRepo, givenReview, pass] = process.argv.slice(2);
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
  p.on("console", (m) => { if (m.type() === "error" && !m.text().includes("status of 400")) errors.push(m.text()); });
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
  let repo, review;
  try {
    const first = givenRepo ? { id: givenRepo } : (await api("GET", "/repositories")).repositories[0];
    if (!first) throw new Error("No repository is connected.");
    // Read by its id just before anything changes: these are put back.
    repo = await api("GET", `/repositories/${first.id}`);
    if (!repo.rules) throw new Error("The server gives no review rules: nothing could be put back.");
    if (givenReview) {
      review = await api("GET", `/reviews/${givenReview}`);
      if (review.repository_id !== repo.id) throw new Error("That review is not of this repository.");
      if (!review.check || !review.check.can_pass) throw new Error("That review has no failing check that can be passed.");
    }
    else {
      for (const r of (await api("GET", "/reviews")).reviews.filter((r) => r.repository_id === repo.id)) {
        const whole = await api("GET", `/reviews/${r.id}`);
        if (whole.check && whole.check.can_pass) {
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

  let failed = null;
  try {
    mark("the merge check under Review rules");
    await p.goto(`${base}/repositories/${repo.id}`);
    await p.waitForSelector("#rules-check");
    await pause(1200);
    await p.locator("#rules-check").scrollIntoViewIfNeeded();
    await p.selectOption("#rules-severity", "major");
    await pause(900);
    await p.selectOption("#rules-check", "minor");
    mark("stricter than what is posted: said");
    await pause(3000);
    await p.selectOption("#rules-check", "major");
    await pause(1200);
    await click(p.locator("button", { hasText: "Save rules" }));
    await p.waitForFunction(() => ["Saved.", "Nothing to save."].includes(document.querySelector(".rules-status").textContent));
    await pause(1500);
    mark("the pull requests, each with its check");
    const short = p.locator(".check-short").first();
    if (await short.waitFor({ timeout: 5000 }).then(() => true, () => false)) await short.scrollIntoViewIfNeeded();
    await pause(2500);

    if (review) {
      mark("a review whose check fails");
      await p.goto(`${base}/reviews/${review.id}`);
      await p.waitForSelector(".check-card");
      await p.locator(".check-card").scrollIntoViewIfNeeded();
      await pause(3000);
      await click(p.locator(".check-card button", { hasText: "Pass this check" }));
      await p.waitForSelector(".pass-panel");
      await p.keyboard.type("A false alarm: the value is a constant", { delay: 45 });
      await pause(1200);
      if (pass === "pass") {
        mark("passed by hand");
        await click(p.locator(".pass-panel button[type=submit]"));
        await p.waitForSelector(".check-card q");
      } else {
        mark("cancelled");
        await click(p.locator(".pass-panel button", { hasText: "Cancel" }));
      }
      await pause(2500);
    }
    mark(errors.length ? `console errors: ${errors.join(" | ")}` : "no console errors");
  } catch (e) {
    failed = e;
  }
  // Both are said when both go wrong.
  try {
    await api("PUT", `/repositories/${repo.id}`, { rules: repo.rules });
  } catch (e) {
    console.error(`The rules were NOT put back (${e.message}). They were: ${JSON.stringify(repo.rules)}`);
    failed = failed || e;
  }
  await ctx.close();
  await browser.close();
  if (failed) throw failed;
  if (errors.length) process.exit(1);
})();
