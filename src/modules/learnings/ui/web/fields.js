// The two fields a person fills when turning a kind of finding down: the
// reason and the paths it applies to. Used by the button on a finding and
// by the Learnings page.

import { h } from "../../shell/dom.js";

export const MAX_REASON = 500;

// `id`: a prefix for the fields' ids. Returns {node, read(), focus()}.
export function reasonAndScope(id, given = {}) {
  const reason = h("textarea", { id: `${id}-reason`, rows: "3", class: "lrn-text", "aria-describedby": `${id}-reason-help`, value: given.reason || "" });
  const count = h("p", { id: `${id}-reason-help`, class: "help" });
  const scope = h("input", { id: `${id}-scope`, type: "text", spellcheck: "false", autocapitalize: "off", "aria-describedby": `${id}-scope-help`, value: given.scope || "" });
  function counted() {
    const n = [...reason.value.trim()].length;
    count.textContent = `${n} of ${MAX_REASON} characters. The decision model reads it to tell the same kind from a different one, so say what is fine here and why.`;
    count.classList.toggle("error", n > MAX_REASON);
  }
  reason.addEventListener("input", counted);
  counted();
  const node = h("div", {},
    h("div", { class: "field" }, h("label", { for: `${id}-reason` }, "Why (optional)"), reason, count),
    h("div", { class: "field" }, h("label", { for: `${id}-scope` }, "Only in these paths (optional)"), scope,
      h("p", { id: `${id}-scope-help`, class: "help" }, "A folder such as ", h("code", {}, "src/legacy/"), ", a file, or a pattern such as ", h("code", {}, "*.test.ts"), " (in any folder). Empty: the whole repository.")));
  return { node, read: () => ({ reason: reason.value, scope: scope.value }), focus: () => reason.focus() };
}
