// The Learnings page (decision 0035): what each repository's team turned
// down, how often each one held something back and when last, so a stale or
// too broad one shows; edit the reason and the paths, switch one off,
// remove it, or add one by hand. /learnings/{id} shows one. Every text is a
// model's or a person's: only ever set as text. Follows
// "learnings.changed", "review.finished" and "live.resync", but never
// redraws while something is being edited: it reads again once that ends.

import { get, post, put, del } from "../../shell/api.js";
import { clear, h } from "../../shell/dom.js";
import { on, off } from "../../shell/registry.js";
import { may, needs } from "../../shell/session.js";
import { reasonAndScope } from "./fields.js";

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

function when(at) {
  return new Date(at).toLocaleString();
}

function plural(n, one, many) {
  return `${n} ${n === 1 ? one : many}`;
}

function reviewLink(id, text) {
  return typeof id === "string" && UUID.test(id) ? h("a", { href: `/reviews/${id}` }, text) : text;
}

export function drawLearnings(main, path) {
  const id = path.replace(/^\/learnings\/?/, "").split("/")[0];
  if (!id) return drawAll(main);
  let one = id;
  try {
    one = decodeURIComponent(id);
  } catch {
    // Not an address of ours: the server answers that there is no such learning.
  }
  return drawOne(main, one);
}

// Reads `path` now and when something changed, and draws the newest answer
// (`draw(data)`, or `failed(error)`). While `busy()` nothing is drawn, also
// when the edit began with the answer on its way: `freed()`, called when the
// edit ends, reads again.
function follow(path, draw, failed, busy) {
  let asked = 0;
  let missed = false;
  let stopped = false;
  async function heard() {
    if (stopped) return;
    missed = busy();
    if (missed) return;
    const mine = ++asked;
    let show;
    try {
      const data = await get(path);
      show = () => draw(data);
    } catch (e) {
      show = () => failed(e);
    }
    if (stopped || mine !== asked) return;
    missed = busy();
    if (!missed) show();
  }
  const kinds = ["learnings.changed", "review.finished", "live.resync"];
  kinds.forEach((k) => on(k, heard));
  heard();
  return {
    heard,
    freed: () => missed && heard(),
    stop() {
      stopped = true;
      kinds.forEach((k) => off(k, heard));
    },
  };
}

function used(l) {
  if (l.held_back === null) return "How often it held something back is not known while the code reviewer is off.";
  if (!l.held_back && !l.labelled) return "Has not held anything back yet.";
  const parts = [];
  if (l.held_back) parts.push(`Held back ${plural(l.held_back, "finding", "findings")}`);
  if (l.labelled) parts.push(`${l.held_back ? "labelled" : "Labelled"} ${plural(l.labelled, "critical finding", "critical findings")} (posted all the same)`);
  return [parts.join(", "), "; last in ", reviewLink(l.last_review_id, "a review"), ` of ${when(l.last_applied_at)}.`];
}

