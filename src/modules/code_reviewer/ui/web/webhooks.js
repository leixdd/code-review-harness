// GitHub's webhooks (decision 0040), a card of the Settings page: whether
// they are on, the address and the steps for GitHub's own settings page,
// and the last signed deliveries. Read only: the secret is set in the
// server's environment and never comes here, and nothing is made on GitHub.
// Follows "webhooks.changed". All text is put in as text.

import { get } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { debounced, fallback, listen } from "./live.js";
import { when } from "./parts.js";

const code = (text) => h("code", {}, text);

function addressRow(address) {
  const input = h("input", { id: "webhook-address", type: "text", readonly: true, value: address, onfocus: () => input.select() });
  const said = h("span", { class: "muted", role: "status" });
  const copy = h("button", { type: "button", class: "secondary small-button", onclick: async () => {
    try {
      await navigator.clipboard.writeText(address);
      said.textContent = "Copied.";
    } catch {
      input.focus();
      said.textContent = "Select it and copy it by hand.";
    }
  } }, "Copy address");
  return h("div", { class: "field" }, h("label", { for: "webhook-address" }, "Payload URL"), input, h("div", { class: "actions" }, copy, said));
}

function setUp(w) {
  if (!w.secret_set) {
    return [
      h("p", {}, "Webhooks are off: ", code("REVIEWER_WEBHOOK_SECRET"), " is not set, so deliveries are refused. New pull requests are found by polling."),
      h("p", { class: "help" }, "To switch them on, make a secret (", code("openssl rand -hex 32"), "), set it in the server's environment and restart the server. It is never shown here."),
    ];
  }
  return [
    h("p", {}, "Webhooks are on: a secret is set.", w.previous_secret_set ? " The one before it is accepted too; remove " : "", w.previous_secret_set ? code("REVIEWER_WEBHOOK_SECRET_PREVIOUS") : "", w.previous_secret_set ? " once GitHub has the new one." : ""),
    w.address
      ? addressRow(w.address)
      : h("p", { class: "notice" }, code("REVIEWER_PUBLIC_URL"), " is not set, so the server does not know its own address. In GitHub, give the address people reach it at, followed by ", code(w.path), "."),
    h("details", {}, h("summary", {}, "Set it up on GitHub"),
      h("ol", {},
        h("li", {}, "Open the repository on GitHub, then Settings, Webhooks, Add webhook."),
        h("li", {}, "Payload URL: the address above."),
        h("li", {}, "Content type: ", code("application/json"), "."),
        h("li", {}, "Secret: the value of ", code("REVIEWER_WEBHOOK_SECRET"), " on this server."),
        h("li", {}, "Leave SSL verification enabled."),
        h("li", {}, "Choose \"Let me select individual events\", tick Pull requests, and untick Pushes."),
        h("li", {}, "Leave Active ticked and press Add webhook. GitHub sends a ping, which appears below.")),
      h("p", { class: "help" }, "This does not connect the repository here: do that, and switch automatic review on, under Repositories.")),
  ];
}

function row(d) {
  const what = d.action ? `${d.event}: ${d.action}` : d.event;
  const where = d.repository ? (d.number ? `${d.repository} #${d.number}` : d.repository) : "";
  return h("tr", {},
    h("td", { "data-label": "Time" }, when(d.received_at)),
    h("td", { "data-label": "Event" }, what),
    h("td", { "data-label": "Repository" }, where || h("span", { class: "muted" }, "none named")),
    h("td", { "data-label": "Outcome" }, d.says, d.review_id ? [" ", h("a", { href: "/reviews/" + d.review_id }, "Open the review")] : null));
}

const SHOWN = 8;

function table(rows) {
  return h("table", { class: "pulls" },
    h("thead", {}, h("tr", {}, ["Time", "Event", "Repository", "Outcome"].map((t) => h("th", { scope: "col" }, t)))),
    h("tbody", {}, rows.map(row)));
}

// The newest ones; the others behind a line that stays open (`open`) when
// the list is drawn again.
function deliveries(w, open) {
  if (!w.deliveries.length) return h("p", { class: "muted" }, w.secret_set ? "No signed delivery yet." : "No deliveries.");
  const older = w.deliveries.slice(SHOWN);
  return [table(w.deliveries.slice(0, SHOWN)),
    older.length ? h("details", { class: "older", open }, h("summary", {}, `${older.length} older`), table(older)) : null];
}

export function webhooksCard() {
  const setup = h("div", {}, h("p", { class: "muted" }, "Loading…"));
  const last = h("div", {});
  const error = h("p", { class: "error", role: "alert" });
  let shown = null; // what the set-up part was drawn from: not drawn again over an opened list or a selected address
  let stopped = false;
  let asked = 0;
  async function load() {
    const mine = ++asked;
    try {
      const w = await get("/webhooks");
      if (stopped || mine !== asked) return;
      error.textContent = "";
      const now = JSON.stringify([w.secret_set, w.previous_secret_set, w.address, w.path]);
      if (now !== shown) {
        shown = now;
        clear(setup).append(...setUp(w));
      }
      const open = Boolean(last.querySelector("details.older[open]"));
      clear(last).append(h("div", {}, h("h3", {}, "Last deliveries"), deliveries(w, open)));
      if (w.refused.count) {
        last.append(h("p", { class: "muted" }, `${w.refused.count} refused since the server started because the signature was missing or not right, the last one ${when(w.refused.last_at)}. If GitHub shows 401 for its deliveries, the two secrets differ.`));
      }
      last.append(h("p", { class: "help" }, `Kept for ${w.kept_days} days, without their content. A repository whose deliveries arrive is still polled, at least every ${w.polled_every_mins} minutes.`));
    } catch (err) {
      if (!stopped && mine === asked) error.textContent = err.message;
    }
    if (!stopped) poll.arm();
  }
  const poll = fallback(() => load(), 10000, () => true);
  const soon = debounced(load);
  const unlisten = listen([["webhooks.changed", soon], ["live.resync", () => load()], ["live.state", poll.state]]);
  load();
  return {
    el: h("section", { class: "card", id: "webhooks" },
      h("h2", {}, "Webhooks"),
      h("p", { class: "help" }, "Where GitHub can reach this server, a pull request is reviewed as soon as it opens or changes, instead of at the next poll."),
      setup, error, last),
    stop: () => {
      stopped = true;
      soon.cancel();
      poll.stop();
      unlisten();
    },
  };
}
