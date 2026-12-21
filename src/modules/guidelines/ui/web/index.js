// The guidelines module's entry: registers its page (Guidelines) with the
// shell. The page lists the default guideline files and the repositories,
// edits one at a time and previews what the reviewer will be told.

import { page } from "../../shell/registry.js";
import { drawGuidelines } from "./guidelines.js";

export default {
  id: "guidelines",
  setup(module) {
    page({
      id: module.id,
      nav: "Guidelines",
      paths: ["/guidelines"],
      draw(main, path, go) {
        return drawGuidelines(main, path, go);
      },
    });
  },
};
