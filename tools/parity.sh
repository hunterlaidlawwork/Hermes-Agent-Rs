#!/usr/bin/env bash
# Regenerates the method list of PARITY.md from the installed gateway and marks what src/lib.rs speaks.
set -euo pipefail
W=$(ls -d ~/.hermes/installs/*/environments/*/workspace | head -1)
cd "$W"
grep -rhoE '@(method|_scoped_rpc|_profile_handler|_projects_handler|_with_db)\("[a-z_]+\.[a-zA-Z_.]+"' tui_gateway/*.py | sed -E 's/.*\("//; s/"//' | sort -u > /tmp/hermes-methods.txt
USED=$(grep -oE '"[a-z_]+\.[a-z_.]+"' "$OLDPWD/src/lib.rs" | tr -d '"' | sort -u)
echo "total $(wc -l < /tmp/hermes-methods.txt)"
for m in $(cat /tmp/hermes-methods.txt); do if echo "$USED" | grep -qx "$m"; then echo "[x] $m"; else echo "[ ] $m"; fi; done
