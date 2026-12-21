#!/usr/bin/env python3
"""The module graph of the artisan crate, read from the sources, checked
against the layer table in layers.txt.

    python3 devtools/arch/deps.py            # check: exit 1 on a cycle or an upward import
    python3 devtools/arch/deps.py --graph    # print every edge (production code)
    python3 devtools/arch/deps.py --tests    # print the edges test code adds
    python3 devtools/arch/deps.py --mermaid  # the graph as a Mermaid flowchart

A module is a file: `src/<name>.rs` is `<name>`, `src/server/<name>.rs` is
`server/<name>` (`src/server/mod.rs` is `server`), except that a folder under
`src/tools/` or `src/modules/` is one module (`tools/framing`,
`modules/clipping`). An edge is any `crate::x`, `super::x` or `self::x` path
(in a `use`, grouped `use crate::{x, y}`, or written in full). Comments are
left out. Code under `#[cfg(test)]` is checked separately: test code may
reach any module of the same layer or below, and cycles through tests are
allowed (Rust permits them), but tests may not import a higher layer either.
In a sealed layer (layers.txt) production code may import a module only
through its root, the folder's mod.rs.
"""
import os
import re
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
SRC = os.path.join(ROOT, "src")
LAYERS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "layers.txt")


def strip_comments(text):
    """Remove // and /* */ comments, keep strings (crude but enough here)."""
    out = []
    i, n = 0, len(text)
    in_str = False
    while i < n:
        c = text[i]
        if in_str:
            out.append(c)
            if c == "\\" and i + 1 < n:
                out.append(text[i + 1])
                i += 2
                continue
            if c == '"':
                in_str = False
            i += 1
            continue
        if c == '"':
            # raw strings r#"..."# : skip to the matching end
            m = re.match(r'r(#+)"', text[i - 1:i + 10]) if i > 0 and text[i - 1] == "r" else None
            if m:
                end = text.find('"' + m.group(1), i + 1)
                out.append(text[i:end + 1 + len(m.group(1))] if end >= 0 else text[i:])
                i = end + 1 + len(m.group(1)) if end >= 0 else n
                continue
            in_str = True
            out.append(c)
            i += 1
            continue
        if c == "'" and i + 2 < n:
            # char literals like '"' or '\''
            m = re.match(r"'(\\.|[^\\'])'", text[i:i + 4])
            if m:
                out.append(m.group(0))
                i += len(m.group(0))
                continue
        if text.startswith("//", i):
            j = text.find("\n", i)
            i = n if j < 0 else j
            continue
        if text.startswith("/*", i):
            j = text.find("*/", i + 2)
            i = n if j < 0 else j + 2
            continue
        out.append(c)
        i += 1
    return "".join(out)


def split_tests(code):
    """(production code, test code): every item after #[cfg(test)] is test code."""
    prod, tests = [], []
    i = 0
    for m in re.finditer(r"#\[cfg\(test\)\]", code):
        if m.start() < i:
            continue
        prod.append(code[i:m.start()])
        # the item runs to its matching closing brace, or to `;` if none opens first
        j = m.end()
        depth = 0
        while j < len(code):
            ch = code[j]
            if ch == ";" and depth == 0:
                j += 1
                break
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    j += 1
                    break
            j += 1
        tests.append(code[m.end():j])
        i = j
    prod.append(code[i:])
    return "".join(prod), "\0".join(tests)


def inline_mods(code):
    """[(start, end, name)] of every `mod name { ... }` written inline."""
    spans = []
    for m in re.finditer(r"\bmod\s+(\w+)\s*\{", code):
        depth, j = 1, m.end()
        while j < len(code) and depth:
            if code[j] == "{":
                depth += 1
            elif code[j] == "}":
                depth -= 1
            j += 1
        spans.append((m.start(), j, m.group(1)))
    return spans


