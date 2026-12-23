# Notifications

Tells a channel when a review finds something serious, fails or needs a person, since nobody watches the page (backlog B-20, decision 0046). Everything is off until an admin ticks it. Connecting a channel, for the owner: [docs/notifications.md](../../../docs/notifications.md).

- **What you give it:** a channel's variables in the server's environment (`REVIEWER_NOTIFY_...`), and on the page which kind goes to which channel.
- **What you get:** a short message with what happened, the repository and number, the counts by severity and a link. Never code or a finding's comment; titles only when switched on.

## How it works

- `look.rs` works out what there is to tell from what the other modules have stored, through the plain functions in `Sources` (the shell hands them over): 2 s after an event that matters, every 30 s, and a whole day back at the start and every 10 minutes. The event bus only says when. A notice is a row, unique by channel, kind and subject (`owner/name#12@head`), so looking again tells nothing twice. Each source is read on its own, and each stored row: one that cannot be read keeps no other from being told.
- What has no row of its own (the budget's level, a hold) is compared with `notify_states`; the change and its notice are one transaction, and the first look is silent.
- `sender.rs` has a task per channel: puts what waits into one message, writes it as `sending`, sends it, and writes what came of it.
- `model.rs` is what makes a notice, the pace and what makes a title harmless; `words.rs` the message; both without a clock, table or network.
- `channels/` has a file per service. **To add one:** a file with a `Channel` (name, label, `setup`, `knows_repeats`, `send`), a line in `Channels::from_env`, and its name in `server/counters.rs` (`CHANNELS`, a test compares them).

## Once, or twice

LINE (its retry key) and the webhook (`X-Reviewer-Delivery`) tell a repeat: with no answer, the message is sent again until there is one or five tries are over. Slack and SMTP cannot: a message whose outcome is unknown, also because the server stopped while sending it, is sent once more and then listed as "Not known". So it arrives at most twice, and can be lost only if both tries were. Never twice for another reason.

## API (under `/api`)

Every route with its shapes: [docs/api.md](../../../docs/api.md#notifications). `GET|PUT /notifications`, `POST /notifications/channels/{channel}/test`, `GET /notifications/repositories`, `PUT /notifications/repositories/{owner}/{name}`. Reading is a viewer's, the rest an admin's. Event: `notifications.changed` `{}`.

## Tables (migrations 7000-7999)

7001: `notify_settings`, `notify_routes` (a switch that is on, and since when), `notify_channels`, `notify_repositories` (silenced), `notify_states`, `notify_deliveries` (one message; its text is removed once it ends), `notify_notices`. Kept 30 days. No address or secret.

## Page (`ui/web/`)

`notifications.js` is `/notifications`; `repository.js` the card on a repository's page (`notifications.repository` in the registry); `live.js` reads again on an event.

## With other modules

Imports none. With the code reviewer or the costs off, their kinds never happen. Switched off for a while, it tells at most the last 24 hours when it is back.
