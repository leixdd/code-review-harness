// One's own account: the password, and the API tokens scripts and other
// programs sign in with. A new token is shown once, here, and nowhere again.

import { get, put, post, del } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { load as loadSession, session, signedOut, askAgain } from "../../shell/session.js";
import { field, forManager, newPassword, passwordHelp, when } from "./parts.js";

export function drawAccount(main) {
  const title = h("h1", {}, "Your account");
  if (!session().sign_in) {
    main.append(title, h("section", { class: "card" }, h("h2", {}, "No sign-in"), h("p", {}, session().notice), h("p", { class: "muted" }, "Once there is an account, everyone signs in, on this machine too.")));
    return null;
  }
  let stopped = false;
  const about = h("p", { class: "muted" }, "Loading…");
  const body = h("div", { class: "acc-page" });
  main.append(title, about, body);

  get("/account").then((a) => {
    if (stopped) return;
    clear(about).append(`${a.name}, ${a.role}. ${a.sessions} open session${a.sessions === 1 ? "" : "s"}. Password last changed ${when(a.password_changed_at)}.`);
    body.append(passwordCard(a), tokensCard(() => stopped), sessionsCard());
  }).catch((e) => clear(about).append(h("span", { class: "error" }, e.message)));

  return () => {
    stopped = true;
  };
}

function passwordCard(a) {
  const current = h("input", { id: "acc-current", name: "current-password", type: "password", autocomplete: "current-password", required: true });
  const next = newPassword("acc-new", a.min_password);
  const again = h("input", { id: "acc-again", name: "new-password-again", type: "password", autocomplete: "new-password", required: true });
  const error = h("p", { class: "error", role: "alert" });
  const done = h("span", { class: "muted", role: "status" });
  async function save(event) {
    event.preventDefault();
    error.textContent = done.textContent = "";
    if (next.value !== again.value) {
      error.textContent = "The two new passwords are not the same.";
      again.focus();
      return;
    }
    try {
      await put("/account/password", { current: current.value, new: next.value });
      current.value = next.value = again.value = "";
      done.textContent = "Changed. Your other sessions and all your tokens have ended.";
      document.dispatchEvent(new Event("accounts.tokens"));
    } catch (e) {
      error.textContent = e.message;
    }
  }
  return h("form", { class: "card", method: "post", onsubmit: save },
    h("h2", {}, "Password"),
    forManager(a.name),
    h("div", { class: "fields" },
      field("acc-current", "Current password", current),
      field("acc-new", "New password", next, passwordHelp(a.min_password)),
      field("acc-again", "New password again", again)),
    h("p", { class: "help" }, "Changing it signs you out everywhere else and ends all your API tokens."),
    error,
    h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Change the password"), done));
}

function tokensCard(gone) {
  const list = h("div", { class: "list" }, h("p", { class: "muted" }, "Loading…"));
  const shown = h("div", { role: "status" });
  const name = h("input", { id: "acc-token-name", type: "text", required: true, maxlength: "80", autocomplete: "off", placeholder: "nightly script" });
  const days = h("select", { id: "acc-token-days" },
    ["30", "90", "365"].map((d) => h("option", { value: d }, `${d} days`)), h("option", { value: "" }, "Does not expire"));
  days.value = "90";
  const error = h("p", { class: "error", role: "alert" });

  async function load() {
    try {
      const { tokens } = await get("/account/tokens");
      if (gone()) return;
      clear(list);
      if (!tokens.length) list.append(h("p", { class: "muted" }, "No tokens."));
      for (const t of tokens) list.append(row(t));
    } catch (e) {
      clear(list).append(h("p", { class: "error" }, e.message));
    }
  }
  function row(t) {
    const act = h("span", { class: "actions" });
    const first = () => clear(act).append(h("button", { type: "button", class: "secondary small-button", "aria-label": `Revoke ${t.name}`, onclick: ask }, "Revoke"));
    function ask() {
      clear(act).append(
        h("button", { type: "button", class: "secondary danger small-button", onclick: revoke }, "Revoke now"),
        h("button", { type: "button", class: "secondary small-button", onclick: () => { first(); act.querySelector("button").focus(); } }, "Keep"));
      act.querySelector("button").focus();
    }
    async function revoke() {
      try {
        await del("/account/tokens/" + t.id);
        clear(shown);
        await load();
        name.focus();
      } catch (e) {
        clear(act).append(h("span", { class: "error" }, e.message));
      }
    }
    first();
    return h("div", { class: "row" },
      h("span", { class: "grow" }, h("strong", {}, t.name), " ", t.expired ? h("span", { class: "badge status-failed" }, "expired") : null,
        h("span", { class: "muted small block" }, `Made ${when(t.created_at)}, ${t.expires_at ? (t.expired ? "expired " : "expires ") + when(t.expires_at) : "does not expire"}, ${t.last_used_at ? "last used " + when(t.last_used_at) : "never used"}.`)),
      act);
  }
  async function make(event) {
    event.preventDefault();
    error.textContent = "";
    clear(shown);
    try {
      const t = await post("/account/tokens", { name: name.value, expires_in_days: days.value ? Number(days.value) : null });
      name.value = "";
      const copied = h("span", { class: "muted", role: "status" });
      const copy = h("button", { type: "button", class: "secondary small-button", onclick: async () => {
        try {
          await navigator.clipboard.writeText(t.token);
          copied.textContent = "Copied.";
        } catch {
          copied.textContent = "Select it and copy it by hand.";
        }
      } }, "Copy");
      shown.append(h("div", { class: "notice" },
        h("p", {}, h("strong", {}, `The token "${t.name}", shown this once: `), "copy it now."),
        h("code", { class: "acc-token" }, t.token),
        h("p", { class: "help" }, "Send it as the header Authorization: Bearer <token>. It can do what you can do, except make tokens."),
        h("div", { class: "actions" }, copy, copied)));
      load();
    } catch (e) {
      error.textContent = e.message;
    }
  }
  const reload = () => (gone() ? document.removeEventListener("accounts.tokens", reload) : load());
  document.addEventListener("accounts.tokens", reload);
  load();
  return h("section", { class: "card" },
    h("h2", {}, "API tokens"),
    h("p", { class: "help" }, "For scripts and other programs, in place of your password."),
    list,
    shown,
    h("form", { onsubmit: make },
      h("h3", {}, "New token"),
      h("div", { class: "fields" }, field("acc-token-name", "What uses it", name), field("acc-token-days", "Ends after", days)),
      error,
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Make the token"))));
}

function sessionsCard() {
  const error = h("p", { class: "error", role: "alert" });
  async function everywhere() {
    try {
      await del("/account/sessions");
      await loadSession();
      if (signedOut()) await askAgain();
    } catch (e) {
      error.textContent = e.message;
    }
  }
  return h("section", { class: "card" },
    h("h2", {}, "Sessions"),
    h("p", { class: "help" }, "Signs you out in every browser, this one too. Your API tokens go on working."),
    error,
    h("div", { class: "actions" }, h("button", { type: "button", class: "secondary", onclick: everywhere }, "Sign out everywhere")));
}