def path_trees(code, start):
    """The paths of the use-tree that starts at `start` (just after `crate::`,
    `super::` or `self::`): `a::b`, `a::{b, c::d}` -> [[a, b], [a, b'], ...]."""
    out = []

    def parse(i, prefix):
        # one segment list, possibly ending in a {group}
        segs = list(prefix)
        while True:
            m = re.match(r"\s*(\w+|\*)", code[i:])
            if m and m.group(1) not in ("as",):
                segs.append(m.group(1))
                i += m.end()
                n = re.match(r"\s*::\s*", code[i:])
                if n:
                    i += n.end()
                    if code[i:i + 1] == "{":
                        i = group(i + 1, segs)
                        return i
                    continue
                out.append(segs)
                return i
            if code[i:i + 1] == "{":
                return group(i + 1, segs)
            out.append(segs)
            return i

    def group(i, prefix):
        while i < len(code):
            m = re.match(r"\s*", code[i:])
            i += m.end()
            if code[i:i + 1] == "}":
                return i + 1
            i = parse(i, prefix)
            m = re.match(r"\s*(as\s+\w+\s*)?", code[i:])
            i += m.end()
            if code[i:i + 1] == ",":
                i += 1
        return i

    parse(start, [])
    return out


# Folders whose sub-folders are one unit each: a tool (tools/<tool>/) and a
# module (modules/<module>/).
UNIT_FOLDERS = ("tools", "modules")


def unit_of(modpath):
    """A tool folder or a module folder is one unit: tools/<tool>/... is
    `tools/<tool>`, modules/<module>/... is `modules/<module>`."""
    if len(modpath) >= 2 and modpath[0] in UNIT_FOLDERS and os.path.isdir(os.path.join(SRC, modpath[0], modpath[1])):
        return modpath[0] + "/" + modpath[1]
    return "/".join(modpath)


def is_listing(code):
    """A mod.rs that only lists its folder's modules (no code of its own)."""
    rest = re.sub(r"(?m)^\s*(pub(\(crate\))?\s+)?mod\s+\w+\s*;\s*$", "", code)
    return not rest.strip()


def modules():
    """{module path tuple: file} for every source file but the crate roots."""
    mods = {}
    for dirpath, _, files in os.walk(SRC):
        for f in sorted(files):
            if not f.endswith(".rs"):
                continue
            rel = os.path.relpath(os.path.join(dirpath, f), SRC)
            parts = rel[:-3].split(os.sep)
            if parts[0] == "bin" or rel in ("lib.rs", "main.rs"):
                continue
            if parts[-1] == "mod":
                parts = parts[:-1]
            mods[tuple(parts)] = os.path.join(dirpath, f)
    return mods


