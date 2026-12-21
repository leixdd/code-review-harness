// What the modules that are on offer the page, and what they offer each
// other. The shell imports no module: it asks the server which are on
// (GET /api/modules), loads each one's entry file
// (/js/modules/<id>/index.js, by convention from the id), and each entry
// registers here what it brings:
//
//   page({id, nav, paths, draw})  a page: its nav label, the path prefixes
//                                 it answers, how it is drawn into <main>
//   provide(name, value)          something another module may use;
//   hook(name)                    gives it, or undefined when that module is
//                                 off, so a module hides what it cannot do
//   on(name, fn) / emit(name, ...args)   plain events between modules

const pages = [];
const hooks = new Map();
const listeners = new Map();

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
  for (const fn of listeners.get(name) || []) fn(...args);
}
