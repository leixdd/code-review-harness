// Records the Guidelines page on a real server: the default files and the
// repositories, the React file edited and saved (the page saying it differs
// from the built-in), the list following the change, the preview of what
// the reviewer will be told for React, an empty OWASP file refused, leaving
// with unsaved text asked about, the React file back to the built-in, and
// guidelines stored for a repository. Same style as rec-insights.js
// (visible cursor, paced clicks).
//
//   node rec-guidelines.js <base> <outdir> [owner/name]
//
// No model is called. The repository is the first one listed when none is
// given (it may be left out: that part is then skipped). What the recording
// changes is put back at the end, also when it fails part-way: the React
// override and the repository's stored guidelines are as they were.
const { chromium } = require("playwright");
const signIn = require("./sign-in.js");
const [base = "http://127.0.0.1:8090", out = "rec-guidelines", given] = process.argv.slice(2);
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
  p.on("console", (m) => { if (m.type() === "error" && !m.text().includes("status of 400")) errors.push(m.text()); });
  const t0 = Date.now();
  const mark = (what) => console.log(((Date.now() - t0) / 1000).toFixed(1).padStart(6), what);
  const pause = (ms) => p.waitForTimeout(ms);
  // Every call must succeed: a snapshot or a put-back that fails stops the
  // recording with the server's sentence, never silently.
  const api = async (method, path, data) => {
    const r = await p.request.fetch(`${base}/api${path}`, { method, data });
    if (!r.ok()) throw new Error(`${method} ${path}: ${r.status()} ${await r.text()}`);
    return r.json();
  };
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

  // What is put back at the end (the API answers a repository with nothing
  // stored as text null, not 404). If it cannot be read nothing is changed.
  let react, repo, repoBefore;
  try {
    react = await api("GET", "/guidelines/defaults/react");
    const list = await api("GET", "/guidelines");
    repo = given || (list.repositories[0] && list.repositories[0].repository);
    repoBefore = repo ? await api("GET", `/guidelines/repositories/${repo}`) : null;
  } catch (e) {
    await ctx.close();
    await browser.close();
    throw e;
  }
  // Each put-back is tried on its own; any that fails is said and the run fails.
  const restore = async () => {
    const failed = [];
    const step = async (what, f) => {
      try {
        await f();
      } catch (e) {
        failed.push(`${what}: ${e.message}`);
      }
    };
    await step("the React file", () => (react.text !== null ? api("PUT", "/guidelines/defaults/react", { text: react.text }) : api("DELETE", "/guidelines/defaults/react")));
    if (repo) {
      await step(repo, () => (repoBefore.text !== null ? api("PUT", `/guidelines/repositories/${repo}`, { text: repoBefore.text }) : api("DELETE", `/guidelines/repositories/${repo}`)));
    }
    if (failed.length) throw new Error("Could not put back " + failed.join("; "));
  };

  try {
    mark("the list");
    await p.goto(base + "/guidelines");
    await p.waitForSelector("a.row");
    await pause(2000);
    await p.mouse.wheel(0, 500);
    await pause(1500);
    await p.mouse.wheel(0, -500);
    await pause(800);

    mark("React edited and saved");
    await click(p.locator("a.row", { hasText: "React" }));
    await p.waitForFunction(() => { const t = document.querySelector("#gl-text"); return t && t.value.length > 0; });
    await pause(1500);
    await click(p.locator("#gl-text"));
    await p.keyboard.press("Control+End");
    await p.keyboard.type("\n- Server components that call a client-only hook.", { delay: 35 });
    await pause(1200);
    await click(p.locator("button", { hasText: "Save" }));
    await p.waitForSelector("text=Saved. Reviews started from now on use it.");
    await pause(1800);
    await click(p.locator("summary", { hasText: "The built-in text" }));
    await pause(1500);

    mark("the list follows");
    await click(p.locator("a", { hasText: "← Guidelines" }));
    await p.waitForSelector("a.row >> text=Edited here");
    await pause(1500);

    mark("the preview for React");
    const box = p.locator("#gl-stack-react");
    await box.scrollIntoViewIfNeeded();
    await click(box);
    await click(p.locator("button", { hasText: "Show what the reviewer will be told" }));
    await p.waitForSelector(".gl-preview-out h3 + pre");
    await pause(800);
    const found = p.locator(".gl-preview-out h3 + pre");
    await found.evaluate((el) => {
      el.scrollIntoView({ behavior: "smooth", block: "start" });
      const at = el.textContent.indexOf("React:");
      el.scrollTop = Math.max(0, (at / el.textContent.length) * el.scrollHeight - 60);
    });
    await pause(3000);

    mark("an empty OWASP file refused");
    await p.goto(base + "/guidelines/defaults/owasp");
    await p.waitForFunction(() => { const t = document.querySelector("#gl-text"); return t && t.value.length > 0; });
    await pause(1000);
    await click(p.locator("#gl-text"));
    await p.keyboard.press("Control+a");
    await p.keyboard.press("Delete");
    await pause(800);
    await click(p.locator("button", { hasText: "Save" }));
    await p.waitForSelector("[role=alert]:has-text('cannot be switched off')");
    await pause(2500);

    mark("leaving with unsaved text asks");
    p.once("dialog", async (d) => { await pause(1200); await d.dismiss(); });
    await click(p.locator("nav a", { hasText: "Guidelines" }));
    await pause(1500);
    await click(p.locator("button", { hasText: "Discard changes" }));
    await pause(1200);

    mark("React back to the built-in");
    await p.goto(base + "/guidelines/defaults/react");
    await p.waitForFunction(() => { const t = document.querySelector("#gl-text"); return t && t.value.length > 0; });
    await pause(1000);
    p.once("dialog", async (d) => { await pause(1000); await d.accept(); });
    await click(p.locator("button", { hasText: "Back to the built-in" }));
    await p.waitForSelector("text=Back to the built-in text for reviews started from now on.");
    await pause(2000);

    if (repo) {
      mark(`guidelines stored for ${repo}`);
      const [owner, name] = repo.split("/");
      await p.goto(`${base}/guidelines/repositories/${owner}/${name}`);
      await p.waitForSelector("#gl-text");
      await pause(1200);
      await click(p.locator("#gl-text"));
      await p.keyboard.press("Control+a");
      await p.keyboard.type("- Every query goes through the db/ helpers; report raw SQL.\n- Money is in cents (integers).", { delay: 30 });
      await pause(800);
      await click(p.locator("button", { hasText: "Save" }));
      await p.waitForSelector("text=Saved. Reviews started from now on use it.");
      await pause(2000);
      await click(p.locator("a", { hasText: "← Guidelines" }));
      await p.waitForSelector("a.row");
      await pause(2000);
    }
    mark(errors.length ? `console errors: ${errors.join(" | ")}` : "no console errors");
  } finally {
    try {
      await restore();
    } finally {
      // The video is finished and the browser closed whatever happened above.
      await ctx.close();
      await browser.close();
    }
  }
  if (errors.length) process.exit(1);
})();
