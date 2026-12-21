// The Settings page: how many reviews run at the same time. The limit is
// the server's (GET/PUT /api/settings); this page shows and sends it. The
// queue line follows "queue.changed"; the field follows "settings.changed"
// only while the person is not editing it.

import { get, put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { fallback, listen } from "./live.js";

export function drawSettings(main) {
  const input = h("input", { id: "max-concurrent", type: "number", min: "1", max: "16", step: "1", inputmode: "numeric", "aria-describedby": "max-concurrent-help max-concurrent-error" });
  const error = h("p", { id: "max-concurrent-error", class: "error", role: "alert" });
  const queue = h("p", { class: "muted", role: "status" }, "Loading…");
  const saved = h("span", { class: "muted", role: "status" });
  let stopped = false;
  let edited = false;
  input.addEventListener("input", () => (edited = true));
  const poll = fallback(() => load(false), 5000, () => true);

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
      edited = false;
      show(s);
      saved.append("Saved.");
    } catch (err) {
      error.append(err.message);
    }
  }

  async function load(first) {
    try {
      const s = await get("/settings");
      if (stopped) return;
      if (first) input.value = s.max_concurrent_reviews;
      show(s);
    } catch (err) {
      if (!stopped) clear(queue).append(h("span", { class: "error" }, err.message));
    }
    if (!stopped) poll.arm();
  }
  const unlisten = listen([
    ["queue.changed", show],
    ["settings.changed", (d) => {
      if (!edited && document.activeElement !== input) input.value = d.max_concurrent_reviews;
    }],
    ["live.resync", () => load(false)],
    ["live.state", poll.state],
  ]);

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
  return () => {
    stopped = true;
    poll.stop();
    unlisten();
  };
}
