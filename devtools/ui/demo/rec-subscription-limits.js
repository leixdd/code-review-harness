// Records the subscription's limits on a real server (B-31, decision
// 0039): the Settings card with each window's share, reset time and age; a
// share the server refuses with its sentence; automatic reviews held from
// the share used now; the Reviews page saying why and until when, and a
// waiting review's page when there is one; then the setting back as it
// was. Same style as rec-models-per-job.js (visible cursor, paced clicks).
//
//   node rec-subscription-limits.js <base> <outdir>
//
// The server's reviews must run on Claude Code (or a stand-in) and one must
// have reported the limits. No model is called. While it runs, automatic
// reviews on that server wait; the setting is put back at the end, also on
// failure.
const { chromium, request } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-subscription-limits"] = process.argv.slice(2);
const CURSOR = () => {
  addEventListener("DOMContentLoaded", () => {
    const d = document.createElement("div");
    d.style.cssText = "position:fixed;z-index:2147483647;left:-40px;top:-40px;width:18px;height:18px;margin:-9px 0 0 -9px;border-radius:50%;background:rgba(36,86,214,.35);border:2px solid rgba(36,86,214,.9);pointer-events:none;transition:left .05s linear,top .05s linear";
    document.body.appendChild(d);
    addEventListener("mousemove", (e) => { d.style.left = e.clientX + "px"; d.style.top = e.clientY + "px"; }, true);
  });
};
const answer = async (r, what) => {
  if (!r.ok()) throw new Error(`${what}: ${r.status()} ${await r.text()}`);
  return r.json();
};

(async () => {
  const api = await request.newContext();
  await signIn({ request: api }, base);
  const before = await answer(await api.get(base + "/api/settings"), "reading the settings");
  // Shares that can hold: of the 5-hour or 7-day window, with its reset to
  // come. The setting takes 100 at most; a share can be over it.
  const known = before.limits?.applies ? before.limits.windows : [];
  const shares = known.filter((w) => /^(five_hour|seven_day)$/.test(w.window) && w.used_percent >= 1 && w.resets_at && !w.reset_since).map((w) => Math.min(100, Math.floor(w.used_percent)));
  if (!shares.length) throw new Error("no share used is known: the server's reviews must run on Claude Code, and one must have reported the limits");
  const browser = await chromium.launch({ args: ["--no-proxy-server"] });
  try {
    await record(browser, Math.max(...shares), before.hold_auto_at_percent);
  } finally {
    // As it was, whatever happened.
    await answer(await api.put(base + "/api/settings", { data: { hold_auto_at_percent: before.hold_auto_at_percent } }), "putting the setting back");
    await browser.close();
    await api.dispose();
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});

async function record(browser, share, was) {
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
  const card = p.locator("#subscription-limits");
  const settings = async () => {
    await p.goto(base + "/settings");
    await card.locator("li").first().waitFor();
    await card.evaluate((el) => el.scrollIntoView({ behavior: "smooth", block: "center" }));
    await pause(1500);
  };
  const save = async (value) => {
    await hover(p.locator("#hold-auto"));
    await p.locator("#hold-auto").fill("");
    if (value !== null) await p.locator("#hold-auto").pressSequentially(String(value), { delay: 120 });
    await pause(500);
    await hover(card.locator("button[type=submit]"));
    await card.locator("button[type=submit]").click();
  };

  await settings();
  mark("each window: how much is used, when it resets, how old the figure is");
  await hover(card.locator("li").first());
  await pause(2500);
  await save(150);
  await card.locator("#hold-auto-error", { hasText: "1 to 100" }).waitFor();
  mark("refused: not from 1 to 100");
  await pause(1800);
  await save(share);
  await card.locator(".notice", { hasText: "waiting until" }).waitFor();
  mark("automatic reviews wait from the share used now");
  await pause(2800);

  await p.goto(base + "/reviews");
  await p.locator(".limits-line .notice").waitFor();
  await p.locator(".limits-line").evaluate((el) => el.scrollIntoView({ behavior: "smooth", block: "center" }));
  mark("Reviews: the limits, and why automatic reviews wait");
  await hover(p.locator(".limits-line"));
  await pause(2800);
  const held = p.locator("a.row", { hasText: "Waiting until" }).first();
  if (await held.count()) {
    await hover(held);
    await pause(1200);
    await held.click();
    await p.locator("section.card", { hasText: "Waiting until" }).waitFor();
    mark("a waiting review: why, and until when");
    await pause(2800);
  }

  await settings();
  await save(was);
  await card.locator("[role=status]", { hasText: /^Saved/ }).waitFor();
  mark("the setting as it was");
  await pause(1800);
  await ctx.close();
  if (errors.length) throw new Error("console errors: " + errors.join(" | "));
}
