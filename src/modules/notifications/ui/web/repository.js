// A repository's own switch, a card on its page: whether what happens there
// is told. Which kinds go where is the Notifications page's.

import { put } from "../../shell/api.js";
import { clear, h } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";
import { follow } from "./live.js";

// `show` sets it to what the server says, but never while it is being saved;
// `saved` is called after each try, with what was stored or nothing. The
// element stays the same, so focus and an error stay with it.
export function followSwitch(id, name, silent, saved, label) {
  const input = h("input", { id, type: "checkbox", role: "switch", checked: !silent });
  const error = h("span", { class: "error small", role: "alert" });
  let saving = false;
  input.addEventListener("change", async () => {
    const focused = document.activeElement === input;
    saving = true;
    input.disabled = true;
    error.textContent = "";
    let stored;
    try {
      const path = name.split("/").map(encodeURIComponent).join("/");
      stored = await put(`/notifications/repositories/${path}`, { silent: !input.checked });
    } catch (e) {
      input.checked = !input.checked;
      error.textContent = e.message;
    }
    saving = false;
    input.disabled = false;
    // Focus leaves what is disabled; it comes back unless it went elsewhere.
    if (focused && (!document.activeElement || document.activeElement === document.body)) input.focus();
    saved(stored);
  });
  return {
    el: h("div", { class: "toggle" }, h("label", { class: "switch", for: id }, input, h("span", {}, label)), error),
    show(is) {
      if (!saving) input.checked = !is;
    },
  };
}

export function repositoryCard(name) {
  const body = h("div", {});
  const el = h("section", { class: "card ntf-repository" }, h("h2", {}, "Notifications"), body);
  let row = null;
  const live = follow("/notifications/repositories", (data) => {
    const own = data.repositories.find((r) => r.repository.toLowerCase() === name.toLowerCase());
    if (!own) return;
    if (row) {
      row.show(own.silent);
      return;
    }
    row = followSwitch("ntf-follow", own.repository, own.silent, () => {
      live.took();
      live.load();
    }, "Tell what happens in this repository");
    clear(body).append(h("div", {},
      needs("admin", row.el),
      h("p", { class: "help" }, "What is told, and where, is chosen under ", h("a", { href: "/notifications" }, "Notifications"), ". Nothing from while it was off is told later.")));
  }, (e) => {
    // A switch that is there stays: the next answer sets it.
    if (!row) clear(body).append(h("p", { class: "error" }, e.message));
  });
  return { el, stop: live.stop };
}
