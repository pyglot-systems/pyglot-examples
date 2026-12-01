#!/usr/bin/env sh
set -eu
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"
OUTPUT="target/parentheses-run.current.json"
cargo run --locked --quiet -p pyglot-lab -- parse \
  crates/pyglot-lab/grammars/parentheses.pyglot \
  --lexer crates/pyglot-lab/grammars/parentheses.lex \
  --input crates/pyglot-lab/fixtures/parentheses-valid.txt \
  --format json > "$OUTPUT"
cmp design/data/parentheses-run.json "$OUTPUT"
