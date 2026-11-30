# ELR(1) grammar conflict checker

This external-consumer CLI reads Pyglot EBNF from a file or stdin and calls the
public `ParserPlan::build` API. It reports whether a deterministic ELR(1) parser
plan is ready; when build diagnostics are available, it prints the public
shift/reduce, reduce/reduce, or convergence category with its lookahead and
participant count. A diagnosed conflict is not claimed to prove source-language
ambiguity. The checker does not inspect private pilot state or infer a conflict
cause beyond the public diagnostic.

## Run

From the examples workspace root:

```sh
cargo run --locked -p convergence -- crates/convergence/fixtures/assignment.pyglot
cat path/to/your-grammar.pyglot | cargo run --locked -p convergence
```

The checked-in assignment grammar should report:

```text
ELR(1) parser generation: ready
```

The process exits unsuccessfully when parser generation reports conflicts or the
grammar cannot be compiled, so it can be used as a simple build check in scripts.

## Detailed convergence evidence

The exact legal-versus-overlapping convergence construction is maintained once,
in the canonical implementation test rather than copied into this external
examples repository. See the [Example 3.5 pilot evidence](https://github.com/pyglot-systems/pyglot/blob/main/core/tests/elr1_convergence.rs)
and the [architecture guide](https://github.com/pyglot-systems/pyglot/blob/main/ARCHITECTURE.md). The public high-level diagnostic preserves conflict category, lookahead spelling, optional symbol, and participant count; it intentionally does not expose the pilot graph or claim more than its contract.
