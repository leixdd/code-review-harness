// Records signing in on a real server that has accounts: a wrong password,
// then the right one at the address first opened; an account added for a
// viewer, who then sees what is switched off and why; an API token made,
// shown once and revoked; a session that ends while a guideline is being
// typed, signed in again over the page with the text kept; the audit log,
// filtered; the viewer's account removed. Same style as rec-guidelines.js
// (visible cursor, paced clicks).
//
//   REC_NAME=ada REC_PASSWORD='...' node rec-sign-in.js <base> <outdir>
//
// REC_NAME is an enabled admin. No model is called and nothing is posted.
// The account it adds ("demo-viewer") is removed at the end, also when it
// fails part-way; the token is revoked; the typed guideline is not saved.
// The audit log keeps the entries: it cannot be edited.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-sign-in"] = process.argv.slice(2);
const { REC_NAME: admin, REC_PASSWORD: password } = process.env;
if (!admin || !password) {
  console.error("Set REC_NAME and REC_PASSWORD to an admin's of this server.");
  process.exit(2);
}
const TOKEN = "nightly report";
const DEMO = "demo-viewer", DEMO_PASSWORD = "only for this recording";
const CURSOR = () => {
  addEventListener("DOMContentLoaded", () => {
    const d = document.createElement("div");
    d.style.cssText = "position:fixed;z-index:2147483647;left:-40px;top:-40px;width:18px;height:18px;margin:-9px 0 0 -9px;border-radius:50%;background:rgba(36,86,214,.35);border:2px solid rgba(36,86,214,.9);pointer-events:none;transition:left .05s linear,top .05s linear";
    document.body.appendChild(d);
    addEventListener("mousemove", (e) => { d.style.left = e.clientX + "px"; d.style.top = e.clientY + "px"; }, true);
  });
};
// The recording's account and token gone, whatever happened; an error when
// one could not be removed.
async function putBack(browser) {
  const ctx = await browser.newContext();
  const api = async (method, path) => {
    const r = await ctx.request.fetch(base + "/api" + path, { method });
    if (!r.ok()) throw new Error(`putting back: ${method} ${path} answered ${r.status()} ${await r.text()}`);
    return method === "GET" ? r.json() : null;
  };
  await signIn(ctx, base);
  // Each step is tried whatever became of the one before.
  const failed = [];
  const attempt = (step) => step().catch((e) => failed.push(e.message));
  await attempt(async () => {
    for (const t of (await api("GET", "/account/tokens")).tokens) if (t.name === TOKEN) await api("DELETE", `/account/tokens/${t.id}`);
  });
  await attempt(async () => {
    for (const a of (await api("GET", "/accounts")).accounts) if (a.name === DEMO) await api("DELETE", `/accounts/${a.id}`);
  });
  await attempt(() => api("DELETE", "/session"));
  await ctx.close();
  if (failed.length) throw new Error(failed.join("; "));
}
async function record(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light", recordVideo: { dir: out, size: { width: 1280, height: 800 } } });
  await ctx.addInitScript(CURSOR);
  const p = await ctx.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  // The wrong password and the ended session are answered 401 on purpose.
  p.on("console", (m) => { if (m.type() === "error" && !/status of 401|WebSocket/.test(m.text())) errors.push(m.text()); });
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
  const type = async (loc, text) => {
    await click(loc);
    await loc.pressSequentially(text, { delay: 35 });
    await pause(300);
  };
  const enter = async (name, secret) => {
    await type(p.locator("#sign-in-name"), name);
    await type(p.locator("#sign-in-password"), secret);
    await click(p.getByRole("button", { name: "Sign in" }));
  };

  await p.goto(base + "/costs");
  await p.waitForSelector("#sign-in-name");
  await pause(1200);
  await enter(admin, "not the password");
  await p.waitForSelector(".sign-in .error:not(:empty)");
  mark("a wrong password");
  await pause(1500);
  await type(p.locator("#sign-in-password"), password);
  await p.keyboard.press("Enter");
  await p.waitForSelector("h1:has-text('Costs')");
  mark("signed in, at the address opened first");
  await pause(1800);

  await click(p.locator("#nav a", { hasText: "Accounts" }));
  await p.waitForSelector(".acc-row");
  await pause(1000);
  await type(p.locator("#acc-name"), DEMO);
  await type(p.locator("#acc-password"), DEMO_PASSWORD);
  await click(p.getByRole("button", { name: "Add the account" }));
  await p.waitForSelector(`text=${DEMO} is added.`);
  mark("an account added for a viewer");
  await pause(1500);
  await click(p.getByRole("button", { name: "Sign out" }));
  await p.waitForSelector("#sign-in-name");
  await enter(DEMO, DEMO_PASSWORD);
  await p.waitForSelector("#nav a");
  await pause(800);
  await click(p.locator("#nav a", { hasText: "Settings" }));
  await p.waitForSelector(".gate-why");
  mark("what a viewer may not do is switched off, with the reason");
  await pause(2500);
  await click(p.getByRole("button", { name: "Sign out" }));
  await p.waitForSelector("#sign-in-name");
  await enter(admin, password);
  await p.waitForSelector("#nav a");

  await click(p.locator(".who-name"));
  await type(p.locator("#acc-token-name"), TOKEN);
  await click(p.getByRole("button", { name: "Make the token" }));
  await p.waitForSelector(".acc-token");
  // On screen for the recording: it is revoked right after.
  mark("a token, shown once");
  await pause(2200);
  await click(p.getByRole("button", { name: `Revoke ${TOKEN}` }));
  await click(p.getByRole("button", { name: "Revoke now" }));
  await p.waitForSelector(".acc-token", { state: "detached" });
  mark("revoked");
  await pause(1000);

  await click(p.locator("#nav a", { hasText: "Guidelines" }));
  await click(p.locator("main a[href*='react']").first());
  await p.waitForSelector("#gl-text:not([readonly])");
  const typed = "\n- Typed just before the session ended.";
  await click(p.locator("#gl-text"));
  await p.keyboard.press("Control+End");
  await p.locator("#gl-text").pressSequentially(typed, { delay: 30 });
  await pause(500);
  // The session ends on the server, as one that expired.
  await ctx.request.delete(base + "/api/session");
  await p.waitForSelector("dialog[open]");
  mark("the session ended: sign in again over the page");
  await pause(1800);
  await p.locator("#sign-in-password").pressSequentially(password, { delay: 35 });
  await p.keyboard.press("Enter");
  await p.waitForSelector("dialog", { state: "detached" });
  if (!(await p.inputValue("#gl-text")).endsWith(typed)) throw new Error("the typed text was lost");
  mark("back, the text still there");
  await pause(1800);
  await click(p.getByRole("button", { name: "Discard changes" }));

  await click(p.locator("#nav a", { hasText: "Accounts" }));
  const row = p.locator(".acc-row", { hasText: DEMO });
  await click(row.getByRole("button", { name: `Remove ${DEMO}` }));
  await click(row.locator(".acc-extra button.danger"));
  await p.waitForSelector(`text=${DEMO} is removed.`);
  await pause(800);
  await click(p.locator("#nav a", { hasText: "Audit log" }));
  await p.waitForSelector(".aud-entry");
  await pause(2000);
  await type(p.locator("#aud-about"), DEMO);
  await p.keyboard.press("Enter");
  await pause(2500);
  mark("the audit log, about that account");
  await click(p.getByRole("button", { name: "Sign out" }));
  await p.waitForSelector("#sign-in-name");
  await pause(1000);
  await ctx.close();
  if (errors.length) throw new Error("console errors: " + errors.join(" | "));
}
(async () => {
  const browser = await chromium.launch({ args: ["--no-proxy-server"] });
  // Both said when both fail: what went wrong first, and what is left behind.
  const failed = [];
  try {
    await record(browser).catch((e) => failed.push(e));
    await putBack(browser).catch((e) => failed.push(e));
  } finally {
    await browser.close();
  }
  if (failed.length) throw failed.length > 1 ? new AggregateError(failed, "the recording and putting back both failed") : failed[0];
})().catch((e) => {
  console.error(e);
  process.exit(1);
});
