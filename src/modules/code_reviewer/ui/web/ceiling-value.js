// The values of the two ceiling fields, in Settings and in a repository's
// rules. No imports: `devtools/ui/tests/ceiling-value.test.mjs` runs it.

// What a number field holds: null when it is empty, else the number. Text
// that is no number is an error, never "empty": a browser gives such a field
// the value "" and says so only in `validity.badInput`.
export function typed(input, label) {
  const text = input.value.trim();
  const n = Number(text);
  if (input.validity.badInput || Number.isNaN(n)) throw new Error(`${label}: that is no number. Give one, such as 0.50 or 200000, or leave the field empty.`);
  return text === "" ? null : n;
}

// Whether the server's environment sets this ceiling.
export const fixed = (ceiling, key) => ceiling.from[key] === "env";

// The text a field shows: the value in force where the environment sets it,
// else what is saved here.
export function shown(ceiling, key) {
  const v = fixed(ceiling, key) ? ceiling.in_force[key] : ceiling.saved[key];
  return v === null || v === undefined ? "" : String(v);
}

// Of the fields with unsaved text, those that keep it when the server's
// `ceiling` is shown again: all but one the environment sets by now.
export const kept = (changed, ceiling) => changed.filter((key) => !fixed(ceiling, key));

// How an estimate's ceiling is shown: `sure` when all of it likely fits,
// else the words over the files that come last (none given: null).
export function estimated(c) {
  const n = (c.last || []).length;
  const words = c.outcome === "will_be_cut" ? "Come last, so left out first" : "Come last, should it not all fit";
  return { sure: c.outcome === "likely_all", title: c.outcome !== "likely_all" && n ? `${words} (${n}):` : null };
}
