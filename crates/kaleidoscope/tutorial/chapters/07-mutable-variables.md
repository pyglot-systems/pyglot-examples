# Chapter 7 — Mutable variables

**LLVM source:** [Extending the Language: Mutable Variables](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl07.html)  
**Status here:** partial prerequisite. Identifier references use caller environments and function calls get local parameter maps; language-level `var`, assignment, nested lexical scopes, and mutable storage are absent.

## Objective and Pyglot approach

The LLVM chapter adds local declarations, mutation, and mutable arguments, then represents locations with allocas/loads/stores before optional promotion to SSA. Pyglot supplies recognition and parse observations; variable lifetime, scope, and mutation semantics belong to this example's AST/evaluator and LLVM lowering.

`Factor` turns an identifier into a variable reference. `eval_with_runtime` resolves it in the current `HashMap<String, f64>`; the CLI starts top-level evaluation with an empty map, while each function invocation builds a fresh map from its formal parameters and evaluated arguments. This gives per-call parameter scope, not the `var/in` lexical scopes or assignment locations introduced by the LLVM chapter.

The current environment boundary is conceptually:

```rust
fn eval_with_runtime(
    expr: &Expr,
    env: &mut HashMap<String, f64>,
    runtime: &Runtime,
    call_depth: usize,
) -> Result<f64, String>
```

It resolves names but does not insert, update, or scope bindings; those semantics must be designed before adding assignment syntax.

## Current evidence

```sh
cargo test --locked names_resolve_through_the_caller_owned_environment
cargo test --locked unknown_names_and_division_zero_are_semantic_errors
```

The first test binds `item = 3.5` in a Rust-owned environment and evaluates `item * 2` to `7`. Running `cargo run --locked -- run 'item * 2'` currently reports an unknown variable because the CLI has no binding setup.

## Future target checkpoint (not implemented)

A target lesson might add `var x = 1 in x = x + 2; x` and produce `3`, with a nested-scope test proving restoration of shadowed values. This syntax and output are not supported today. Before LLVM lowering, specify scope entry/exit, assignment result, uninitialized names, shadowing, and interaction with loop induction variables.

## Exercises

- Add `var/in` and assignment productions to the one-top-level-item grammar, then construct typed AST nodes from reductions.
- Implement interpreter scope push/pop that restores shadowed bindings even if evaluation returns an error.
- Add LLVM entry-block storage and load/store lowering; verify whether `mem2reg` promotion preserves interpreter behavior.
