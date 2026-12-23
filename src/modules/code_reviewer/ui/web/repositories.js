// The Repositories pages: connect a GitHub repository, its settings, its
// open pull requests with a Review button, and posting a finished review.
// Everything here is a request to the API and what it answers; GitHub's,
// a repository's and a model's words are put in as text. Both pages follow
// the server's events ("repository.changed", "pulls.changed", and the
// status of the reviews a pull request table shows), refetching once per
// burst; the forms, the review rules being typed and an open post preview
// are never redrawn by an event.

import { get, post, put, del } from "../../shell/api.js";
import { h, clear } from "../../shell/dom.js";
import { hook } from "../../shell/registry.js";
import { may, needs } from "../../shell/session.js";
import { field, statusBadge, toggle, when } from "./parts.js";
import { postPanel } from "./post-preview.js";
import { checkInShort } from "./merge-check.js";
import { reviewHistory } from "./follow-up.js";
import { rulesCard, rulesText } from "./review-rules.js";
import { waitingWords } from "./limits.js";
import { REVIEW_STATUS, debounced, fallback, listen } from "./live.js";

const AUTO_REVIEW = "Review new pull requests automatically";
const AUTO_POST = "Post reviews to the pull request automatically";
const NEW_COMMITS = "Review new commits on pull requests already reviewed";

async function githubNotice(into) {
  try {
    const g = await get("/github");
    if (!g.configured) {
      into.append(h("p", { class: "notice" },
        "GitHub is not connected: log in on the server's machine with `gh auth login`, or set REVIEWER_GITHUB_TOKEN, then restart the server."));
    }
  } catch {
    // The list below says what went wrong.
  }
}

export function drawRepositories(main, go) {
  const notice = h("div", {});
  const url = h("input", { id: "repo-url", placeholder: "owner/name or https://github.com/owner/name", spellcheck: "false", autocomplete: "off" });
  const note = h("div", { class: "note", role: "status" });
  const list = h("div", { class: "list" }, h("p", { class: "muted" }, "Loading…"));

  async function connect(event) {
    event.preventDefault();
    clear(note).append(h("p", {}, "Checking the repository on GitHub…"));
    try {
      const repo = await post("/repositories", { url: url.value });
      go("/repositories/" + repo.id);
    } catch (err) {
      clear(note).append(h("p", { class: "error" }, err.message));
    }
  }

  function row(r) {
    const removeArea = h("span", { class: "actions" });
    function askRemove() {
      clear(removeArea).append(
        h("span", { class: "small" }, `Remove ${r.full_name}? Its reviews are kept.`),
        h("button", { type: "button", class: "secondary danger", onclick: remove }, "Remove"),
        h("button", { type: "button", class: "secondary", onclick: () => { restore(); removeArea.querySelector("button").focus(); } }, "Keep"));
      removeArea.querySelector("button.danger").focus();
    }
    function restore() {
      clear(removeArea).append(h("button", { type: "button", class: "secondary", onclick: askRemove, "aria-label": `Remove ${r.full_name}` }, "Remove"));
    }
    async function remove() {
      try {
        await del("/repositories/" + r.id);
        load();
      } catch (err) {
        clear(removeArea).append(h("span", { class: "error" }, err.message));
      }
    }
    restore();
    return h("article", { class: "repo card" },
      h("header", { class: "repo-head" },
        h("a", { href: "/repositories/" + r.id }, h("strong", {}, r.full_name)),
        h("span", { class: "muted small" }, `${r.reviews} review${r.reviews === 1 ? "" : "s"}`)),
      h("fieldset", { class: "plain toggles", disabled: !may("admin") },
        toggle(`auto-review-${r.id}`, "Auto review", r.auto_review, (on) => put("/repositories/" + r.id, { auto_review: on }), null, `Auto review for ${r.full_name}`),
        toggle(`auto-post-${r.id}`, "Auto post", r.auto_post, (on) => put("/repositories/" + r.id, { auto_post: on }), null, `Auto post for ${r.full_name}`),
        toggle(`new-commits-${r.id}`, "New commits", r.review_new_commits, (on) => put("/repositories/" + r.id, { review_new_commits: on }), null, `Review new commits for ${r.full_name}`)),
      h("p", { class: "muted small" }, r.last_polled_at ? `Last checked ${when(r.last_polled_at)}.` : r.auto_review ? "Not checked yet." : "Automatic review is off."),
      r.auto_paused ? h("p", { class: "notice small" }, r.auto_paused) : null,
      r.last_error ? h("p", { class: "error small" }, r.last_error) : null,
      may("admin") ? removeArea : null);
  }

  let stopped = false;
  async function load() {
    try {
      const { repositories } = await get("/repositories");
      if (stopped) return;
      // Redrawn under the person's focus: it goes back to the same control.
      const focused = list.contains(document.activeElement) ? document.activeElement.id : null;
      clear(list);
      if (!repositories.length) list.append(h("p", { class: "muted" }, "No repository is connected yet."));
      for (const r of repositories) list.append(row(r));
      if (focused) document.getElementById(focused)?.focus();
    } catch (err) {
      if (!stopped) clear(list).append(h("p", { class: "error" }, err.message));
    }
  }
  const refresh = debounced(load);

  main.append(
    h("h1", {}, "Repositories"),
    notice,
    h("form", { class: "card", onsubmit: connect },
      h("h2", {}, "Connect a GitHub repository"),
      needs("admin",
        field("repo-url", "Repository", url, "The server's GitHub login must be able to see it."),
        h("div", { class: "actions" }, h("button", { type: "submit", class: "primary" }, "Connect"))),
      note),
    h("section", {}, h("h2", {}, "Connected"), list));
  githubNotice(notice);
  load();
  const unlisten = listen([[["repository.changed", "pulls.changed", "live.resync"], refresh]]);
  return () => {
    stopped = true;
    refresh.cancel();
    unlisten();
  };
}

