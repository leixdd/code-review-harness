// The Notifications page (decision 0046): each channel with its state and a
// test, what goes where, the repositories, and the last messages with what
// came of them. The server never says an address or a secret, so there is
// none here. Follows "notifications.changed"; a switch being saved is never
// drawn over.

import { post, put } from "../../shell/api.js";
import { clear, h } from "../../shell/dom.js";
import { may, needs } from "../../shell/session.js";
import { follow } from "./live.js";
import { followSwitch } from "./repository.js";

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;
const when = (at) => new Date(at).toLocaleString();
const code = (text) => h("code", {}, text);
const RESULT = { sent: "ok", refused: "bad", gave_up: "bad", unsure: "warn", expired: "warn", waiting: "warn", sending: "warn" };

function badge(kind, text) {
  return h("span", { class: "badge ntf-" + kind }, text);
}

function minutes(secs) {
  if (secs < 60) return secs === 1 ? "second" : `${secs} seconds`;
  const m = Math.round(secs / 60);
  return m === 1 ? "minute" : `${m} minutes`;
}

function listed(names) {
  return names.map((n, i) => [i ? (i === names.length - 1 ? " and " : ", ") : "", code(n)]);
}

function channelCard(c, said, test) {
  const state = c.state === "ready" ? badge("ok", "Set up") : c.state === "wrong" ? badge("bad", "Cannot be used") : badge("off", "Not set up");
  const line = c.state === "wrong"
    ? h("p", { class: "error" }, c.problem)
    : c.state === "missing"
      ? h("p", { class: "muted small" }, "Missing on the server: ", listed(c.variables), ".")
      : h("p", { class: "muted small" }, c.waiting ? `${c.waiting} waiting for the next message.` : "Nothing waiting.");
  const button = h("button", { type: "button", class: "secondary small-button", id: "ntf-test-" + c.name, disabled: said.busy, onclick: () => test(c) }, said.busy ? "Sending…" : "Send a test");
  return h("section", { class: "ntf-channel", id: "ntf-channel-" + c.name },
    h("h3", {}, c.label, " ", state), line,
    c.state === "ready" && may("admin") ? h("div", { class: "actions" }, button) : null,
    h("p", { class: said.bad ? "error small" : "small", role: "status" }, said.text));
}

function what(d) {
  if (d.test) return "A test";
  if (!d.what.length) return "Notifications";
  return [d.what.map((w) => {
    const place = w.repository && w.number ? `${w.repository} #${w.number}` : w.repository;
    const link = typeof w.review_id === "string" && UUID.test(w.review_id);
    return h("span", { class: "block" }, w.label || w.kind, place ? [": ", link ? h("a", { href: "/reviews/" + w.review_id }, place) : place] : null);
  }), d.more ? h("span", { class: "block muted" }, `and ${d.more} more`) : null];
}

function deliveryRow(d, labels) {
  const tries = d.tries > 1 ? ` ${d.tries} tries.` : "";
  const next = d.next_try_at && d.tries ? ` Next try ${when(d.next_try_at)}.` : "";
  const result = d.result === "waiting" && !d.tries ? "To be sent" : d.says;
  return h("tr", {},
    h("td", { "data-label": "Time" }, when(d.at)),
    h("td", { "data-label": "Channel" }, labels[d.channel] || d.channel),
    h("td", { "data-label": "What" }, what(d)),
    h("td", { "data-label": "Result" }, badge(RESULT[d.result] || "off", result), " ", h("span", { class: "small" }, d.why || "", tries, next, d.answered ? h("span", { class: "muted" }, ` (${d.answered})`) : null)));
}

const SHOWN = 8;

function deliveryTable(rows, labels) {
  return h("table", { class: "pulls ntf-last" },
    h("thead", {}, h("tr", {}, ["Time", "Channel", "What", "Result"].map((t) => h("th", { scope: "col" }, t)))),
    h("tbody", {}, rows.map((d) => deliveryRow(d, labels))));
}

