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
   | `REVIEWER_BEHIND_PROXY` | `on` when your proxy adds the caller's address as the last of `X-Forwarded-For`. Failed sign-ins are then counted per caller, and the audit log shows the caller's address. **Never on without such a proxy**: anyone could write any address there. |
   | `REVIEWER_BIND` | Where the proxy reaches it, `127.0.0.1:8090`. If it must be another address, let only the proxy through to it. |

   The proxy must pass WebSocket upgrades on `/api/events`. For example, Caddy does all of this with:

   ```
   reviews.example.com {
       reverse_proxy 127.0.0.1:8090
   }
   ```

   nginx needs `proxy_http_version 1.1`, the `Upgrade` and `Connection` headers, `proxy_set_header Host $host` and `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for`.

4. **Add the others** on the Accounts page, or with `reviewer-server account add`. Scripts and other programs use an API token of an account of their own, with the lowest role that does.

The server warns at startup when it is reachable over plain http, or behind https without `REVIEWER_BEHIND_PROXY`.

## Webhooks

With polling (the default) nothing needs to reach the server. Where GitHub can reach it, a pull request is reviewed seconds after it opens or changes (decision 0040):

1. Make a secret of at least 32 characters, `openssl rand -hex 32`, set it as `REVIEWER_WEBHOOK_SECRET` in the server's environment and restart the server. It comes from the environment only and is never shown.
2. On GitHub, in the repository's **Settings, Webhooks, Add webhook**: the Payload URL from the server's Settings page (`https://reviews.example.com/api/webhooks/github`), content type `application/json`, the same secret, SSL verification enabled, and under "Let me select individual events" only **Pull requests**. GitHub sends a ping, which the Settings page then lists.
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
        request_body {
            max_size 1MB
        }
        reverse_proxy 127.0.0.1:8090
    }
    handle {
        respond 404
    }
}
```

nginx, in the public `server` block:

```
location = /api/webhooks/github {
    limit_except POST { deny all; }
    client_max_body_size 1m;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_pass http://127.0.0.1:8090;
}
location / { return 404; }
```

The Settings page shows the address made from `REVIEWER_PUBLIC_URL`; when the public name is another one, as here, give GitHub that one. Make the first admin before the proxy all the same: a rule mistyped there would otherwise open the whole server. The path itself needs no account and no sign-in, only the signature.

GitHub's addresses change and are listed at `https://api.github.com/meta` (`hooks`); letting only those through is a further limit, not a replacement for the secret.

If GitHub shows **401** for its deliveries, the secrets differ; **404**, no secret is set on the server; **400**, the content type is not `application/json`; **413**, the event was over 1 MB, and polling takes the pull request.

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
