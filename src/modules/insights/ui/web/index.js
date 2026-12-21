// The insights module's entry: registers its page (Insights) with the shell
// and offers other modules' pages the mark buttons for a finding
// ("insights.feedback": feedbackFor(reviewId) -> {node(findingId), stop()}).
// A page that finds no such hook (this module off) shows no buttons.

import { page, provide } from "../../shell/registry.js";
import { drawDashboard } from "./dashboard.js";
import { feedbackFor } from "./feedback.js";

export default {
  id: "insights",
  setup(module) {
    provide("insights.feedback", feedbackFor);
    page({
      id: module.id,
      nav: "Insights",
      paths: ["/insights"],
      draw(main, path, go) {
        return drawDashboard(main, go);
      },
    });
  },
};
