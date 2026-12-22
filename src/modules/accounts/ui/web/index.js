// The accounts module's entry: one's own account (from the header), and for
// admins the accounts and the audit log.

import { page } from "../../shell/registry.js";
import { drawAccount } from "./account.js";
import { drawAccounts } from "./accounts.js";
import { drawAudit } from "./audit.js";

export default {
  id: "accounts",
  setup(module) {
    page({ id: module.id, nav: "Accounts", role: "admin", paths: ["/accounts"], draw: (main) => drawAccounts(main) });
    page({ id: module.id + "-audit", nav: "Audit log", role: "admin", paths: ["/audit"], draw: (main) => drawAudit(main) });
    page({ id: module.id + "-own", paths: ["/account"], draw: (main) => drawAccount(main) });
  },
};
