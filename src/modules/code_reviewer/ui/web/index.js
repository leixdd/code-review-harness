// The code reviewer's entry: registers its pages with the shell: Reviews,
// Repositories, Settings and Calibration, and the header's "now running"
// widget.

import { page, status } from "../../shell/registry.js";
import { nowWidget } from "./now.js";
import { drawList } from "./reviews.js";
import { drawReview } from "./review.js";
import { drawRepositories, drawRepository } from "./repositories.js";
import { drawSettings } from "./settings.js";
import { drawCalibration } from "./calibration.js";

export default {
  id: "code_reviewer",
  setup(module) {
    status(nowWidget);
    page({
      id: module.id,
      nav: "Reviews",
      paths: ["/reviews"],
      draw(main, path, go) {
        const id = path.split("/")[2];
        return id ? drawReview(main, id, go) : drawList(main, go);
      },
    });
    page({
      id: module.id + "-repositories",
      nav: "Repositories",
      paths: ["/repositories"],
      draw(main, path, go) {
        const id = path.split("/")[2];
        return id ? drawRepository(main, id) : drawRepositories(main, go);
      },
    });
    page({
      id: module.id + "-settings",
      nav: "Settings",
      paths: ["/settings"],
      draw(main) {
        return drawSettings(main);
      },
    });
    page({
      id: module.id + "-calibration",
      nav: "Calibration",
      paths: ["/calibration"],
      draw(main) {
        return drawCalibration(main);
      },
    });
  },
};
