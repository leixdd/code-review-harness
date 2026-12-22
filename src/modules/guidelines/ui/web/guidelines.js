// The Guidelines page (decision 0031): the default guideline files
// (general, owasp, one per stack) and each repository's stored guidelines,
// edited one at a time in a plain textarea; a preview of what the reviewer
// will be told for chosen stacks and repository (GET /api/guidelines/
// preview, built by the run's own code, no model call). Guideline text is
// only ever set as text (a textarea's value, a <pre>'s text), never as HTML.
// It follows "guidelines.changed" and "live.resync". An editor with unsaved
// text asks before the page is left: a link, the back button, a reload.

import { get, put, del } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { may, session, why } from "../../shell/session.js";
import { on, off } from "../../shell/registry.js";

const STACKS = [
  ["typescript", "JavaScript/TypeScript"],
  ["react", "React"],
  ["nextjs", "Next.js"],
  ["rust", "Rust"],
  ["python", "Python"],
];

function when(at) {
  return at ? new Date(at).toLocaleString() : "";
}

function thousands(n) {
  return n.toLocaleString("en-US");
}

export function drawGuidelines(main, path, go) {
  const rest = path.replace(/^\/guidelines\/?/, "");
  const parts = rest.split("/").filter(Boolean).map(decodeURIComponent);
  if (parts[0] === "defaults" && parts.length === 2) return drawEditor(main, { kind: "default", name: parts[1] }, go);
  if (parts[0] === "repositories" && parts.length === 3) return drawEditor(main, { kind: "repository", name: `${parts[1]}/${parts[2]}` }, go);
  return drawOverview(main);
}

// ---------- The overview: the files, the repositories, the preview ----------

function drawOverview(main) {
  const defaults = h("div", { class: "list", "aria-live": "polite" }, h("p", { class: "muted" }, "Loading…"));
  const repositories = h("div", { class: "list" });
  const repoNote = h("p", { class: "help" });
  const preview = previewCard();
  main.append(
    h("h1", {}, "Guidelines"),
    h("section", { class: "card" },
      h("p", { class: "gl-lead" }, "What the reviewer is told to look for. A review uses the first of these that exists:"),
      h("ol", { class: "gl-order" },
        h("li", {}, "the guidelines given with the request;"),
        h("li", {}, "the repository's own ", h("code", {}, ".reviewer/guidelines.md"), ", read from its base branch (it is reviewed with the code, so it wins);"),
        h("li", {}, "the guidelines stored here for the repository;"),
        h("li", {}, "the default files below (general, the OWASP Top 10, then each stack detected), each as edited here or else built in.")),
      h("p", { class: "help" }, "An edit applies to reviews started after it is saved. The command-line reviewer has no database: it always uses the files.")),
    h("h2", {}, "Default guidelines"),
    defaults,
    h("h2", {}, "Repositories"),
    repoNote,
    repositories,
    h("h2", {}, "Preview"),
    preview.node,
  );

  let stopped = false;
  async function load() {
    try {
      const data = await get("/guidelines");
      if (stopped) return;
      clear(defaults).append(...data.defaults.map((d) =>
        h("a", { class: "row", href: `/guidelines/defaults/${encodeURIComponent(d.name)}` },
          h("span", { class: "grow" }, h("strong", {}, d.label), " ", h("span", { class: "muted small" }, `${d.name}.md`)),
          d.overridden
            ? h("span", { class: "badge gl-edited" }, "Edited here")
            : h("span", { class: "badge gl-builtin" }, "Built in"),
          d.updated_at ? h("span", { class: "muted small" }, when(d.updated_at)) : null)));
      clear(repositories);
      repoNote.textContent = data.repositories_known
        ? "Each connected repository, and any with guidelines stored here. Stored guidelines are used only when the repository has no .reviewer/guidelines.md."
        : "The code reviewer is off, so which repositories are connected is not known. Repositories with guidelines stored here are listed.";
      if (!data.repositories.length) repositories.append(h("p", { class: "muted" }, "No repository is connected. Connect one on the Repositories page."));
      for (const r of data.repositories) {
        const [owner, name] = r.repository.split("/");
        repositories.append(h("a", { class: "row", href: `/guidelines/repositories/${encodeURIComponent(owner)}/${encodeURIComponent(name)}` },
          h("span", { class: "grow" }, h("strong", {}, r.repository)),
          r.stored ? h("span", { class: "badge gl-edited" }, "Stored here") : h("span", { class: "badge gl-builtin" }, "None stored"),
          r.connected === false ? h("span", { class: "badge gl-builtin" }, "Not connected") : null));
      }
      preview.setRepositories(data.repositories.map((r) => r.repository));
    } catch (e) {
      if (!stopped) clear(defaults).append(h("p", { class: "error", role: "alert" }, e.message));
    }
  }
  const refresh = () => load();
  on("guidelines.changed", refresh);
  on("live.resync", refresh);
  load();
  return () => {
    stopped = true;
    off("guidelines.changed", refresh);
    off("live.resync", refresh);
  };
}

