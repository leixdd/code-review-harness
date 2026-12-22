// The Settings page's "Models per job" card (B-04, decision 0032): one row
// per model job (the review, the second look, the summary of the change,
// answers to replies) with its provider, model,
// effort and, where the provider is reached at one, base URL. It shows what
// is in force and where each value comes from (the environment, the saved
// setting, the default); a value the server's environment fixes is shown
// disabled with the variable to change. Saving sends PUT /api/settings
// {job_models: {<job>: {...} | null}}; the server checks it and refuses with
// a sentence. Keys are never asked for or sent: they come only from the
// server's environment. The server is the only judge: this file only shows
// and sends.

import { put } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { needs } from "../../shell/session.js";

const TITLES = { review: "Review", check: "Second look (check)", summary: "Summary of the change", reply: "Answers to replies" };
const FROM = { env: "environment", saved: "saved here", default: "default" };
const FIELDS = { provider: "provider", model: "model", effort: "effort", base_url: "base URL" };
// The older variables that still set a job's value where its own is unset.
const OLD = {
  review: { provider: "REVIEWER_PROVIDER", model: "REVIEWER_MODEL", effort: "REVIEWER_CLI_EFFORT or REVIEWER_REASONING_EFFORT", base_url: "REVIEWER_LLM_URL" },
  check: { provider: "REVIEWER_CHECK_WITH", model: "REVIEWER_CLASSIFIER_MODEL", base_url: "REVIEWER_CLASSIFIER_URL" },
};

