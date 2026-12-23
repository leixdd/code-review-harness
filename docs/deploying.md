# Deploying where others can reach it

Out of the box the server listens on `127.0.0.1:8090`, has no account, and does whatever its own machine asks. To let others reach it:

1. **Make the first admin**, on the server's machine, with the server's `DATABASE_URL`:

   ```bash
   reviewer-server account add ada --role admin      # asks for the password, twice
   ```

   Or from a script, on standard input: `reviewer-server account add ada --role admin < password-file`. Never as an argument. There is no way to do this over HTTP. From then on everyone signs in, also on a server already running. Until then the server refuses to start on any address but a loopback one.

   **Before the proxy, not after.** Without an account the server does what its own machine asks, and a proxy on that machine looks like it: nginx connects from `127.0.0.1` and by default sends `Host: 127.0.0.1:8090`. The server refuses a request with a header proxies add (`Forwarded`, `X-Forwarded-*`, `X-Real-IP`, `Via`), but nginx's bare `proxy_pass` adds none, and such a proxy cannot be detected: everyone who reaches it would be an admin.

2. **Put a proxy with TLS in front** (Caddy, nginx, a load balancer) and keep the server itself on loopback or a private address. It speaks plain http only.

3. **Tell the server how it is reached:**

   | Variable | Value |
   |---|---|
   | `REVIEWER_PUBLIC_URL` | The address people open, `https://reviews.example.com`: a scheme and a host, not a path. With https the cookies are `Secure`. |
   | `REVIEWER_BEHIND_PROXY` | `on` when your proxy writes the caller's address into `X-Forwarded-For`; the last address there is the one read. Failed sign-ins, and wrong webhook signatures, are then counted per caller, and the audit log shows the caller's address. **On only when every way to the server goes through such a proxy**: anyone who reaches it past the proxy could write any address there. |
   | `REVIEWER_BIND` | Where the proxy reaches it, `127.0.0.1:8090`. If it must be another address, let only the proxy through to it. |

   The proxy must pass WebSocket upgrades on `/api/events`, and must write `X-Forwarded-For` itself, dropping what the caller sent. Caddy does both unasked (unless `trusted_proxies` is set):

   ```
   reviews.example.com {
       reverse_proxy 127.0.0.1:8090
   }
   ```

   nginx, with `$remote_addr` rather than the often seen `$proxy_add_x_forwarded_for`, which passes on what the caller wrote:

   ```
   server {
       listen 443 ssl;
       server_name reviews.example.com;
       ssl_certificate     /etc/ssl/reviews.example.com.pem;
       ssl_certificate_key /etc/ssl/reviews.example.com.key;
       client_max_body_size 6m;
       location / {
           proxy_set_header Host $host;
           proxy_set_header X-Forwarded-For $remote_addr;
           proxy_pass http://127.0.0.1:8090;
       }
       location = /api/events {
           proxy_http_version 1.1;
           proxy_set_header Upgrade $http_upgrade;
           proxy_set_header Connection "upgrade";
           proxy_set_header Host $host;
           proxy_set_header X-Forwarded-For $remote_addr;
           proxy_pass http://127.0.0.1:8090;
       }
   }
   ```

4. **Add the others** on the Accounts page, or with `reviewer-server account add`. Scripts and other programs use an API token of an account of their own, with the lowest role that does.

The server warns at startup when it is reachable over plain http, or behind https without `REVIEWER_BEHIND_PROXY`.

## Webhooks

With polling (the default) nothing needs to reach the server. Where GitHub can reach it, a pull request is reviewed seconds after it opens or changes (decision 0040):

1. Make a secret of at least 32 characters, `openssl rand -hex 32`, set it as `REVIEWER_WEBHOOK_SECRET` in the server's environment and restart the server. It comes from the environment only and is never shown.
2. On GitHub, in the repository's **Settings, Webhooks, Add webhook**: the Payload URL from the server's Settings page (`https://reviews.example.com/api/webhooks/github`), content type `application/json`, the same secret, SSL verification enabled, and under "Let me select individual events" only **Pull requests** (and **Pull request review comments** for a repository that answers replies; without them the poller finds the replies). GitHub sends a ping, which the Settings page then lists.
3. Connect the repository on the Repositories page, with automatic review on. The webhook changes when a pull request is looked at, not which ones are reviewed.

The server never makes the webhook itself. Polling goes on beside it, at least every 15 minutes, and catches what was missed.

**To change the secret without a gap:** put the old one in `REVIEWER_WEBHOOK_SECRET_PREVIOUS` and the new one in `REVIEWER_WEBHOOK_SECRET`, restart, change it on GitHub, then remove the old one and restart.

**To expose only this path:** publish `POST /api/webhooks/github` and nothing else, and keep the page and the rest of the API on the private network. Caddy:

```
hooks.example.com {
    @github {
        method POST
        path /api/webhooks/github
    }
    handle @github {
        reverse_proxy 127.0.0.1:8090
    }
    handle {
        respond 404
    }
}
```

nginx:

```
server {
    listen 443 ssl;
    server_name hooks.example.com;
    ssl_certificate     /etc/ssl/hooks.example.com.pem;
    ssl_certificate_key /etc/ssl/hooks.example.com.key;
    location = /api/webhooks/github {
        limit_except POST { deny all; }
        client_max_body_size 1m;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_pass http://127.0.0.1:8090;
    }
    location / { return 404; }
}
```

Both write the caller's address into `X-Forwarded-For` and drop what the caller sent. With `REVIEWER_BEHIND_PROXY=on` wrong signatures are then counted per caller; with it off they all count as the proxy's. Neither blocks a delivery that is signed right.

