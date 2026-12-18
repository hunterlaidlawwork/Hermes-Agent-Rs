#!/usr/bin/env bash
# Merge worker deliveries from incoming/<name>/ into src/. Never deletes: src/ is copied to attic/ first.
# usage: tools/integrate.sh <name> [<name>...]   (no names = every dir in incoming/)
set -euo pipefail
cd "$(dirname "$0")/.."
names=("$@"); [ ${#names[@]} -eq 0 ] && names=($(ls incoming))
stamp=$(date +%Y%m%d-%H%M%S)
mkdir -p "attic/src-$stamp" && cp -a src/. "attic/src-$stamp/" && cp Cargo.toml "attic/src-$stamp/Cargo.toml.bak"
for n in "${names[@]}"; do
  d="incoming/$n"; [ -d "$d" ] || { echo "skip $n (no delivery)"; continue; }
  if [ -d "$d/src" ]; then cp -a "$d/src/." src/; echo "merged src: $n"; fi
  if [ -f "$d/deps.toml" ]; then
    while IFS= read -r line; do
      [[ -z "${line// }" || "$line" =~ ^# ]] && continue
      if [[ "$line" =~ ^\[ ]]; then echo "NOTE $n: section header in deps.toml needs manual merge: $line"; continue; fi
      key="${line%%=*}"; key="${key// }"
      if grep -qE "^${key} *=" Cargo.toml; then echo "dep exists: $key ($n)"; else
        # insert under the first [dependencies] block
        sed -i "0,/^\[dependencies\]/s//[dependencies]\n$line/" Cargo.toml && echo "dep added: $key ($n)"
      fi
    done < "$d/deps.toml"
  fi
done
CARGO_TARGET_DIR="$PWD/target-workers" cargo check --lib 2>&1 | grep -E "^(error|warning: unused)" -A6 | head -80 || true
echo "--- check tail"; CARGO_TARGET_DIR="$PWD/target-workers" cargo check --lib 2>&1 | tail -2
