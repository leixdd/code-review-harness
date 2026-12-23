# Connecting notifications

The reviewer can tell a Slack channel, a LINE group, a mailbox or another tool when a review finds something serious, fails or waits for a person. Everything is built and off. To go live: set the channel's variables on the server, restart it, press **Send a test** on the page **Notifications**, then tick what goes where. No code changes.

It was built against stand-ins, not against the real services. The test button is the first real message, so do not skip it.

Every variable below is a secret, or an address only the server needs. Set them in the server's environment (docs/deploying.md), never in the repository or a chat. The page never shows them: it says "Set up", or which variable is missing.

## Before you start

- Set `REVIEWER_PUBLIC_URL` (docs/deploying.md), so that messages link to our page. Without it they link to the pull request.
- The server must be able to reach the service: `hooks.slack.com` and `api.line.me` over https (443), your mail server over SMTP on its port (465, or the one you set, often 587).
- If the server's environment sets `REVIEWER_MODULES`, add `notifications` to it.
- Restart the server after changing a variable: they are read once, at the start.

## Slack

1. On https://api.slack.com/apps choose **Create New App**, **From scratch**, name it, and pick the workspace.
2. Open **Incoming Webhooks**, switch it on, **Add New Webhook to Workspace**, and choose the channel. A workspace may need its admin to approve this.
3. Copy the address (`https://hooks.slack.com/services/...`). Whoever has it can post to that channel.

```sh
REVIEWER_NOTIFY_SLACK_URL=https://hooks.slack.com/services/...
```

One address is one Slack channel. For another channel, add a webhook and replace the address.

## LINE

LINE Notify ended in 2025. This uses a LINE Official Account with the Messaging API, whose free plan has a small number of messages a month: a message to a group counts once for each member.

