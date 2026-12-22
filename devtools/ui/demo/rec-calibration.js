// Records the Calibration page on a real server: a stored evaluation run
// imported (no model call), the lines in force, both sliders moved slowly
// so the table, the sentence and the strip chart follow, "Use the
// recommended lines", one point relabelled, the lines saved; then a review
// started afterwards, whose page says which lines labelled its findings.
// Same style as rec-security-checks.js (visible cursor, paced clicks).
//
//   node rec-calibration.js <base> <outdir> <eval.json> <diff file>
//
// <eval.json>: a run of the evaluation set made with the decision model
// (`reviewer --eval`; an older one is scored again by the server). The
// server must take the second look with the decision model. The import
// costs nothing; the review at the end is one review on the server's own
// provider (paid on the API; free against stand-in models). The saved
// lines stay on the server: press "Back to the default" afterwards to undo.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const fs = require("fs");
const [base = "http://127.0.0.1:8090", out = "rec-calibration", evalJson, diffFile] = process.argv.slice(2);
if (!evalJson || !diffFile) {
  console.error("usage: node rec-calibration.js <base> <outdir> <eval.json> <diff file>");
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
  p.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  const t0 = Date.now();
  const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
  const pause = (ms) => p.waitForTimeout(ms);
  const hover = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
    await pause(350);
    return b;
  };
  const click = async (loc) => {
    await hover(loc);
    await loc.click();
  };
  const scrollTo = async (loc, ms = 1200) => {
    await loc.evaluate((el) => el.scrollIntoView({ behavior: "smooth", block: "start" }));
    await pause(ms);
  };
  // Drags a slider's thumb from its value to `to` (whole percent), slowly.
  const slide = async (id, target) => {
    let to = target;
    const loc = p.locator("#" + id);
    const b = await hover(loc);
    // Whole percents, as the page's sliders are; checked, so a slider
    // without a usable end fails plainly instead of moving the mouse to NaN.
    const from = Math.round(Number(await loc.inputValue()));
    const max = Number((await loc.getAttribute("max")) ?? 100);
    if (!Number.isFinite(from) || !(max > 0)) throw new Error(`#${id} has no usable value (${from}) or end (${max})`);
    to = Math.max(0, Math.min(max, Math.round(to)));
    const at = (v) => b.x + 8 + (b.width - 16) * (v / max);
    await p.mouse.move(at(from), b.y + b.height / 2, { steps: 8 });
    await p.mouse.down();
    const step = to > from ? 1 : -1;
    for (let v = from; step > 0 ? v < to : v > to; v += step) {
      await p.mouse.move(at(v + step), b.y + b.height / 2);
      await pause(90);
    }
    await p.mouse.up();
    await pause(400);
  };

  await p.goto(base + "/calibration");
  await p.locator("#live.on").waitFor();
  await p.waitForSelector("text=/In force:/");
  mark("the page, with the lines in force");
  await pause(4000);

  // The evidence: a stored run brought in, no model called.
  const evidence = p.locator("h2", { hasText: "Evidence" });
  await scrollTo(evidence, 1500);
  await hover(p.locator("#cal-import"));
  await p.locator("#cal-import").setInputFiles(evalJson);
  await p.waitForSelector("text=/Imported /", { timeout: 30000 });
  mark("imported the stored run");
  await pause(3000);

  // The lines: both sliders, slowly; the table, the sentence and the chart follow.
  await scrollTo(p.locator("h2", { hasText: "The lines" }), 1500);
  await pause(2500);
  await slide("cal-confirm", 99);
  await pause(1800);
  await slide("cal-confirm", 85);
  await pause(1800);
  await slide("cal-reject", 70);
  await pause(1800);
  await p.locator(".cal-chart").scrollIntoViewIfNeeded();
  await pause(2500);
  mark("moved both sliders");

  await click(p.getByRole("button", { name: "Use the recommended lines" }));
  await pause(1500);
  await p.locator(".cal-recommendation").scrollIntoViewIfNeeded();
  await pause(4500);
  mark("the recommended lines");

  // One point a person knows is a false alarm.
  const points = p.locator("h2", { hasText: /^Points/ });
  await scrollTo(points, 1500);
  const select = p.locator(".cal-point-unlabelled select").first();
  await select.scrollIntoViewIfNeeded();
  await hover(select);
  await select.selectOption("false");
  await pause(2500);
  mark("relabelled one point");

  await scrollTo(p.locator("h2", { hasText: "The lines" }), 1500);
  await pause(1500);
  await click(p.getByRole("button", { name: "Save", exact: true }));
  await p.waitForSelector("text=Saved: reviews started");
  await p.evaluate(() => window.scrollTo({ top: 0, behavior: "smooth" }));
  await pause(4000);
  mark("saved");

  // A review started afterwards uses the saved lines and says so.
  await click(p.locator("nav a", { hasText: "Reviews" }));
  await click(p.getByRole("button", { name: "Paste a diff" }));
  await p.locator("#diff").fill(fs.readFileSync(diffFile, "utf8"));
  await pause(1500);
  await click(p.getByRole("button", { name: "Start review" }));
  await p.waitForSelector(".second-look", { timeout: 300000 });
  await p.locator(".second-look").scrollIntoViewIfNeeded();
  const said = await p.locator(".second-look").innerText();
  mark("the review: " + said);
  await hover(p.locator(".second-look"));
  await pause(5000);
  console.log("page errors:", errors);
  await ctx.close();
  await browser.close();
})().catch((e) => { console.error(e); process.exit(1); });