// One learning's card. `ctx`: {changed(), editing(card, bool), removed?()}. After a
// change it redraws itself, since the list waits while another card is open.
function card(l, ctx) {
  const box = h("article", { class: "card lrn-card" + (l.enabled ? "" : " lrn-off") });
  const error = h("p", { class: "error", role: "alert" });
  let open = false;
  function editing(is) {
    if (is !== open) ctx.editing(box, open = is);
  }
  // `fn` answers the learning as it is now, or null when it was removed.
  async function act(button, fn) {
    button.disabled = true;
    error.textContent = "";
    try {
      const now = await fn();
      if (now) {
        l = now;
        show();
      } else if (ctx.removed) {
        ctx.removed();
      } else {
        box.remove();
      }
      editing(false);
      ctx.changed();
    } catch (e) {
      error.textContent = e.message;
      button.disabled = false;
    }
  }
  const api = `/learnings/${encodeURIComponent(l.id)}`;

  function show() {
    const toggle = h("button", { type: "button", class: "secondary" }, l.enabled ? "Switch off" : "Switch on");
    toggle.addEventListener("click", () => act(toggle, () => put(api, { enabled: !l.enabled })));
    const edit = h("button", { type: "button", class: "secondary" }, "Edit");
    edit.addEventListener("click", form);
    const remove = h("button", { type: "button", class: "secondary" }, "Remove");
    remove.addEventListener("click", () => ask(remove));
    box.classList.toggle("lrn-off", !l.enabled);
    const tags = [l.owasp, l.cwe].filter(Boolean);
    clear(box).append(h("div", {},
      h("header", { class: "lrn-head" },
        h("span", { class: "badge " + (l.enabled ? "lrn-on" : "lrn-is-off") }, l.enabled ? "On" : "Switched off"),
        l.severity ? h("span", { class: "badge lrn-plain" }, l.severity) : null,
        tags.map((t) => h("span", { class: "badge lrn-plain" }, t)),
        h("span", { class: "muted small" }, l.repository)),
      h("h3", {}, h("a", { href: `/learnings/${encodeURIComponent(l.id)}` }, l.title)),
      l.comment ? h("p", {}, l.comment) : null,
      h("p", {}, h("strong", {}, "Why: "), l.reason || h("span", { class: "muted" }, "no reason given")),
      h("p", {}, h("strong", {}, "Applies to: "), l.scope ? h("code", {}, l.scope) : "the whole repository"),
      h("p", {}, used(l)),
      h("p", { class: "muted small" }, `Added ${when(l.created_at)} by ${l.made_by || "somebody not recorded"}`,
        l.review_id ? [" from ", l.finding_id, " of ", reviewLink(l.review_id, "a review"), l.file ? [", in ", h("code", {}, l.file)] : null] : ", typed by hand", "."),
      error,
      may("admin") ? h("div", { class: "actions" }, toggle, edit, remove) : null));
  }

  function ask(button) {
    const yes = h("button", { type: "button", class: "primary" }, "Remove it");
    yes.addEventListener("click", () => act(yes, async () => {
      await del(api);
      return null;
    }));
    const no = h("button", { type: "button", class: "secondary" }, "Keep it");
    no.addEventListener("click", () => {
      editing(false);
      show();
    });
    editing(true);
    button.parentElement.replaceWith(h("div", {}, h("p", { role: "alert" }, "Remove this learning? This kind of finding is flagged again from the next review on."), h("div", { class: "actions" }, yes, no)));
    yes.focus();
  }

  function form() {
    editing(true);
    const fields = reasonAndScope(`lrn-${l.id}`, l);
    const save = h("button", { type: "submit", class: "primary" }, "Save");
    const cancel = h("button", { type: "button", class: "secondary" }, "Cancel");
    cancel.addEventListener("click", () => {
      editing(false);
      show();
    });
    const node = h("form", { "aria-label": `Edit the learning ${l.title}` }, h("h3", {}, l.title), fields.node, error, h("div", { class: "actions" }, save, cancel));
    node.addEventListener("submit", (e) => {
      e.preventDefault();
      act(save, () => put(api, fields.read()));
    });
    clear(box).append(node);
    fields.focus();
  }

  show();
  return box;
}

function drawOne(main, id) {
  const body = h("div", { "aria-live": "polite" }, h("p", { class: "muted" }, "Loading…"));
  main.append(h("p", {}, h("a", { href: "/learnings" }, "← Learnings")), h("h1", {}, "Learning"), body);
  let editing = false;
  const ctx = {
    changed: () => feed.heard(),
    editing(_, is) {
      editing = is;
      if (!is) feed.freed();
    },
    removed() {
      feed.stop();
      clear(body).append(h("p", {}, "Removed. This kind of finding is flagged again from the next review on."));
    },
  };
  const feed = follow(`/learnings/${encodeURIComponent(id)}`,
    (l) => clear(body).append(card(l, ctx)),
    (e) => clear(body).append(h("p", { class: "error", role: "alert" }, e.message, " It may have been removed.")),
    () => editing);
  return feed.stop;
}

