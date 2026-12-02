# Conservative C# target-typed `new` modernization

This standalone consumer uses authored Pyglot grammar and lexer descriptions to recognize one bounded statement form:

```csharp
Type variable = new Type();
```

It rewrites the constructor expression to `new()` only when both simple type spellings are identical and the argument list is empty. The implementation uses the public `GlobalScanner`, `GlobalScannerPlan`, `ParserPlan`, and source-observer APIs; it is not a full C# parser or compiler and does not infer semantic type identity.

## Run

From the examples workspace root:

```sh
cargo run --locked -p csharp-modernize -- crates/csharp-modernize/fixtures/sample.cs
```

Pass `-` explicitly to read standard input. The program writes the rewritten source to stdout and leaves the input file untouched. For the sample, only `Widget item = new Widget();` changes; mismatched types and constructor arguments remain as written.

## Boundaries

- Types and variable names are single ASCII identifiers; qualified, generic, nullable, and other compound types are unsupported.
- `var`, mismatched declared/constructed spellings, non-empty constructor arguments, and object initializers are not edited.
- Statement-level semicolons are used to isolate parser candidates. Ordinary/verbatim strings and line/block comments are lexed as opaque or skipped so their semicolons/text are not candidates. If interpolated-string syntax is present, the entire input is returned unchanged because its embedded C# expressions need nested lexical analysis.
- Any comments within the exact `new Type()` replacement range cause that candidate to be skipped, preserving trivia. Other bytes are copied from source unchanged.
- If tokenization cannot determine safe boundaries, the whole source is returned unchanged. Raw-string recognition is deliberately conservative; the scanner may skip an unnecessarily broad suffix in this unsupported syntax rather than risk an edit inside it.
- Edit spans are half-open UTF-8 byte ranges in the original input. The pass is idempotent and reports no edits for already target-typed construction.

`cargo test -p csharp-modernize` exercises matching and rejected cases, multiple edits, idempotence, comment/string preservation, and Unicode-prefix byte coordinates. This example demonstrates a deliberately small source-to-source transformation, not general C# modernization safety.
