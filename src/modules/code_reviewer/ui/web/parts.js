// Small pieces both of the module's views use.

import { h } from "../../shell/dom.js";

export function money(usd) {
  return "$" + Number(usd).toFixed(usd < 0.1 ? 4 : 2);
}

export function when(iso) {
  return new Date(iso).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

export function statusBadge(status) {
  return h("span", { class: "badge status-" + status }, status);
}

export function field(id, label, control, help) {
  return h("div", { class: "field" }, h("label", { for: id }, label), control, help ? h("p", { class: "help" }, help) : null);
}

// A labelled on/off switch: a real checkbox, so it works from the keyboard.
// `change(on)` is awaited; when it fails the switch goes back.
export function toggle(id, label, on, change, help) {
  const input = h("input", { id, type: "checkbox", role: "switch", checked: on });
  const error = h("span", { class: "error small", role: "alert" });
  input.addEventListener("change", async () => {
    input.disabled = true;
    error.textContent = "";
    try {
      await change(input.checked);
    } catch (err) {
      input.checked = !input.checked;
      error.textContent = err.message;
    }
    input.disabled = false;
  });
  return h("div", { class: "toggle" },
    h("label", { class: "switch", for: id }, input, h("span", {}, label)),
    help ? h("p", { class: "help" }, help) : null,
    error);
}

// "owner/name #12", or null when the review is of no pull request.
export function pullLabel(r) {
  return r.pull ? `${r.pull.repo} #${r.pull.number}` : null;
}