function previewCard() {
  const boxes = STACKS.map(([id, label]) => {
    const box = h("input", { type: "checkbox", value: id, id: `gl-stack-${id}` });
    return { box, node: h("label", { class: "gl-check", for: `gl-stack-${id}` }, box, " ", label) };
  });
  const repo = h("select", { id: "gl-repo" }, h("option", { value: "" }, "(none: a pasted diff or a local checkout)"));
  const out = h("div", { class: "gl-preview-out", "aria-live": "polite" });
  const button = h("button", { type: "button", class: "primary", onclick: show }, "Show what the reviewer will be told");
  async function show() {
    const stacks = boxes.filter((b) => b.box.checked).map((b) => b.box.value).join(",");
    const params = new URLSearchParams({ stacks });
    if (repo.value) params.set("repository", repo.value);
    clear(out).append(h("p", { class: "muted" }, "Building…"));
    button.disabled = true;
    try {
      const p = await get(`/guidelines/preview?${params}`);
      const g = p.guidelines;
      // h() skips null children; Element.append would print them.
      clear(out).append(h("div", {},
        h("p", {}, `Instructions ${p.instructions}. Guidelines: ${sourceOf(g)}.`),
        g.texts.length ? h("p", { class: "muted small" }, "Guideline texts: " + g.texts.map((t) => `${t.name} ${t.fingerprint}`).join(", ") + ".") : null,
        p.note ? h("p", { class: "notice" }, p.note) : null,
        h("p", { class: "muted small gl-fixes" }, p.one_click_fixes ? "One-click fixes are asked for" + (p.repository ? ", as this repository's rules say." : ", as in a review that is not of a connected repository.") : "One-click fixes are not asked for: this repository's rules have them off."),
        h("p", { class: "help" }, "The first request of a review, exactly as sent, except that the diff's block is empty here: a review puts each part of the change in it. No model was called."),
        h("details", {}, h("summary", {}, "System message"), h("pre", { class: "gl-pre" }, p.system)),
        h("h3", {}, "User message"),
        h("pre", { class: "gl-pre" }, p.user)));
    } catch (e) {
      clear(out).append(h("p", { class: "error", role: "alert" }, e.message));
    } finally {
      button.disabled = false;
    }
  }
  const node = h("section", { class: "card" },
    h("fieldset", { class: "plain" }, h("legend", { class: "gl-legend" }, "Stacks"), h("div", { class: "gl-checks" }, boxes.map((b) => b.node))),
    h("div", { class: "field gl-repo-field" }, h("label", { for: "gl-repo" }, "Repository"), repo),
    h("div", { class: "actions" }, button),
    out);
  return {
    node,
    setRepositories(names) {
      const chosen = repo.value;
      clear(repo).append(h("option", { value: "" }, "(none: a pasted diff or a local checkout)"), ...names.map((n) => h("option", { value: n }, n)));
      repo.value = names.includes(chosen) ? chosen : "";
    },
  };
}

