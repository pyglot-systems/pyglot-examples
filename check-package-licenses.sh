#!/bin/sh
# Keep each independently publishable workspace crate's legal files in its archive.
set -eu

cd "$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"

for package in calculator convergence csharp-modernize pyglot-lab pyglot-visualizer token-source; do
    listing=$(cargo package --offline -p "$package" --list --allow-dirty 2>/dev/null)
    for required in NOTICE LICENSE-MIT LICENSE-APACHE; do
        if ! printf '%s\n' "$listing" | grep -Fx "$required" >/dev/null; then
            printf '%s: package archive is missing %s\n' "$package" "$required" >&2
            exit 1
        fi
    done
    printf '%s: NOTICE, LICENSE-MIT and LICENSE-APACHE are packaged\n' "$package"
done
