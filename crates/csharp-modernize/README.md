# C# source frontend and syntax-only modernization

## Current API and behavior

The currently implemented public API is only
`modernize(source: &str) -> Result<RewriteResult, String>`. It recognizes a
narrow semicolon-isolated form, `Type variable = new Type();`, when both types
are identical simple ASCII identifiers and the constructor has no arguments.
It returns rewritten source and non-overlapping source-byte edits; it does not
write files. The accepted grammar/scanner currently supports this one rule, not
whole C# compilation units.

The implementation is a syntax-only candidate generator, not a C# compiler or
semantic type resolver. It does not expose `lex`, `parse`, a `CompilationUnit`,
public tokens, a syntax tree, structured lexical/parse diagnostics, or structured
coverage results. Types and names are single ASCII identifiers; qualified,
generic, nullable, and other compound types, `var`, mismatched spellings,
non-empty arguments, and object initializers are not edited. It partitions on
semicolons after scanning ordinary/verbatim strings and line/block comments as
opaque/skipped text. Interpolated-string spellings and incomplete tokenization
conservatively suppress all edits for the entire input; the raw-string regex is
broad and may suppress a suffix. Comments in the exact replacement range prevent
that edit. Nonmatching syntax is preserved, not reported as invalid C#.

From the examples workspace root, the current demonstration is:

```sh
cargo run --locked -p csharp-modernize -- crates/csharp-modernize/fixtures/sample.cs
cargo test --locked -p csharp-modernize
```

The first command prints rewritten source to stdout and leaves the input file
unchanged. See the [current source](src/lib.rs) for the exact supported behavior.

## Target frontend contract (planned; not yet implemented)

The frontend analyzes one exact decoded UTF-8 source snapshot. All ranges are
half-open UTF-8 byte spans into that input; spans belong to that snapshot only
and are not persistent identities across edits. The source/report lifetime is
the snapshot binding. Editor integrations retain their own document identity and
version (for example URI+LSP version or bufnr+changedtick) and derive negotiated
UTF-8/16/32 positions from the same source; the frontend does not accept or
invent editor versions.

`lex(source)` and `parse(source)` are separate entry points over the same
package-owned Pyglot scanner/grammar. The planned lex report has
`LexStatus::{Complete, Partial}`, source-ordered tokens, lexical diagnostics,
and coverage issues. Each token records terminal kind/class, exact byte span,
and its lexeme is exactly the source slice at that span. Trivia is never
normalized or deleted: it is exposed as trivia tokens where the lexer recognizes
it, and otherwise remains an exact source gap. A parse report distinguishes
`ParseStatus::{AcceptedSubset, NotAccepted, NotAttempted}` and carries a root
only for `AcceptedSubset`. On lexical failure, `lex` retains the valid token
prefix and exact failure span; `parse` is `NotAttempted` and has no root. On any
parser rejection, partial `SourceParseObserver` events are withheld as a tree.

Planned reports use typed outcomes and diagnostic records, not message parsing:

```text
LexReport {
  status: LexStatus::{Complete, Partial},
  tokens: source-ordered token/trivia observations,
  diagnostics: Vec<Diagnostic>,
  coverage_issues: Vec<CoverageIssue>
}
ParseReport {
  status: ParseStatus::{AcceptedSubset, NotAccepted, NotAttempted},
  root: Option<SyntaxNode>,
  diagnostics: Vec<Diagnostic>,
  coverage_issues: Vec<CoverageIssue>
}
Diagnostic {
  phase: Lex | Parse,
  code: stable code,
  kind: stable lexical or Pyglot parser-failure kind,
  severity: Error | Warning | Information,
  outcome: Partial | NotAccepted,
  span: optional half-open byte span in this exact input,
  expected_terminals: optional ordered names when the parser supplies them,
  message: presentation text, not a stable API
}
CoverageIssue {
  code: stable code,
  kind: KnownUnsupportedSyntax | SubsetMismatch,
  severity: Warning | Information,
  span: optional half-open byte span in this exact input
}
```

