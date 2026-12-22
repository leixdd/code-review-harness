// Records learning from dismissals (B-15) on a real server: a finding on a
// pull request's review, "Don't flag this here" with a reason, the
// Learnings page following, a folder to limit it to, switched off and on,
// a later review that held the same kind back (when one is given), and the
// learning removed. Same style as rec-guidelines.js (visible cursor, paced
// clicks).
//
//   node rec-learnings.js <base> <outdir> <review id> [held-back review id]
//
// No model is called and nothing is posted. The first review must be a pull
// request's, with a finding of the reviewer not dismissed yet; the second,
// one that shows "Held back". What the recording adds is removed at the
// end, also when it fails part-way; learnings already there are not touched.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-learnings", review, later] = process.argv.slice(2);
if (!review) {
  console.error("usage: node rec-learnings.js <base> <outdir> <review id> [held-back review id]");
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
  const browser = await chromium.launch();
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
  const api = async (method, path) => {
    const r = await p.request.fetch(`${base}/api${path}`, { method });
    if (!r.ok()) throw new Error(`${method} ${path}: ${r.status()} ${await r.text()}`);
    return r.status() === 204 ? null : r.json();
  };
  const click = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    if (!b) throw new Error(`not visible: ${loc}`);
    await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
    await pause(350);
    await loc.click();
  };
  // Which learnings came from this review: only ones that appear while
  // recording are removed.
  const made = async () => (await api("GET", `/learnings?review_id=${review}`)).learnings.map((l) => l.id);
  let before;
  try {
    before = await made();
  } catch (e) {
    await ctx.close();
    await browser.close();
    throw e;
  }
  const restore = async () => {
    // Each on its own, all of those that stay said together.
    const left = [];
    for (const id of await made()) {
      if (!before.includes(id)) await api("DELETE", `/learnings/${id}`).catch((e) => left.push(e.message));
    }
    if (left.length) throw new Error(left.join("; "));
  };

  try {
    mark("a finding, dismissed with a reason");
    await p.goto(`${base}/reviews/${review}`);
    await p.waitForSelector(".lrn-button");
    await pause(1200);
    await click(p.locator(".lrn-button").first());
    await pause(800);
    await p.keyboard.type("Request logs are wanted here; operations reads them.", { delay: 35 });
    await pause(800);
    await click(p.locator(".lrn-form button[type=submit]"));
    const link = p.locator(".lrn-dismiss a", { hasText: "See or change it" }).last();
    await link.waitFor();
    await pause(2000);
    const id = (await made()).find((x) => !before.includes(x));
    if (!id) throw new Error(`no new learning appeared for review ${review}`);

    mark("the learning");
    await click(p.locator(`.lrn-dismiss a[href="/learnings/${id}"]`));
    await p.waitForSelector(".lrn-card");
    await pause(2000);

    mark("limited to a folder");
    await click(p.locator("button", { hasText: "Edit" }));
    await click(p.locator(`#lrn-${id}-scope`));
    await p.keyboard.type("app/", { delay: 60 });
    await pause(600);
    await click(p.locator("button", { hasText: "Save" }));
    await p.waitForSelector(".lrn-card code >> text=app/");
    await pause(1500);

    mark("switched off, and on");
    await click(p.locator("button", { hasText: "Switch off" }));
    await p.waitForSelector("text=Switched off");
    await pause(1500);
    await click(p.locator("button", { hasText: "Switch on" }));
    await p.waitForSelector("button >> text=Switch off");
    await pause(1200);

    if (later) {
      mark("a later review held the same kind back");
      await p.goto(`${base}/reviews/${later}`);
      await p.waitForSelector(".held-back");
      await p.locator(".held-back").evaluate((el) => el.scrollIntoView({ behavior: "smooth", block: "center" }));
      await pause(3500);
    }

    mark("the list, and removing it");
    await p.goto(`${base}/learnings`);
    const card = p.locator(".lrn-card", { has: p.locator(`a[href="/learnings/${id}"]`) });
    await card.waitFor();
    await pause(1800);
    await click(card.locator("button", { hasText: "Remove" }));
    await pause(1500);
    await click(p.locator("button", { hasText: "Remove it" }));
    await card.waitFor({ state: "detached" });
    await pause(1800);
    mark(errors.length ? `console errors: ${errors.join(" | ")}` : "no console errors");
  } finally {
    // Said, not thrown: it would hide what made the recording fail.
    await restore().catch((e) => {
      console.error(`Could not remove what the recording added: ${e.message}`);
      process.exitCode = 1;
    });
    await ctx.close();
    await browser.close();
  }
  if (errors.length) process.exit(1);
})();
