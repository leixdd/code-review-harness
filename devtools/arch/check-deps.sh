#!/usr/bin/env bash
# Checks the crate's module graph against devtools/arch/layers.txt: exit 1,
# naming each edge, on a cycle, an import of a higher layer, or an import
# between two tools (or two modules) that is not on the allow list. Then
# checks the web page's imports (jsdeps.py): the web shell imports no
# module, a module only the shell and itself. Run before committing.
#   devtools/arch/check-deps.sh            check (Rust, then the page)
#   devtools/arch/check-deps.sh --graph    every import (production code)
#   devtools/arch/check-deps.sh --tests    the imports test code adds
#   devtools/arch/check-deps.sh --mermaid  the graph as a Mermaid flowchart
set -euo pipefail
here="$(dirname "$0")"
if [ $# -gt 0 ]; then exec python3 "$here/deps.py" "$@"; fi
python3 "$here/deps.py"
python3 "$here/jsdeps.py"
