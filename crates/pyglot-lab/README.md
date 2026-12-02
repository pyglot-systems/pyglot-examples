# Pyglot grammar lab

A reusable consumer CLI for experimenting with the current authored grammar and lexer sources. It requires no example-specific Rust for each language. Grammar and lexer files are passed explicitly, and target input is either one named file or stdin selected with `--input -`.

From the examples workspace root:

```sh
cargo run --locked -p pyglot-lab -- check crates/pyglot-lab/grammars/parentheses.pyglot
cargo run --locked -p pyglot-lab -- scan crates/pyglot-lab/grammars/parentheses.lex --input crates/pyglot-lab/fixtures/parentheses-valid.txt
cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/parentheses.pyglot --lexer crates/pyglot-lab/grammars/parentheses.lex --input - <<'EOF'
(()())
EOF
cargo run --locked -p pyglot-lab -- parse crates/pyglot-lab/grammars/json.pyglot --lexer crates/pyglot-lab/grammars/json.lex --input - --format json <<'EOF'
{"values":[true,null,"λ"]}
EOF
```

The `scan` text output reports terminal names, scanner rule identities, escaped lexemes, and half-open UTF-8 byte spans. `parse` reports terminal observations and component reductions only on complete acceptance; malformed input returns a nonzero process status and a diagnostic. `--format json` is available for all three commands and emits protocol-versioned, machine-readable success and failure records; it includes parse events, conflict details, and optional source spans. The protocol is a reusable experimental consumer surface, not a guarantee of long-term compatibility.

The checked-in JSON grammar and lexer are authored descriptions for the generated scanner and generated ELR(1) parser, not a call to Pyglot's separate handwritten JSON parser. The process-level test corpus differentially compares their acceptance with `pyglot::json::parse`, retained as an independent reference. The editor prototype reuses this generic lab process and structured output; it performs whole-buffer syntax checks, not JSON value construction or incremental parsing.

Try the cases in `fixtures/`: the nested balanced-parentheses sample is valid; the incomplete sample reaches EOF before a closing group; and the invalid sample contains an unrecognized multibyte scalar. `tests/cli.rs` checks process status and standard streams, including structured-output behavior and the generated JSON differential corpus.

## Reproducible corpus runner

A corpus is a JSON manifest with grammar and lexer paths relative to the manifest, plus ordered cases. Every referenced file must remain inside the manifest directory: absolute paths, `..` traversal, and symlinks resolving outside are rejected before referenced files are read. Each case has a nonempty unique name and an input path relative to the manifest; accepted cases cannot include failure expectations, while rejected cases require a supported `failure_kind` (`unexpected_token`, `early_eof`, `lexical_failure`, `parse_conflict`, or `internal`). The optional `span` is a half-open UTF-8 byte range; endpoints must be ordered, in range, and on UTF-8 boundaries. Extra observed tree/structure assertions are intentionally not offered: the public source parse observer reports terminal/reduction events, not a constructed syntax tree.

```sh
cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/parentheses-corpus.json
cargo run --locked -p pyglot-lab -- corpus crates/pyglot-lab/parentheses-corpus.json --format json
```

The command generates parser and scanner plans once per manifest, then evaluates each case independently. Text output gives an aggregate and per-case result; process status is success only if all expectations match. JSON output uses protocol version 1 and includes ordered case outcomes and actual failure kind/span where available. This format is experimental, like the single-input JSON protocol.

The current source frontend keeps lexer descriptions and context-free grammar descriptions separate. This tool does not define a combined `.pyglot` container or infer source meaning from a filename suffix.
