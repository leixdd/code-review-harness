// A repository's own switch, a card on its page: whether what happens there
// is told. Which kinds go where is the Notifications page's.

import { put } from "../../shell/api.js";
import { clear, h } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";
import { follow } from "./live.js";

export function followSwitch(id, name, silent, saved, label) {
  const input = h("input", { id, type: "checkbox", role: "switch", checked: !silent });
  const error = h("span", { class: "error small", role: "alert" });
  input.addEventListener("change", async () => {
    input.disabled = true;
    error.textContent = "";
    try {
      const path = name.split("/").map(encodeURIComponent).join("/");
      saved(await put(`/notifications/repositories/${path}`, { silent: !input.checked }));
    } catch (e) {
      input.checked = !input.checked;
      error.textContent = e.message;
    }
    input.disabled = false;
  });
  return h("div", { class: "toggle" }, h("label", { class: "switch", for: id }, input, h("span", {}, label)), error);
}

export function repositoryCard(name) {
  const body = h("div", {});
  const el = h("section", { class: "card ntf-repository" }, h("h2", {}, "Notifications"), body);
  let shown = null;
  const live = follow("/notifications/repositories", (data) => {
    const own = data.repositories.find((r) => r.repository.toLowerCase() === name.toLowerCase());
    if (!own || shown === own.silent) return;
    shown = own.silent;
    clear(body).append(h("div", {},
      needs("admin", followSwitch("ntf-follow", own.repository, own.silent, (r) => {
        live.took();
        shown = r.silent;
      }, "Tell what happens in this repository")),
      h("p", { class: "help" }, "What is told, and where, is chosen under ", h("a", { href: "/notifications" }, "Notifications"), ". Nothing from while it was off is told later.")));
  }, (e) => {
    shown = null;
    clear(body).append(h("p", { class: "error" }, e.message));
  });
  return { el, stop: live.stop };
}
