// Reads `path` now, on "notifications.changed" and every 10 s while the live
// connection is away, and draws the newest answer. A change made here
// (`took`) wins over an answer asked for before it.

import { get } from "../../shell/api.js";
import { connected } from "../../shell/live.js";
import { on, off } from "../../shell/registry.js";

export function follow(path, draw, failed) {
  let asked = 0;
  let stopped = false;
  let soon = null;
  async function load() {
    const mine = ++asked;
    try {
      const data = await get(path);
      if (!stopped && mine === asked) draw(data);
    } catch (e) {
      if (!stopped && mine === asked) failed(e);
    }
  }
  const heard = () => {
    clearTimeout(soon);
    soon = setTimeout(load, 200);
  };
  const kinds = ["notifications.changed", "live.resync"];
  kinds.forEach((k) => on(k, heard));
  const timer = setInterval(() => connected() || load(), 10000);
  load();
  return {
    load,
    took() {
      asked += 1;
    },
    stop() {
      stopped = true;
      clearTimeout(soon);
      clearInterval(timer);
      kinds.forEach((k) => off(k, heard));
    },
  };
}