function sourceOf(g) {
  const edited = g.overridden || [];
  if (g.source === "default") return edited.length ? `the defaults (${g.defaults.join(", ")}), with ${edited.join(", ")} as edited here` : `the built-in defaults (${g.defaults.join(", ")})`;
  if (g.source === "repository_override") return "stored here for the repository";
  if (g.source === "repository") return "the repository's own";
  return "given with the request";
}

// Who saved it, where the server has accounts.
function by(view) {
  if (view.updated_by) return " by " + view.updated_by;
  return session().sign_in ? " (by whom: not recorded)" : "";
}

// ---------- The editor: one default file, or one repository's ----------

function drawEditor(main, what, go) {
  const isDefault = what.kind === "default";
  const api = isDefault ? `/guidelines/defaults/${encodeURIComponent(what.name)}` : `/guidelines/repositories/${what.name.split("/").map(encodeURIComponent).join("/")}`;
  const title = h("h1", {}, what.name);
  const state = h("p", { class: "muted", "aria-live": "polite" });
  // Read-only, and every button off, until the stored text has loaded: one
  // click must never send an empty text over what is stored.
  const area = h("textarea", { id: "gl-text", rows: "18", spellcheck: "false", readonly: true, "aria-describedby": "gl-count gl-help" });
  const count = h("p", { id: "gl-count", class: "help" });
  const help = h("p", { id: "gl-help", class: "help" }, isDefault
    ? "Markdown, sent as written (<!-- comments --> left out) where the guidelines go, before the change. Saving the file's own text again removes the edit."
    : "Markdown, sent as written (<!-- comments --> left out) in place of the default files, only when the repository has no .reviewer/guidelines.md.");
  const message = h("p", { class: "gl-message", role: "status" });
  const error = h("p", { class: "error", role: "alert" });
  const elsewhere = h("p", { class: "notice", hidden: true }, "This was changed elsewhere since you opened it. Saving replaces that change.");
  const save = h("button", { type: "button", class: "primary", disabled: true, onclick: () => submit() }, "Save");
  const reset = h("button", { type: "button", class: "secondary", hidden: true, onclick: () => remove() }, isDefault ? "Back to the built-in" : "Remove");
  const discard = h("button", { type: "button", class: "secondary", disabled: true, onclick: () => { if (view) { area.value = saved; changed(); } } }, "Discard changes");
  const builtIn = h("pre", { class: "gl-pre" });
  const builtInBox = isDefault ? h("details", { class: "gl-builtin-box" }, h("summary", {}, "The built-in text"), builtIn) : null;
  let saved = "";
  let builtInText = "";
  let view = null;
  let stopped = false;
  let busy = false; // a save or a removal is out
  let asked = 0; // the newest load; an older answer is dropped

  main.append(
    h("p", {}, h("a", { href: "/guidelines" }, "← Guidelines")),
    title,
    state,
    elsewhere,
    h("section", { class: "card" },
      h("div", { class: "field" }, h("label", { for: "gl-text" }, isDefault ? "Text a review is told" : "Guidelines for this repository"), area, count, help),
      error,
      may("admin") ? h("div", { class: "actions" }, save, reset, discard) : h("p", { class: "help gate-why" }, why("admin")),
      message));
  if (builtInBox) main.append(builtInBox);

  const dirty = () => view !== null && area.value !== saved;

  function changed() {
    const n = [...area.value].length;
    const limit = view ? view.limit_chars : 20000;
    count.textContent = `${thousands(n)} of ${thousands(limit)} characters` + (n > limit ? `: over the limit by ${thousands(n - limit)}.` : ".");
    count.className = n > limit ? "help error" : "help";
    discard.disabled = busy || !dirty();
    save.disabled = busy || !dirty();
    reset.disabled = busy;
    if (isDefault && view) {
      const differs = area.value.trim() !== builtInText.trim();
      state.textContent = (view.overridden ? `Edited here${view.updated_at ? ", saved " + when(view.updated_at) + by(view) : ""}` : "Built in: no edit is saved") +
        `. ${differs ? "The text below differs from the built-in." : "The text below is the built-in text."}` + (dirty() ? " Unsaved changes." : "");
    } else if (view) {
      state.textContent = (view.stored ? `Stored here${view.updated_at ? ", saved " + when(view.updated_at) + by(view) : ""}` : "Nothing stored: reviews use the default files") +
        (view.connected === false ? ". This repository is not connected." : ".") + (dirty() ? " Unsaved changes." : "");
    }
  }

  function show(v) {
    view = v;
    if (isDefault) {
      title.textContent = v.label;
      builtInText = v.built_in;
      builtIn.textContent = v.built_in;
      saved = v.text !== null ? v.text : v.built_in;
      reset.hidden = !v.overridden;
    } else {
      saved = v.text || "";
      reset.hidden = !v.stored;
    }
    area.value = saved;
    area.readOnly = !may("admin");
    elsewhere.hidden = true;
    changed();
  }

  // A load never replaces text typed meanwhile: it says the file changed
  // elsewhere instead. A failed first load leaves the editor read-only.
  async function load() {
    const mine = ++asked;
    try {
      const v = await get(api);
      if (stopped || mine !== asked) return;
      if (dirty()) elsewhere.hidden = false;
      else show(v);
    } catch (e) {
      if (!stopped && mine === asked) error.textContent = (view ? "" : "The stored text could not be loaded, so it cannot be edited now: ") + e.message;
    }
  }

  async function submit() {
    if (!view || busy || !dirty()) return;
    busy = true;
    error.textContent = "";
    message.textContent = "";
    changed();
    try {
      const v = await put(api, { text: area.value });
      asked++; // an older load's answer is not shown over this one
      show(v);
      message.textContent = isDefault && !v.overridden ? "Saved: it is the built-in text, so no edit is kept." : "Saved. Reviews started from now on use it.";
    } catch (e) {
      error.textContent = e.message;
    } finally {
      busy = false;
      changed();
    }
  }

  async function remove() {
    if (!view || busy) return;
    const sure = isDefault ? "Go back to the built-in text? The edit is removed." : "Remove the guidelines stored for this repository?";
    if (!window.confirm(sure)) return;
    busy = true;
    error.textContent = "";
    changed();
    try {
      const v = await del(api);
      asked++;
      show(v);
      message.textContent = isDefault ? "Back to the built-in text for reviews started from now on." : "Removed. Reviews of this repository use the default files.";
    } catch (e) {
      error.textContent = e.message;
    } finally {
      busy = false;
      changed();
    }
  }

  area.addEventListener("input", changed);
  area.addEventListener("keydown", (event) => {
    if ((event.ctrlKey || event.metaKey) && event.key === "s") {
      event.preventDefault();
      submit();
    }
  });

  // Leaving with unsaved text: the shell asks stay() before it leaves the
  // view (a link in the page, the back button); a reload or closing the tab
  // gets the browser's own question.
  const onUnload = (event) => {
    if (dirty()) {
      event.preventDefault();
      event.returnValue = "";
    }
  };
  window.addEventListener("beforeunload", onUnload);

  const onChanged = (e) => {
    const same = e && e.scope === what.kind && String(e.name).toLowerCase() === what.name.toLowerCase();
    if (!same) return;
    if (dirty()) elsewhere.hidden = false;
    else load();
  };
  const onResync = () => {
    if (!dirty()) load();
  };
  on("guidelines.changed", onChanged);
  on("live.resync", onResync);
  load();
  area.focus();
  const leave = () => {
    stopped = true;
    window.removeEventListener("beforeunload", onUnload);
    off("guidelines.changed", onChanged);
    off("live.resync", onResync);
  };
  leave.stay = () => dirty() && !window.confirm("Leave without saving? Your changes to the guidelines are lost.");
  return leave;
}
