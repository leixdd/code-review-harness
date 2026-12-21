// The costs module's entry: registers its page (Costs) with the shell and
// puts a small budget notice in the page header on every page (the shell's
// status area): nothing while the month is under its warning threshold.

import { page, status } from "../../shell/registry.js";
import { drawCosts } from "./costs.js";
import { budgetNotice } from "./notice.js";

export default {
  id: "costs",
  setup(module) {
    status(budgetNotice);
    page({
      id: module.id,
      nav: "Costs",
      paths: ["/costs"],
      draw(main) {
        return drawCosts(main);
      },
    });
  },
};
