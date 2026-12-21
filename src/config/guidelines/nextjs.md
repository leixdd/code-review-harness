<!-- Added for Next.js code. -->
- Server and client boundaries: a client component ("use client") importing server-only code or reading secrets; server-only values passed to the client as props; `"use client"` added where a server component would do.
- Environment variables: a secret exposed through a `NEXT_PUBLIC_` name, or a non-public variable read in client code (it will be undefined).
- Server actions and route handlers are public endpoints: each must check who is calling and validate its input itself, even when the page that uses it is protected.
- Data fetching: caching and revalidation that serve one user's data to another, or stale data after a write that does not revalidate; request-specific data (cookies, headers) read in code that is meant to be static.
- Redirects and rewrites built from user input (open redirect); `next/image` remote patterns that are wider than needed.
- Middleware that is relied on as the only authorisation check.
- Plain `<img>` and `<a>` where `next/image` and `next/link` matter for the page (large images, internal navigation).