// What a pull request's newest review says, and what can be done with it.
// `openPost(button)` opens the preview; while it is open the button is
// hidden, so the panel's own Post button is the only one of that name.
function reviewCell(review, openPost, panelFor) {
  if (!review) return h("span", { class: "muted" }, "Not reviewed");
  const parts = [h("a", { href: "/reviews/" + review.id }, statusBadge(review.status)), review.trigger === "auto" ? h("span", { class: "badge" }, "auto") : null];
  if (review.stale) parts.push(h("span", { class: "muted small block" }, "new commits since this review"));
  if (review.status === "failed") parts.push(h("span", { class: "error small block" }, review.error || "The review failed."));
  if (review.posted_url) {
    parts.push(h("span", { class: "small block" }, h("a", { href: review.posted_url, target: "_blank", rel: "noopener" }, "Posted")));
  } else if (review.status === "done") {
    if (review.post_error) parts.push(h("span", { class: "error small block" }, review.post_error));
    const opener = h("button", { type: "button", class: "secondary small-button", hidden: panelFor === review.id }, "Post to pull request");
    opener.addEventListener("click", () => openPost(opener));
    if (may("reviewer")) parts.push(opener);
  } else if (review.status === "queued" || review.status === "running") {
    if (review.waiting) parts.push(h("span", { class: "muted small block" }, waitingWords(review.waiting)));
    parts.push(h("span", { class: "muted small block" }, review.post ? "Posted when it finishes." : "Not posted by itself."));
  }
  parts.push(checkInShort(review.check));
  return h("span", {}, parts);
}

