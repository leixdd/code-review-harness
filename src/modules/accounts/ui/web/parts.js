// Small pieces the module's pages share.

import { h } from "../../shell/dom.js";

export const when = (t) => new Date(t).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });

export function field(id, label, control, help) {
  return h("div", { class: "field" }, h("label", { for: id }, label), control, help ? h("p", { class: "help" }, help) : null);
}

export function newPassword(id, min) {
  return h("input", { id, name: "new-password", type: "password", autocomplete: "new-password", required: true, minlength: String(min), maxlength: "200" });
}

export const passwordHelp = (min) => `At least ${min} characters: a few words you can remember are better than a short riddle.`;

// The name a password belongs to, for a password manager; not shown.
export const forManager = (name) => h("input", { type: "text", name: "username", autocomplete: "username", value: name, readonly: true, hidden: true });
