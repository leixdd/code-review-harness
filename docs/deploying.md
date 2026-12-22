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
