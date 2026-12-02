# C# source frontend and syntax-only modernization

This crate is a small C# 12.0-oriented source-analysis example built on one
package-owned Pyglot lexer and grammar. It is not a compiler, semantic model,
project loader, or editor integration.

## Public API and behavior

`CSharpFrontend::new()` builds the reusable scanner/parser plans. Use its separate
`lex(source)` and strict `parse(source)` operations; reuse the frontend for
multiple snapshots. The historic `modernize(source)` convenience function is
preserved and previews the one conservative rule. None of these operations writes
a file. See the [public API](src/frontend.rs) and [shared grammar](grammars/target_typed_new.pyglot).

The frontend analyzes one exact decoded UTF-8 snapshot. Every range is a
half-open UTF-8 byte span into that source; spans and occurrence ordinals are
snapshot-local. `LexToken::lexeme` is the exact source slice at its span.
Whitespace and comments are emitted as trivia tokens; the strict parser filters
trivia internally but the lexical report retains it.

`LexStatus::{Complete, Partial}` is independent of
`ParseStatus::{AcceptedSubset, NotAccepted, NotAttempted}`:

- `lex` retains the token prefix and lexical diagnostic at a no-match. Raw-string
  delimiters are a known stateful boundary: the opener is emitted, scanning is
  `Partial`, and parsing is `NotAttempted`.
- Parsing is attempted only after a complete lexical pass. It must consume every
  significant token through EOF. Only `AcceptedSubset` publishes a
  `CompilationUnit` root; a rejected parse withholds all partial observer events
  as a tree while retaining lexical evidence.
- Stable typed diagnostic codes/kinds and separate coverage issues are for
  program behavior. Message text is presentation only. A subset mismatch says
  only that this grammar did not accept the input; it does not claim that C# is
  invalid. `SubsetMismatch` accompanies ordinary unexpected-token/early-EOF
  grammar rejection only; parser internal/conflict/lexical-source failures and
  projection invariants do not claim a source-coverage mismatch. Recognized
  interpolation, preprocessor markers, unsupported reserved words, and
  Unicode-escaped identifier forms carry known unsupported coverage information.

The root is a Pyglot-observed component/reduction projection, not a lossless CST,
complete C# AST, EBNF occurrence tree, or type system. Nodes retain source-order
node/token children and spans are hulls of observed token spans. Pyglot reduction
events identify a completed component and child arity, not the particular
production alternative; alternatives beneath one component may be
indistinguishable. No span is fabricated when no token extent was observed.

Level-3 operations are deliberately C#-specific structural traversals:
`component_captures`, syntax-only `outline_symbols`, `folding_ranges`, and
`navigate_syntax`. The `target_typed_new` candidate is found only under parsed
local declarations. It exposes stable rule/code names, separately named
finding/edit spans (currently the same extent for this rule), named source
captures, replacement bytes, `SyntacticPatternOnly`
evidence, and a non-contract rationale. Identical simple type spellings do not
prove symbol/type identity, language-version compatibility, or safety. No
semantic resolution or automatic file write is implied.

## Supported subset and limits

The documented baseline is C# 12.0, not the SDK's default/latest language
version. The grammar covers compilation units with using directives, block and
file-scoped namespaces, class/struct/interface/record declarations, simple
qualified names, fields/properties/methods/parameters, blocks, local declarations, return/if/else/while statements, literals, parenthesized and
precedence-layered expressions, member access/invocation, object creation, and
`target_typed_new`. The [official lexical structure](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/lexical-structure),
[namespaces](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/namespaces),
[classes](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/classes),
[structs](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/structs),
[interfaces](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/interfaces),
[statements](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/statements), and
[expressions](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions)
are the syntax references. Annex A is not treated as a complete parser-ready
grammar.

Important exclusions include generic/nullable/array/pointer types, alias and
`static` using directives, constructors, accessors with bodies, lambdas, query
expressions, switch/for/foreach/try statements, and many C# operators and
expressions. Interpolated strings are lexed as opaque unsupported tokens and raw
strings stop scanning at their opener; preprocessor directives are not parsed.
All C# reserved keywords have explicit lexical recognition, including
`UNSUPPORTED_RESERVED_KEYWORD` for reserved spellings with no grammar production.
Those tokens carry `KnownUnsupportedSyntax` coverage and cannot be reclassified as
identifiers; strict parsing rejects them without claiming that valid unsupported
constructs are invalid C#. Contextual keywords are treated separately: only the
subset's selected contextual spellings (`async`, `partial`, `record`, `get`,
`set`, `init`) have distinct tokens, and the current `IdentifierName` productions
do not accept all of those in identifier positions. Other contextual spellings
remain identifiers rather than being blanket-reserved. Literal Unicode identifiers
and `@`-escaped names (including `@goto`) are supported; Unicode-escaped
identifier sequences are deliberately emitted as `UNSUPPORTED_IDENTIFIER_ESCAPE`
until decoded start/part categories are checked. This rejects even a valid escape
such as `\u0061` as out of subset, not as invalid C#; it also prevents an invalid
start escape such as `\u0031` from becoming an identifier. Ordinary string and
character tokens accept only C# simple/hex/Unicode escape forms; an unknown escape
stops lexing. Integer versus real numeric suffix forms are kept separate so
repeated or mismatched suffixes cannot be accepted as one literal.

