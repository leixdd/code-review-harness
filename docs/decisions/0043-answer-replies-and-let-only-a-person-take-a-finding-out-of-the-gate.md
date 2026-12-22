---
status: accepted
date: 2026-12-22
decision-makers: the brief of backlog B-14 (off by default, who is answered, one shared path, what the model never withdraws, the merge check, limits, drafts, roles), implementer (the rest, not yet reviewed by the owner)
---

# Answer replies in their thread; the model may withdraw a finding, only a person takes it out of the merge check

## Context and Problem Statement

The harness posts review comments and never reads what is said to them. A developer who shows that a finding is wrong is met with silence, and the finding comes back. But whoever can comment writes text that a model then reads, and a finding can fail a required check (decision 0037). An answer to a reply must not become a way to talk the gate open.

## Considered Options

- **What a withdrawal does to the merge check:** nothing until a person confirms; or it counts at once when the second look agrees.
- **How our own comments are known:** by the login, by a mark in the text, or by ids stored here.
- **How a reply is taken once:** a lock, or a row whose key is GitHub's comment id.
- **How replies are found:** each pull request's threads, or one list per repository with `since` and an ETag; and a webhook.
- **Who holds back on what may never be withdrawn:** the instructions, or the code.

## Decision Outcome

From the brief: off by default, per repository. Answered are the pull request's author and the people of the repository, by `author_association` `OWNER`, `MEMBER` or `COLLABORATOR`; never bots or ourselves, nothing in a resolved thread or on a closed pull request. The poller and the webhook share one path, and a reply is answered once. One call per reply on a job of its own (`reply`). A withdrawal needs a reason in the code or the thread; a critical finding, a secret or a known vulnerability is only withdrawn by a person. A withdrawal by the model goes on failing the check until an admin confirms it on our page. It never makes a learning. With automatic posting off, an answer is a draft.

**Decided by the implementer, not yet reviewed by the owner:**

- **The code holds the line, not the instructions.** The model must quote its reason, and the quote must be in the code shown or in a person's message; otherwise the finding stands. What only a person may withdraw is decided after the model spoke, whatever it said. The words "Withdrawn" and "stands" are ours.
- **The second look agrees at 80%.** The decision model is asked whether the reason is true of the code and settles the finding. Under 80%, or with no answer, the finding stands and the thread says so. The line is not measured. With the check job on a chat model there is no second look: the withdrawal then rests on the quote, and on the admin for the check.
- **Ours are known by ids.** The ids of our line comments are read back from GitHub once, when the first reply to a review arrives; our answers' ids are stored. An answer carries a hidden mark with its row's id, for the one case where its id was not written: the server stopped, or GitHub's response was lost. The mark then finds it, only while its row has no id, and only on a comment by the login we post as (asked of GitHub then): anybody can copy a mark, and a copied one makes nobody's words ours.
- **The row is the claim.** `replies.comment_id` is unique. A row says `posting` before GitHub is asked; one found so is looked for in the thread by its mark first. If the thread cannot be read, nothing is posted. A person's Send looks first too.
- **A failure is put off, bounded, and ends with a person.** A row that fails waits behind the others; after 3 tries a reply is `failed` and an unposted answer a draft, with why on the page. GitHub's rate limit is waited out (what it says, else 2 minutes) and is no try, for a day at most. One comment that cannot be taken up does not keep the others from it, and the repository's page says so.
- **One worker.** Replies are answered one after another, so the limits need no lock.
- **Limits:** 3 answers in a thread; 10 replies of a pull request read by a model in an hour, also those that got `nothing`, since each costs a call. Then one message that a person should take over.
- **Replies wait** while the budget is spent with `pause_auto` or the subscription's limit holds automatic reviews; they are not dropped.
- **Replies written before the switch was turned on are not answered,** nor is one edited after it was read.
- **Polling:** one request per repository and look, a 304 when nothing changed; every 15 minutes where a comment webhook has worked within a day; none while GitHub has fewer than 500 requests left.
- **A withdrawal ends when the finding is found again on lines that changed,** or by a review of the whole pull request: it was about other code. It then counts again, confirmed or not. A draft or an answer on its way that was written before that no longer withdraws it. There is no way to take a confirmation back except such a review.
- **Costs** are counted beside the reviews (`replies` and its fields, a login's reported figure apart too) and in the billed total and the budget.
- **A model never writes a block GitHub applies with a click** (decision 0042): `post_review`'s rules drop the word that makes one from a code block in any prose of a model's, a finding's comment too.
- **A person's draft is posted as written,** with our footer and mark: it is their text, not a model's.

### Consequences

- Good: a wrong finding is withdrawn where the developer said why, and does not come back.
- Good: the worst a hostile reply can win is a wrong sentence in a thread and a label on our page; the check does not move.
- Bad: with the merge check on, a right withdrawal still waits for an admin.
- Bad: a `MEMBER` or a `COLLABORATOR` can be somebody who may only read. Being answered harms nobody, and arguing a finding away moves no check without an admin; and GitHub may show a private member of an organisation as `CONTRIBUTOR` or `NONE`, who is then not answered unless the pull request is theirs.
- Bad: findings listed in the summary (over 30, or off the diff) have no thread, so nobody can reply to them.
- Bad: one repository's many replies delay another's, as one worker answers all.

## More Information

Cases: [devtools/eval/replies](../../devtools/eval/replies/README.md). All nine passed once on Claude Sonnet with the decision model as the second look (2026-12-22): one sample each, and the second look was asked once (99.99%). Otherwise run against stand-ins only; GitHub itself has not been asked. Routes: [api.md](../api.md#replies-to-review-comments).

To revisit: the 80% line, once real withdrawals can be compared with what people decided; asking GitHub for a person's permission instead of the association (one request per person).
