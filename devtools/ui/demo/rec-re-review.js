// Records follow-up reviews (B-03) on a REAL server: a pull request already
// reviewed gets a new commit; with "Review new commits" switched on, the
// server reviews only what changed since, labels each finding new or
// already reported and posts only the new ones; then, with the switch off,
// another commit is reviewed by hand with "Review again". In the style of
// rec-pull-requests.js (the visible cursor dot, paced clicks, smooth
// scrolling).
//
//   PUSH_CMD='<shell command that pushes a commit to the pull request>' \
//   PUSH2_CMD='<shell command that pushes another commit>' \
//   node rec-re-review.js <base> <outdir> <repository id> <pr number>
//
// The repository must be connected with automatic review on, and the pull
// request must have a finished review. The "Review new commits" switch is
// put back as it was at the start when the recording ends. It makes two reviews on the
// server's provider and, with automatic posting on, posts two reviews to
// the pull request: point it at a test repository, or at stand-ins.
// Writes <outdir>/*.webm; convert with
//   ffmpeg -i in.webm -c:v libx264 -pix_fmt yuv420p -movflags +faststart out.mp4
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const { exec } = require("child_process");
const run = (cmd) => new Promise((resolve, reject) => exec(cmd, { timeout: 60000 }, (err) => (err ? reject(err) : resolve())));
const [base = "http://127.0.0.1:8090", out = "rec-re-review", repoId, pr = "1"] = process.argv.slice(2);
if (!repoId || !process.env.PUSH_CMD || !process.env.PUSH2_CMD) {
  console.error("usage: PUSH_CMD=... PUSH2_CMD=... node rec-re-review.js <base> <outdir> <repository id> <pr number>");
  process.exit(2);
}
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
  p.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  const t0 = Date.now();
  const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
  const pause = (ms) => p.waitForTimeout(ms);
  const click = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    if (!b) throw new Error(`not visible, so it cannot be clicked: ${loc}`);
    await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
    await pause(350);
    await loc.click();
  };
  const scrollBy = async (dy, ms = 1800) => { await p.evaluate((d) => window.scrollBy({ top: d, behavior: "smooth" }), dy); await pause(ms); };
  const top = async () => { await p.evaluate(() => window.scrollTo({ top: 0, behavior: "smooth" })); await pause(900); };
  const row = () => p.locator("table.pulls tbody tr").filter({ has: p.locator(`a:text-is("#${pr}")`) });
  const history = () => row().locator(".review-history li");
  const finished = async (n) => {
    // This pull request's history shows n reviews and the newest has
    // finished (the page follows the server's events; no reload).
    for (let i = 0; i < 600; i++) {
      const items = history();
      const k = await items.count();
      if (k >= n && /\b(done|failed)\b/.test(await items.nth(k - 1).innerText())) return;
      await pause(500);
    }
    throw new Error(`no finished review number ${n}`);
  };
  const readReview = async () => {
    await p.waitForSelector(".finding");
    await pause(3000);
    const height = await p.evaluate(() => document.documentElement.scrollHeight);
    for (let y = 0; y < Math.min(height - 800, 2800); y += 400) await scrollBy(400, 1700);
    await top();
  };

  // 1. The repository: its switches and the pull request's reviews so far.
  await p.goto(base + "/repositories/" + repoId);
  await p.waitForSelector("#review-new-commits");
  await row().waitFor();
  await pause(3000);
  const before = await history().count();
  // The switch as it was, put back at the end (step 4 turns it off).
  const wasOn = await p.locator("#review-new-commits").isChecked();
  mark(`repository page, ${before} review(s) listed`);

  // 2. "Review new commits" on, then a commit is pushed outside the page.
  if (!(await p.locator("#review-new-commits").isChecked())) await click(p.locator("#review-new-commits"));
  await pause(2500);
  await run(process.env.PUSH_CMD);
  mark("commit pushed");
  await row().scrollIntoViewIfNeeded();
  // The poller queues the follow-up and the page follows it live.
  await finished(Math.max(before, 1) + 1);
  mark("follow-up reviewed");
  await pause(3500);

  // 3. The follow-up: what it follows, new and already reported, addressed?
  await click(history().last().locator("a[href^='/reviews/']").first());
  await readReview();
  mark("follow-up read");
  await p.goBack();
  await p.waitForSelector("#review-new-commits");
  await row().waitFor();
  await pause(1500);

  // 4. The switch off; another commit; "Review again" by hand.
  await click(p.locator("#review-new-commits"));
  await pause(2000);
  await run(process.env.PUSH2_CMD);
  mark("second commit pushed");
  const again = row().getByRole("button", { name: /^Review again/ });
  for (let i = 0; i < 20 && !(await again.count()); i++) {
    await pause(1500);
    await p.reload();
    await row().waitFor();
  }
  const count = await history().count();
  await click(again);
  mark("review again pressed");
  await finished(count + 1);
  mark("second follow-up reviewed");
  await pause(3000);
  await click(history().last().locator("a[href^='/reviews/']").first());
  await readReview();

  // The switch back as it was before the recording.
  await p.goto(base + "/repositories/" + repoId);
  const toggle = p.locator("#review-new-commits");
  await toggle.waitFor();
  if ((await toggle.isChecked()) !== wasOn) {
    await toggle.click();
    await p.waitForFunction((on) => document.getElementById("review-new-commits").checked === on && !document.getElementById("review-new-commits").hasAttribute("aria-busy"), wasOn);
    await pause(1000);
  }
  mark(`"Review new commits" left ${wasOn ? "on" : "off"}, as it was`);

  console.log("page errors:", errors);
  await ctx.close();
  await browser.close();
  if (errors.length) process.exit(1);
})().catch((e) => { console.error(e); process.exit(1); });