def edges():
    """{unit: (production deps, test-only deps)}, and the problems found
    while reading (an import that names a folder, not a module)."""
    mods = modules()
    codes = {}
    listings = set()
    for mp, path in mods.items():
        with open(path, encoding="utf-8") as fh:
            codes[mp] = strip_comments(fh.read())
        if os.path.basename(path) == "mod.rs" and is_listing(codes[mp]):
            listings.add(mp)
    known = set(mods)
    # `Tool::Name` is declared by the tool whose `impl Tool { ... }` holds it.
    declared = {}
    for mp, code in codes.items():
        for m in re.finditer(r"\bimpl\s+Tool\s*\{", code):
            depth, j = 1, m.end()
            while j < len(code) and depth:
                depth += {"{": 1, "}": -1}.get(code[j], 0)
                j += 1
            body = code[m.end():j]
            for d in re.finditer(r"\bpub\s+(?:const\s+fn|const|fn)\s+(\w+)", body):
                declared[d.group(1)] = unit_of(list(mp))

    def resolve(full):
        for n in range(len(full), 0, -1):
            if tuple(full[:n]) in known:
                return tuple(full[:n])
        return None

    result, problems = {}, []
    # (from unit, to unit, the module named): production imports that reach
    # into another unit past its root (a sealed unit's mod.rs is its interface)
    deep = set()
    units = {}
    for mp in mods:
        if mp in listings:
            continue
        units.setdefault(unit_of(list(mp)), []).append(mp)
    for unit, members in units.items():
        sets = [set(), set()]
        for mp in members:
            code = codes[mp]
            spans = inline_mods(code)
            prod, tests = split_tests(code)
            test_ranges = []
            # where the test code is in `code` (split_tests keeps the order)
            pos = 0
            for t in [x for x in tests.split("\0") if x]:
                k = code.find(t, pos)
                if k >= 0:
                    test_ranges.append((k, k + len(t)))
                    pos = k + len(t)

            def here(i):
                inner = [name for (a, b, name) in spans if a < i < b]
                return list(mp) + inner

            def add(i, target):
                if target is None:
                    return
                if target in listings:
                    problems.append(f"{unit}: imports the folder {'/'.join(target)}; name the module")
                    return
                u = unit_of(list(target))
                if u == unit:
                    return
                is_test = any(a <= i < b for a, b in test_ranges)
                sets[1 if is_test else 0].add(u)
                if not is_test and "/".join(target) != u:
                    deep.add((unit, u, "/".join(target)))

            for m in re.finditer(r"(?<![\w:])(crate|super|self)\s*::\s*", code):
                base = here(m.start())
                kind = m.group(1)
                i = m.end()
                if kind == "crate":
                    root = []
                elif kind == "self":
                    root = base
                else:
                    root = base[:-1]
                    while True:
                        n = re.match(r"super\s*::\s*", code[i:])
                        if not n:
                            break
                        root = root[:-1]
                        i += n.end()
                for p in path_trees(code, i):
                    add(m.start(), resolve(root + [x for x in p if x not in ("*", "self")]) or (tuple(root) if tuple(root) in known else None))
            # a child module named directly (`api::router` in server/mod.rs)
            for m in re.finditer(r"(?<![\w:])(\w+)\s*::", code):
                child = tuple(here(m.start()) + [m.group(1)])
                if child in known:
                    add(m.start(), child)
            for m in re.finditer(r"(?<!\w)Tool::(\w+)", code):
                if m.group(1) in declared and declared[m.group(1)] != unit:
                    is_test = any(a <= m.start() < b for a, b in test_ranges)
                    sets[1 if is_test else 0].add(declared[m.group(1)])
        result[unit] = (sets[0], sets[1] - sets[0])
    return result, sorted(set(problems)), deep


def read_layers():
    """layers.txt: `<module> <layer>` lines, `closed <layer>` (its modules may
    not import each other), `allow <from> <to>` (an exception to that),
    `open <module>` (a module of a closed layer that may use the others) and
    `sealed <layer>` (its modules may be imported only through their root,
    the folder's mod.rs: their interface)."""
    layers, closed, allowed, opened, sealed = {}, set(), set(), set(), set()
    with open(LAYERS, encoding="utf-8") as fh:
        for line in fh:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            if parts[0] == "closed" and len(parts) == 2:
                closed.add(int(parts[1]))
            elif parts[0] == "allow" and len(parts) == 3:
                allowed.add((parts[1], parts[2]))
            elif parts[0] == "open" and len(parts) == 2:
                opened.add(parts[1])
            elif parts[0] == "sealed" and len(parts) == 2:
                sealed.add(int(parts[1]))
            elif len(parts) == 2:
                layers[parts[0]] = int(parts[1])
            else:
                sys.exit(f"layers.txt: cannot read the line {line!r} "
                         "(want: <module> <layer>, closed <layer>, sealed <layer>, open <module> or allow <from> <to>)")
    return layers, closed, allowed, opened, sealed


