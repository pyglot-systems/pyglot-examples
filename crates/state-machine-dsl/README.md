# State-machine DSL

This standalone example consumes Pyglot as an external dependency and keeps four concerns explicit:

1. **Syntax:** `grammars/state-machine.pyglot` and `grammars/state-machine.lex` recognize a small machine-description language.
2. **Structure:** the Rust library runs structural queries for state, initial-state, and transition declarations, then uses caller-declared checked roles to extract identifier text and byte spans.
3. **Semantics:** `validate` binds initial/source/target names against declared states, rejects duplicate states and transitions, rejects conflicting `(state, event)` targets, and requires exactly one declared initial state.
4. **Execution and presentation:** a validated machine simulates one event sequence deterministically and renders stable Graphviz DOT and Mermaid descriptions.

A role such as `TransitionDecl.source` is a caller-supplied structural contract about one child position in this grammar. It identifies syntactic text; it does not resolve a state name. Name resolution happens only in the separate validation phase. Query/role extraction and semantic validation therefore have different inputs, errors, and guarantees.

## Try the example

From the examples workspace root:

```sh
cargo run --locked -p state-machine-dsl -- validate crates/state-machine-dsl/fixtures/valid/turnstile.sm
cargo run --locked -p state-machine-dsl -- simulate crates/state-machine-dsl/fixtures/valid/turnstile.sm --event coin --event push
cargo run --locked -p state-machine-dsl -- graph crates/state-machine-dsl/fixtures/valid/turnstile.sm --out-dir target/turnstile-graphs
```

The simulator starts at the unique `initial` state, prints each accepted step, and reports an unsupported event with its current state, step, and supported event tokens. The `graph` command writes `state-machine.dot` and `state-machine.mmd` to the requested directory. Both renderers preserve declaration order, so the checked-in golden files are stable and reviewable.

## Syntax

```text
machine turnstile {
  state locked;
  state unlocked;
  initial locked;
  transition locked -> unlocked on coin;
  transition unlocked -> locked on push;
}
```

Identifiers are ASCII and case-sensitive; keyword spellings are reserved. The scanner treats unknown characters as lexical failures, which the CLI reports as unsupported tokens with byte spans. State references bind by exact spelling during validation. Event identifiers label transitions rather than requiring a separate declaration, and simulation accepts an event only when the current state has a matching transition. Syntactically valid but semantically invalid names are retained through structural extraction so validation can report duplicates and unknown references separately from parse failures.

## Checks

```sh
cargo test --locked -p state-machine-dsl
cargo run --locked -p pyglot-lab -- check crates/state-machine-dsl/grammars/state-machine.pyglot
cargo run --locked -p pyglot-lab -- scan crates/state-machine-dsl/grammars/state-machine.lex --input crates/state-machine-dsl/fixtures/valid/turnstile.sm
```

The tests exercise structural extraction, semantic rejection classes, simulation diagnostics, and deterministic graph goldens. This is a bounded DSL example, not a general-purpose state-machine engine or a claim that syntax roles provide semantic symbol resolution.
