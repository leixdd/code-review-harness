// The subscription's limits (decision 0039), as the server last read them
// from a review's own output: the short line on the Reviews page and the
// card on the Settings page with the share that holds automatic reviews.
// Every figure is the server's; one it does not have is said to be not
// reported. The words "read 3 minutes ago" are kept current here by the
// clock; the figures only change with an answer from the API.

import { put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";

// "14:30" today, else with the day.
export function clock(iso) {
  const at = new Date(iso);
  const time = { hour: "2-digit", minute: "2-digit" };
  return at.toDateString() === new Date().toDateString()
    ? at.toLocaleTimeString(undefined, time)
    : at.toLocaleString(undefined, { month: "short", day: "numeric", ...time });
}

function ago(iso) {
  const minutes = Math.floor((Date.now() - new Date(iso)) / 60000);
  const of = (n, unit) => `${n} ${unit}${n === 1 ? "" : "s"} ago`;
  if (minutes < 1) return "just now";
  if (minutes < 60) return of(minutes, "minute");
  if (minutes < 48 * 60) return of(Math.floor(minutes / 60), "hour");
  return of(Math.floor(minutes / 1440), "day");
}

// "read 3 minutes ago", kept current by the clock wherever it is drawn.
const readWords = (iso) => `read ${ago(iso)}`;
const age = (iso) => h("span", { "data-read-at": iso }, readWords(iso));
setInterval(() => {
  for (const el of document.querySelectorAll("[data-read-at]")) el.textContent = readWords(el.dataset.readAt);
}, 30000);

function words(w) {
  if (w.reset_since) return `${w.label}: reset ${clock(w.resets_at)}, not reported since`;
  const used = w.used_percent === null ? "share used not reported" : `${w.used_percent}% used`;
  return [`${w.label}: ${used}, ${w.resets_at ? `resets ${clock(w.resets_at)}` : "reset time not reported"} (`, age(w.read_at), ")"];
}

// Why a hold is, with how old the figure behind it is: a list, for h().
const reason = (hold) => [`${hold.why} (`, age(hold.read_at), ")"];

// "Waiting until 14:30. Why (read 3 minutes ago)", for a review held for a
// limit: a list, for h().
export function waitingWords(waiting) {
  return [`Waiting until ${clock(waiting.until)}. `, reason(waiting)];
}

// The other words follow the clock too: `draw` again every half minute, until
// the function answered is called.
function ticking(draw) {
  const t = setInterval(draw, 30000);
  return () => clearInterval(t);
}

function holdNotice(l) {
  return l.hold ? h("p", { class: "notice" }, `Automatic reviews are waiting until ${clock(l.hold.until)}. `, reason(l.hold), " Reviews started by hand still run.") : null;
}

// Where reviews are queued: {el, show(limits), stop}.
export function limitsLine() {
  const el = h("div", { class: "limits-line" });
  let last = null;
  function draw() {
    clear(el);
    if (!last || last.provider === "api" || !last.provider) return;
    const text = last.windows.length && last.applies ? last.windows.map((w, i) => [i ? " · " : "", words(w)])
      : last.applies ? "The Claude subscription's limits: not reported yet." : last.note;
    if (last.problem && last.applies) el.append(h("p", { class: "notice" }, last.problem));
    else el.append(h("p", { class: "muted small" }, text));
    if (last.hold) el.append(holdNotice(last));
    else if (last.warning) el.append(h("p", { class: "notice" }, last.warning));
  }
  return { el, show: (limits) => { last = limits; draw(); }, stop: ticking(draw) };
}

// The Settings page's card: {el, show(settings), stop}. `saved(settings)`
// is called with the answer of a save. What is being typed is never
// replaced by an event.
export function limitsCard(saved) {
  const info = h("div", { id: "limits-info" }, h("p", { class: "muted" }, "Loading…"));
  const input = h("input", { id: "hold-auto", type: "number", min: "1", max: "100", step: "1", inputmode: "numeric", placeholder: "off", "aria-describedby": "hold-auto-help hold-auto-unsaved hold-auto-error" });
  const error = h("p", { id: "hold-auto-error", class: "error", role: "alert" });
  const unsaved = h("span", { id: "hold-auto-unsaved", class: "help", role: "status" });
  const done = h("span", { class: "muted", role: "status" });
  let last = null;
  let server; // the saved share; null: off; undefined: not known yet
  let edited = false;
  input.addEventListener("input", () => {
    edited = true;
    clear(done);
    clear(unsaved).append("Not saved.");
  });

  function draw() {
    if (!last) return;
    clear(info);
    if (last.windows.length) {
      if (!last.applies) info.append(h("p", { class: "help" }, "Last read from Claude Code:"));
      info.append(h("ul", { class: "plain-list" }, last.windows.map((w) => h("li", {}, words(w)))));
    } else if (last.problem) {
      info.append(h("p", { class: "notice" }, last.problem));
    } else if (last.applies) {
      info.append(h("p", {}, "Not reported yet: Claude Code has not said how much is used in a review on this server."));
    }
    if (last.extra_usage) info.append(h("p", { class: "notice" }, "Claude Code says calls are running on extra usage, past the subscription's limits."));
    if (last.hold) info.append(holdNotice(last));
    else if (last.warning) info.append(h("p", { class: "notice" }, last.warning));
    info.append(h("p", { class: "help" }, last.note));
  }

  function show(s) {
    last = s.limits;
    server = s.hold_auto_at_percent;
    if (!edited && document.activeElement !== input) input.value = server ?? "";
    draw();
  }

  async function save(event) {
    event.preventDefault();
    clear(error);
    clear(done);
    if (server === undefined) {
      error.append("Not saved: the settings have not loaded yet. Try again in a moment.");
      return;
    }
    if (input.validity.badInput) {
      error.append("Give a whole number from 1 to 100, or leave it empty for off.");
      return;
    }
    try {
      const s = await put("/settings", { hold_auto_at_percent: input.value.trim() === "" ? null : Number(input.value) });
      edited = false;
      clear(unsaved);
      input.value = s.hold_auto_at_percent ?? "";
      saved(s);
      done.append(s.hold_auto_at_percent === null ? "Saved: off." : "Saved.");
    } catch (err) {
      error.append(err.message);
    }
  }

  const el = h("form", { class: "card", id: "subscription-limits", novalidate: true, onsubmit: save },
    h("h2", {}, "Subscription limits"),
    info,
    needs("admin",
      h("div", { class: "field narrow" },
        h("label", { for: "hold-auto" }, "Hold automatic reviews from (% used)"),
        input,
        unsaved,
        h("p", { id: "hold-auto-help", class: "help" }, "Empty: off. While a window of the Claude subscription is this full, automatic reviews stay in the queue until it resets; none is dropped, and reviews started by hand always run. When Claude Code says a limit is reached, automatic reviews wait for its reset in any case."),
        error),
      h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Save"), done)));
  return { el, show, stop: ticking(draw) };
}
