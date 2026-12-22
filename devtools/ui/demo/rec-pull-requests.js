// Records a walkthrough of the pull request features on a REAL server:
// connect a repository, switch automatic review on, a pull request opened
// during the recording is reviewed and posted by itself, then (auto post
// off) a manual review is previewed, edited and posted, then Settings.
// Adapted from the marketing harness's devtools/ui/demo/rec-walkthrough.js
// (the visible cursor dot, paced clicks, smooth scrolling).
//
//   OPEN_PR_CMD='<shell command that opens the second pull request>' \
//   node rec-pull-requests.js <base> <outdir> <owner/name> <manual pr number> <auto pr number>
//
// It makes two PAID reviews and POSTS two real reviews to the repository's
// pull requests. <manual pr number> must already be open and not yet
// reviewed on this server; OPEN_PR_CMD must open <auto pr number>.
// Writes <outdir>/*.webm; convert with
//   ffmpeg -i in.webm -c:v libx264 -pix_fmt yuv420p -movflags +faststart out.mp4
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const { exec } = require("child_process");
// Runs the command without blocking the event loop, so the browser keeps
// being watched and recorded while it runs; gives up after a minute.
const run = (cmd) => new Promise((resolve, reject) => exec(cmd, { timeout: 60000 }, (err) => (err ? reject(err) : resolve())));
const [base = "http://127.0.0.1:8090", out = "rec-pull-requests", repo, manualPr = "1", autoPr = "2"] = process.argv.slice(2);
if (!repo || !process.env.OPEN_PR_CMD) {
  console.error("usage: OPEN_PR_CMD=... node rec-pull-requests.js <base> <outdir> <owner/name> <manual pr> <auto pr>");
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
  const t0 = Date.now();
  const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
  const pause = (ms) => p.waitForTimeout(ms);
  const click = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
    await pause(350);
    await loc.click();
  };
  const scrollBy = async (dy, ms = 1800) => { await p.evaluate((d) => window.scrollBy({ top: d, behavior: "smooth" }), dy); await pause(ms); };
  const top = async () => { await p.evaluate(() => window.scrollTo({ top: 0, behavior: "smooth" })); await pause(900); };
  const row = (n) => p.locator("table.pulls tbody tr").filter({ has: p.locator(`a:text-is("#${n}")`) });

  // 1 and 2. Connect the repository.
  await p.goto(base + "/repositories");
  await p.waitForSelector("#repo-url");
  await pause(2500);
  await click(p.locator("#repo-url"));
  await p.locator("#repo-url").pressSequentially("https://github.com/" + repo, { delay: 35 });
  await pause(700);
  await click(p.getByRole("button", { name: "Connect", exact: true }));
  // Connecting opens the repository's own page: the configuration and
  // the open pull requests.
  await p.waitForSelector("#auto-review");
  await row(manualPr).waitFor();
  mark("connected");
  await pause(4000);

  // 3. Automatic review on (automatic posting is on already).
  await click(p.locator("#auto-review"));
  await pause(3000);
  mark("auto review on");

  // 4. A pull request is opened on GitHub now, outside the page.
  await run(process.env.OPEN_PR_CMD);
  mark("pull request opened");
  // The table reloads by itself only while a review runs: reload until the
  // server's poller has queued the new pull request.
  for (let i = 0; i < 30; i++) {
    await pause(4000);
    await p.reload();
    await p.waitForSelector("table.pulls");
    const r = row(autoPr);
    if (await r.count() && !/Not reviewed/.test(await r.innerText())) break;
  }
  mark("picked up by the poller");
  await row(autoPr).locator("a[href*=\"pullrequestreview\"]").first().waitFor({ timeout: 300000 });
  mark("reviewed and posted");
  await row(autoPr).scrollIntoViewIfNeeded();
  await pause(4000);

  // 5. The review it posted.
  await click(row(autoPr).locator("a[href^='/reviews/']").first());
  await p.waitForSelector(".finding");
  await pause(3500);
  const height = await p.evaluate(() => document.documentElement.scrollHeight);
  for (let y = 0; y < Math.min(height - 800, 2400); y += 400) await scrollBy(400, 1700);
  await top();
  await p.goBack();
  await p.waitForSelector("#auto-post");
  await row(manualPr).waitFor();
  await pause(1500);

  // 6. Automatic posting off, then a manual review.
  await click(p.locator("#auto-post"));
  await pause(3000);
  await click(row(manualPr).getByRole("button", { name: /Review pull request/ }));
  mark("manual review started");
  const postButton = row(manualPr).getByRole("button", { name: /Post to pull request/ });
  await postButton.waitFor({ timeout: 300000 });
  mark("manual review finished, waiting to be posted");
  await postButton.scrollIntoViewIfNeeded();
  await pause(3000);

  // 7. Preview, edit, leave one comment out, post.
  await click(postButton);
  const panel = p.locator(".post-panel");
  const summary = panel.locator("textarea").first();
  await summary.waitFor();
  await pause(3500);
  await click(summary);
  await p.keyboard.press("Control+End");
  await p.keyboard.type("\n\nChecked by a person before posting.", { delay: 30 });
  await pause(1500);
  await scrollBy(450, 2200);
  const leaveOut = panel.locator("input[type=checkbox]").first();
  await click(leaveOut);
  await pause(2500);
  const send = panel.getByRole("button", { name: "Post to pull request" });
  await click(send);
  await p.locator("text=Posted:").first().waitFor({ timeout: 60000 });
  mark("edited review posted");
  await pause(4000);

  // 8. Settings: reviews running at the same time.
  await click(p.locator("nav a", { hasText: "Settings" }));
  await p.waitForSelector("#max-concurrent");
  await pause(4500);

  console.log("page errors:", errors);
  await ctx.close();
  await browser.close();
})().catch((e) => { console.error(e); process.exit(1); });