function drawAll(main) {
  const select = h("select", { id: "lrn-repo" });
  const list = h("div", { class: "lrn-list", "aria-live": "polite" }, h("p", { class: "muted" }, "Loading…"));
  const adding = h("div", {});
  main.append(
    h("h1", {}, "Learnings"),
    h("section", { class: "card" },
      h("p", { class: "lrn-lead" }, "What each repository's team decided is not to be flagged there. When a review finds the same kind again, the finding stays in the review with a label and is not posted; the summary says how many were held back."),
      h("p", { class: "help" }, "Add one from a finding, with \"Don't flag this here\" on a pull request's review, or by hand below. A critical finding, a secret and a known vulnerability are never held back. A reviewer dismisses a finding; an admin adds one by hand, changes or removes one.")),
    h("div", { class: "lrn-bar" }, h("div", { class: "field" }, h("label", { for: "lrn-repo" }, "Repository"), select)),
    list,
    adding);

  const open = new Set(); // cards being edited
  let chosen = new URLSearchParams(location.search).get("repository") || "";
  const add = addForm(() => feed.heard());
  adding.append(add.node);

  select.addEventListener("change", () => {
    if (open.size && !window.confirm("Show other learnings? What you are editing here is not saved.")) {
      select.value = chosen;
      return;
    }
    chosen = select.value;
    history.replaceState(history.state, "", chosen ? `/learnings?repository=${encodeURIComponent(chosen)}` : "/learnings");
    open.clear();
    feed.heard();
  });

  const ctx = {
    changed: () => feed.heard(),
    // Of a card no longer shown, "ended" changes nothing for the others.
    editing(box, is) {
      if (is) open.add(box);
      else open.delete(box);
      if (!open.size) feed.freed();
    },
  };

  function draw(data) {
    const same = (a, b) => a.toLowerCase() === b.toLowerCase();
    const names = data.repositories.slice();
    for (const l of data.learnings) if (!names.some((n) => same(n, l.repository))) names.push(l.repository);
    names.sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase()));
    const of = (n) => data.learnings.filter((l) => same(l.repository, n));
    clear(select).append(h("option", { value: "" }, `All repositories (${data.learnings.length})`), ...names.map((n) => h("option", { value: n }, `${n} (${of(n).length})`)));
    chosen = names.find((n) => same(n, chosen)) || "";
    select.value = chosen;
    const shown = chosen ? of(chosen) : data.learnings;
    clear(list).append(...(shown.length ? shown.map((l) => card(l, ctx)) : [h("p", { class: "muted" }, "Nothing dismissed yet: every finding is posted as usual.")]));
    add.repositories(data.repositories, data.repositories_known, chosen);
  }
  const feed = follow("/learnings", draw,
    (e) => clear(list).append(h("p", { class: "error", role: "alert" }, e.message)),
    () => open.size > 0);
  return feed.stop;
}

// A learning typed by hand. Its fields stay as typed when the list redraws.
function addForm(added) {
  const repo = h("select", { id: "lrn-add-repo" });
  const title = h("input", { id: "lrn-add-title", type: "text", maxlength: "300", required: true });
  const comment = h("textarea", { id: "lrn-add-comment", rows: "2", class: "lrn-text" });
  const note = h("p", { role: "status" });
  const error = h("p", { class: "error", role: "alert" });
  let fields = reasonAndScope("lrn-add");
  const slot = h("div", {}, fields.node);
  const save = h("button", { type: "submit", class: "primary" }, "Add");
  const form = h("form", { "aria-label": "Add a learning by hand" },
    h("div", { class: "field" }, h("label", { for: "lrn-add-repo" }, "Repository"), repo),
    h("div", { class: "field" }, h("label", { for: "lrn-add-title" }, "What not to flag, in a few words"), title),
    h("div", { class: "field" }, h("label", { for: "lrn-add-comment" }, "In more words (optional)"), comment),
    slot, error, h("div", { class: "actions" }, save), note);
  const off = h("p", { class: "muted" });
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    save.disabled = true;
    error.textContent = note.textContent = "";
    try {
      const l = await post("/learnings", { repository: repo.value, title: title.value, comment: comment.value, ...fields.read() });
      title.value = comment.value = "";
      fields = reasonAndScope("lrn-add");
      clear(slot).append(fields.node);
      note.textContent = `Added for ${l.repository}.`;
      added();
    } catch (err) {
      error.textContent = err.message;
    }
    save.disabled = false;
  });
  return {
    node: h("details", { class: "card lrn-add" }, h("summary", {}, "Add one by hand"), off, needs("admin", form)),
    repositories(names, known, chosen) {
      const before = repo.value || chosen;
      clear(repo).append(...names.map((n) => h("option", { value: n }, n)));
      if (names.includes(before)) repo.value = before;
      form.hidden = !names.length;
      off.textContent = names.length ? "" : known ? "Connect a repository on the Repositories page first." : "The code reviewer is off, so which repositories are connected is not known.";
    },
  };
}
