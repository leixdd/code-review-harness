// Records "Models per job" on the Settings page on a real server (B-04,
// decision 0032): what each job uses now and where each value comes from,
// the review job moved to Claude Code with a model and effort of its own
// and saved, a value the server refuses with its sentence, the second
// look set to the review's own model (chat) from the keyboard; then a
// review started afterwards, whose page says which models each job used
// and that they were saved; last both jobs back to the defaults. Same
// style as rec-calibration.js (visible cursor, paced clicks).
//
//   node rec-models-per-job.js <base> <outdir> <diff file>
//
// The server's environment must leave the review job's provider unset (no
// REVIEWER_PROVIDER or REVIEWER_REVIEW_PROVIDER) and have Claude Code (or a
// stand-in `claude`) on its PATH. The review at the end is one review on
// Claude Code's login (against a stand-in, free); nothing else calls a
// model. Both jobs are put back to the defaults at the end.
const { chromium, request } = require("playwright");
const signIn = require("./sign-in.js");
const fs = require("fs");
const [base = "http://127.0.0.1:8090", out = "rec-models-per-job", diffFile] = process.argv.slice(2);
if (!diffFile) {
  console.error("usage: node rec-models-per-job.js <base> <outdir> <diff file>");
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
// Both jobs back to the defaults, whatever happened: the server is never
// left with the recording's choices.
async function restore() {
  const api = await request.newContext();
  try {
    await signIn({ request: api }, base);
    const r = await api.put(base + "/api/settings", { data: { job_models: { review: null, check: null } } });
    if (!r.ok()) throw new Error(`putting both jobs back to the defaults failed: ${r.status()} ${await r.text()}`);
  } finally {
    await api.dispose();
  }
}
(async () => {
  const browser = await chromium.launch({ args: ["--no-proxy-server"] });
  try {
    await record(browser);
  } finally {
    await restore();
    await browser.close();
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});

async function record(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light", recordVideo: { dir: out, size: { width: 1280, height: 800 } } });
  await signIn(ctx, base);
  await ctx.addInitScript(CURSOR);
  const p = await ctx.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  // The refused save is answered 400 on purpose; anything else is an error.
  p.on("console", (m) => { if (m.type() === "error" && !/status of 400/.test(m.text())) errors.push(m.text()); });
  const t0 = Date.now();
  const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
  const pause = (ms) => p.waitForTimeout(ms);
  const hover = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
    await pause(350);
  };
  const click = async (loc) => {
    await hover(loc);
    await loc.click();
  };
  const type = async (loc, text) => {
    await click(loc);
    await loc.fill("");
    await loc.pressSequentially(text, { delay: 60 });
  };
  const scrollTo = async (loc, ms = 1200) => {
    await loc.evaluate((el) => el.scrollIntoView({ behavior: "smooth", block: "start" }));
    await pause(ms);
  };
  const job = (name) => p.locator(`form.job:has(#job-${name}-provider)`);

  await p.goto(base + "/settings");
  await p.waitForSelector("#job-review-provider");
  mark("Settings");
  await pause(1200);
  const card = p.locator("#models-per-job");
  await scrollTo(card, 2000);
  mark("what each job uses now, and where each value comes from");
  await hover(job("review").locator(".job-in-force"));
  await pause(1800);

  // The review job on Claude Code, with a model and an effort of its own.
  if (await p.locator("#job-review-provider").isDisabled()) throw new Error("the server's environment fixes the review job's provider: start it without REVIEWER_PROVIDER");
  await click(p.locator("#job-review-provider"));
  await p.selectOption("#job-review-provider", "claude-cli");
  await pause(800);
  await type(p.locator("#job-review-model"), "sonnet");
  await click(p.locator("#job-review-effort"));
  await p.selectOption("#job-review-effort", "high");
  await pause(600);
  await click(job("review").locator("button[type=submit]"));
  await p.waitForFunction(() => /saved here/.test(document.querySelector("form.job .job-in-force")?.textContent || ""));
  mark("saved: in force from the saved setting");
  await pause(2200);

  // A base URL that is not https: refused with the server's sentence.
  await scrollTo(job("check"), 1000);
  await click(p.locator("#job-check-provider"));
  await p.selectOption("#job-check-provider", "api");
  await pause(600);
  await type(p.locator("#job-check-base_url"), "http://example.com/v1");
  await click(job("check").locator("button[type=submit]"));
  await p.waitForFunction(() => /not https/.test([...document.querySelectorAll("form.job p.error")].map((e) => e.textContent).join(" ")));
  mark("refused: the base URL is not https");
  await pause(2600);

  // The second look on the review's own model, from the keyboard.
  await p.locator("#job-check-base_url").fill("");
  await p.focus("#job-check-provider");
  await p.keyboard.press("Home");
  await p.keyboard.press("ArrowDown");
  await p.keyboard.press("ArrowDown"); // chat
  await pause(700);
  const onSave = () => p.evaluate(() => document.activeElement.textContent === "Save" && !!document.activeElement.closest("form.job")?.querySelector("#job-check-provider"));
  for (let i = 0; i < 8 && !(await onSave()); i++) {
    await p.keyboard.press("Tab");
    await pause(250);
  }
  if (!(await onSave())) throw new Error("Tab did not reach the second look's Save button");
  await p.keyboard.press("Enter");
  await p.waitForFunction(() => /asked as chat/.test(document.querySelectorAll("form.job .job-in-force")[1]?.textContent || ""));
  mark("the second look on the review's own model (chat), saved from the keyboard");
  await pause(2200);

  // A review started now uses what was saved.
  const diff = fs.readFileSync(diffFile, "utf8");
  const id = await p.evaluate(async (diff) => {
    const r = await fetch("/api/reviews", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ diff }) });
    const body = await r.text();
    if (!r.ok) throw new Error(`the review was refused: ${r.status} ${body}`);
    return JSON.parse(body).id;
  }, diff);
  if (typeof id !== "string") throw new Error(`the review has no id: ${id}`);
  await p.goto(`${base}/reviews/${id}`);
  await p.waitForSelector(".models-used", { timeout: 120000 });
  mark("the review's page: the models each job used, saved");
  await hover(p.locator(".models-used"));
  await pause(3000);

  // Back to the defaults, from the page (and again by `restore` in any case).
  await p.goto(base + "/settings");
  await p.waitForSelector("#job-review-provider");
  await scrollTo(card, 1000);
  for (const name of ["review", "check"]) {
    await click(job(name).locator("button", { hasText: "Back to the defaults" }));
    await pause(900);
  }
  mark("both jobs back to the defaults");
  await pause(1800);

  await ctx.close();
  if (errors.length) throw new Error("console errors: " + errors.join(" | "));
}
