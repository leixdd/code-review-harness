---
status: accepted
date: 2026-12-22
decision-makers: the brief of backlog B-19 (one signed route, the secret from the environment, the payload only a hint, one path with the poller, polling stays), implementer (the rest, not yet reviewed by the owner)
---

# A webhook is a signed hint that makes the poller's own look happen sooner

## Context and Problem Statement

Automatic review polls: a new pull request waits up to a minute, and every look asks GitHub about every repository. Where GitHub can reach the server it can say itself that a pull request changed. That needs a route that writes and that nobody signs in for, on a server whose guard refuses exactly that (decision 0036), and a second way into the queue beside the poller's.

## Considered Options

- **What the payload is for:** the review's facts (head, draft, branches), or only which pull request to look at.
- **How the route is let through:** as an open route, or as a kind of its own.
- **Who judges:** rules of the webhook's own, or the poller's.
- **Where deliveries wait:** in memory, or in a queue table worked off by workers.
- **After many wrong signatures from an address:** refuse the address, or only slow the checking down.
- **Polling beside a webhook:** unchanged, off, or less often.

## Decision Outcome

From the brief: `POST /api/webhooks/github` is the only write open without sign-in, and takes only a valid `X-Hub-Signature-256` over the raw body, compared in constant time before the body is parsed. The secret is `REVIEWER_WEBHOOK_SECRET`, at least 32 characters, never stored, logged or shown, with `REVIEWER_WEBHOOK_SECRET_PREVIOUS` for changing it. The event, the repository's name and the number are read and nothing else; the pull request is asked of GitHub, and the poller's rules decide. Every right signature gets the same answer. Polling stays, and is what catches everything missed.

**Decided by the implementer, not yet reviewed by the owner:**

- **A need of its own, `Need::Signed`.** The guard lets through exactly the declared method and path, tells the handler no `Actor`, and applies neither the loopback and `Host` rules nor the cross-site check to it: GitHub's request comes from outside, through a proxy, and a signature says more than any of them. A test holds the list to this one route.
- **One look.** `poller::queue_new` judges and queues, for all open pull requests of a repository or for the one a webhook named. One look of a repository is made at a time, whoever makes it, and `insert_pull` refuses an automatic review of a head tried already, under its lock. A closed pull request, which a poll never sees, is left alone.
- **A burst is one look.** A look waits until a pull request has been quiet for 3 seconds, at most 10. The deliveries wait in memory. A stop loses them, and the first poll after a start looks at every repository; the page then says "left to the next poll".
- **1 MB at most.** A pull request event is tens of kilobytes. More is refused (413) and left to polling.
- **A right signature always passes.** Wrong ones are counted per address (an IPv6 /64); after 30 in a minute the answer is 429 and that address's requests are checked one at a time. Refusing the address itself would let anybody block GitHub: they can have GitHub send wrongly signed deliveries here from their own repository, and behind a proxy all callers may share one address. A header that is missing or malformed is refused before the body is read.
- **Every 15 minutes beside a working webhook.** A repository is left out of a poll only when a signed `pull_request` delivery came for it within 24 hours, the poller's last whole look at it was within 15 minutes and found nothing, and nothing has happened since that no webhook tells of: a changed setting, a review queued, running or finished, a delivery that could not be dealt with. Otherwise it is polled as before.
- **What is kept:** the delivery id, time, event, action, repository, number, outcome and review, for 7 days. GitHub lets a delivery be sent again for 3. Wrong signatures are counted in memory only, so they cannot fill the table.
- **JSON only.** GitHub's form encoding is refused with a sentence that GitHub's own list of deliveries shows.
- **404 when no secret is set,** which tells a caller that webhooks are off, as it tells the person setting them up.

### Consequences

- Good: a review starts seconds after the push, and a quiet repository with a webhook costs a fifteenth of the requests at the default interval.
- Good: a forged, repeated or stale delivery can at worst make the server look at a pull request it would have looked at anyway.
- Bad: the server must be reachable from outside, if only on this one path.
- Bad: when a webhook is removed on GitHub, that repository's pull requests can wait up to 15 minutes for up to a day.
- Bad: a wrong signature of the right form costs the reading and hashing of up to 1 MB. The proxy in front is the place for a harder limit.

## More Information

The signature check is tested with GitHub's published example ("Validating webhook deliveries"). Run against stand-ins only: no delivery of GitHub's own has been received. The nginx and Caddy examples of deploying.md were run as written (nginx 1.24, Caddy 2.6; only ports and certificates changed). The routes are in [api.md](../api.md#code-reviewer-webhooks), setting it up in [deploying.md](../deploying.md#webhooks).

To revisit: a GitHub App would bring its own webhook for all repositories; several server processes would need the waiting deliveries and the one-look lock in Postgres (B-25).
