// Records the Webhooks card on a real server's Settings page: whether they
// are on, the address and its Copy button, the steps for GitHub's own
// settings page opened, and the last deliveries. Same style as
// rec-merge-check.js (visible cursor, paced clicks).
//
//   node rec-webhooks.js <base> <outdir>
//
// With REC_WEBHOOK_SECRET (the server's REVIEWER_WEBHOOK_SECRET) it signs a
// ping and a push as GitHub would and sends them, so they are seen
// arriving. Neither makes the server look at anything. No model is called,
// nothing goes to GitHub and no setting is changed, so there is nothing to
// put back; the two deliveries stay listed until they are 7 days old. The
// secret is never shown or printed.
const { createHmac, randomUUID } = require("crypto");
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-webhooks"] = process.argv.slice(2);
const secret = process.env.REC_WEBHOOK_SECRET;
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
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light", permissions: ["clipboard-read", "clipboard-write"], recordVideo: { dir: out, size: { width: 1280, height: 800 } } });
  const errors = [];
  let failed = null;
  try {
    await signIn(ctx, base);
    await ctx.addInitScript(CURSOR);
    const p = await ctx.newPage();
    p.on("pageerror", (e) => errors.push(String(e)));
    p.on("console", (m) => { if (m.type() === "error") errors.push(m.text()); });
    const t0 = Date.now();
    const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
    const pause = (ms) => p.waitForTimeout(ms);
    const click = async (loc) => {
      await loc.scrollIntoViewIfNeeded();
      const b = await loc.boundingBox();
      if (!b) throw new Error(`not visible, so not clicked: ${loc}`);
      await p.mouse.move(b.x + Math.min(b.width / 2, 60), b.y + b.height / 2, { steps: 15 });
      await pause(350);
      await loc.click();
    };
    const send = async (event, payload) => {
      const body = JSON.stringify(payload);
      const id = randomUUID();
      const r = await ctx.request.post(`${base}/api/webhooks/github`, {
        data: Buffer.from(body),
        headers: { "content-type": "application/json", "x-github-event": event, "x-github-delivery": id, "x-hub-signature-256": "sha256=" + createHmac("sha256", secret).update(body).digest("hex") },
      });
      if (r.status() !== 202) throw new Error(`the ${event} was answered ${r.status()}: is REC_WEBHOOK_SECRET the server's?`);
    };
    mark("the Webhooks card");
    await p.goto(`${base}/settings`);
    const card = p.locator("#webhooks");
    const steps = card.locator("summary", { hasText: "Set it up on GitHub" });
    await card.getByText(/^Webhooks are (on|off)/).waitFor();
    await card.evaluate((e) => e.scrollIntoView({ block: "start" }));
    await pause(2000);
    if (await card.getByRole("button", { name: "Copy address" }).count()) {
      mark("the address copied");
      await click(card.getByRole("button", { name: "Copy address" }));
      await pause(1200);
    }
    if (await steps.count()) {
      mark("the steps for GitHub");
      await click(steps);
      await pause(4000);
    }
    if (secret) {
      const pings = card.locator("tbody tr").filter({ hasText: "GitHub reached this server" });
      const pushes = card.locator("tbody tr").filter({ hasText: /push.*Nothing to do for this event/ });
      mark("a signed ping arrives");
      await send("ping", { zen: "Keep it logically awesome.", repository: { full_name: "ann/shop" } });
      await pings.first().waitFor();
      await card.getByText("Last deliveries").evaluate((e) => e.scrollIntoView({ block: "start" }));
      await pause(1800);
      mark("a push, which nothing depends on");
      await send("push", { ref: "refs/heads/main", repository: { full_name: "ann/shop" } });
      await pushes.first().waitFor();
    }
    await pause(2500);
    mark("end");
  } catch (e) {
    failed = e;
  }
  await ctx.close();
  await browser.close();
  if (failed) throw failed;
  if (errors.length) {
    console.error("console errors:", errors);
    process.exit(1);
  }
})().catch((e) => {
  console.error(String(e.message || e));
  process.exit(1);
});