Initial stable code families are `csharp.lexical_failure`,
`csharp.parse.unexpected_token`, `csharp.parse.early_eof`,
`csharp.parse.conflict`, `csharp.parse.internal`,
`csharp.coverage.unsupported_construct`, and
`csharp.coverage.subset_mismatch`. A lexical no-match is `phase=Lex`/
`csharp.lexical_failure`, `LexStatus::Partial`, and `ParseStatus::NotAttempted`.
A complete token stream rejected by the grammar yields `ParseStatus::NotAccepted`
with no root. A recognized but deliberately unsupported construct is a coverage
issue, not an invalid-C# diagnostic. An ordinary grammar mismatch has
`csharp.coverage.subset_mismatch` and means only “not accepted by this subset”;
it does not imply C# is invalid. These outcomes remain separate even when more
than one applies. Every significant token must be accounted for through EOF
before a root is published; the parser cannot skip or approximate unsupported
syntax into success.

On strict full-buffer success, the root is `CompilationUnit`, whose ordered
children are reconstructed from Pyglot's observed
`ComponentReduced { component, arity }` and terminal events. Nodes have a
component-derived kind, ordered node/token children, and an optional span equal
to the hull of observed token spans. This is a **Pyglot-observed
component/reduction tree**, not a lossless CST, complete C# AST, type system, or
map to authored EBNF production occurrences. Reductions identify a completed
component and child arity, not the particular authored production occurrence;
alternatives under the same component may be indistinguishable in the observed
events/tree. Equal-kind nodes remain distinct by tree position and span within
this one source snapshot.
No observed token means no fabricated span; no root is published for a partial
parse.

Planned level-3 captures and target-typed-`new` candidates carry a stable
`rule`/`code` (initial rule code `csharp.modernize.target_typed_new`), a
`finding_span` (selection/explanation extent), named
`captures: [{ name, span }]` (for example `declared_type`, `variable_name`,
`constructed_type`, and `constructor_expression`), and a distinct exact
`edit: { span, replacement }`.
They also carry a stable evidence kind such as `SyntacticPatternOnly` and a
human rationale; prose is not parsed as API and no semantic validation is
implied. All spans are bound to the exact source input/report lifetime. The
frontend does not hash the source or own document versions: LSP keeps `(URI,
version)`, and native editor adapters keep their buffer revision as stale-result
guards. Textual type equality does not establish symbol/type identity,
language-version compatibility, or safety to apply. No automatic file writes
are part of the frontend.

## C# 12.0 subset baseline (planned)

Use C# 12.0 as the documented syntax baseline, not SDK-default/latest language
versions. The intended levels are a scoped subset, not a transcription of the
whole [Annex A grammar](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/grammar): the specification itself says it is
not a complete ANTLR-ready grammar. Authoritative production references are
[lexical structure §6](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/lexical-structure),
[namespaces §14](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/namespaces),
[classes §15](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/classes),
[structs](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/structs),
[interfaces](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/interfaces),
[statements §13](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/statements), and
[expressions §12](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions).
The implementation plan names productions narrowly: `compilation_unit`,
`using_directive`, namespace declarations, `class_declaration`/struct/interface
and record declarations; field/property/method/parameter declarations; block,
local declaration, return and if/else statements; and precedence-layered
primary/member/invocation/object-creation expressions. The object-creation
production includes `target_typed_new` (not a production named
`implicit_object_creation_expression`).

The intended scanner must explicitly bound Unicode/escaped identifiers,
contextual keywords, preprocessor directives, numeric forms, strings/comments,
interpolation and raw-string delimiters. Features not implemented and tested
remain unsupported; a Roslyn-valid fixture outside the subset is a coverage case,
not parser success or a C# syntax error. Roslyn may be used only as a pinned
independent test oracle (`Microsoft.CodeAnalysis.CSharp` 4.8.0 with
`LanguageVersion.CSharp12`), never to produce runtime syntax nodes or semantic
claims.

## Tutorials (planned until implemented)

Levels 1–3 are not yet shipped. They will use one evolving C# source fixture and
one shared authored lexer/grammar: (1) generated-scanner tokens/highlighting;
(2) strict parser structure with explicit acceptance/rejection; (3) direct
structural captures, outline symbols, folding ranges, and syntax-only
navigation. Each chapter will have a real focused command/test, implementation
links, and current limits. These are C#-specific traversals, not a universal
query language. Definition/references wait for optional semantics.

Levels 4–7 remain roadmap: (4) optional semantic/type resolution; (5)
compiler-backed diagnostics/validation; (6) reviewable transformations and code
actions; (7) project/workbench analysis and downstream editor integrations.
The levels are extended alongside their consumers rather than as a separate doc
campaign, and later stages must not upgrade syntax observations into semantic
facts.

