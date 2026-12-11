# State-machine DSL

This standalone example consumes Pyglot as an external dependency and keeps four concerns explicit:

1. **Syntax:** `grammars/state-machine.pyglot` and `grammars/state-machine.lex` recognize a small machine-description language.
2. **Structure:** the Rust library runs structural queries for state, initial-state, and transition declarations, then uses caller-declared checked roles to extract identifier text and byte spans.
3. **Semantics:** `validate` binds initial/source/target names against declared states, rejects duplicate states and transitions, rejects conflicting `(state, event)` targets, and requires exactly one declared initial state.
4. **Execution and presentation:** a validated machine records actual simulator steps, renders stable DOT and Mermaid exports, and supplies source-mapped graph data to the native visualizer.

A role such as `TransitionDecl.source` is a caller-supplied structural contract about one child position in this grammar. It identifies syntactic text; it does not resolve a state name. Name resolution happens only in the separate validation phase. Query/role extraction and semantic validation therefore have different inputs, errors, and guarantees.

## Try the example

From the examples workspace root:

```sh
cargo run --locked -p state-machine-dsl -- validate crates/state-machine-dsl/fixtures/valid/turnstile.sm
cargo run --locked -p state-machine-dsl -- simulate crates/state-machine-dsl/fixtures/valid/turnstile.sm --event coin --event push
cargo run --locked -p state-machine-dsl -- graph crates/state-machine-dsl/fixtures/valid/turnstile.sm --out-dir target/turnstile-graphs
```

The simulator starts at the unique `initial` state, prints each accepted step, and reports an unsupported event with its current state, step, and supported event tokens. The `graph` command writes `state-machine.dot` and `state-machine.mmd` to the requested directory. Both renderers preserve declaration order, so the checked-in golden files are stable and reviewable.

## Interactive graph

Run `cargo run --locked -p pyglot-visualizer` from the workspace root and select **State machine**. The mode uses the visualizer's existing `egui_graphs` hierarchical graph view, with zoom/pan, node/edge selection, always-visible state and event labels, and a bounded projection of up to 128 states and 512 transitions. The full validated machine still drives simulation when the visible graph omits nodes or edges.

Enter space-separated event tokens to execute the machine. The slider reveals a prefix of the simulator's actual successful steps; the highlighted edges come from those fired transition declarations, not from an inferred path through a static graph. The textual execution trace lists the source state, event, and target state of each step, distinguishing the shown prefix from subsequent steps. Selecting a state or transition highlights its exact declaration bytes in the source editor. Declaration IDs are bound to the exact source snapshot and its caller-owned revision; they are not persistent or globally allocated IDs. A selected transition can rename only its event identifier: the checked edit carries the snapshot revision, byte interval, and expected original token bytes; the candidate is reparsed, revalidated (including reserved-word and `(state, event)` conflict checks), and compared for the intended one-event semantic delta before the source and validated machine are published together. **Undo last graph event rename** restores the exact original source snapshot and validates it at a fresh revision. Node positions are visual layout only; state/reference renaming is not part of this edit.

DOT and Mermaid remain interoperable exports. A standalone SVG export is deliberately deferred: the native visualizer solves the missing-Graphviz workflow without adding a second layout engine, while a static SVG would be a separate, non-interactive render path rather than an extension of the simulation/source-navigation view. This is an in-repository path; it does not install Graphviz, remove Gas City, modify system packages, or bypass package conflicts. If a standalone SVG becomes necessary later, it should consume a shared graph/layout model rather than introduce a competing layout implementation.

The source-edit regression fixture includes Unicode comments and CRLF line endings; tests verify untouched prefix/suffix bytes remain identical and that reparsing produces the equivalent state path after an event rename. The visualizer test also verifies atomic source/model publication and snapshot-based undo.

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

The tests exercise structural extraction and source spans, semantic rejection classes, snapshot-bound execution traces, revision-checked source edits with reparsing/semantic checks, and deterministic DOT/Mermaid goldens. This is a bounded DSL example, not a general-purpose state-machine engine or a claim that syntax roles provide semantic symbol resolution.
