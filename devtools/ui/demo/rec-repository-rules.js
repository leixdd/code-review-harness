// Records a repository's review rules on a real server: the open pull
// requests automatic review skips and why, the rules typed and saved, a
// pattern refused with the server's sentence, then a review's page (the
// rules in force, the findings held back) and its post preview with a
// held-back finding ticked and the preview cancelled. Same style as
// rec-guidelines.js (visible cursor, paced clicks).
//
//   node rec-repository-rules.js <base> <outdir> [repository id] [review id]
//
// No model is called by the recording and nothing is posted. The rules
// saved are the repository's own again at the end, also when it fails
// part-way; meanwhile automatic review follows them. The rules typed only
// skip more than the defaults, but a repository whose own rules are
// stricter would have its skipped pull requests reviewed: use one with the
// default rules, or stand-ins. The review is the repository's newest
// finished one not posted that holds something back (none: that part is
// left out).
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-repository-rules", givenRepo, givenReview] = process.argv.slice(2);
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
  const type = async (id, text) => {
    await click(p.locator(id));
    await p.keyboard.press("Control+a");
    await p.keyboard.type(text, { delay: 45 });
    await pause(600);
  };

  let repo, review;
  try {
    const first = givenRepo ? { id: givenRepo } : (await api("GET", "/repositories")).repositories[0];
    if (!first) throw new Error("No repository is connected.");
    // Read by its id just before anything changes: these are put back.
    repo = await api("GET", `/repositories/${first.id}`);
    if (!repo.rules) throw new Error("The server gives no review rules: nothing could be put back.");
    if (givenReview) review = await api("GET", `/reviews/${givenReview}`);
    else {
      for (const r of (await api("GET", "/reviews")).reviews.filter((r) => r.repository_id === repo.id && r.status === "done" && !r.posted_url)) {
        const whole = await api("GET", `/reviews/${r.id}`);
        if (whole.held_back.length) {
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
    mark("the open pull requests");
    await p.goto(`${base}/repositories/${repo.id}`);
    await p.waitForSelector("table.pulls, .rules-card");
    await pause(1500);
    await p.locator("text=Open pull requests").scrollIntoViewIfNeeded();
    await pause(2000);

    mark("the rules typed and saved");
    await type("#rules-branches", "main\nrelease/*");
    if (!(await p.isChecked("#rules-bots"))) await click(p.locator("#rules-bots"));
    await type("#rules-paths", "generated/\n*.gen.ts");
    await p.locator("#rules-severity").scrollIntoViewIfNeeded();
    await p.selectOption("#rules-severity", "major");
    await pause(900);
    await click(p.locator("button", { hasText: "Save rules" }));
    await p.waitForSelector(".rules-card .error:not(:empty)");
    mark("a pattern refused, then corrected");
    await pause(2800);
    await type("#rules-paths", "generated/**\n*.gen.ts");
    await click(p.locator("button", { hasText: "Save rules" }));
    await p.waitForFunction(() => ["Saved.", "Nothing to save."].includes(document.querySelector(".rules-status").textContent));
    await pause(1800);

    mark("the list says why");
    const why = p.locator(".auto-skipped").first();
    if (await why.waitFor({ timeout: 5000 }).then(() => true, () => false)) await why.scrollIntoViewIfNeeded();
    await pause(3000);

    if (review) {
      mark("a review's held-back findings");
      await p.goto(`${base}/reviews/${review.id}`);
      await p.waitForSelector(".label-held");
      await pause(2200);
      await p.locator(".label-held").first().scrollIntoViewIfNeeded();
      await pause(2500);
      mark("the preview: one ticked, then cancelled");
      await click(p.locator("button", { hasText: "Post to pull request" }).first());
      await p.waitForSelector(".post-held");
      await pause(1500);
      await click(p.locator(".post-held input[type=checkbox]").first());
      await pause(2500);
      await click(p.locator(".post-panel button", { hasText: "Cancel" }));
      await pause(1000);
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
