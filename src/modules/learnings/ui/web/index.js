// The learnings module's entry: registers its page (Learnings) with the
// shell and offers other modules' pages the "Don't flag this here" button
// for a finding ("learnings.dismiss": dismissFor(reviewId) ->
// {node(finding), stop()}). A page that finds no such hook (this module
// off) shows no button and no link to a learning.

import { page, provide } from "../../shell/registry.js";
import { dismissFor } from "./dismiss.js";
import { drawLearnings } from "./learnings.js";

export default {
  id: "learnings",
  setup(module) {
    provide("learnings.dismiss", dismissFor);
    page({
      id: module.id,
      nav: "Learnings",
      paths: ["/learnings"],
      draw(main, path) {
        return drawLearnings(main, path);
      },
    });
  },
};
