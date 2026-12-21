// The Settings page: how many reviews run at the same time, and which
// model the server uses. The limit is the server's (GET/PUT /api/settings);
// this page shows and sends it. The queue line follows "queue.changed"; the
// field follows "settings.changed" only while the person is not editing
// it. Leaving the field with the server's value in it ends the editing;
// leaving it with another value keeps the person's text and says it is not
// saved. The model is read-only: it is set where the server is started.

import { get, put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { fallback, listen } from "./live.js";

export function drawSettings(main) {
  const input = h("input", { id: "max-concurrent", type: "number", min: "1", max: "16", step: "1", inputmode: "numeric", "aria-describedby": "max-concurrent-help max-concurrent-unsaved max-concurrent-error" });
  const error = h("p", { id: "max-concurrent-error", class: "error", role: "alert" });
  const queue = h("p", { class: "muted", role: "status" }, "Loading…");
  const saved = h("span", { class: "muted", role: "status" });
  const unsaved = h("span", { id: "max-concurrent-unsaved", class: "help", role: "status" });
  let stopped = false;
  let edited = false;
  let server = null; // the last value from the server
  function fromServer(value) {
    server = value;
    if (!edited && document.activeElement !== input) input.value = value;
  }
  input.addEventListener("input", () => {
    edited = true;
    clear(unsaved);
  });
  input.addEventListener("blur", () => {
    clear(unsaved);
    if (server === null) return;
    if (!edited || Number(input.value) === server) {
      edited = false;
      input.value = server;
    } else {
      unsaved.append(`Not saved (the saved value is ${server}).`);
    }
  });
  const poll = fallback(() => load(), 5000, () => true);
  const model = h("p", {}, "Loading…");
  // Where the second look goes: shown so that it cannot be missed when
  // reviews run on a login and the checks leave the machine.
  const check = h("p", { id: "check-source" }, "");

  function show(s) {
    clear(queue).append(`${s.running} running, ${s.queued} waiting.`);
    // A queue event carries the counts only: the model line keeps what the
    // settings answer said.
    if (s.model_source) clear(model).append(`Reviews use ${s.model_source}.`);
    if (s.check_with) {
      clear(check).append(s.check_sent_to
        ? `The second look at each finding uses the decision model at ${s.check_sent_to}: the finding and the lines it points at are sent there. Set REVIEWER_CHECK_WITH=chat to keep everything on the chat model's provider.`
        : "The second look at each finding uses the chat model, on the same provider as the reviews.");
    }
  }

  async function save(event) {
    event.preventDefault();
    clear(error);
    clear(saved);
    try {
      const s = await put("/settings", { max_concurrent_reviews: Number(input.value) });
      edited = false;
      clear(unsaved);
      server = s.max_concurrent_reviews;
      input.value = server;
      show(s);
      saved.append("Saved.");
    } catch (err) {
      error.append(err.message);
    }
  }

  async function load() {
    try {
      const s = await get("/settings");
      if (stopped) return;
      fromServer(s.max_concurrent_reviews);
      show(s);
    } catch (err) {
      if (!stopped) clear(queue).append(h("span", { class: "error" }, err.message));
    }
    if (!stopped) poll.arm();
  }
  const unlisten = listen([
    ["queue.changed", show],
    ["settings.changed", (d) => fromServer(d.max_concurrent_reviews)],
    ["live.resync", () => load()],
    ["live.state", poll.state],
  ]);

  main.append(
    h("h1", {}, "Settings"),
    h("form", { class: "card", onsubmit: save },
      h("h2", {}, "Reviews"),
      h("div", { class: "field narrow" },
        h("label", { for: "max-concurrent" }, "Reviews running at the same time"),
        input,
        unsaved,
        h("p", { id: "max-concurrent-help", class: "help" }, "From 1 to 16. More than this wait in the queue and start as others finish."),
        error),
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Save"), saved),
      queue),
    h("section", { class: "card" },
      h("h2", {}, "Model"),
      model,
      check,
      h("p", { class: "help" }, "Set when the server starts (REVIEWER_PROVIDER, REVIEWER_MODEL, REVIEWER_CHECK_WITH). On a subscription's login, its usage limits can slow automatic reviews: the limit above is the control.")));
  load();
  return () => {
    stopped = true;
    poll.stop();
    unlisten();
  };
}
