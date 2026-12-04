#!/usr/bin/env sh
set -eu

ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"

REQUIRED_TYPST_VERSION="0.15.1"
if ! command -v typst >/dev/null 2>&1; then
  echo "Typst $REQUIRED_TYPST_VERSION is required; install it before building figures." >&2
  exit 1
fi
actual_version="$(typst --version)"
case "$actual_version" in
  "typst $REQUIRED_TYPST_VERSION ("*) ;;
  *)
    echo "Expected Typst $REQUIRED_TYPST_VERSION, found: $actual_version" >&2
    exit 1
    ;;
esac

# Keep package inputs local to this checkout and all build outputs under ignored target/.
export TYPST_PACKAGE_CACHE_PATH="${TYPST_PACKAGE_CACHE_PATH:-$ROOT/target/typst-package-cache}"
export TYPST_PACKAGE_PATH="$ROOT/target/typst-local-packages"
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"

OUT="$ROOT/target/typst"
mkdir -p "$OUT/design" "$OUT/kaleidoscope" \
  "$TYPST_PACKAGE_CACHE_PATH" "$TYPST_PACKAGE_PATH"

printf 'Using %s; output: %s\n' "$actual_version" "$OUT"

for figure in visualizer-concept grammar-navigation-architecture observed-derivation representation-boundaries cetz-layout-study; do
  typst compile --format svg "design/$figure.typ" "$OUT/design/$figure.svg"
  typst compile --format pdf "design/$figure.typ" "$OUT/design/$figure.pdf"
done

# Render beside target artifacts, never over the tracked tutorial preview.
TUTORIAL_SOURCE="crates/kaleidoscope/tutorial/figures/pyglot-kaleidoscope-pipeline.typ"
typst compile --format svg "$TUTORIAL_SOURCE" "$OUT/kaleidoscope/pyglot-kaleidoscope-pipeline.svg"
typst compile --format png --ppi 56 "$TUTORIAL_SOURCE" "$OUT/kaleidoscope/pyglot-kaleidoscope-pipeline.png"
