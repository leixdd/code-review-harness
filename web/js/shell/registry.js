// What the modules that are on offer the page, and what they offer each
// other. The shell imports no module: it asks the server which are on
// (GET /api/modules), loads each one's entry file
// (/js/modules/<id>/index.js, by convention from the id), and each entry
// registers here what it brings:
//
//   page({id, nav, paths, draw, role})
//                                 a page: its nav label (none: not in the
//                                 navigation), the role it needs (none: any;
//                                 the server decides), the path prefixes
//                                 it answers, how it is drawn into <main>
//                                 (draw may return a leave function; a
//                                 leave.stay() that returns true keeps the
//                                 view, e.g. after asking about unsaved text)
//   provide(name, value)          something another module may use;
//   hook(name)                    gives it, or undefined when that module is
//                                 off, so a module hides what it cannot do
//   on(name, fn) / off(name, fn) / emit(name, ...args)
//                                 plain events between modules; the server's
//                                 events arrive here too (live.js): "review.
//                                 finished", "queue.changed", ..., and the
//                                 shell's own "live.state" {connected} and
//                                 "live.resync" (refetch what you show)
//   status(fn)                    a widget for the header's "now running"
//                                 area: fn() returns a DOM node the module
//                                 keeps up to date; the shell only places it

const pages = [];
const hooks = new Map();
const listeners = new Map();
const widgets = [];

export function page(p) {
  pages.push(p);
}

export function allPages() {
  return pages.slice();
}

export function provide(name, value) {
  hooks.set(name, value);
}

export function hook(name) {
  return hooks.get(name);
}

export function on(name, fn) {
  if (!listeners.has(name)) listeners.set(name, new Set());
  listeners.get(name).add(fn);
}

export function emit(name, ...args) {
  // A copy: a listener may unsubscribe while it runs; one that throws does
  // not stop the others.
  for (const fn of [...(listeners.get(name) || [])]) {
    try {
      fn(...args);
    } catch (e) {
      console.error(e);
    }
  }
}

export function off(name, fn) {
  const set = listeners.get(name);
  if (set) set.delete(fn);
}

export function status(fn) {
  widgets.push(fn);
}

export function allStatus() {
  return widgets.slice();
}
