// The Settings page: how many reviews run at the same time, where the
// packages a change adds are looked up for known vulnerabilities, and which
// model the server uses. The sources' checkboxes are drawn once from the
// server's list and only ticked from the server while the person has not
// changed them since the last save. The limit is the server's (GET/PUT /api/settings);
// this page shows and sends it. The queue line follows "queue.changed"; the
// field follows "settings.changed" only while the person is not editing
// it. Leaving the field with the server's value in it ends the editing;
// leaving it with another value keeps the person's text and says it is not
// saved. The models per job are their own card (models-per-job.js): set in
// the server's environment, or saved here where the environment sets nothing.
// So are the subscription's limits (limits.js).
// GitHub's webhooks are a card of their own too (webhooks.js), read only.

import { get, put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";
import { fallback, listen } from "./live.js";
import { ceilingForm } from "./ceiling.js";
import { modelsPerJob } from "./models-per-job.js";
import { limitsCard } from "./limits.js";
import { webhooksCard } from "./webhooks.js";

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

  // Known vulnerabilities: a checkbox per source the server knows.
  const sourcesBox = h("div", {}, "Loading…");
  const sourcesError = h("p", { class: "error", role: "alert" });
  const sourcesSaved = h("span", { class: "muted", role: "status" });
  const sourcesUnsaved = h("span", { class: "help", role: "status" });
  const boxes = new Map();
  // Disabled until the server's list has been drawn: a list that was never
  // loaded is never sent (an empty one would switch the check off).
  const sourcesSave = h("button", { type: "submit", class: "primary", disabled: true }, "Save");
  let sourcesEdited = false;
  let sourcesServer = null; // the ids on, as the server last said
  function sourcesFromServer(known, on) {
    if (Array.isArray(on)) sourcesServer = on;
    if (!boxes.size && Array.isArray(known)) {
      clear(sourcesBox);
      for (const src of known) {
        const id = "vuln-source-" + src.id;
        const box = h("input", { id, type: "checkbox", "aria-describedby": id + "-about" });
        box.addEventListener("change", () => {
          sourcesEdited = true;
          clear(sourcesSaved);
          clear(sourcesUnsaved).append("Not saved.");
        });
        boxes.set(src.id, box);
        sourcesBox.append(h("div", { class: "field" },
          h("label", { class: "switch", for: id }, box, h("span", {}, src.name)),
          h("p", { id: id + "-about", class: "help" }, src.about)));
      }
    }
    if (boxes.size && sourcesServer) sourcesSave.disabled = false;
    if (!sourcesEdited && sourcesServer) for (const [id, box] of boxes) box.checked = sourcesServer.includes(id);
  }
  async function saveSources(event) {
    event.preventDefault();
    clear(sourcesError);
    clear(sourcesSaved);
    if (!boxes.size || !sourcesServer) return;
    const on = [...boxes].filter(([, box]) => box.checked).map(([id]) => id);
    try {
      const s = await put("/settings", { vulnerability_sources: on });
      sourcesEdited = false;
      clear(sourcesUnsaved);
      sourcesFromServer(s.known_vulnerability_sources, s.vulnerability_sources);
      show(s);
      sourcesSaved.append(s.vulnerability_sources.length ? "Saved." : "Saved: the check is off.");
    } catch (err) {
      sourcesError.append(err.message);
    }
  }
  const model = h("p", {}, "Loading…");
  // Where the second look goes: shown so that it cannot be missed when
  // reviews run on a login and the checks leave the machine.
  const check = h("p", { id: "check-source" }, "");

  const jobs = modelsPerJob((s) => show(s));
  const ceiling = ceilingForm((s) => show(s));
  const limits = limitsCard((s) => show(s));
  const webhooks = webhooksCard();
  let refreshes = 0; // the settings.changed refreshes asked for so far

  function show(s) {
    clear(queue).append(`${s.running} running, ${s.queued} waiting.`);
    if (s.job_models) jobs.show(s.job_models);
    if (s.ceiling) ceiling.show(s.ceiling);
    if (s.limits) limits.show(s);
    // A queue event carries the counts only: the model line keeps what the
    // settings answer said.
    if (s.model_source) clear(model).append(`Reviews use ${s.model_source}.`, s.models ? h("span", { class: "block muted" }, `Per job: ${s.models}.`) : "");
    if (s.check_with) {
      clear(check).append(s.check_sent_to
        ? `The second look at each finding is sent to ${s.check_sent_to} (${s.check_source.replace(/^second look: /, "")}): the finding and the lines it points at go there. Choose chat for the second look below (or set REVIEWER_CHECK_WITH=chat) to keep everything on the review's provider.`
        : `The second look at each finding uses ${s.check_source.replace(/^second look: /, "")}.`);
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
      sourcesFromServer(s.known_vulnerability_sources, s.vulnerability_sources);
      show(s);
    } catch (err) {
      if (!stopped) clear(queue).append(h("span", { class: "error" }, err.message));
    }
    if (!stopped) poll.arm();
  }
  // The settings again; only the newest answer is shown, so a slow older
  // one never lands last.
  function again() {
    const asked = ++refreshes;
    get("/settings").then(
      (s) => { if (!stopped && asked === refreshes) show(s); },
      (err) => { if (!stopped && asked === refreshes) clear(queue).append(h("span", { class: "error" }, err.message)); });
  }
  const unlisten = listen([
    ["queue.changed", show],
    ["settings.changed", (d) => {
      fromServer(d.max_concurrent_reviews);
      sourcesFromServer(null, d.vulnerability_sources);
      // The models per job are not in the event: read them again.
      again();
    }],
    ["limits.changed", () => again()],
    ["live.resync", () => load()],
    ["live.state", poll.state],
  ]);

  main.append(
    h("h1", {}, "Settings"),
    h("form", { class: "card", onsubmit: save },
      h("h2", {}, "Reviews"),
      needs("admin", h("div", { class: "field narrow" },
        h("label", { for: "max-concurrent" }, "Reviews running at the same time"),
        input,
        unsaved,
        h("p", { id: "max-concurrent-help", class: "help" }, "From 1 to 16. More than this wait in the queue and start as others finish."),
        error),
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Save"), saved)),
      queue),
    ceiling.el,
    h("form", { class: "card", onsubmit: saveSources },
      h("h2", {}, "Known vulnerabilities"),
      h("p", { class: "help" }, "When a change adds or updates a package in Cargo.lock, package-lock.json or requirements.txt, it is looked up in these sources; no model is used. A source that cannot be reached makes the review incomplete."),
      needs("admin", h("fieldset", { class: "plain" }, h("legend", { class: "sr-only" }, "Sources of known vulnerabilities"), sourcesBox),
      sourcesUnsaved,
      sourcesError,
      h("div", { class: "actions" }, sourcesSave, sourcesSaved))),
    h("section", { class: "card" },
      h("h2", {}, "Model"),
      model,
      check,
      h("p", { class: "help" }, "What reviews started now use, as set in the server's environment and in Models per job below. On a subscription's login, its limits are below.")),
    limits.el,
    jobs.el,
    webhooks.el);
  load();
  return () => {
    stopped = true;
    limits.stop();
    poll.stop();
    unlisten();
    webhooks.stop();
  };
}
