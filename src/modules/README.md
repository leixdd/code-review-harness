# modules: layer 5

The features people use. Each module is one folder you can carry: its routes (`api.rs`), its JSON and pure logic (`model.rs`), its queries (`db.rs`), its workers, its tables (`migrations/`), its web page (`ui/web/`) and its README.

| Module | What it is for |
|---|---|
| [`code_reviewer`](code_reviewer/README.md) | Ask for a review, watch it run, read its findings. |
| [`insights`](insights/README.md) | See how the reviewer is doing: review records added up, marks on findings, the server's health. |
| [`costs`](costs/README.md) | What the reviews cost per review, repository and month, and a monthly budget that warns and can pause automatic review. |
| [`guidelines`](guidelines/README.md) | Edit the review guidelines in the page. |
| [`notifications`](notifications/README.md) | Tell Slack, LINE, a mailbox or another tool when a review finds something serious, fails or needs a person. |
| [`accounts`](accounts/README.md) | Sign in, roles, API tokens, and the audit log. Always on. |

## Rules

- Every route declares the role it needs in the module's `ROUTES` (`mod.rs`); one that does not is refused.
- A module never imports another module. Where one needs another's function, it declares the plain function it wants and the server shell hands it over when both are on.
- A module is switched on or off with `REVIEWER_MODULES`. Off means no routes, no migrations run and no page; its tables are never dropped.
- Logic stays behind the API; the page stays thin.

How to add one: [docs/modules.md](../../docs/modules.md).
