---
status: accepted
date: 2026-12-23
decision-makers: the brief of backlog B-20 (four channels behind one trait, secrets and addresses from the environment only, off by default, what a message never holds, retries and digests), implementer (the rest, not yet reviewed by the owner)
---

# Notifications worked out from what is stored, and sent by a task per channel

## Context and Problem Statement

A critical finding or a failed review is only on the page and the pull request, and nobody watches the page. The owner wants a channel told, and will connect the real accounts later: that must need only variables and a test button.

## Considered Options

- **What starts a notice:** the event bus; an outbox row written by the module something happens in; or working it out from what is stored.
- **Email:** our own SMTP client, the `lettre` crate, or no email and the webhook instead.
- **An unknown outcome (no answer, a stop while sending):** never send again, always send again, or by what the receiver can tell apart.

## Decision Outcome

From the brief: the module and its trait, Slack's incoming webhook, LINE's Messaging API, email with TLS, a signed webhook; the environment only; titles off by default; bounded retries, `Retry-After`, a digest, expiry; nothing from the past.

**Decided by the implementer, not yet reviewed by the owner:**

- **Worked out from what is stored; events only say when to look.** The bus is in memory, so a stop would lose what it carried. An outbox would have the reviewer write another module's rows. Here a unique row per channel, kind and subject makes looking twice harmless. The cost: a few seconds' delay and a query every 30 seconds.
- **`lettre` for email** (MIT, maintained, no TLS stack of its own: it uses the rustls, ring and system certificates the server has). SMTP's dialogue, STARTTLS, header encoding and sign-in are where a client of our own would have its security faults. Slack, LINE and the webhook are one POST each on `reqwest`: no crate.
- **Seven kinds:** serious findings, failed, incomplete, the merge check, something waiting for a person (a draft and a withdrawal together), the budget, automatic reviews held (and going on). Only reviews of pull requests: whoever pastes a diff is watching it.
- **One notice per commit and kind.** Reviewing the same head again tells nothing, also when it finds something else; the rest of a cut review, which is of other files, may tell again.
- **A change of the settings first looks at what happened before it,** which the old settings tell. When that cannot be read, a change that would tell it wrongly or lose it (another severity, titles on, a hold or the budget on) is refused with a 503; one that only tells less always goes.
- **A source or a stored row that cannot be read stops nothing else:** the other sources are told, old rows are removed, and an odd message or notice ends as given up, listed.
- **A failed try is repeated by what the receiver can tell apart:** LINE and the webhook until there is an answer; Slack and email once more, so at most twice, rather than losing the message.
- **The pace:** the first message at once, then at most one every 5 minutes and 6 an hour per channel; five tries over about 40 minutes; 24 hours. LINE's used-up month is a refusal, not a wait.
- **A wrong variable switches off its channel only,** and so does a client that cannot be made (never one that follows redirects or has no time limit); it is named on the page and in the log. Slack's address must be Slack's own, so its messages cannot go elsewhere by a slip.
- **A viewer may read the page:** it names no address, and a repository and number they can see already. The server's words for a service's answer are fixed; the service's own are never shown, since they could quote the address.

### Consequences

- Good: a stop, a slow channel or a lost event loses nothing and delays no review; another channel is one file.
- Bad: built against stand-ins only. The formats come from the services' documentation (named in each file); the first real message is the owner's test.
- Bad: a Slack or email message can arrive twice when the server stops while sending it.
- Bad: one Slack channel, LINE group and list of receivers for the server; a repository can be silenced, not sent elsewhere.

## More Information

[docs/notifications.md](../notifications.md); [src/modules/notifications](../../src/modules/notifications/README.md). To revisit: when a team wants its repositories in a channel of their own, or minor failures drown the serious ones.
