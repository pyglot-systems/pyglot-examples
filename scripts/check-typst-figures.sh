#!/usr/bin/env sh
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"

sh "$ROOT/scripts/build-typst-figures.sh"
sh "$ROOT/design/check-generated.sh"

for artifact in \
  design/visualizer-concept.svg design/visualizer-concept.pdf \
  design/observed-derivation.svg design/observed-derivation.pdf \
  design/representation-boundaries.svg design/representation-boundaries.pdf \
  design/cetz-layout-study.svg design/cetz-layout-study.pdf \
  kaleidoscope/pyglot-kaleidoscope-pipeline.svg \
  kaleidoscope/pyglot-kaleidoscope-pipeline.png; do
  if [ ! -s "$ROOT/target/typst/$artifact" ]; then
    echo "Missing or empty Typst artifact: target/typst/$artifact" >&2
    exit 1
  fi
done

if [ ! -s "$ROOT/crates/kaleidoscope/tutorial/figures/pyglot-kaleidoscope-pipeline.png" ]; then
  echo "The tracked Kaleidoscope PNG preview is missing or empty." >&2
  exit 1
fi

printf 'Typst figures and parser-evidence replay passed. Artifacts are under target/typst/.\n'
