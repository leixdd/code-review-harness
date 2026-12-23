// Records the Notifications page on a real server: the channels and their
// state, a test to each one that is set up and what the service answered,
// serious findings switched on for the first of them and its line moved,
// a repository silenced on its own page and followed again, the last
// messages; last, the switches put back and the page once more.
// Same style as rec-costs.js (visible cursor, paced clicks).
//
//   REC_STAND_INS=yes node rec-notifications.js <base> <outdir>
//
// "Send a test" really sends, so it refuses to run until REC_STAND_INS=yes
// says that the server's REVIEWER_NOTIFY_... variables point at stand-ins.
// It needs at least one channel set up and one connected repository. No
// model is called. What it switches is put back also when it fails.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8095", out = "rec-notifications"] = process.argv.slice(2);
if (process.env.REC_STAND_INS !== "yes") {
  console.error("This sends test messages. Set REC_STAND_INS=yes only when the server's channels are stand-ins.");
  process.exit(1);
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
  p.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
  const t0 = Date.now();
  const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
  const pause = (ms) => p.waitForTimeout(ms);
  const click = async (loc) => {
    await loc.scrollIntoViewIfNeeded();
    const b = await loc.boundingBox();
    await p.mouse.move(b.x + b.width / 2, b.y + b.height / 2, { steps: 15 });
    await pause(350);
    await loc.click();
  };
  const json = async (path) => (await p.request.get(base + "/api" + path)).json();
  const put = async (path, data) => {
    const r = await p.request.put(base + "/api" + path, { data });
    if (!r.ok()) throw new Error(`PUT ${path}: ${r.status()} ${await r.text()}`);
  };

  const before = await json("/notifications");
  const ready = before.channels.filter((c) => c.state === "ready");
  if (!ready.length) throw new Error("no channel is set up on this server");
  const first = ready[0].name;
  const { repositories } = await json("/repositories");
  if (!repositories.length) throw new Error("no repository is connected");
  const repo = repositories[0];
  const own = (await json("/notifications/repositories")).repositories.find((r) => r.repository === repo.full_name);
  if (!own) throw new Error(`${repo.full_name} is not in GET /api/notifications/repositories`);
  const wasOn = before.kinds.find((k) => k.name === "findings").channels.includes(first);
  const switched = (on, at) => put("/notifications", { findings_at: at, switches: { findings: { [first]: on } } });
  const silent = (is) => put("/notifications/repositories/" + repo.full_name, { silent: is });
  const putBack = async () => {
    try {
      await switched(wasOn, before.findings_at);
    } finally {
      await silent(own.silent);
    }
  };
  try {
    await switched(false, "critical");
    await silent(false);
    await p.goto(base + "/notifications");
    await p.locator("#live.on").waitFor();
    await p.locator(`#ntf-findings-${first}`).waitFor();
    mark("the channels, each set up or with what is missing");
    await pause(2500);
    for (const c of ready) {
      await click(p.locator(`#ntf-test-${c.name}`));
      await p.locator(`#ntf-channel-${c.name} [role=status]`, { hasText: /\S/ }).waitFor({ timeout: 20000 });
      mark(`a test to ${c.label}`);
      await pause(900);
    }
    await click(p.locator(`#ntf-findings-${first}`));
    await p.waitForFunction((id) => { const i = document.getElementById(id); return i && i.checked && !i.disabled; }, `ntf-findings-${first}`);
    mark("serious findings, to the first of them");
    await pause(1200);
    await p.locator("#ntf-at").scrollIntoViewIfNeeded();
    await p.locator("#ntf-at").selectOption("major");
    mark("from major");
    await pause(1800);
    await p.locator(".ntf-last").first().evaluate((el) => el.scrollIntoView({ behavior: "smooth", block: "center" }));
    mark("the last messages");
    await pause(2500);
    await p.goto(base + "/repositories/" + repo.id);
    await p.locator("#ntf-follow").waitFor();
    await click(p.locator("#ntf-follow"));
    mark("a repository silenced on its own page");
    await pause(1800);
    await click(p.locator("#ntf-follow"));
    await pause(1200);
  } finally {
    await putBack();
  }
  await p.goto(base + "/notifications");
  await p.locator(`#ntf-findings-${first}`).waitFor();
  mark("put back, and the page as it was");
  await pause(2500);
  await ctx.close();
  await browser.close();
  if (errors.length) {
    console.error("page errors:", errors);
    process.exit(1);
  }
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