Literal strictness follows C#: a character literal holds exactly one UTF-16
code unit, so a supplementary scalar (two UTF-16 code units) and a `\U` escape
that decodes to a supplementary or surrogate code point are rejected, while
`'a'`, `'\u0061'`, and the usual single-unit escapes are retained. Ordinary
string and character literals reject every C# line terminator (CR, LF, NEL,
LINE SEPARATOR, PARAGRAPH SEPARATOR); line comments and whitespace keep their
own terminator behavior. One known subset laxity remains: a lone-surrogate
`\u` escape in a character literal is still lexed; that is a subset limit, not
a C# validity claim. Object initializers assign with `=` only; a colon
alternative is not C# syntax and is rejected. Parenless object creation (for
example `new C { P = 1 }` without an argument list) is valid C# that the narrow
subset intentionally does not cover; the capability corpus records it as
valid-but-uncovered, not as invalid C#. A source may
be valid C# yet be outside this grammar. Roslyn may be an independent test oracle,
but it does not produce runtime nodes or semantic claims.

## Tutorials: executable levels 1–3

All chapters use the same evolving C# source at
[`fixtures/sample.cs`](fixtures/sample.cs), the same scanner/grammar, and focused
executable tests. The exact focused probes live beside the reusable JSON
[capability corpus](fixtures/capabilities/corpus.json), whose fixture paths are
relative to that manifest. Each record separates C# syntax validity,
compiler/semantic status, frontend parse status, and frontend semantic-analysis
status; future LSP or Visualizer adapters can consume this same source-backed
matrix. From the workspace root:

### Level 1 — generated scanner and source spans

```sh
cargo run --locked -p csharp-modernize -- lex crates/csharp-modernize/fixtures/sample.cs
cargo run --locked -p csharp-modernize -- lex crates/csharp-modernize/fixtures/capabilities/var-local.cs
cargo run --locked -p csharp-modernize -- lex crates/csharp-modernize/fixtures/capabilities/goto-invocation-invalid.cs
cargo test --locked -p csharp-modernize scanner_emits_source_slices_and_trivia_with_utf8_byte_spans
cargo test --locked -p csharp-modernize --test capabilities
```

The command prints terminal, token class, exact source slice, and UTF-8 byte
span. Whitespace/comments remain visible as trivia; Unicode identifiers retain
byte offsets, not character counts. A no-match produces `LexStatus::Partial`
with its valid token prefix. Raw-string delimiters are an explicit coverage
boundary, not a guessed ordinary string.

### Level 2 — strict subset parsing and status

```sh
cargo run --locked -p csharp-modernize -- parse crates/csharp-modernize/fixtures/sample.cs
cargo test --locked -p csharp-modernize parser_accepts_complete_source_and_exposes_a_component_root
cargo test --locked -p csharp-modernize malformed_subset_parse_has_no_partial_tree_but_keeps_tokens
cargo test --locked -p csharp-modernize --test capabilities
```

The parse command reports `AcceptedSubset`, `NotAccepted`, or `NotAttempted`,
plus a component tree only on full acceptance. The parser never silently skips
an unrecognized token or publishes a tree from a failed parse. Rejection means
“outside this executable subset,” not “invalid C#.” The capability corpus
keeps the invalid `goto(1)` probe separate from valid-but-unimplemented
`goto label;`, syntax-valid but compilation-invalid `return;`, and the incomplete
class probe. `return;` is accepted by the syntax frontend while its semantic
analysis remains `not_performed`; the corpus separately records the historical
CSharp1 Roslyn 2.3.0 result (no syntax-tree diagnostics, compilation error
CS0126). An incomplete class is rejected with no root.

### Level 3 — structural queries and reviewable candidates

```sh
cargo run --locked -p csharp-modernize -- inspect crates/csharp-modernize/fixtures/sample.cs
cargo test --locked -p csharp-modernize shared_realistic_sample_accepts_and_exposes_l3_structure
cargo test --locked -p csharp-modernize modernization_candidate_has_named_captures_and_preserves_every_other_byte
```

`inspect` prints syntax-only outline entries, fold spans, and target-typed-new
findings/captures. The evolving sample exercises additive/multiplicative
precedence, an auto-property, and a `var` local. Expression-bodied properties and
generic types are recorded as C#-valid current gaps, not permanent grammar
restrictions; update their expected frontend outcomes as coverage advances. The
Rust API additionally supports component captures and smallest-containing-component
navigation by byte offset. Definition/reference navigation waits for optional
semantic identity. Candidate edits preserve every
byte outside their explicit finding/edit spans; comments inside a candidate
range, mismatched type spellings, `var`, non-empty arguments, and object
initializers are not rewritten.

The historic command remains a rewrite preview to stdout:

```sh
cargo run --locked -p csharp-modernize -- crates/csharp-modernize/fixtures/sample.cs
cargo test --locked -p csharp-modernize
```

Later roadmap levels—optional semantics, compiler-backed diagnostics, broader
code actions, project analysis, and downstream integrations—are not part of this
implementation. In particular, there is no .NET project discovery, Roslyn
runtime dependency, LSP/Neovim adapter, or Visualizer integration.

## Parser-generation regression evidence

The exact small grammar fixtures under
[`tests/fixtures/generator`](tests/fixtures/generator) preserve two generator
outcomes and their working alternatives. The member grammar with separate
field/property/method alternatives reports a `ShiftReduce` conflict on
`IDENTIFIER` (one participant); the left-factored common type/name prefix builds
and parses a field, method, and property. This is evidence of a parser-generation
conflict and a workable equivalent formulation, **not** by itself a proof of
source-grammar ambiguity.

`InitializerSequence = Item (COMMA Item)* COMMA?` is classified as
`Unsupported(RequiresDeterminization)`, not as ambiguity. The right-recursive
`Item CommaTail?; CommaTail = COMMA InitializerSequence?` formulation builds and
accepts both lists with and without a trailing comma, and rejects a doubled
separator. Executable regression tests pin these observations.
