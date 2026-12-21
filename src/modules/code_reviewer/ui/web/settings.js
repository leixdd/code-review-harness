// The Settings page: how many reviews run at the same time. The limit is
// the server's (GET/PUT /api/settings); this page shows and sends it.

import { get, put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";

export function drawSettings(main) {
  const input = h("input", { id: "max-concurrent", type: "number", min: "1", max: "16", step: "1", inputmode: "numeric", "aria-describedby": "max-concurrent-help max-concurrent-error" });
  const error = h("p", { id: "max-concurrent-error", class: "error", role: "alert" });
  const queue = h("p", { class: "muted", role: "status" }, "Loading…");
  const saved = h("span", { class: "muted", role: "status" });
  let timer = null;

  function show(s) {
    clear(queue).append(`${s.running} running, ${s.queued} waiting.`);
  }

  async function save(event) {
    event.preventDefault();
    clear(error);
    clear(saved);
    try {
      const s = await put("/settings", { max_concurrent_reviews: Number(input.value) });
      input.value = s.max_concurrent_reviews;
      show(s);
      saved.append("Saved.");
    } catch (err) {
      error.append(err.message);
    }
  }

  async function load(first) {
    try {
      const s = await get("/settings");
      if (first) input.value = s.max_concurrent_reviews;
      show(s);
    } catch (err) {
      clear(queue).append(h("span", { class: "error" }, err.message));
    }
    timer = setTimeout(() => load(false), 5000);
  }

  main.append(
    h("h1", {}, "Settings"),
    h("form", { class: "card", onsubmit: save },
      h("h2", {}, "Reviews"),
      h("div", { class: "field narrow" },
        h("label", { for: "max-concurrent" }, "Reviews running at the same time"),
        input,
        h("p", { id: "max-concurrent-help", class: "help" }, "From 1 to 16. More than this wait in the queue and start as others finish."),
        error),
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Save"), saved),
      queue));
  load(true);
  return () => clearTimeout(timer);
}
