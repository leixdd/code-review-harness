// The code reviewer's entry: registers its page with the shell.

import { page } from "../../shell/registry.js";
import { drawList } from "./reviews.js";
import { drawReview } from "./review.js";

export default {
  id: "code_reviewer",
  setup(module) {
    page({
      id: module.id,
      nav: "Reviews",
      paths: ["/reviews"],
      draw(main, path, go) {
        const id = path.split("/")[2];
        return id ? drawReview(main, id) : drawList(main, go);
      },
    });
  },
};