export function modelsPerJob(onSaved) {
  const body = h("div", {}, h("p", { class: "muted" }, "Loading…"));
  const rows = new Map(); // job name -> row
  let providers = [];

  function provider(name) {
    return providers.find((p) => p.name === name) || { efforts: [], takes_base_url: false, default_model: "" };
  }

  // One job's row, drawn once and then filled from the server.
  function row(job) {
    const id = (f) => `job-${job.job}-${f}`;
    const env = (f) => `${job.env_prefix}_${f.toUpperCase()}`;
    const select = h("select", { id: id("provider"), "aria-describedby": id("provider-help") });
    for (const p of job.providers) select.append(h("option", { value: p }, p));
    const model = h("input", { id: id("model"), type: "text", autocomplete: "off", spellcheck: "false", "aria-describedby": id("model-help") });
    const effort = h("select", { id: id("effort"), "aria-describedby": id("effort-help") });
    const baseUrl = h("input", { id: id("base_url"), type: "url", autocomplete: "off", spellcheck: "false", inputmode: "url", "aria-describedby": id("base_url-help") });
    const help = {
      provider: h("p", { id: id("provider-help"), class: "help" }),
      model: h("p", { id: id("model-help"), class: "help" }),
      effort: h("p", { id: id("effort-help"), class: "help" }),
      base_url: h("p", { id: id("base_url-help"), class: "help" }),
    };
    const fieldOf = {
      model: h("div", { class: "field" }, h("label", { for: id("model") }, "Model"), model, help.model),
      effort: h("div", { class: "field" }, h("label", { for: id("effort") }, "Effort"), effort, help.effort),
      base_url: h("div", { class: "field job-url" }, h("label", { for: id("base_url") }, "Base URL"), baseUrl, help.base_url),
    };
    const followsNote = h("p", { class: "help" });
    const inForce = h("p", { class: "job-in-force", role: "status" });
    const problem = h("p", { class: "error", role: "alert" });
    const error = h("p", { class: "error", role: "alert" });
    const saved = h("span", { class: "muted", role: "status" });
    const unsaved = h("span", { class: "help", role: "status" });
    const save = h("button", { type: "submit", class: "primary" }, "Save");
    const reset = h("button", { type: "button" }, "Back to the defaults");
    const r = { job, select, model, effort, baseUrl, edited: false, fixed: [], data: job };

    function fillEffort(p, value) {
      const info = provider(p);
      clear(effort);
      if (!info.efforts.length) {
        effort.append(h("option", { value: "" }, "Takes none"));
        effort.disabled = true;
        return;
      }
      effort.disabled = r.fixed.includes("effort");
      effort.append(h("option", { value: "" }, `The provider's default${info.name === r.data.in_force?.provider && r.data.in_force?.from?.effort !== "saved" && r.data.in_force?.effort ? ` (${r.data.in_force.effort})` : ""}`));
      for (const e of info.efforts) effort.append(h("option", { value: e }, e));
      effort.value = info.efforts.includes(value) ? value : "";
    }

    // Which fields the chosen provider has, and which the environment fixes.
    function shape(values) {
      const p = select.value;
      // What the environment fixes depends on the provider chosen.
      const byProvider = r.data.fixed_by_provider || {};
      r.fixed = (byProvider[p] || r.data.fixed || []).filter((f) => f !== "provider").concat((r.data.fixed || []).includes("provider") ? ["provider"] : []);
      const follows = p === "auto" || p === "chat";
      const info = provider(p);
      for (const f of ["model", "effort", "base_url"]) fieldOf[f].hidden = follows;
      fieldOf.base_url.hidden = follows || !info.takes_base_url;
      clear(followsNote).append(follows
        ? (p === "auto"
          ? "auto: the decision model whenever the server's environment gives a key for it, else the review's own model. Its model and address are the decision model's settings."
          : "chat: the review job's own model, as set above.")
        : "");
      model.placeholder = info.default_model ? `Default: ${info.default_model}` : "The program's own default";
      baseUrl.placeholder = info.default_base_url ? `Default: ${info.default_base_url}` : "";
      if (!follows) fillEffort(p, values ? values.effort || "" : effort.value);
      select.disabled = r.fixed.includes("provider");
      model.disabled = r.fixed.includes("model");
      baseUrl.disabled = r.fixed.includes("base_url");
      for (const f of ["provider", "model", "effort", "base_url"]) {
        const fixedHere = r.fixed.includes(f);
        const base = {
          provider: `One of ${job.providers.join(", ")}.`,
          model: "The model's name as the provider knows it. Empty: the provider's default.",
          effort: "How hard the model thinks, where the provider takes it.",
          base_url: "The redacted diff and the findings are sent to this address: change it only to a server you trust. It must be https, on a host and port the server's environment gave a key for (the key is never set here, and is only sent to the place it was given for).",
        }[f];
        const old = (OLD[job.job] || {})[f];
        clear(help[f]).append(fixedHere ? `Set in the server's environment (${env(f)}${old ? `, or the older ${old}` : ""}): change it there. ` : "", base);
      }
    }

    function fill(data) {
      r.data = data;
      r.fixed = data.fixed || [];
      const now = data.in_force;
      clear(inForce);
      if (now) {
        const from = ["provider", "model", "effort", "base_url"].filter((k) => now.from[k]).map((k) => `${FIELDS[k]}: ${FROM[now.from[k]] || now.from[k]}`).join(", ");
        inForce.append(h("strong", {}, "In force: "), now.line, now.asked !== now.provider ? ` (asked as ${now.asked})` : "", ". ", h("span", { class: "muted" }, `From: ${from}.`));
      }
      clear(problem).append(data.problem || "");
      // While a person edits, keep their values, but what the environment
      // fixes is the server's new word for the provider they chose.
      if (r.edited) {
        shape();
        return;
      }
      const s = data.saved || {};
      select.value = r.fixed.includes("provider") || !s.provider ? (now ? now.asked : data.default_provider) : s.provider;
      model.value = r.fixed.includes("model") ? (now ? now.model : "") : s.model || "";
      baseUrl.value = r.fixed.includes("base_url") ? (now && now.base_url ? now.base_url : "") : s.base_url || "";
      shape({ effort: r.fixed.includes("effort") ? (now && now.effort) || "" : s.effort || "" });
    }

    const changed = () => {
      r.edited = true;
      clear(saved);
      clear(unsaved).append("Not saved.");
    };
    select.addEventListener("change", () => {
      changed();
      shape();
    });
    for (const el of [model, effort, baseUrl]) el.addEventListener("input", changed);
    effort.addEventListener("change", changed);

    async function send(value) {
      clear(error);
      clear(saved);
      try {
        const s = await put("/settings", { job_models: { [job.job]: value } });
        r.edited = false;
        clear(unsaved);
        show(s.job_models);
        saved.append(value === null ? "Back to the defaults. Reviews started from now on use them." : "Saved. Reviews started from now on use it; a running review keeps what it started with.");
        if (onSaved) onSaved(s);
      } catch (err) {
        error.append(err.message);
      }
    }
    function submit(event) {
      event.preventDefault();
      const p = select.value;
      const value = { provider: p };
      if (p !== "auto" && p !== "chat") {
        if (!r.fixed.includes("model") && model.value.trim()) value.model = model.value.trim();
        if (!r.fixed.includes("effort") && !effort.disabled && effort.value) value.effort = effort.value;
        if (!r.fixed.includes("base_url") && provider(p).takes_base_url && baseUrl.value.trim()) value.base_url = baseUrl.value.trim();
      }
      send(value);
    }
    reset.addEventListener("click", () => send(null));

    r.el = h("form", { class: "job", onsubmit: submit, "aria-labelledby": id("title") },
      h("h3", { id: id("title") }, TITLES[job.job] || job.job),
      h("p", { class: "help" }, job.about),
      inForce,
      problem,
      needs("admin", h("div", { class: "fields" },
        h("div", { class: "field" }, h("label", { for: id("provider") }, "Provider"), select, help.provider),
        fieldOf.model,
        fieldOf.effort),
      fieldOf.base_url,
      followsNote,
      unsaved,
      error,
      h("div", { class: "actions" }, save, reset, saved)));
    r.fill = fill;
    return r;
  }

  function show(jm) {
    if (!jm) return;
    if (jm.error) {
      clear(body).append(h("p", { class: "error" }, jm.error));
      rows.clear();
      return;
    }
    providers = jm.providers || [];
    if (!rows.size) clear(body);
    for (const job of jm.jobs || []) {
      let r = rows.get(job.job);
      if (!r) {
        r = row(job);
        rows.set(job.job, r);
        body.append(r.el);
      }
      r.fill(job);
    }
  }

  const el = h("section", { class: "card", id: "models-per-job" },
    h("h2", {}, "Models per job"),
    h("p", { class: "help" }, "Each model job has its own provider, model, effort and, for an API, base URL. A value set in the server's environment wins and is shown here fixed; a saved value applies to reviews started after saving, and a running review keeps what it started with; anything else is the default. Keys are never saved here: they come only from the server's environment."),
    body);
  return { el, show };
}