// The newest ones; the others behind a line that stays open when drawn again.
function deliveries(list, labels, open) {
  const older = list.slice(SHOWN);
  return h("div", {}, deliveryTable(list.slice(0, SHOWN), labels),
    older.length ? h("details", { class: "older", open }, h("summary", {}, `${older.length} older`), deliveryTable(older, labels)) : null);
}

export function drawNotifications(main) {
  const channels = h("div", { class: "ntf-channels" });
  const choices = h("div", {}, h("p", { class: "muted" }, "Loading…"));
  const options = h("div", {});
  const last = h("div", {});
  const repositories = h("div", {});
  const error = h("p", { class: "error", role: "alert" });
  const reposError = h("p", { class: "error", role: "alert" });
  const saveError = h("p", { class: "error", role: "alert" });
  const said = {}; // by channel, what its test came to
  let data = null;
  let drawnFor = null; // what the switches were drawn from: focus stays while nothing changed
  let saving = 0;
  clear(main).append(
    h("h1", {}, "Notifications"),
    h("p", { class: "muted" }, "Tells a channel when a review finds something serious, fails or needs a person. Nothing is told until it is ticked below, and nothing from before."),
    error,
    h("section", { class: "card ntf-card" }, h("h2", {}, "Channels"),
      h("p", { class: "help" }, "Addresses and passwords are set in the server's environment, never here; ", code("docs/notifications.md"), " says how, for each channel."),
      channels),
    h("section", { class: "card ntf-card" }, h("h2", {}, "What is told, and where"), choices, options, saveError),
    h("section", { class: "card ntf-card" }, h("h2", {}, "Repositories"), repositories),
    h("section", { class: "card ntf-card" }, h("h2", {}, "Last messages"), last));

  async function test(c) {
    said[c.name] = { busy: true, text: "" };
    drawChannels();
    try {
      const d = await post(`/notifications/channels/${c.name}/test`);
      const ok = d.result === "sent";
      said[c.name] = { bad: !ok, text: ok ? `${c.label} took it. Look there whether it arrived.` : `${d.says}: ${d.why}` };
    } catch (e) {
      said[c.name] = { bad: true, text: e.message };
    }
    drawChannels();
    live.load();
  }

  function drawChannels() {
    const focus = channels.contains(document.activeElement) ? document.activeElement.id : null;
    clear(channels).append(...data.channels.map((c) => channelCard(c, said[c.name] || {}, test)));
    if (focus) document.getElementById(focus)?.focus();
  }

  async function save(change, input) {
    const focused = document.activeElement === input ? input.id : null;
    saving += 1;
    input.disabled = true;
    saveError.textContent = "";
    try {
      const next = await put("/notifications", change);
      live.took();
      data = next;
    } catch (e) {
      saveError.textContent = e.message;
    }
    saving -= 1;
    if (!saving) {
      drawnFor = null;
      draw(data);
      // Focus left the switch when it was disabled; it comes back unless it
      // went elsewhere meanwhile.
      if (focused && (!document.activeElement || document.activeElement === document.body)) document.getElementById(focused)?.focus();
    }
  }

  function matrix() {
    return h("table", { class: "pulls ntf-matrix" },
      h("thead", {}, h("tr", {}, h("th", { scope: "col" }, "What"), data.channels.map((c) => h("th", { scope: "col" }, c.label)))),
      h("tbody", {}, data.kinds.map((k) => h("tr", {},
        h("td", { "data-label": "" }, h("strong", {}, k.label), h("p", { class: "help" }, k.help)),
        data.channels.map((c) => {
          const checked = k.channels.includes(c.name);
          const input = h("input", { type: "checkbox", id: `ntf-${k.name}-${c.name}`, checked, "aria-label": `${k.label}: ${c.label}`,
            // One that is on can always be switched off.
            disabled: c.state !== "ready" && !checked, title: c.state === "ready" ? null : `${c.label} is not set up` });
          input.addEventListener("change", () => save({ switches: { [k.name]: { [c.name]: input.checked } } }, input));
          return h("td", { "data-label": "", class: "ntf-tick" }, h("label", {}, input, h("span", { class: "ntf-name" }, c.label)));
        })))));
  }

  function drawChoices() {
    const now = JSON.stringify([data.channels.map((c) => c.state), data.kinds, data.findings_at, data.include_titles]);
    if (saving || now === drawnFor) return;
    drawnFor = now;
    // Somebody else's change draws them again: focus stays on the same one.
    const focus = choices.contains(document.activeElement) ? document.activeElement.id : null;
    const at = h("select", { id: "ntf-at" }, h("option", { value: "critical" }, "Critical only"), h("option", { value: "major" }, "Major and critical"));
    at.value = data.findings_at;
    at.addEventListener("change", () => save({ findings_at: at.value }, at));
    const titles = h("input", { type: "checkbox", role: "switch", id: "ntf-titles", checked: data.include_titles });
    titles.addEventListener("change", () => save({ include_titles: titles.checked }, titles));
    clear(choices).append(...[needs("admin", matrix(),
      h("div", { class: "field ntf-at" }, h("label", { for: "ntf-at" }, "A finding is serious from"), at),
      h("div", { class: "toggle" }, h("label", { class: "switch", for: "ntf-titles" }, titles, h("span", {}, "Include finding titles")),
        h("p", { class: "help" }, "Off: a message says how many findings and where to read them. On: also up to 3 titles, which can say what is wrong with code that is not public. Known secrets are taken out, and links and mentions made harmless.")))].flat());
    clear(options).append(h("div", {},
      h("p", { class: "help" }, `A message goes at once; what happens in the ${minutes(data.gather_secs)} after it comes together in the next, at most ${data.hourly} an hour for each channel. What cannot be sent within ${data.expires_hours} hours is dropped. The same commit reviewed again is not told again.`),
      data.public_url_set ? null : h("p", { class: "notice" }, code("REVIEWER_PUBLIC_URL"), " is not set, so messages link to the pull request instead of the review here.")));
    if (focus) document.getElementById(focus)?.focus();
  }

  function draw(d) {
    data = d;
    error.textContent = "";
    drawChannels();
    drawChoices();
    const labels = Object.fromEntries(d.channels.map((c) => [c.name, c.label]));
    const open = Boolean(last.querySelector("details.older[open]"));
    clear(last).append(d.deliveries.length
      ? deliveries(d.deliveries, labels, open)
      : h("p", { class: "muted" }, "Nothing was sent yet."),
    h("p", { class: "help" }, `Kept for ${d.kept_days} days, without the messages themselves.`));
  }

  const live = follow("/notifications", draw, (e) => {
    error.textContent = e.message;
  });
  // A row for each repository, kept while it is listed: drawn again only
  // when the list itself changes, and then with the same rows.
  let rows = new Map();
  let list = null;
  const repos = follow("/notifications/repositories", (d) => {
    reposError.textContent = "";
    d.repositories.forEach((r) => rows.get(r.repository)?.show(r.silent));
    const now = JSON.stringify([d.repositories_known, d.repositories.map((r) => r.repository)]);
    if (now === list) return;
    list = now;
    const focus = repositories.contains(document.activeElement) ? document.activeElement : null;
    rows = new Map(d.repositories.map((r) => [r.repository, rows.get(r.repository) || followSwitch("ntf-repo-" + r.repository, r.repository, r.silent, () => {
      repos.took();
      repos.load();
    }, r.repository)]));
    clear(repositories).append(h("div", {}, d.repositories.length
      ? needs("admin", h("div", { class: "toggles" }, [...rows.values()].map((r) => r.el)))
      : h("p", { class: "muted" }, d.repositories_known ? "No repository is connected." : "The code reviewer is off, so there are no repositories."),
    h("p", { class: "help" }, "On: what happens there is told as ticked above. Off: nothing about it is."), reposError));
    focus?.focus();
  }, (e) => {
    reposError.textContent = e.message;
    if (list === null) clear(repositories).append(reposError);
  });
  return () => {
    live.stop();
    repos.stop();
  };
}
