// The web shell: asks which modules are on, loads each one's entry, draws
// the navigation and routes between the modules' pages, places the modules'
// status widgets in the header and keeps the live connection to the server
// (live.js). It names no module.

import { get } from "./api.js";
import { h, clear } from "./dom.js";
import { allPages, allStatus, on } from "./registry.js";
import { start as startLive } from "./live.js";

const main = document.getElementById("main");
const nav = document.getElementById("nav");
const now = document.getElementById("now");
const live = document.getElementById("live");
let leave = null;
let shown = null;

function pageFor(path) {
  return allPages().find((p) => p.paths.some((prefix) => path === prefix || path.startsWith(prefix + "/")));
}

// A view's leave function may carry stay(): true keeps the view (it asked
// the person, e.g. about unsaved text).
function staying(path) {
  return Boolean(leave && leave.stay && shown !== null && path !== shown && leave.stay());
}

export function go(path) {
  if (staying(new URL(path, location.origin).pathname)) return;
  history.pushState(null, "", path);
  route();
}

function route() {
  if (leave) leave();
  leave = null;
  const pages = allPages();
  let page = pageFor(location.pathname);
  if (!page && pages.length) {
    // The landing page is the first module's.
    history.replaceState(null, "", pages[0].paths[0]);
    page = pages[0];
  }
  clear(nav);
  for (const p of pages) {
    nav.append(h("a", { href: p.paths[0], class: p === page ? "current" : "", "aria-current": p === page ? "page" : null }, p.nav));
  }
  clear(main);
  if (!page) {
    main.append(h("p", { class: "muted" }, "No module is switched on."));
    return;
  }
  shown = location.pathname;
  leave = page.draw(main, location.pathname, go) || null;
  main.focus();
}

// Links inside the page navigate without a reload.
document.addEventListener("click", (event) => {
  const a = event.target.closest && event.target.closest("a[href]");
  if (!a || a.origin !== location.origin || a.target || event.metaKey || event.ctrlKey || a.hasAttribute("download")) return;
  if (a.pathname.startsWith("/api/")) return;
  event.preventDefault();
  go(a.pathname + a.search);
});
window.addEventListener("popstate", () => {
  // Kept: the address goes back to the view.
  if (staying(location.pathname)) history.pushState(null, "", shown);
  else route();
});

// "Live" while the page hears the server; "Reconnecting…" while not.
function liveState({ connected }) {
  live.textContent = connected ? "Live" : "Reconnecting…";
  live.className = connected ? "live on" : "live off";
  live.title = connected ? "Updates arrive as they happen." : "The page lost its live connection; it checks every few seconds until it is back.";
}

async function start() {
  on("live.state", liveState);
  live.textContent = "Connecting…";
  live.className = "live";
  startLive();
  try {
    const { modules } = await get("/modules");
    const enabled = modules.filter((m) => m.enabled).sort((a, b) => a.order - b.order);
    for (const m of enabled) {
      const entry = await import(`/js/modules/${m.id}/index.js`);
      entry.default.setup(m);
    }
  } catch (e) {
    main.append(h("p", { class: "error" }, "The page could not start: " + e.message));
    return;
  }
  for (const widget of allStatus()) {
    try {
      const node = widget();
      if (node) now.append(node);
    } catch (e) {
      console.error(e);
    }
  }
  route();
}

start();
