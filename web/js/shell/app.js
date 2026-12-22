// The web shell: asks which modules are on, loads each one's entry, draws
// the navigation and routes between the modules' pages, places the modules'
// status widgets in the header and keeps the live connection to the server
// (live.js). It names no module. Where the server needs a sign-in, that comes
// first (session.js), and nothing else is loaded before it.

import { get } from "./api.js";
import { h, clear } from "./dom.js";
import { allPages, allStatus, on } from "./registry.js";
import { start as startLive } from "./live.js";
import { load, may, onSession, askAgain, signInView, signOut, signedOut, stillSignedIn, why } from "./session.js";

const main = document.getElementById("main");
const nav = document.getElementById("nav");
const now = document.getElementById("now");
const live = document.getElementById("live");
const who = document.getElementById("who");
let leave = null;
let shown = null; // the path and query the view on screen was drawn for
// Our place in the history (history.state.i), so a refused back or forward
// is undone by going the other way, never by adding an entry.
let index = 0;
let undoing = false;

function pageFor(path) {
  return allPages().find((p) => p.paths.some((prefix) => path === prefix || path.startsWith(prefix + "/")));
}

const here = () => location.pathname + location.search;
const placeOf = (state) => (state && typeof state.i === "number" ? state.i : 0);

// A view's leave function may carry stay(): true keeps the view (it asked
// the person, e.g. about unsaved text). Every navigation redraws the view,
// so every one asks: another path, another query, or the same address.
function staying() {
  return Boolean(leave && leave.stay && shown !== null && leave.stay());
}

export function go(path) {
  if (staying()) return;
  index += 1;
  history.pushState({ i: index }, "", path);
  route();
}

function route() {
  if (leave) leave();
  leave = null;
  const pages = allPages();
  let page = pageFor(location.pathname);
  if (!page && pages.length) {
    // The landing page is the first module's.
    history.replaceState({ i: index }, "", pages[0].paths[0]);
    page = pages[0];
  }
  clear(nav);
  for (const p of pages) {
    if (!p.nav || (p.role && !may(p.role))) continue;
    nav.append(h("a", { href: p.paths[0], class: p === page ? "current" : "", "aria-current": p === page ? "page" : null }, p.nav));
  }
  clear(main);
  if (!page) {
    main.append(h("p", { class: "muted" }, "No module is switched on."));
    return;
  }
  shown = here();
  if (page.role && !may(page.role)) {
    main.append(h("h1", {}, page.nav || "Not for your role"), h("p", { class: "notice" }, why(page.role)));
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
window.addEventListener("popstate", (event) => {
  if (undoing) {
    // The step back to the kept view's entry: nothing to draw.
    undoing = false;
    return;
  }
  const to = placeOf(event.state);
  if (staying()) {
    // Kept: go back to the view's own entry, by as many steps as were taken.
    undoing = index !== to;
    if (undoing) history.go(index - to);
    return;
  }
  index = to;
  route();
});

// "Live" while the page hears the server; "Reconnecting…" while not.
function liveState({ connected }) {
  live.textContent = connected ? "Live" : "Reconnecting…";
  live.className = connected ? "live on" : "live off";
  live.title = connected ? "Updates arrive as they happen." : "The page lost its live connection; it checks every few seconds until it is back.";
}

// "Signed in as ann (admin)" and Sign out; without accounts, that there is
// no sign-in.
function whoState(me) {
  clear(who);
  if (!me.sign_in) {
    who.append(h("a", { href: "/account", class: "who-name", title: me.notice }, "No sign-in"));
  } else if (me.account) {
    who.append(
      h("a", { href: "/account", class: "who-name", "aria-label": `Signed in as ${me.account.name}, ${me.account.role}: your account` }, me.account.name, h("span", { class: "muted" }, ` (${me.account.role})`)),
      h("button", { type: "button", class: "link", onclick: leaveAndSignOut }, "Sign out"));
  } else if (nav.childElementCount) {
    who.append(h("button", { type: "button", class: "link", onclick: () => askAgain() }, "Sign in"));
  }
}

async function leaveAndSignOut() {
  if (staying()) return;
  try {
    // Its unsaved text was asked about just now: the browser need not ask again.
    if (leave) leave();
    leave = null;
    await signOut();
  } catch (e) {
    clear(main).append(h("p", { class: "error" }, "You could not be signed out: " + e.message));
  }
}

async function start() {
  index = placeOf(history.state);
  history.replaceState({ ...(history.state || {}), i: index }, "");
  on("live.state", liveState);
  onSession(whoState);
  try {
    await load();
    if (signedOut()) await signInView(main);
    clear(main);
    live.textContent = "Connecting…";
    live.className = "live";
    startLive(stillSignedIn);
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
