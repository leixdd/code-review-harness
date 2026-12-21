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