1. Make a LINE Official Account, and switch on the **Messaging API** in its manager (https://manager.line.biz, Settings).
2. On https://developers.line.biz/console/ open the account's channel. Under **Messaging API** issue a **Channel access token**.
3. To tell a group: allow the account to join groups there, and invite it to the group. The group's id (`C` and 32 digits) is only in what LINE sends to a webhook when the account joins or somebody writes: whoever runs that webhook reads `source.groupId`. To tell one person: that person adds the account as a friend; your own id (`U...`) is under **Basic settings**, "Your user ID".

```sh
REVIEWER_NOTIFY_LINE_TOKEN=...
REVIEWER_NOTIFY_LINE_TO=C0123456789abcdef0123456789abcdef
```

LINE also answers "taken" when a person has blocked the account or never added it: look whether the test really arrived.

## Email

From your mail provider you need the server's name, and a user and password that may send. Many (Google, Microsoft) want an *app password*, or an SMTP relay, instead of a person's own password.

```sh
REVIEWER_NOTIFY_SMTP_HOST=smtp.example.com
REVIEWER_NOTIFY_SMTP_USER=reviewer@example.com
REVIEWER_NOTIFY_SMTP_PASSWORD=...
REVIEWER_NOTIFY_EMAIL_FROM=reviewer@example.com
REVIEWER_NOTIFY_EMAIL_TO=team@example.com
```

- `REVIEWER_NOTIFY_EMAIL_TO` takes up to 20 addresses with commas between them; each receiver sees the others.
- The port is 465, with TLS from the start. If your provider names port 587, add `REVIEWER_NOTIFY_SMTP_PORT=587`: STARTTLS is then used, and required. `REVIEWER_NOTIFY_SMTP_TLS` (`implicit`, `starttls`) is only for a provider that does it another way round. Mail is never sent without TLS, except to a mail server on the same machine (`off`).
- "Sent" means the mail server took it. If it does not arrive, look in the spam folder, and at the domain's SPF and DKIM.

## Webhook (any other tool)

For Teams, Discord or a script of your own, through something small that receives our JSON and passes it on: those services do not take this shape directly.

```sh
REVIEWER_NOTIFY_WEBHOOK_URL=https://tools.example.com/reviewer
REVIEWER_NOTIFY_WEBHOOK_SECRET=...   # openssl rand -hex 32
```

The receiver gets a `POST` with `Content-Type: application/json`:

```json
{
  "id": "0f9d...", "at": "2026-12-23T10:00:00Z", "test": false,
  "text": "ann/shop #12: 1 critical finding.\nhttps://reviews.example.com/reviews/...",
  "notices": [{
    "kinds": ["findings"], "text": "ann/shop #12: 1 critical finding.",
    "repository": "ann/shop", "pull_request": 12, "review_id": "7c1e...",
    "findings": { "critical": 1, "major": 0, "minor": 0, "trivial": 0, "info": 0 },
    "titles": [], "until": null, "times": 1, "url": "https://reviews.example.com/reviews/..."
  }],
  "more": 0
}
```

`kinds` are `findings`, `failed`, `incomplete`, `check`, `waiting`, `budget`, `held`; `findings` is null where there are none to count; `more` counts notices left out of a long message.

Checking it, before reading the body as JSON:

1. `X-Reviewer-Signature` is `sha256=` and the HMAC-SHA256, in lower-case hexadecimal, with the secret, over `X-Reviewer-Timestamp`, a dot, and the body's exact bytes. Compare in constant time.
2. Refuse a timestamp (Unix seconds) more than 5 minutes away.
3. `X-Reviewer-Delivery` is the same when a message is sent again: drop one seen before.

An example to test against: secret `0123456789abcdef0123456789abcdef`, timestamp `1766480000`, body `{"id":"x"}` give `sha256=eefb609c6e14ac9e565f5f7877ef9a2641686634dea16c3d9fedf1deb838d0c5`.

Answer 2xx within 15 seconds. 429 and 5xx are tried again (`Retry-After` is kept to); any other answer, a redirect included, is final.

## What happens after

- Nothing from before a switch was on is told, and nothing about a repository while it is silenced.
- A channel's first message goes at once. What happens in the 5 minutes after it comes together in one message, and there are at most 6 messages an hour. What cannot be sent within 24 hours is dropped, and listed.
- The same commit reviewed again is not told again.
- A review that the Claude subscription's limit stopped is told as incomplete, with when the limit resets. An automatic one that waits in the queue for the reset is not told of by itself: "Automatic reviews held" says it once.
- Messages hold the repository, the number, how many findings of each severity, and a link. Never code or a comment. Finding titles only with **Include finding titles**, which is off: a title can say what is wrong with code that is not public. Switched off again, they also go from messages still to be sent.
- If the server stops at the very moment a Slack or email message is sent, that one can arrive twice. LINE sorts a repeat out itself, and a webhook's receiver can.
- `REVIEWER_NOTIFY_GATHER_SECS` (300), `REVIEWER_NOTIFY_HOURLY` (6) and `REVIEWER_NOTIFY_RETRY_SECS` (30) change the pace; they rarely need it.

## What an error means

The page says each in a sentence. The usual ones:

| On the page | What to do |
|---|---|
| Not set up, with a variable's name | Set that variable and restart. |
| "... cannot be used: ..." | The variable is there but wrong; the sentence says how. |
| The service could not be reached | The address, or a firewall between the server and the service. Tried again by itself. |
| Slack does not know this webhook any more | The webhook or its app was removed: make a new one. |
| The Slack channel is archived / gone | Make a webhook for another channel. |
| LINE does not accept the token | Issue a new token. |
| LINE does not know the receiver | The id is wrong, or the account is not in the group: invite it. |
| This month's LINE messages are used up | A larger plan, or wait for the next month. |
| The mail server did not accept the user name or password | Most often: an app password is needed. |
| The mail server refused the sender or a receiver | The sender must be an address that user may send from. |
| The connection to the mail server could not be made safe (TLS) | The port and `REVIEWER_NOTIFY_SMTP_TLS` do not fit, or the server's name is not the one in its certificate. |
| The receiver did not accept the signature | Both sides need the same secret, and clocks that agree. |
| Not known | No answer came. It may have arrived: look there. |

A message refused for good is not sent again. Press **Send a test** once it is put right; what happens from then on is told.