export function drawRepository(main, id) {
  const title = h("h1", {}, "Repository");
  const notice = h("div", {});
  const config = h("section", { class: "card" }, h("p", { class: "muted" }, "Loading…"));
  const pullsArea = h("div", {}, h("p", { class: "muted" }, "Loading the open pull requests from GitHub…"));
  const panelArea = h("div", {});
  const note = h("div", { class: "note", role: "status" });
  let repo = null;
  let stopped = false;
  let panelOpen = false;
  let panelFor = null;
  let busy = false;
  let autoQueued = false;
  // The reviews the table shows: their events refetch it.
  let shown = new Set();
  const poll = fallback(() => loadPulls(), 5000, () => busy && !panelOpen);

  // The review rules, drawn once; what is typed there is never replaced.
  const rulesArea = h("div", { class: "rules-area" });
  // The notifications module's switch, when that module is on.
  const toldArea = h("div", { class: "rules-area" });
  let told = null;
  let rules = null;
  let rulesSaved = 0;
  // What the table's "Not reviewed automatically" notes were worked out
  // from: when it changes, the table is asked for again.
  const settingsOf = (r) => JSON.stringify([r.auto_review, r.auto_since, r.review_new_commits, rulesText(r.rules)]);
  let pullsFor = null;

  const info = h("div", {});
  // The switches are drawn once (so focus stays put); the line under them
  // follows each answer.
  function drawConfig() {
    clear(config).append(
      h("h2", {}, "Configuration"),
      // `append` is the browser's: it takes no list, as `needs` may give, and no null.
      ...[needs("admin", toggle("auto-review", AUTO_REVIEW, repo.auto_review, async (on) => {
        repo = await put("/repositories/" + id, { auto_review: on });
        drawInfo();
      }, "When on, each pull request opened from now on is reviewed once, as soon as the server sees it."),
      toggle("review-new-commits", NEW_COMMITS, repo.review_new_commits, async (on) => {
        repo = await put("/repositories/" + id, { review_new_commits: on });
        drawInfo();
      }, "With automatic review on: when a pull request reviewed here gets new commits, only what changed since is reviewed, and findings already reported are not posted again. This covers every pull request reviewed here, also ones opened before automatic review was switched on (unlike first reviews). Review again does the same by hand."),
      toggle("auto-post", AUTO_POST, repo.auto_post, async (on) => {
        repo = await put("/repositories/" + id, { auto_post: on });
        drawInfo();
        loadPulls();
      }, "When off, a finished review waits here until you post it with the Post button. The merge check, if it is on in the review rules, is set either way."))].flat(),
      info);
    drawInfo();
  }

  function drawInfo() {
    clear(info).append(h("div", {},
      h("p", { class: "muted small" },
        repo.auto_review && repo.auto_since ? `Pull requests opened after ${when(repo.auto_since)} are reviewed automatically. ` : "",
        repo.auto_review && repo.review_new_commits ? "New commits on reviewed pull requests are reviewed too. " : "",
        repo.last_polled_at ? `Last checked ${when(repo.last_polled_at)}.` : ""),
      repo.auto_paused ? h("p", { class: "notice" }, repo.auto_paused) : null,
      repo.ceiling_note ? h("p", { class: "notice" }, repo.ceiling_note) : null,
      repo.last_error ? h("p", { class: "error" }, repo.last_error) : null));
  }

  function openPost(reviewId, opener) {
    if (panelOpen) return;
    panelOpen = true;
    panelFor = reviewId;
    opener.hidden = true;
    poll.stop();
    const close = () => {
      panelOpen = false;
      panelFor = null;
      clear(panelArea);
      loadPulls();
    };
    clear(panelArea).append(postPanel(reviewId, (review) => {
      panelOpen = false;
      panelFor = null;
      clear(panelArea).append(h("p", { class: "card" }, "Posted: ", h("a", { href: review.posted_url, target: "_blank", rel: "noopener" }, review.posted_url)));
      loadPulls();
    }, close));
    panelArea.scrollIntoView({ block: "start" });
  }

  async function startReview(number, button, body) {
    button.disabled = true;
    clear(note);
    try {
      const review = await post(`/repositories/${id}/pulls/${number}/reviews`, body || {});
      if (review.limit_warning) note.append(h("p", { class: "notice" }, review.limit_warning));
      // One refetch with the "pulls.changed" this causes.
      refreshPulls();
    } catch (err) {
      clear(note).append(h("p", { class: "error" }, err.message));
      button.disabled = false;
    }
  }

  async function loadPulls() {
    poll.stop();
    const before = rulesSaved;
    try {
      const { pulls, repository } = await get(`/repositories/${id}/pulls`);
      if (stopped) return;
      pullsFor = settingsOf(repository);
      // Asked for before the rules were saved here: it may have the old
      // ones, and the list is asked for again.
      if (before === rulesSaved) {
        repo = repository;
        if (rules) {
          rules.show(repo.rules);
          rules.listed(pulls, repo.auto_paused);
        }
      }
      const table = h("table", { class: "pulls" },
        h("thead", {}, h("tr", {}, ["Pull request", "Author", "Branch", "Updated", "Review", ""].map((t) => h("th", { scope: "col" }, t)))),
        h("tbody", {}, pulls.map((p) => {
          // Never reviewed: Review. New commits since: Review again (only
          // what changed). Reviewed at this head: the whole pull request again.
          const reviewed = (p.reviews || []).some((v) => v.status === "done");
          const again = reviewed && p.review && p.review.stale;
          // One held for the subscription's limit can be run by hand now.
          const held = p.review && p.review.waiting;
          const label = held ? "Review now" : !reviewed ? "Review" : again ? "Review again" : "Review whole again";
          const button = h("button", { type: "button", class: (reviewed && !again ? "secondary" : "primary") + " small-button", "aria-label": `${label}: pull request #${p.number}` }, label);
          button.addEventListener("click", () => startReview(p.number, button, reviewed && !again && !held ? { full: true } : {}));
          const busy = p.review && (p.review.status === "queued" || p.review.status === "running");
          if (busy && !held) button.disabled = true;
          return h("tr", {},
            h("td", { "data-label": "Pull request" }, h("a", { href: p.html_url, target: "_blank", rel: "noopener" }, `#${p.number}`), " ", p.title,
              p.draft ? [" ", h("span", { class: "badge muted" }, "draft")] : null),
            h("td", { "data-label": "Author" }, p.author),
            h("td", { "data-label": "Branch" }, h("code", {}, p.head_ref), " → ", h("code", {}, p.base_ref)),
            h("td", { "data-label": "Updated" }, when(p.updated_at)),
            h("td", { "data-label": "Review" }, reviewCell(p.review, (opener) => openPost(p.review.id, opener), panelFor),
              (p.auto_skipped || []).length ? h("span", { class: "muted small block auto-skipped" }, `Not reviewed automatically: ${p.auto_skipped.map((s) => s.why).join(", ")}.`) : null,
              (p.reviews || []).length > 1 ? reviewHistory(p.reviews) : null),
            h("td", { "data-label": "" }, may("reviewer") ? button : null));
        })));
      clear(pullsArea).append(
        h("p", { class: "muted" }, repo.auto_post
          ? "The review is posted to the pull request when it finishes."
          : "When a review finishes, preview it and post it with the Post button."),
        ...(may("reviewer") ? [] : [needs("reviewer")]),
        pulls.length ? table : h("p", { class: "muted" }, "No open pull requests."));
      drawInfo();
      shown = new Set(pulls.filter((p) => p.review).map((p) => p.review.id));
      autoQueued = pulls.some((p) => p.review && p.review.status === "queued" && p.review.trigger === "auto");
      busy = pulls.some((p) => p.review && (p.review.status === "queued" || p.review.status === "running"));
    } catch (err) {
      if (!stopped) clear(pullsArea).append(h("p", { class: "error" }, err.message));
    }
    if (!stopped) poll.arm();
  }
  const refreshPulls = debounced(loadPulls);

  // The repository changed (elsewhere, or its last look): the switches
  // follow unless one is being changed here, and the line under them.
  async function loadRepo() {
    const before = rulesSaved;
    try {
      const next = await get("/repositories/" + id);
      if (stopped || !repo) return;
      // Asked for before the rules were saved here: ask again.
      if (before !== rulesSaved) {
        refreshRepo();
        return;
      }
      repo = next;
      for (const [inputId, on] of [["auto-review", repo.auto_review], ["auto-post", repo.auto_post], ["review-new-commits", repo.review_new_commits]]) {
        const input = document.getElementById(inputId);
        if (input && !input.disabled) input.checked = on;
      }
      if (rules) rules.show(repo.rules);
      drawInfo();
      if (pullsFor !== null && pullsFor !== settingsOf(repo)) refreshPulls();
    } catch (err) {
      if (!stopped) clear(note).append(h("p", { class: "error" }, err.message));
    }
  }
  const refreshRepo = debounced(loadRepo);

  async function start() {
    try {
      repo = await get("/repositories/" + id);
      clear(title).append(repo.full_name);
      drawConfig();
      rules = rulesCard(id, repo.rules, (next) => {
        repo = next;
        rulesSaved += 1;
        drawInfo();
        refreshPulls();
      });
      clear(rulesArea).append(rules.el);
      const card = hook("notifications.repository");
      // Another module's: whatever goes wrong in it stays in its place.
      if (card && !stopped) {
        try {
          told = card(repo.full_name);
          clear(toldArea).append(told.el);
        } catch (err) {
          clear(toldArea).append(h("p", { class: "error" }, "The notifications of this repository cannot be shown: " + err.message));
        }
      }
    } catch (err) {
      clear(config).append(h("p", { class: "error" }, err.message));
      return;
    }
    loadPulls();
  }

  main.append(
    h("p", {}, h("a", { href: "/repositories" }, "← All repositories")),
    title,
    notice,
    config,
    rulesArea,
    toldArea,
    h("section", {}, h("h2", {}, "Open pull requests"), note, pullsArea),
    panelArea);
  githubNotice(notice);
  start();
  const unlisten = listen([
    ["pulls.changed", (d) => d.repository_id === id && refreshPulls()],
    ["repository.changed", (d) => d.id === id && refreshRepo()],
    [REVIEW_STATUS, (d) => shown.has(d.id) && refreshPulls()],
    // Each refetch asks GitHub, so only while an automatic review is queued.
    ["limits.changed", () => autoQueued && !panelOpen && refreshPulls()],
    ["live.resync", () => {
      refreshRepo();
      refreshPulls();
    }],
    ["live.state", poll.state],
  ]);
  // Unsaved rules: asked before leaving, by the shell (stay) or the browser.
  const onUnload = (event) => {
    if (rules && rules.dirty()) {
      event.preventDefault();
      event.returnValue = "";
    }
  };
  window.addEventListener("beforeunload", onUnload);
  const leave = () => {
    stopped = true;
    told?.stop?.();
    poll.stop();
    refreshPulls.cancel();
    refreshRepo.cancel();
    unlisten();
    window.removeEventListener("beforeunload", onUnload);
  };
  leave.stay = () => Boolean(rules && rules.dirty()) && !window.confirm("Leave without saving? Your changes to the review rules are lost.");
  return leave;
}