def find_cycles(graph):
    """Every strongly connected component with more than one module (Tarjan)."""
    index, low, stack, on, out = {}, {}, [], set(), []
    counter = [0]

    def visit(v):
        index[v] = low[v] = counter[0]
        counter[0] += 1
        stack.append(v)
        on.add(v)
        for w in sorted(graph.get(v, ())):
            if w not in index:
                visit(w)
                low[v] = min(low[v], low[w])
            elif w in on:
                low[v] = min(low[v], index[w])
        if low[v] == index[v]:
            comp = []
            while True:
                w = stack.pop()
                on.discard(w)
                comp.append(w)
                if w == v:
                    break
            if len(comp) > 1:
                out.append(sorted(comp))

    sys.setrecursionlimit(10000)
    for v in sorted(graph):
        if v not in index:
            visit(v)
    return out


def main():
    args = sys.argv[1:]
    e, read_problems, deep = edges()
    if "--graph" in args or "--tests" in args:
        which = 1 if "--tests" in args else 0
        for m in sorted(e):
            if e[m][which]:
                print(f"{m}: {' '.join(sorted(e[m][which]))}")
        return 0
    layers, closed, allowed, opened, sealed = read_layers()
    if "--mermaid" in args:
        print("flowchart TD")
        for m in sorted(e):
            for d in sorted(e[m][0]):
                print(f"  {m.replace('/', '_')} --> {d.replace('/', '_')}")
        return 0
    problems = list(read_problems)
    for m in sorted(opened):
        if m not in layers:
            problems.append(f"open {m}: not a module in devtools/arch/layers.txt")
    for m in sorted(e):
        if m not in layers:
            problems.append(f"{m}: not in devtools/arch/layers.txt (give it a layer)")
    for m in sorted(layers):
        if m not in e:
            problems.append(f"{m}: in devtools/arch/layers.txt but there is no such module")
    for a, b in sorted(allowed):
        if a in e and b not in e[a][0]:
            problems.append(f"allow {a} {b}: {a} no longer uses {b}, so remove the line")
    for m in sorted(e):
        if m not in layers:
            continue
        for kind, deps in (("", e[m][0]), (" (in its tests)", e[m][1])):
            for d in sorted(deps):
                if d not in layers:
                    continue
                if layers[d] > layers[m]:
                    problems.append(
                        f"upward import{kind}: {m} (layer {layers[m]}) uses {d} (layer {layers[d]})")
                elif not kind and layers[d] == layers[m] and layers[m] in closed and m not in opened and (m, d) not in allowed:
                    problems.append(
                        f"import within closed layer {layers[m]}: {m} uses {d} "
                        f"(not in the allow list of devtools/arch/layers.txt)")
    for a, b, target in sorted(deep):
        if b in layers and layers[b] in sealed:
            problems.append(
                f"import past an interface: {a} uses {target}; use what the mod.rs of {b} offers "
                f"(layer {layers[b]} is sealed in devtools/arch/layers.txt)")
    graph = {m: e[m][0] for m in e}
    for comp in find_cycles(graph):
        # name one edge of the cycle, in order
        path = cycle_path(graph, comp)
        problems.append("cycle: " + " -> ".join(path))
    if problems:
        for p in problems:
            print(p)
        print(f"\n{len(problems)} problem(s). The rules: no cycles, no import of a higher layer "
              "(devtools/arch/layers.txt, docs/architecture.md).")
        return 1
    n = sum(len(v[0]) for v in e.values())
    print(f"OK: {len(e)} modules, {n} imports, no cycle, nothing imports a higher layer.")
    return 0


def cycle_path(graph, comp):
    """A shortest cycle through the first module of the component."""
    start = comp[0]
    members = set(comp)
    prev = {start: None}
    queue = [start]
    while queue:
        v = queue.pop(0)
        for w in sorted(graph.get(v, ())):
            if w not in members:
                continue
            if w == start:
                path = [v]
                while prev[path[-1]] is not None:
                    path.append(prev[path[-1]])
                return list(reversed(path)) + [start]
            if w not in prev:
                prev[w] = v
                queue.append(w)
    return comp


if __name__ == "__main__":
    sys.exit(main())
