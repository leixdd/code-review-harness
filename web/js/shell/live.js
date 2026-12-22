// The server's events, live: one WebSocket to /api/events (see docs/api.md,
// "Events"). Each event the server sends is passed on through the
// registry's emit(kind, data), so a view subscribes with on(kind, fn) and
// leaves with off(kind, fn). Events are notifications: a view refetches
// what it shows over the API, or patches it from the small payload.
//
// It reconnects by itself (1 s, doubling to 15 s). After a reconnect, and
// when the server says this page fell behind ("resync"), it emits
// "live.resync": refetch, do not trust the gap. Every change of state is
// "live.state" {connected}; connected() says it now. While not connected,
// views fall back to asking the API every few seconds. The server closes the
// connection when the sign-in ends, and refuses one without: before each
// reconnect the shell looks whether it still holds (start's `before`).

import { emit } from "./registry.js";

let socket = null;
let open = false;
let wait = 1000;
let opened = false;
let before = async () => {};

export function connected() {
  return open;
}

function state(on) {
  if (open === on) return;
  open = on;
  emit("live.state", { connected: on });
}

function connect() {
  const url = (location.protocol === "https:" ? "wss://" : "ws://") + location.host + "/api/events";
  try {
    socket = new WebSocket(url);
  } catch {
    later();
    return;
  }
  socket.addEventListener("open", () => {
    wait = 1000;
    state(true);
    // The first open follows the views' own first load; a reconnect may
    // have missed events.
    if (opened) emit("live.resync", {});
    opened = true;
  });
  socket.addEventListener("message", (m) => {
    let frame;
    try {
      frame = JSON.parse(m.data);
    } catch {
      return;
    }
    if (!frame || typeof frame.kind !== "string" || frame.kind === "hello") return;
    if (frame.kind === "resync") emit("live.resync", {});
    else emit(frame.kind, frame.data || {}, frame.at);
  });
  socket.addEventListener("close", () => {
    socket = null;
    state(false);
    later();
  });
  // An error is followed by close, which reconnects.
}

function later() {
  setTimeout(() => before().then(connect, connect), wait);
  wait = Math.min(wait * 2, 15000);
}

// Starts once, from the shell.
export function start(look) {
  if (look) before = look;
  if (!socket) connect();
}
