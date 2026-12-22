// Who is signed in, and signing in. The server decides what a person may
// do, on every request (docs/api.md, "Signing in"); this only asks it who
// that is, shows it, and draws what a role may not use as switched off, with
// the reason.
//
// When a request finds the session over (401), the sign-in form opens over
// the page, which stays as it is with whatever was typed in it; once signed
// in, the request is sent again. There is no "return to" address to follow:
// the page was never left. When it is somebody else who signs in, or their
// role is another one now, the page is loaded anew for them and the request
// is not sent.

import { get, post, del, onUnauthorized } from "./api.js";
import { h, clear } from "./dom.js";

let drawn = null; // whom the page is drawn for: {id, name, role}; id null: no accounts yet
let me = { sign_in: false, account: null, role: "admin", notice: null };
const watchers = new Set();
const ROLES = ["viewer", "reviewer", "admin"];
const A_ROLE = { viewer: "a viewer", reviewer: "a reviewer", admin: "an admin" };

export const session = () => me;
export const signedOut = () => me.sign_in && !me.account;
export const may = (role) => ROLES.indexOf(me.role) >= ROLES.indexOf(role);
export const why = (role) => `Only ${role === "admin" ? "an admin" : "a reviewer or an admin"} can do this: you are ${A_ROLE[me.role] || "not signed in"}.`;

// The controls as they are when the role may use them; else inside a
// disabled fieldset, under the reason. (A disabled fieldset switches off
// everything in it, whatever the code around does to a single button.)
export function needs(role, ...nodes) {
  if (may(role)) return nodes;
  return h("fieldset", { class: "plain gate", disabled: true }, h("p", { class: "help gate-why" }, why(role)), nodes);
}

export function onSession(fn) {
  watchers.add(fn);
}

function now(s) {
  me = s;
  if (me.account || !me.sign_in) drawn = { id: me.account && me.account.id, name: me.account && me.account.name, role: me.role };
  for (const fn of watchers) fn(me);
}

export async function load() {
  now(await get("/session"));
  return me;
}

// Before any view's own "leave?" listener, so it comes first and can stop them.
let leaving = false;
window.addEventListener("beforeunload", (event) => {
  if (leaving) event.stopImmediatePropagation();
});

// After now(): is this still the page of the person and role in `before`? If
// not it is loaded anew, and which of the two changed is answered. What
// somebody else typed on it goes without the page's "leave?": it is not for
// the new person to keep.
function anew(before) {
  if (!before || (before.id === drawn.id && before.role === drawn.role)) return null;
  const person = before.id && before.id !== drawn.id;
  if (person) leaving = true;
  location.reload();
  return person ? "person" : "role";
}

// The form, for the first sign-in (in the page) and a later one (over it).
function form(done, hint) {
  const name = h("input", { id: "sign-in-name", name: "username", type: "text", autocomplete: "username", autocapitalize: "none", spellcheck: "false", required: true, maxlength: "64" });
  const password = h("input", { id: "sign-in-password", name: "password", type: "password", autocomplete: "current-password", required: true });
  const error = h("p", { class: "error", role: "alert" });
  const button = h("button", { type: "submit", class: "primary" }, "Sign in");
  if (hint) name.value = hint;
  async function submit(event) {
    event.preventDefault();
    if (button.disabled) return;
    button.disabled = true;
    error.textContent = "";
    try {
      await post("/session", { name: name.value, password: password.value });
      password.value = "";
      await load();
      done();
    } catch (e) {
      error.textContent = e.message;
      password.value = "";
      password.focus();
    }
    button.disabled = false;
  }
  return h("form", { class: "sign-in", method: "post", onsubmit: submit },
    h("div", { class: "field" }, h("label", { for: "sign-in-name" }, "Name"), name),
    h("div", { class: "field" }, h("label", { for: "sign-in-password" }, "Password"), password),
    error,
    h("div", { class: "actions" }, button));
}

// Draws the sign-in view into `main`; resolves once signed in.
export function signInView(main) {
  return new Promise((resolve) => {
    const f = form(resolve);
    clear(main).append(h("section", { class: "card sign-in-card" },
      h("h1", {}, "Sign in"), f,
      h("p", { class: "help" }, "No account, or the password forgotten? An admin of this server can help.")));
    f.querySelector("input").focus();
  });
}

let asking = null; // the promise of the form that is open
let dismissed = false;

// Opens the sign-in form over the page; true once the same person is back,
// with the same role.
export function askAgain() {
  if (asking) return asking;
  const before = drawn;
  now({ ...me, sign_in: true, account: null });
  dismissed = false;
  asking = new Promise((resolve) => {
    const dialog = h("dialog", { class: "sign-in-dialog", "aria-labelledby": "sign-in-title" });
    const close = (ok, later = !ok) => {
      asking = null;
      dismissed = later;
      dialog.close();
      dialog.remove();
      resolve(ok);
    };
    // The requests that wait are the page's: they go on only as the person
    // and role it was drawn for. For somebody else the form stays over the
    // page until it is gone, so nothing on it can be sent as them.
    const f = form(() => {
      const other = anew(before);
      if (other !== "person") close(!other, false);
    }, before && before.name);
    dialog.append(
      h("h2", { id: "sign-in-title" }, "Sign in again"),
      h("p", { class: "muted" }, "Your session has ended. What is on the page stays as it is."),
      f);
    f.querySelector(".actions").append(h("button", { type: "button", class: "secondary", onclick: () => close(false) }, "Not now"));
    dialog.addEventListener("cancel", (event) => {
      event.preventDefault();
      close(false);
    });
    document.body.append(dialog);
    dialog.showModal();
    [...f.querySelectorAll("input")].find((input) => !input.value)?.focus();
  });
  return asking;
}

// "Not now" is an answer: the page's own requests do not ask again, the
// button in the header does.
onUnauthorized(() => (dismissed ? Promise.resolve(false) : askAgain()));

// Before the live connection is made again: whether there is a session.
export async function stillSignedIn() {
  let s;
  try {
    s = await get("/session");
  } catch {
    return; // The server is away: connecting will say so.
  }
  if (s.sign_in && !s.account) {
    if (!dismissed) await askAgain();
    return;
  }
  dismissed = false;
  // Another tab may have signed in as somebody else.
  const before = drawn;
  now(s);
  anew(before);
}

export async function signOut() {
  await del("/session");
  location.assign("/");
}
