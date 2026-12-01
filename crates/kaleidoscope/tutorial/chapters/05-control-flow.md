# Chapter 5 — Control flow

**LLVM source:** [Extending the Language: Control Flow](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl05.html)  
**Status here:** partial and executable: `if/then/else` is implemented; `for/in` is not.

## Objective and Pyglot approach

The LLVM chapter extends the language with value-producing conditionals and a loop expression, then lowers them to blocks and branches. The active [`grammar.pyglot`](../../grammar.pyglot) treats `Conditional` as an expression separate from the arithmetic level. This is a deliberate precedence rule: the `else` arm may contain arithmetic; to use the whole conditional as an operand, parenthesize it.

The Rust interpreter evaluates the condition and only the selected branch. A condition is true for ordered nonzero values, matching the emitter's LLVM `fcmp one`; zero and NaN select the else arm. The LLVM path creates then/else/merge blocks and joins their values with `phi`. The exact factoring avoids the ambiguous alternative that puts `if Expr then Expr else Expr` at `Factor` while also allowing arithmetic around it.

The interpreter's branch choice is explicit:

```rust
let condition = eval(condition, env)?;
if !condition.is_nan() && condition != 0.0 {
    eval(then_branch, env)
} else {
    eval(else_branch, env)
}
```

The NaN check is not cosmetic: it keeps this interpreter aligned with LLVM's ordered-not-equal predicate.

## Incremental path

1. Test true, false, nested, and parenthesized conditionals; put a division-by-zero expression in the unselected arm to prove evaluation is lazy.
2. Inspect the AST range from `if` through the end of the else arm.
3. Read the emitted branches and `phi`; nested arms must name their actual final predecessor block.
4. Extend with `for/in` only after defining the induction variable's scope, optional step default, termination test, and returned value. That loop remains future work.

## Run and evidence

```sh
cargo run --locked -- run 'if 0 then 1 else 2'
# 2
cargo test --locked conditionals_evaluate_only_the_selected_branch_and_nest
cargo test --locked conditional_ir_uses_a_branch_and_phi_merge
```

With LLVM enabled, `cargo test --locked --features llvm llvm_jit_matches_the_interpreter_for_the_supported_subset` covers nested branch execution and `cargo test --locked --features llvm jit_executes_only_the_selected_conditional_branch` exercises a dead division-by-zero branch.

## Exercises

- Implement `for variable = start, condition, step in body`, with step defaulting to `1.0`, and add tests for zero iterations, one iteration, and a terminating multi-iteration loop.
- Give the loop expression an explicit result contract and test nested loops/scopes before implementing LLVM blocks.
- Compare interpreter and JIT behavior for loop boundaries and non-finite arithmetic.
