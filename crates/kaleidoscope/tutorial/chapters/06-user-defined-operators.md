# Chapter 6 — User-defined operators

**LLVM source:** [Extending the Language: User-defined Operators](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl06.html)  
**Status here:** research and exercise only; the compiler's grammar and precedence are static.

## Objective and Pyglot approach

The LLVM chapter teaches unary/binary operator definitions, operator precedence, associativity, and function-backed implementations. Its parser is handwritten and can consult a precedence table while parsing. A generated `ParserPlan` in this example is built from a static grammar; adding a precedence declaration at runtime cannot mutate that already-built plan. No dynamic-precedence support is claimed.

Three architectures remain worth comparing:

1. **Semantic precedence elaboration:** tokenize a broad operator family and let a generated grammar produce an operator/operand chain. A separate precedence-climbing or shunting-yard pass uses the current operator environment to build a typed expression tree. This avoids rebuilding parser plans but makes expression structure partly application-semantic.
2. **Plan regeneration per operator environment:** lower the current operator table into a new grammar, build a new `ParserPlan`, and key any cache by an immutable environment revision. This preserves grammar-driven tree construction but adds generation cost and explicit artifact invalidation/lifetime rules.
3. **Evolving grammar environment:** maintain persistent grammar revisions and generated artifacts as declarations are added. This is the broadest design and requires new public lifecycle contracts; it is not an implicit feature of the current API.

The source grammar and application environment must state which precedence is active for each input. A cache key cannot be only the source string or current function table.

A semantic-elaboration prototype could begin with an application-owned table like this (design sketch, not compiled or used by the current parser):

```rust
#[derive(Clone, Copy)]
enum Associativity { Left, Right }

struct OperatorInfo {
    precedence: u8,
    associativity: Associativity,
}
```

The difficult step is not storing numbers; it is preserving operator order and source spans until this table has resolved each chain.

## Current checkpoint and evidence

```sh
cargo test --locked top_level_functions_calls_and_low_precedence_conditional_are_generated
cargo test --locked factor_level_conditional_reports_conflict_and_minimal_witness
```

The first command verifies static grammar candidates, not custom operators. The second records why an inappropriate conditional precedence formulation conflicted; GNU Bison's canonical-LR counterexample shows that candidate was actually ambiguous. Built-in `+ - * /` are the only arithmetic operators in the executable compiler.

## Future target checkpoint (not implemented)

A future exercise could define a new binary operator with an explicit precedence and evaluate a sample such as `5 @ 2` to `3`, then change its precedence and demonstrate the changed tree/result. That output is a design target, not a passing command today. The implementation must first decide operator tokenization, associativity, redefinition, unary binding, parenthesized subexpressions, error recovery, and whether old parsed functions keep their original tree or are reparsed under the new environment.

## Exercises

- Prototype a flat operator-chain AST and a separate precedence elaborator; test left/right associativity, parentheses, unary operators, and unknown operators.
- Compare it with regenerating a parser plan after an immutable operator-environment revision; report plan-build cost separately from parse/runtime cost.
- Specify persistence and invalidation for previously defined function bodies before proposing an evolving grammar environment.
