// The module's side of the live updates: subscribing a view to the
// server's events through the shell's registry (and leaving them), a
// debounce so a burst of events is one request, and the fallback that asks
// the API every few seconds only while the live connection is down.

import { on, off } from "../../shell/registry.js";
import { connected } from "../../shell/live.js";

// Every kind about one review (docs/api.md, "Events").
export const REVIEW = ["review.queued", "review.started", "review.stage", "review.progress", "review.finished", "review.failed", "review.posted", "review.post_failed"];
// The kinds that change a review's status or posting (not its progress).
export const REVIEW_STATUS = ["review.queued", "review.started", "review.finished", "review.failed", "review.posted", "review.post_failed"];

// listen([[kind or [kinds], fn], ...]) subscribes; the function it returns
// unsubscribes all of them (a view's cleanup).
export function listen(pairs) {
  const subs = [];
  for (const [kinds, fn] of pairs) {
    for (const kind of Array.isArray(kinds) ? kinds : [kinds]) {
      on(kind, fn);
      subs.push([kind, fn]);
    }
  }
  return () => subs.forEach(([kind, fn]) => off(kind, fn));
}

// fn once, `ms` after the last call; .cancel() drops a pending call.
export function debounced(fn, ms = 300) {
  let t = null;
  const d = () => {
    clearTimeout(t);
    t = setTimeout(() => {
      t = null;
      fn();
    }, ms);
  };
  d.cancel = () => clearTimeout(t);
  return d;
}

// Asks again (`load`) after `ms`, only while the live connection is down
// and `wanted()` says the view needs it. Call arm() after each load and on
// "live.state"; stop() when the view is left.
export function fallback(load, ms, wanted) {
  let t = null;
  const stop = () => {
    clearTimeout(t);
    t = null;
  };
  const arm = () => {
    stop();
    if (!connected() && wanted()) t = setTimeout(load, ms);
  };
  return { arm, stop, state: () => (connected() ? stop() : arm()) };
}
