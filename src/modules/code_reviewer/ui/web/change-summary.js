// The summary of the change on a review's page (decision 0038): what the
// model wrote, what it was not shown, or why there is none. The words are
// the server's; what a model or a repository wrote is put in as text.

import { h } from "../../shell/dom.js";

const names = (files) => files.flatMap((f, i) => (i ? [", ", h("code", {}, f)] : [h("code", {}, f)]));

// The card of review `r`, or nothing when no summary was asked for.
export function changeSummary(r) {
  const s = r.change_summary;
  if (!s) return null;
  if (s.none) {
    return h("section", { class: "card change-summary", "aria-label": s.title },
      h("p", { class: s.failed ? "notice" : "muted" }, s.none, s.detail ? ` (${s.detail})` : ""));
  }
  return h("section", { class: "card change-summary", "aria-labelledby": "change-summary-title" },
    h("h2", { id: "change-summary-title" }, s.title),
    h("p", { class: "change-overview" }, s.overview),
    s.files.length ? h("ul", {}, s.files.map((l) => h("li", {}, names(l.files), ": ", l.what))) : null,
    s.notes.map((n) => h("p", { class: "muted small" }, n.text + ": ", names(n.files), n.more ? ` and ${n.more} more` : "", ".")),
    h("p", { class: "muted small" }, s.written_by));
}
