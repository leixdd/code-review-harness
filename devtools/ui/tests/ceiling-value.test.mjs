// The two ceiling fields of the page (decision 0041).
// Run: node --test devtools/ui/tests/*.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { fixed, shown, typed } from "../../../src/modules/code_reviewer/ui/web/ceiling-value.js";

const field = (value, badInput = false) => ({ value, validity: { badInput } });

test("text that is no number is refused, never taken as empty", () => {
  // A browser gives a number field with such text the value "".
  assert.throws(() => typed(field("", true), "Ceiling"), /^Error: Ceiling: that is no number/);
  assert.throws(() => typed(field("1,5"), "Ceiling"), /no number/);
  assert.equal(typed(field(" "), "Ceiling"), null);
  assert.equal(typed(field("0"), "Ceiling"), 0);
  assert.equal(typed(field("0.5"), "Ceiling"), 0.5);
});

test("a field the environment sets shows the value in force", () => {
  const ceiling = { from: { max_cost: "env", max_input_tokens: "saved" }, in_force: { max_cost: 2, max_input_tokens: 0 }, saved: { max_cost: 0.5, max_input_tokens: 0 } };
  assert.deepEqual([fixed(ceiling, "max_cost"), shown(ceiling, "max_cost")], [true, "2"]);
  assert.deepEqual([fixed(ceiling, "max_input_tokens"), shown(ceiling, "max_input_tokens")], [false, "0"]);
  const unset = { from: { max_cost: "default" }, in_force: { max_cost: 1 }, saved: { max_cost: null } };
  assert.equal(shown(unset, "max_cost"), "");
});
