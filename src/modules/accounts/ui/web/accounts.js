// The Accounts page, for admins: who may use the server, and as what. The
// server refuses to lose its last admin; its sentence is shown.

import { get, put, post, del } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { session } from "../../shell/session.js";
import { field, forManager, newPassword, passwordHelp, when } from "./parts.js";

const ROLES = [
  ["viewer", "Viewer: reads everything"],
  ["reviewer", "Reviewer: also starts and posts reviews, marks findings"],
  ["admin", "Admin: also changes settings, repositories, accounts"],
];
const roleOptions = (chosen, short) => ROLES.map(([id, label]) => h("option", { value: id, selected: id === chosen }, short ? id : label));

export function drawAccounts(main) {
  let stopped = false;
  let min = 12;
  const list = h("div", { class: "acc-list" }, h("p", { class: "muted" }, "Loading…"));
  const said = h("p", { class: "muted", role: "status" });

  async function load(focus) {
    try {
      const d = await get("/accounts");
      if (stopped) return;
      min = d.min_password;
      password.minLength = min;
      help.textContent = firstPassword();
      clear(list);
      if (d.notice) list.append(h("p", { class: "notice" }, "No account yet, so nobody signs in. " + d.notice));
      for (const a of d.accounts) list.append(row(a));
      if (focus) document.getElementById(focus)?.focus();
    } catch (e) {
      if (!stopped) clear(list).append(h("p", { class: "error" }, e.message));
    }
  }

  function row(a) {
    const mine = session().account && session().account.id === a.id;
    const extra = h("div", { class: "acc-extra" });
    const error = h("p", { class: "error", role: "alert" });
    const role = h("select", { id: "acc-role-" + a.id, "aria-label": `Role of ${a.name}` }, roleOptions(a.role, true));
    async function change(body, words, focus) {
      error.textContent = "";
      try {
        await put("/accounts/" + a.id, body);
        if (stopped) return;
        said.textContent = words;
        // One's own role changed: the page is another one now.
        if (mine) location.reload();
        else load(focus);
      } catch (e) {
        error.textContent = e.message;
        role.value = a.role;
      }
    }
    role.addEventListener("change", () => change({ role: role.value }, `${a.name} is now ${role.value}.`, role.id));
    const toggleId = "acc-toggle-" + a.id;

    function askPassword() {
      const p = newPassword("acc-reset-" + a.id, min);
      clear(extra).append(h("form", { method: "post", onsubmit: (event) => { event.preventDefault(); change({ password: p.value }, `${a.name} has a new password; their sessions and tokens have ended.`, "acc-pass-" + a.id); } },
        forManager(a.name),
        field(p.id, `New password for ${a.name}`, p, passwordHelp(min) + " Tell it to them yourself, and ask them to change it."),
        h("div", { class: "actions" },
          h("button", { type: "submit", class: "primary small-button" }, "Set the password"),
          h("button", { type: "button", class: "secondary small-button", onclick: () => clear(extra) }, "Cancel"))));
      p.focus();
    }
    function askRemove() {
      clear(extra).append(
        h("p", {}, `Remove ${a.name}? Their sessions and tokens end; the audit log keeps the name.`),
        h("div", { class: "actions" },
          h("button", { type: "button", class: "secondary danger small-button", onclick: remove }, "Remove"),
          h("button", { type: "button", class: "secondary small-button", onclick: () => clear(extra) }, "Keep")));
      extra.querySelector("button").focus();
    }
    async function remove() {
      error.textContent = "";
      try {
        await del("/accounts/" + a.id);
        // One's own: the sign-in went with it.
        if (mine) return location.reload();
        said.textContent = `${a.name} is removed.`;
        load("acc-name");
      } catch (e) {
        clear(extra);
        error.textContent = e.message;
      }
    }
    return h("article", { class: "card acc-row" },
      h("div", { class: "acc-head" },
        h("span", { class: "acc-name" }, a.name),
        h("span", { class: "badge" }, a.role),
        mine ? h("span", { class: "badge muted" }, "you") : null,
        a.enabled ? null : h("span", { class: "badge status-failed" }, "disabled")),
      h("p", { class: "muted small" }, `${a.last_signed_in_at ? "Last signed in " + when(a.last_signed_in_at) : "Never signed in"}. ${a.sessions} session${a.sessions === 1 ? "" : "s"}, ${a.tokens} token${a.tokens === 1 ? "" : "s"}. Added ${when(a.created_at)}.`),
      h("div", { class: "actions" },
        role,
        mine ? h("a", { href: "/account" }, "Change your password") : h("button", { type: "button", id: "acc-pass-" + a.id, class: "secondary small-button", onclick: askPassword, "aria-label": `New password for ${a.name}` }, "New password"),
        h("button", { type: "button", id: toggleId, class: "secondary small-button", "aria-label": `${a.enabled ? "Disable" : "Enable"} ${a.name}`, onclick: () => change({ enabled: !a.enabled }, a.enabled ? `${a.name} is disabled; their sessions and tokens have ended.` : `${a.name} is enabled.`, toggleId) }, a.enabled ? "Disable" : "Enable"),
        h("button", { type: "button", class: "secondary danger small-button", "aria-label": `Remove ${a.name}`, onclick: askRemove }, "Remove")),
      error,
      extra);
  }

  const name = h("input", { id: "acc-name", name: "new-account", type: "text", required: true, maxlength: "64", autocomplete: "off", autocapitalize: "none", spellcheck: "false" });
  const role = h("select", { id: "acc-role" }, roleOptions("viewer"));
  const password = newPassword("acc-password", min);
  const firstPassword = () => passwordHelp(min) + " Tell it to them yourself, and ask them to change it.";
  const help = h("span", {}, firstPassword());
  const addError = h("p", { class: "error", role: "alert" });
  async function add(event) {
    event.preventDefault();
    addError.textContent = "";
    try {
      const a = await post("/accounts", { name: name.value, role: role.value, password: password.value });
      name.value = password.value = "";
      said.textContent = `${a.name} is added.`;
      load("acc-name");
    } catch (e) {
      addError.textContent = e.message;
    }
  }

  main.append(
    h("h1", {}, "Accounts"),
    said,
    list,
    session().sign_in ? h("form", { class: "card", method: "post", onsubmit: add },
      h("h2", {}, "Add an account"),
      h("div", { class: "fields" },
        field("acc-name", "Name", name, "Letters, digits and . _ - @ +"),
        field("acc-role", "Role", role)),
      field("acc-password", "First password", password, help),
      addError,
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Add the account"))) : null);
  load();
  return () => {
    stopped = true;
  };
}
