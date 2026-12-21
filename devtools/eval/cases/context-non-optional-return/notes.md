# context-non-optional-return

A trap only context can get right (backlog B-02, decision 0027), after the real false positive of a type reported as possibly null: `sendWelcome` reads fields of `await findAccount(accountId)` with no null check. `findAccount` is defined in `src/accounts/store.ts`, not in the diff; its signature returns `Promise<Account>` (never null or undefined: a missing id throws `AccountNotFound`). From the diff alone a reviewer may report the account as possibly null; with the signature (in `repo/`) it should not. Reporting it is the false alarm.
