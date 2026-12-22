// Records answers to replies on a real server: the switch under Review
// rules, the model the answers are written by in Settings, a review with
// replies and their answers, a draft changed and put back unsent, a finding
// the model withdrew with what the merge check says of it. Same style as
// rec-change-summary.js (visible cursor, paced clicks).
//
//   node rec-answer-replies.js <base> <outdir> [repository id] [review id]
//
// No model is called by it, nothing is posted, no draft saved and no
// withdrawal confirmed. The switch is as it was again at the end, also when
// it fails part-way; it goes on last, so a repository where it was off
// answers no reply for more than a moment. The review is the repository's
// newest with replies, one with a draft or a withdrawal first (none: that
// part is left out).
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-answer-replies", givenRepo, givenReview] = process.argv.slice(2);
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
  let repo;
  const reviews = []; // {id, replies, withdrawn}, the ones worth showing
  try {
    const first = givenRepo ? { id: givenRepo } : (await api("GET", "/repositories")).repositories[0];
    if (!first) throw new Error("No repository is connected.");
    // Read by its id just before anything changes: its switch is put back.
    repo = await api("GET", `/repositories/${first.id}`);
    if (!repo.rules || typeof repo.rules.answer_replies !== "boolean") throw new Error("The server gives no rule for answering replies: nothing could be put back.");
    const ids = givenReview ? [givenReview] : (await api("GET", "/reviews")).reviews.filter((r) => r.repository_id === repo.id && r.status === "done").map((r) => r.id);
    const all = [];
    for (const id of ids) all.push({ id, ...(await api("GET", `/reviews/${id}/replies`)) });
    const with_ = (f) => all.find((r) => f(r) && !reviews.includes(r));
    for (const f of [(r) => r.replies.some((x) => x.status === "answered"), (r) => r.withdrawn.length, (r) => r.replies.some((x) => x.status === "draft")]) {
      if (!reviews.some(f) && with_(f)) reviews.push(with_(f));
    }
  } catch (e) {
    await ctx.close();
    await browser.close();
    throw e;
  }

  let failed = null;
  try {
    mark("which model answers");
    await p.goto(`${base}/settings`);
    await p.locator("#job-reply-provider").waitFor();
    await p.locator("#job-reply-provider").scrollIntoViewIfNeeded();
    await pause(3000);

    for (const r of reviews) {
      mark("a review with replies");
      await p.goto(`${base}/reviews/${r.id}`);
      const box = p.locator(".replies:not(:empty)").first();
      await box.waitFor();
      await box.scrollIntoViewIfNeeded();
      await pause(4500);
      const w = p.locator(".withdrawal").first();
      if (await w.count()) {
        mark("a finding withdrawn: who confirms it, and what the merge check does");
        await w.scrollIntoViewIfNeeded();
        await pause(4500);
      }
      const text = p.locator(".reply-draft textarea").first();
      if (await text.count()) {
        mark("a draft changed, and left unsent");
        const was = await text.inputValue();
        await click(text);
        await p.keyboard.press("Control+Home");
        await p.keyboard.type("You are right. ", { delay: 55 });
        await pause(2500);
        await text.fill(was);
        await pause(1200);
      }
    }

    mark("the switch under Review rules");
    await p.goto(`${base}/repositories/${repo.id}`);
    const box = p.locator("#rules-replies");
    await box.waitFor();
    await pause(1200);
    if (await box.isChecked()) {
      await click(box);
      await pause(1200);
    }
    await click(box);
    await pause(1800);
    await click(p.locator("button", { hasText: "Save rules" }));
    await p.waitForFunction(() => ["Saved.", "Nothing to save."].includes(document.querySelector(".rules-status").textContent));
    await pause(1200);
    mark(errors.length ? `console errors: ${errors.join(" | ")}` : "no console errors");
  } catch (e) {
    failed = e;
  }
  // Both are said when both go wrong.
  try {
    // Only the rule changed here: the others may be somebody's since.
    const now = await api("GET", `/repositories/${repo.id}`);
    if (now.rules.answer_replies !== repo.rules.answer_replies) await api("PUT", `/repositories/${repo.id}`, { rules: { answer_replies: repo.rules.answer_replies } });
  } catch (e) {
    console.error(`The switch was NOT put back (${e.message}). It was: ${repo.rules.answer_replies ? "on" : "off"}`);
    failed = failed || e;
  }
  await ctx.close();
  await browser.close();
  if (failed) throw failed;
  if (errors.length) process.exit(1);
})();