The Settings page shows the address made from `REVIEWER_PUBLIC_URL`; when the public name is another one, as here, give GitHub that one. Make the first admin before the proxy all the same: a rule mistyped there would otherwise open the whole server. The path itself needs no account and no sign-in, only the signature.

GitHub's addresses change and are listed at `https://api.github.com/meta` (`hooks`); letting only those through is a further limit, not a replacement for the secret.

If GitHub shows **401** for its deliveries, the secrets differ; **404**, no secret is set on the server; **400**, the content type is not `application/json`; **413**, the event was over 1 MB, and polling takes the pull request.

## Notifications

Slack, LINE, email or another tool, told by the server: [notifications.md](notifications.md) says which variables each needs. They are secrets, in the server's environment only. The server connects out to `hooks.slack.com`, `api.line.me`, the mail server's port or the webhook's host over TLS; `HTTPS_PROXY` holds for all but mail. A server that sets `REVIEWER_MODULES` itself must add `notifications` to it.

## Metrics and logs

**Metrics** (decision 0044): `GET /api/metrics/prometheus`. Prometheus signs in with an API token, as any other program. Make an account of its own with the role `viewer`, sign in as it, make a token on "Your account", and put it alone in a file only Prometheus can read. The token reads everything a viewer can, findings included, not only the metrics: treat it so, and revoke it on that page when it is not used any more.

```yaml
scrape_configs:
  - job_name: reviewer
    scheme: https
    metrics_path: /api/metrics/prometheus
    scrape_interval: 30s
    scrape_timeout: 25s
    authorization:
      credentials_file: /etc/prometheus/reviewer-token
    static_configs:
      - targets: ["reviews.example.com"]
```

Alerts to start from (the lines are ours; set your own):

```yaml
groups:
  - name: reviewer
    rules:
      - alert: ReviewerQueueStuck
        expr: reviewer_queue_oldest_wait_seconds > 1800 and on(instance, job) max by (instance, job) (reviewer_automatic_reviews_held) == 0
        for: 10m
        annotations: {summary: "A review has waited over 30 minutes and nothing holds it"}
      - alert: ReviewerDatabaseNotRead
        expr: max by (instance, job) (reviewer_metrics_read_failed) == 1
        for: 5m
        annotations: {summary: "The metrics cannot be read from the database: the server's log says why"}
      - alert: ReviewerReviewsFailing
        expr: sum by (instance, job) (increase(reviewer_reviews_finished_total{outcome="failed"}[1h])) >= 3
        annotations: {summary: "3 or more reviews failed in an hour: each one's page says why"}
      - alert: ReviewerIncompleteRising
        # Without those only a ceiling cut: that is a limit somebody set.
        expr: sum by (instance, job) (increase(reviewer_reviews_finished_total{outcome="incomplete"}[6h])) - sum by (instance, job) (increase(reviewer_reviews_cut_by_ceiling_total[6h])) > 0.2 * sum by (instance, job) (increase(reviewer_reviews_finished_total[6h]))
        for: 30m
        annotations: {summary: "More than a fifth of the reviews were incomplete, not counting those only their ceiling cut"}
      - alert: ReviewerModelNotAnswering
        expr: sum by (instance, job) (rate(reviewer_model_requests_total{outcome="no_answer"}[30m])) > 0.2 * sum by (instance, job) (rate(reviewer_model_requests_total[30m]))
        for: 10m
        annotations: {summary: "More than a fifth of the requests to a model got no answer"}
      - alert: ReviewerLimitNear
        expr: reviewer_subscription_used_ratio > 0.9 or (reviewer_github_rate_limit_remaining < 500 and reviewer_github_rate_limit_reset_time_seconds > time())
        annotations: {summary: "The subscription's or GitHub's limit is nearly used up"}
```

Which job a model did is the label `model_job` (`job` is Prometheus's own): `sum by (model_job) (rate(reviewer_model_tokens_total[1h]))`. `REVIEWER_METRICS_REPOSITORIES=20` also counts reviews by repository, the first 20 by name and the rest as `other`; repository names are then readable to whoever reads your Prometheus.

**Logs** go to standard error. `REVIEWER_LOG_FORMAT=json` writes one JSON object per line (`time`, `level`, `event`, `message` and fields such as `review`, `repository`, `pull`, `secs`), which Promtail, Vector, Fluent Bit or `journalctl -o cat` pass on as they are; `REVIEWER_LOG_LEVEL` is `error`, `warn`, `info` (the default) or `debug`, which has a line for each request. Filter on `event`: `review.failed`, `model.request_failed`, `sign_in.refused` (a warning), `stop.failed`. The field `error` says what kind of failure it was: our own sentence in full, the HTTP status or the database's code, `no connection: connection refused`, `no answer in time`, which rule a model's reply broke; of a text GitHub, a provider or an agent wrote, only what it reads like (`not logged in`, `out of credit`, `a limit was reached`) and its length. Lines about a model's requests carry the `review` they were for. A line never holds code, a prompt or an answer, a title, a comment or a secret; the whole sentence of a failed review is on its page. Two things still come out as plain text: a wrong argument or variable refused before the log starts, and what the `account` commands print.

## On the server's machine

```bash
reviewer-server account list
reviewer-server account password ada      # forgotten: a new one; ends its sessions and tokens
reviewer-server account unlock ada        # too many failed sign-ins on the name
```

Each but `list` leaves an entry in the audit log. Whoever has the database has everything: these commands need only `DATABASE_URL`.

## What this does not do

- No TLS of its own, no second factor, no single sign-on, no password reset by email (an admin or the command sets a new one).
- One server process per database.
- An admin can point a model job at another address, which then receives the diffs. Keys stay in the environment and are sent only to the addresses set there (decision 0032).
- The audit log is append-only through the API. Whoever can write to the database can change it. An admin can have entries older than 30 days or more removed; that they did, and what the setting was before, stays in the log for good.
