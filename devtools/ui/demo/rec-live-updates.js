// Records a walkthrough of the real-time updates on a REAL server: with no
// reload anywhere, a pull request opened during the recording appears in
// the repository's table, the header says which review is running and what
// it is doing, the review's own page fills in stage by stage and ends with
// its findings and the link to what was posted; then the Reviews list and
// Settings (the queue's counts and the model in use).
// Same style as rec-pull-requests.js (visible cursor, paced clicks).
//
//   OPEN_PR_CMD='<shell command that opens the pull request>' \
//   node rec-live-updates.js <base> <outdir> <owner/name> <pr number>
//
// It makes ONE paid review and POSTS one real review to that pull request.
// The repository must not be connected on this server yet. The script
// counts page loads and fails if anything reloaded.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const { exec } = require("child_process");
// Runs the command without blocking the event loop, so the browser keeps
// being watched and recorded while it runs; gives up after a minute.
const run = (cmd) => new Promise((resolve, reject) => exec(cmd, { timeout: 60000 }, (err) => (err ? reject(err) : resolve())));
const [base = "http://127.0.0.1:8090", out = "rec-live-updates", repo, pr] = process.argv.slice(2);
if (!repo || !pr || !process.env.OPEN_PR_CMD) {
  console.error("usage: OPEN_PR_CMD=... node rec-live-updates.js <base> <outdir> <owner/name> <pr number>");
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
  let loads = 0;
  p.on("pageerror", (e) => errors.push(String(e)));
  p.on("load", () => { loads += 1; });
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
  const now = p.locator("#now a.running");

  // 1. Connect the repository; the header says the page is live.
  await p.goto(base + "/repositories");
  await p.waitForSelector("#repo-url");
  await p.locator("#live.on").waitFor();
  mark("live");
  await pause(2500);
  await click(p.locator("#repo-url"));
  await p.locator("#repo-url").pressSequentially("https://github.com/" + repo, { delay: 30 });
  await click(p.getByRole("button", { name: "Connect", exact: true }));
  await p.waitForSelector("#auto-review");
  await pause(3000);

  // 2. Automatic review on, then a pull request is opened on GitHub.
  await click(p.locator("#auto-review"));
  await pause(2500);
  await run(process.env.OPEN_PR_CMD);
  mark("pull request opened on GitHub");

  // 3. No reload: the row appears by itself, and the header names the job.
  await row(pr).waitFor({ timeout: 120000 });
  mark("the pull request appeared in the table");
  await now.waitFor({ timeout: 120000 });
  mark("header: " + (await now.innerText()));
  await pause(3500);

  // 4. Follow the header's link to the running review: it fills in live.
  await click(now);
  await p.waitForSelector("text=Working:");
  mark("on the running review");
  await p.waitForSelector("text=/of \\d+ parts? reviewed/", { timeout: 300000 });
  await pause(1500);
  await p.waitForSelector(".finding, .headline", { timeout: 600000 });
  mark("the review finished on the page");
  await p.locator("text=Posted to the pull request").first().waitFor({ timeout: 60000 });
  mark("posted");
  await pause(4000);
  const height = await p.evaluate(() => document.documentElement.scrollHeight);
  for (let y = 0; y < Math.min(height - 800, 2000); y += 400) await scrollBy(400, 1700);
  await top();

  // 5. The list and Settings were kept up to date as well.
  await click(p.locator("nav a", { hasText: "Reviews" }));
  await p.waitForSelector(".row");
  await pause(3500);
  await click(p.locator("nav a", { hasText: "Settings" }));
  await p.waitForSelector("#max-concurrent");
  await pause(4000);

  console.log("page loads:", loads, "(1 means nothing was reloaded)");
  console.log("page errors:", errors);
  await ctx.close();
  await browser.close();
  if (loads !== 1 || errors.length) process.exit(1);
})().catch((e) => { console.error(e); process.exit(1); });
