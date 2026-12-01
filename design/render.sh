#!/usr/bin/env sh
set -eu
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"
export TYPST_PACKAGE_CACHE_PATH="${TYPST_PACKAGE_CACHE_PATH:-$ROOT/target/typst-package-cache}"
mkdir -p "$TYPST_PACKAGE_CACHE_PATH"
for figure in visualizer-concept observed-derivation representation-boundaries cetz-layout-study; do
  typst compile --format svg "design/$figure.typ" "design/$figure.svg"
done
