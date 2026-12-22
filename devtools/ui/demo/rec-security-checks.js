// Records the security checks on a real server from a pasted diff: the
// OWASP default guidelines, the dependency lookup stage, findings tagged by
// OWASP category and CWE, known vulnerabilities with fixed versions, the
// second look by the decision model, then Settings.
//   node rec-security-checks.js <base> <outdir> <diff file>   (samples/security-change.diff)
// One real review (the server's provider) and free OSV/CISA lookups.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const fs = require("fs");
const [base, out, diffFile] = process.argv.slice(2);
if (!base || !out || !diffFile) {
  console.error("usage: node rec-security-checks.js <base> <outdir> <diff file>");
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
  const scrollBy = async (dy, ms = 1900) => { await p.evaluate((d) => window.scrollBy({ top: d, behavior: "smooth" }), dy); await pause(ms); };
  const top = async () => { await p.evaluate(() => window.scrollTo({ top: 0, behavior: "smooth" })); await pause(900); };

  await p.goto(base + "/reviews");
  await p.locator("#live.on").waitFor();
  await pause(2000);
  await click(p.getByRole("button", { name: "Paste a diff" }));
  await p.locator("#diff").fill(fs.readFileSync(diffFile, "utf8"));
  await pause(2500);
  await click(p.getByRole("button", { name: "Check cost and guidelines" }));
  await p.waitForSelector(".note p");
  await p.locator(".note").scrollIntoViewIfNeeded();
  await pause(5000);
  await click(p.getByRole("button", { name: "Start review" }));
  await p.waitForSelector("text=/Working|Checking dependencies/");
  mark("review started");
  const seen = new Set();
  const watch = setInterval(async () => {
    try { const t = await p.locator("main").innerText(); for (const k of ["Checking dependencies", "reviewing", "checking"]) if (t.includes(k)) seen.add(k); } catch {}
  }, 150);
  await p.waitForSelector(".finding", { timeout: 300000 });
  clearInterval(watch);
  mark("finished; stages seen on the page: " + [...seen].join(", "));
  await pause(4500);
  const height = await p.evaluate(() => document.documentElement.scrollHeight);
  for (let y = 0; y < Math.min(height - 800, 5200); y += 420) await scrollBy(420);
  await pause(1500);
  await top();
  await click(p.locator("nav a", { hasText: "Settings" }));
  await p.waitForSelector("#max-concurrent");
  await pause(3000);
  await scrollBy(500, 4500);
  console.log("page errors:", errors);
  console.log("review url:", await p.url());
  await ctx.close();
  await browser.close();
})().catch((e) => { console.error(e); process.exit(1); });
