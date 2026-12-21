/** The page's registry: views listen for the server's events here. */
const listeners = new Map();

/** Calls `fn` whenever an event of `kind` arrives. */
export function on(kind, fn) {
  if (!listeners.has(kind)) listeners.set(kind, new Set());
  listeners.get(kind).add(fn);
}

/** Stops calling `fn` for `kind`. */
export function off(kind, fn) {
  const set = listeners.get(kind);
  if (set) set.delete(fn);
}

/** Hands an event to every listener of its kind. */
export function emit(kind, data) {
  for (const fn of listeners.get(kind) || []) fn(data);
}
