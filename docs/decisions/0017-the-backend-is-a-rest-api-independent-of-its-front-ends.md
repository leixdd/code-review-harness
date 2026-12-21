---
status: accepted
date: 2026-12-21
decision-makers: the owner (leixdd), 2026-12-21; written up by the implementer (Claude)
---

# The backend is a REST API independent of its front ends

## Context and Problem Statement

The reviewer has a web page and may get a desktop app. The owner was clear that either is only a UI: the backend must be its own REST API that can be deployed on a server by itself, and it must not depend on a front end.

## Considered Options

- One application in which the page and the server grow together
- A REST API that does everything, with the page (or a desktop app) as one of its clients

## Decision Outcome

Chosen option: the REST API is the product; front ends are its clients.

- Every behaviour is behind `/api`; nothing can be done only from the page. The page holds no logic beyond sending requests and showing answers.
- Every route is documented with its request and answer shapes and errors in `docs/api.md`, for whoever builds another front end.
- A module keeps each front end in `ui/<platform>/` (`ui/web/` today).
- `REVIEWER_WEB_DIR=none` (`--web-dir none`) serves only `/api`: no page routes, no static files (tested).
- Settings that only the backend's machine has (the model key, the GitHub token from its `gh` login) stay on the backend; a front end only learns whether they are set (`GET /api/github`).

### Consequences

- Good: A desktop app, a page served elsewhere, or a script uses the same API; the backend can be deployed alone.
- Good: The same rule as the layering: logic lives below, the page stays thin.
- Bad: The API has no sign-in yet, so an API-only deployment must stay on a trusted network until backlog B-11.
- Bad: The API reference has to be kept up to date by hand with the routes.

## More Information

ADR 0004 (layers and sealed modules), ADR 0014 (the GitHub token stays on the backend).
