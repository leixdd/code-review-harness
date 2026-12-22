// The Audit log page, for admins: who did what, when, to what. Entries can
// be read and, by age, forgotten; nothing here or in the API changes one.

import { get, put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { field, when } from "./parts.js";

const HOW = { session: "", token: "with a token", open: "no sign-in", command: "on the server's machine", sign_in: "", automatic: "by itself" };

const SAID = { "sign_in.done": "Signed in", "sign_in.failed": "Sign-in failed", "sign_out.done": "Signed out", "sign_out.everywhere": "Signed out everywhere" };

// review.posted -> "Review posted"
const words = (action) => {
  if (SAID[action]) return SAID[action];
  const s = action.replace(/[._]/g, " ");
  return s[0].toUpperCase() + s.slice(1);
};

function whose(e) {
  if (e.how === "automatic") return "Automatic";
  if (e.actor) return e.actor;
  if (e.how === "sign_in") return "Not signed in";
  return e.how === "command" ? "Command" : "Not recorded";
}

function detail(e) {
  const at = /^https:\/\/\S+$/.test(e.detail) ? h("a", { href: e.detail, target: "_blank", rel: "noopener" }, e.detail) : e.detail;
  return e.detail ? h("p", { class: "muted small" }, at) : null;
}

export function drawAudit(main) {
  let stopped = false;
  let next = null;
  let asked = 0;
  const who = h("input", { id: "aud-who", type: "search", autocomplete: "off", spellcheck: "false", placeholder: "a name, or automatic" });
  const action = h("select", { id: "aud-action" }, h("option", { value: "" }, "Everything"));
  const about = h("input", { id: "aud-about", type: "search", autocomplete: "off", spellcheck: "false", placeholder: "a repository, a review's id" });
  const list = h("ul", { class: "aud-list" });
  const state = h("p", { class: "muted", role: "status" }, "Loading…");
  const more = h("button", { type: "button", class: "secondary", hidden: true, onclick: () => load(true) }, "Older entries");

  // What the list shows: older entries are of the same filter, whatever is
  // in the fields meanwhile.
  let shown = new URLSearchParams();
  async function load(older) {
    const mine = ++asked;
    if (!older) {
      shown = new URLSearchParams();
      for (const [k, el] of [["who", who], ["action", action], ["about", about]]) if (el.value.trim()) shown.set(k, el.value.trim());
    }
    const q = new URLSearchParams(shown);
    if (older && next) q.set("before", next);
    try {
      const d = await get("/audit?" + q);
      if (stopped || mine !== asked) return;
      if (action.options.length === 1) for (const a of d.actions) action.append(h("option", { value: a }, words(a)));
      if (!older) clear(list);
      for (const e of d.entries) {
        const how = e.how === "token" && e.token ? `with the token "${e.token}"` : HOW[e.how];
        list.append(h("li", { class: "aud-entry" },
          h("p", { class: "muted small" }, h("time", { datetime: e.at }, when(e.at))),
          h("p", {}, h("strong", {}, whose(e)), how ? h("span", { class: "muted small block" }, how) : null),
          h("div", {}, h("p", {}, words(e.action), e.target && e.target !== e.actor ? [": ", h("span", {}, e.target)] : null), detail(e), e.address ? h("p", { class: "muted small" }, "from " + e.address) : null)));
      }
      next = d.next;
      more.hidden = !next;
      list.hidden = !list.childElementCount;
      state.textContent = list.childElementCount ? "" : "No entry matches.";
    } catch (e) {
      if (!stopped) clear(state).append(h("span", { class: "error" }, e.message));
    }
  }

  const days = h("input", { id: "aud-days", type: "number", min: "30", max: "3650", step: "1", inputmode: "numeric", placeholder: "Keep everything" });
  const kept = h("span", { class: "muted", role: "status" });
  const keptError = h("p", { class: "error", role: "alert" });
  let now = null;
  async function keep(event) {
    event.preventDefault();
    keptError.textContent = kept.textContent = "";
    const n = days.value.trim() === "" ? null : Number(days.value);
    if (n !== null && (now === null || n < now) && !window.confirm(`Entries older than ${n} days are removed now and cannot be brought back. Go on?`)) return;
    try {
      const d = await put("/audit/retention", { keep_days: n });
      now = d.keep_days;
      kept.textContent = now === null ? "Saved: everything is kept." : d.removed === null ? "Saved. The older entries could not be removed now; the server tries again every hour." : `Saved. ${d.removed} older entr${d.removed === 1 ? "y" : "ies"} removed.`;
      load();
    } catch (e) {
      keptError.textContent = e.message;
    }
  }

  main.append(
    h("h1", {}, "Audit log"),
    h("form", { class: "card", role: "search", onsubmit: (event) => { event.preventDefault(); load(); } },
      h("div", { class: "fields" }, field("aud-who", "Who", who), field("aud-action", "What", action), field("aud-about", "About", about)),
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Filter"))),
    list,
    state,
    h("div", { class: "actions" }, more),
    h("form", { class: "card acc-extra", onsubmit: keep },
      h("h2", {}, "How long entries are kept"),
      h("div", { class: "field narrow" }, h("label", { for: "aud-days" }, "Days"), days, h("p", { class: "help" }, "At least 30. Empty: everything is kept. Entries about this setting are never removed.")),
      keptError,
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Save"), kept)));
  action.addEventListener("change", () => load());
  load();
  get("/audit/retention").then((d) => {
    now = d.keep_days;
    if (now !== null) days.value = now;
  }).catch((e) => {
    days.placeholder = "Not known";
    keptError.textContent = "How long entries are kept could not be read: " + e.message;
  });
  return () => {
    stopped = true;
  };
}
