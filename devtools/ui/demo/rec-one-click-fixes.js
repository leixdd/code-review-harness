// Records one-click fixes on a real server: the switch under Review rules, a
// review with an exact fix (before and after, and why another has none), and
// the preview before posting, where one is edited, put in words and left
// out. Same style as rec-change-summary.js (visible cursor, paced clicks).
//
//   node rec-one-click-fixes.js <base> <outdir> [repository id] [review id]
//
// No model is called and nothing is posted: the preview is cancelled. The
// switch is as it was again at the end, also when it fails part-way, and
// the other rules are not touched; a review that starts meanwhile takes the
// one shown. The review is the repository's newest with an exact fix, one not
// posted yet first (none: that part is left out; all posted: no preview).
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-one-click-fixes", givenRepo, givenReview] = process.argv.slice(2);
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
    // Read by its id just before anything changes: its `one_click_fixes` is put back.
    repo = await api("GET", `/repositories/${first.id}`);
    if (!repo.rules || typeof repo.rules.one_click_fixes !== "boolean") throw new Error("The server gives no rule for one-click fixes: nothing could be put back.");
    const has = (r) => (r.exact_fixes || []).some((x) => x.fix);
    if (givenReview) {
      review = await api("GET", `/reviews/${givenReview}`);
      if (review.repository_id !== repo.id) throw new Error("That review is not of this repository.");
      if (!has(review)) throw new Error("That review offers no exact fix.");
    } else {
      for (const r of (await api("GET", "/reviews")).reviews.filter((r) => r.repository_id === repo.id && r.status === "done")) {
        const whole = await api("GET", `/reviews/${r.id}`);
        if (!has(whole)) continue;
        review = review || whole;
        if (!whole.posted_url) {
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
    mark("the switch under Review rules");
    await p.goto(`${base}/repositories/${repo.id}`);
    const box = p.locator("#rules-fixes");
    await box.waitFor();
    await pause(1200);
    // Off and on again, so that it is seen; saved on.
    if (await box.isChecked()) {
      await click(box);
      await pause(1200);
    }
    await click(box);
    await pause(1800);
    await click(p.locator("button", { hasText: "Save rules" }));
    await p.waitForFunction(() => !["", "Saving…"].includes(document.querySelector(".rules-status").textContent));
    const saved = await p.locator(".rules-status").textContent();
    if (!["Saved.", "Nothing to save."].includes(saved)) throw new Error("The rules were not saved: " + saved);
    await pause(1800);

    if (review) {
      mark("a review with an exact fix");
      await p.goto(`${base}/reviews/${review.id}`);
      const fix = p.locator(".exact-fix").first();
      await fix.waitFor();
      await fix.scrollIntoViewIfNeeded();
      await pause(3500);
      const none = p.locator(".no-fix").first();
      if (await none.count()) {
        mark("why another has none");
        await none.scrollIntoViewIfNeeded();
        await pause(2500);
      }
      const post = p.locator("button", { hasText: "Post to pull request" });
      if (await post.count()) {
        mark("edited, in words, left out, in the preview");
        await click(post);
        const block = p.locator(".post-fix").first();
        await block.waitFor();
        await block.scrollIntoViewIfNeeded();
        await pause(2000);
        const text = block.locator("textarea");
        await click(text);
        await p.keyboard.press("Control+End");
        await p.keyboard.type(" // checked", { delay: 55 });
        await pause(2000);
        for (const how of ["prose", "leave_out"]) {
          await block.locator("select").selectOption(how);
          await pause(2000);
        }
        mark("cancelled");
        await click(p.locator(".post-panel button", { hasText: "Cancel" }));
        await pause(1500);
      }
    }
    mark(errors.length ? `console errors: ${errors.join(" | ")}` : "no console errors");
  } catch (e) {
    failed = e;
  }
  // Both are said when both go wrong.
  try {
    // Only the rule changed here: the others may be somebody's since.
    const now = await api("GET", `/repositories/${repo.id}`);
    if (now.rules.one_click_fixes !== repo.rules.one_click_fixes) await api("PUT", `/repositories/${repo.id}`, { rules: { one_click_fixes: repo.rules.one_click_fixes } });
  } catch (e) {
    console.error(`The switch was NOT put back (${e.message}). It was: ${repo.rules.one_click_fixes ? "on" : "off"}`);
    failed = failed || e;
  }
  await ctx.close();
  await browser.close();
  if (failed) throw failed;
  if (errors.length) process.exit(1);
})();
