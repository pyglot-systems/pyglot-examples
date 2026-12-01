# Chapter 9 — Debug information

**LLVM source:** [Adding Debug Information](https://llvm.org/docs/tutorial/MyFirstLanguageFrontend/LangImpl09.html)  
**Status here:** source-span prerequisite only; LLVM debug metadata and DWARF are not implemented.

## Objective and Pyglot boundary

The LLVM chapter adds compile-unit, file, function, lexical-scope, argument, and source-location metadata, then checks the result with a debugger/toolchain. Pyglot's public parse observer supplies target-input byte spans for emitted terminals; the application AST currently retains half-open UTF-8 byte ranges on expression nodes (including explicit grouping) and on prototypes, definitions, externals, and call nodes. These ranges are useful frontend evidence but are not LLVM debug locations. The current representation is deliberately just a byte interval:

```rust
struct SourceRange {
    start: usize,
    end: usize,
}
```

Its half-open UTF-8 byte coordinates are suitable for slicing the original Rust string, but must be converted at the UI boundary for editors using other coordinate units.

The current observer projection reports component name and child arity and collapses authored EBNF occurrence identity. The emitter does not consume AST ranges. Therefore no complete source-to-IR correspondence, line table, DWARF emission, or debugger experience is claimed.

## Current evidence

```sh
cargo test --locked ast_retains_nested_source_ranges_after_a_multibyte_comment
cargo run --locked -- ast '2 + 3 * (4 - 1)'
```

The test slices the original UTF-8 source by the stored byte offsets and checks that the grouped and inner expressions point to the intended text. The AST command is structural output only; it does not carry LLVM debug metadata.

## Future target checkpoint (not implemented)

A later LLVM-enabled checkpoint should preserve file/line/column positions through AST lowering, attach locations to generated instructions, emit object/debug data, and inspect it with `llvm-dwarfdump` or a debugger. The current source-range test is not evidence that these steps work.

## Exercises

- Convert byte offsets to line/column only at the presentation boundary and test multibyte text plus CRLF.
- Decide how synthetic/merged AST nodes map to source ranges without inventing authored occurrence identity.
- Add DIBuilder metadata after IR provenance is explicit; verify line tables and a debugger breakpoint against a real emitted object.
