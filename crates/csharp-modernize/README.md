# C# source frontend and syntax-only modernization

This package grows from the accepted target-typed-`new` consumer into one shared,
progressive C# lexer/parser frontend. Its authored lexer and Pyglot grammar are
the syntax authority for all package examples. The supported grammar is an
explicit subset; neither parse acceptance nor a structural name match is a C#
compiler or semantic type-resolution claim.

## Frontend contract

The frontend analyzes one immutable decoded UTF-8 `&str` snapshot. All spans
are half-open byte ranges `[start, end)` into that exact source. They are valid
only for that snapshot and must not be persisted as stable identities across
edits. Consumers derive line/UTF-16 editor coordinates from the same source
snapshot; the parser does not reinterpret byte offsets as characters or editor
columns.

`lex(source)` and `parse(source)` are separate entry points and use the same
authored C# scanner/grammar definitions. Lexical tokens retain their terminal
kind, exact source slice, and byte span. Trivia is not normalized or deleted:
exposed trivia tokens and exact source gaps preserve comments/whitespace, while
the parser may ignore trivia for recognition. The parser tree contains only
observed syntax tokens and reductions, not invented trivia or inferred tokens.

On strict full-buffer success, `parse` returns a `CompilationUnit` root whose
ordered node/token children are reconstructed from Pyglot's observed
`ComponentReduced { component, arity }` and terminal events. A syntax node's
kind is the corresponding authored component and its optional span is the hull
of its observed token children. This is a **Pyglot-observed component/reduction
tree**, not a lossless CST, complete C# AST, type system, or map to authored
EBNF production occurrences. Equal node kinds remain distinct source
occurrences, distinguished only within this snapshot by their tree position and
span. A node without observed token extent has no fabricated span. No root is
published for a partial parse or for a parser that did not consume the complete
non-trivia input.

Lexical diagnostics, parser failures, and coverage issues are separate
outcomes. A failed parse means “not accepted by this documented subset”; it is
not evidence that arbitrary C# input is invalid. The lexer may still return its
valid token prefix and exact lexical-failure span. A known unsupported lexical
region or grammar construct is reported as a coverage issue, not disguised as
C# syntax validity. Parser acceptance is strict: the grammar must account for
every significant token through EOF; unsupported constructs are never skipped
or approximated into a successful root.

Edits are candidates over the original UTF-8 byte snapshot: ranges are
half-open, sorted, non-overlapping, and preserve every unedited byte exactly.
The target-typed-`new` rule remains syntax-only; textual type equality does not
establish symbol/type identity, language-version compatibility, or safety to
apply. No automatic file writes are provided.

## Progressive subset and tutorials

The generated scanner is independently usable for level 1 token/highlighting
observations. The generated parser adds level 2 structural syntax and explicit
accepted/rejected examples. Level 3 traverses the same component/reduction tree
for named captures, outline symbols, fold ranges, and syntax-only navigation.
These are C#-specific observations, not a universal AST or query language.
Definition/reference resolution is deferred to an optional semantic layer.

The tutorial uses one shared evolving source fixture. Later levels 4–7 are
roadmap only: (4) semantic/type resolution, (5) compiler-backed diagnostics and
validation, (6) reviewable transformations/code actions, and (7) project-wide
analysis and editor integrations. Each later level must retain the lexical and
syntax evidence rather than upgrading syntax guesses into semantic facts.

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
