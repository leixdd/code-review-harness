// The web shell: asks which modules are on, loads each one's entry, draws
// the navigation and routes between the modules' pages. It names no module.

import { get } from "./api.js";
import { h, clear } from "./dom.js";
import { allPages } from "./registry.js";

const main = document.getElementById("main");
const nav = document.getElementById("nav");
let leave = null;

function pageFor(path) {
  return allPages().find((p) => p.paths.some((prefix) => path === prefix || path.startsWith(prefix + "/")));
}

export function go(path) {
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
window.addEventListener("popstate", route);

async function start() {
  try {
    const { modules } = await get("/modules");
    const on = modules.filter((m) => m.enabled).sort((a, b) => a.order - b.order);
    for (const m of on) {
      const entry = await import(`/js/modules/${m.id}/index.js`);
      entry.default.setup(m);
    }
  } catch (e) {
    main.append(h("p", { class: "error" }, "The page could not start: " + e.message));
    return;
  }
  route();
}

start();
