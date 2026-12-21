#!/usr/bin/env python3
"""The web page's imports, checked: the web shell imports no module, and a
module imports only the shell and its own files.

The page is plain ES modules served from two places: the web shell's
`web/js/...` at `/js/...`, and each module's `src/modules/<module>/ui/web/...`
at `/js/modules/<module>/...` (`server::pages`). Each static `import ... from
"x"` and `export ... from "x"` is resolved as the browser resolves it, from
the file's URL, and must name a file that exists. The shell loads the modules
that are on with a dynamic `import()` from the id (app.js); that is how it
uses them, so it is not an import here.

    python3 devtools/arch/jsdeps.py            check (exit 1 and the imports on a problem)
    python3 devtools/arch/jsdeps.py --graph    every import, as owner -> owner
"""

import posixpath
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SHELL = ROOT / "web" / "js"
MODULES = ROOT / "src" / "modules"

IMPORT = re.compile(r'^\s*(?:import|export)\b[^"\'`;]*?\bfrom\s*["\']([^"\']+)["\']|^\s*import\s*["\']([^"\']+)["\']', re.M)
COMMENT = re.compile(r"/\*.*?\*/|^\s*//.*?$", re.S | re.M)


def files():
    """(url, path, owner) of every page file: owner is 'shell' or 'modules/<id>'."""
    for p in sorted(SHELL.rglob("*.js")):
        yield "/js/" + p.relative_to(SHELL).as_posix(), p, "shell"
    for d in sorted(MODULES.glob("*/ui/web")):
        mod = d.parent.parent.name
        for p in sorted(d.rglob("*.js")):
            yield f"/js/modules/{mod}/" + p.relative_to(d).as_posix(), p, f"modules/{mod}"


def owner_of(url):
    m = re.match(r"^/js/modules/([^/]+)/", url)
    if m:
        return f"modules/{m.group(1)}"
    return "shell" if url.startswith("/js/") else None


def path_of(url):
    m = re.match(r"^/js/modules/([^/]+)/(.+)$", url)
    if m:
        return MODULES / m.group(1) / "ui" / "web" / m.group(2)
    return SHELL / url[len("/js/"):] if url.startswith("/js/") else None


def main():
    graph = "--graph" in sys.argv
    problems, edges = [], set()
    for url, path, owner in files():
        text = COMMENT.sub("", path.read_text(encoding="utf-8"))
        for m in IMPORT.finditer(text):
            spec = m.group(1) or m.group(2)
            if not spec.startswith((".", "/")):
                problems.append(f"{url}: imports {spec!r}, not a path (no packages: the page has no bundler)")
                continue
            target = posixpath.normpath(posixpath.join(posixpath.dirname(url), spec)) if spec.startswith(".") else spec
            to = owner_of(target)
            p = path_of(target)
            if p is None or not p.is_file():
                problems.append(f"{url}: imports {spec} ({target}), which is no file of the page")
                continue
            if to != owner:
                edges.add((owner, to))
            if owner == "shell" and to != "shell":
                problems.append(f"{url}: the shell imports {target} ({to}); it loads modules only by id (app.js)")
            elif owner.startswith("modules/") and to not in ("shell", owner):
                problems.append(f"{url}: {owner} imports {target} ({to}); a module uses another only through the registry (registry.js)")
    if graph:
        for a, b in sorted(edges):
            print(f"{a} -> {b}")
    if problems:
        print("\n".join(problems))
        print(f"\n{len(problems)} problem(s) in the page's imports (docs/architecture.md, The web).")
        return 1
    n = sum(1 for _ in files())
    print(f"OK: {n} page files; the shell imports no module, each module only the shell and itself.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
