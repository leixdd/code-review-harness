// The notifications module's entry: registers its page (Notifications) with
// the shell and offers a repository's page its switch
// ("notifications.repository": repositoryCard(fullName) -> {el, stop()}).
// With this module off there is no such hook, and no card.

import { page, provide } from "../../shell/registry.js";
import { drawNotifications } from "./notifications.js";
import { repositoryCard } from "./repository.js";

export default {
  id: "notifications",
  setup(module) {
    provide("notifications.repository", repositoryCard);
    page({
      id: module.id,
      nav: "Notifications",
      paths: ["/notifications"],
      draw(main) {
        return drawNotifications(main);
      },
    });
  },
};
