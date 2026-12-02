# Historical C# 1.x grammar experiment

**Status:** runnable research artifact; not a complete C# grammar, compiler, or product frontend.

This experiment asks what the pinned Pyglot scanner/parser can generate for a bounded historical C# subset. Recognition is authored in [`csharp1.lex`](csharp1.lex) and [`csharp1-core.pyglot`](csharp1-core.pyglot), then exercised through `pyglot-lab`. [`csharp1.pyglot`](csharp1.pyglot) preserves a broader, currently conflicting grammar attempt. The Roslyn project under [`oracle/`](oracle/) is an optional independent test oracle only; it is not called by Pyglot, has no fallback role, and does not change the modern C#12 frontend.

All experiment assets, including the optional NuGet cache configuration, stay under this directory. No root manifest, lockfile, Pyglot implementation, or modernizer source is modified.

## Historical basis and version boundary

The official ECMA archive lists [ECMA-334 first edition, December 2001](https://ecma-international.org/wp-content/uploads/ECMA-334_1st_edition_december_2001.pdf). Ecma's [ECMA-334 publication page](https://ecma-international.org/publications-and-standards/standards/ecma-334/) lists that archive and maps Microsoft C# V1 to ECMA-334:2003 / ISO/IEC 23270:2003. Microsoft documents `ISO-1` (or `1`) as the syntax of C# 1.0/1.2 in its [language-version reference](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/configure-language-version).

The language-version history lists the C# 1.2 changes as **Dispose in foreach** and **foreach over string specialization** ([official history](https://github.com/dotnet/csharplang/blob/main/Language-Version-History.md)). Those are compiler/lowering behaviors, not new grammar productions. `foreach` syntax is in the shared 1.x grammar baseline. The Roslyn oracle's enum contains `CSharp1`, but no distinct `CSharp1_2` value; it therefore cannot distinguish ECMA-era 1.0 from 1.2 or verify either 1.2 lowering behavior. The `CSharp1` parse result is evidence about the compiler's legacy mode, not proof of conformance to a particular ECMA edition.

Production families in the authored grammars are mapped to ECMA-334 first-edition lexical/syntax material (notably §§9–12 and Appendix A). The grammar is independently written in Pyglot notation; normative grammar text is not copied into these files.

## Copyright and licensing boundary

Ecma standards are copyrighted, even though Ecma makes them available to download. Ecma's [text copyright policy](https://ecma-international.org/policies/by-ipr/ecma-text-copyright-policy/) says its default notice was not retroactively inserted into older standards, while the same copyright principle applies in practice. This experiment includes citations and section references only, not copied normative wording or a redistributed ECMA PDF. The grammar and fixtures are original experiment code; no separate ECMA text license is claimed for them.

## Coverage

| Area | Runnable `csharp1-core.pyglot` subset | Deliberate boundary |
| --- | --- | --- |
| Lexing | C# 1.x reserved words; Unicode-category identifiers; verbatim identifiers; decimal/hex integers; real tokens including suffix-only forms (`1f`, `2D`, `3M`); regular/verbatim strings; character literals containing exactly one character or one escape; comments; whitespace; punctuation and compound operators | Unicode escapes inside identifiers, normalization-aware keyword recognition, preprocessor directives, and numeric value/range validation are not implemented. NEL/LS/PS comment termination and whitespace are tested against pinned Roslyn 2.3.0 in CSharp1 mode, but are not claimed as a direct reading of first-edition ECMA text. Regex tokenization is not semantic validation. |
| Compilation units | Simple `using` directives, block namespaces, qualified names | No `using` aliases, `extern alias`, attributes, or file-scoped namespaces. |
| Declarations | Classes, structs, interfaces with method signatures, enums, fields, methods, parameters, predefined/named/array types | No modifiers, base lists, constructors, nested types, properties, indexers, events, operators, delegates, or attributes in the runnable core. The broad attempt explores some other declaration families but does not generate a parser. |
| Statements | Blocks, empty statements, local declarations, return, if/else, while, foreach, break/continue, simple identifier assignment and direct invocation statements | No `for`, `do`, `switch`, `goto`, `try/catch`, `lock`, using statements, labels, or the full statement-expression set. Embedded non-block statements are intentionally omitted. |
| Expressions | Literal/name/parenthesized/object-creation primaries; unary and binary precedence; assignment and conditional expressions; arguments | No casts, member/indexer access in expressions, invocation expressions outside the simple statement form, array creation/access, `is`/`as`, pointer expressions, or complete C# expression grammar. |
| Semantic constraints | None | No name binding, type checking, definite assignment, overload resolution, accessibility, constant evaluation, or C# 1.2 foreach lowering. The parser result is not a safety or compilability claim. |

The lexer recognizes more token spellings than the runnable grammar consumes. For example, `get` and `set` remain identifiers because C# uses them contextually in property accessors; the generated scanner has no contextual reclassification. Properties are therefore excluded rather than globally reserving those names and misclassifying valid identifiers.

## Generated-parser and corpus results

From the repository workspace root (the target directory is ignored and remains inside this experiment):

```sh
export CARGO_TARGET_DIR="$PWD/experiments/csharp-1.x/.cargo-target"
cargo run --locked -p pyglot-lab -- check experiments/csharp-1.x/csharp1-core.pyglot
cargo run --locked -p pyglot-lab -- scan experiments/csharp-1.x/csharp1.lex --input experiments/csharp-1.x/fixtures/valid-token-seams.cs
cargo run --locked -p pyglot-lab -- parse experiments/csharp-1.x/csharp1-core.pyglot --lexer experiments/csharp-1.x/csharp1.lex --input experiments/csharp-1.x/fixtures/valid-simple.cs
cargo run --locked -p pyglot-lab -- corpus experiments/csharp-1.x/corpus.json --format json
```

The core grammar check reports `ELR(1) parser generation: ready`. The final corpus reports **27 passed, 0 failed**: 16 syntax-subset accepts and 11 expected rejections. Accepted cases cover arithmetic precedence, control flow, foreach, calls, declarations, Unicode/verbatim identifiers, strings/chars/numeric suffixes, arrays, `var` syntax, the intentionally semantic-invalid `return;` probe, and tested NEL/LS/PS comment separators. All 11 rejection cases assert the failure kind and exact UTF-8 byte span. Pyglot corpus checks do not produce parse trees or semantic diagnostics. These `--locked` runs used `pyglot-lab 0.1.0` and `pyglot 0.1.0` at the workspace-locked Git revision `b8091a340ff16d16c1809b0623b0fea7de1823f6`.

Exact invocation (after the `CARGO_TARGET_DIR` export above): `cargo run --locked -p pyglot-lab -- corpus experiments/csharp-1.x/corpus.json --format json`. Exact JSON stdout:

```json
{"cases":[{"accepted":true,"expected_accepted":true,"matched":true,"name":"namespace-class-method-precedence"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"local-assignment-and-control-flow"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"csharp12-foreach-syntax"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"simple-invocation-statement"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"unicode-class-and-field-identifiers"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"reserved-keyword-prefix-and-verbatim-identifier"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"verbatim-string-character-and-numeric-literals"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"interface-struct-enum-and-array-types"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"factored-typed-member-conflict-witness"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"NEL-line-comment-terminator"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"LS-line-comment-terminator"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"PS-line-comment-terminator"},{"accepted":false,"expected_accepted":false,"failure_kind":"unexpected_token","matched":true,"name":"valid-enum-trailing-comma-not-in-core-subset","span":{"end":29,"start":28}},{"accepted":false,"expected_accepted":false,"failure_kind":"unexpected_token","matched":true,"name":"missing-return-semicolon","span":{"end":57,"start":56}},{"accepted":false,"expected_accepted":false,"failure_kind":"unexpected_token","matched":true,"name":"csharp9-record-rejected","span":{"end":6,"start":0}},{"accepted":false,"expected_accepted":false,"failure_kind":"unexpected_token","matched":true,"name":"csharp2-generics-rejected","span":{"end":10,"start":9}},{"accepted":true,"expected_accepted":true,"matched":true,"name":"return-without-value-is-semantic-not-syntax"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"var-as-ordinary-identifier"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"var-as-declared-type-name"},{"accepted":true,"expected_accepted":true,"matched":true,"name":"var-inferred-local-is-contextual"},{"accepted":false,"expected_accepted":false,"failure_kind":"unexpected_token","matched":true,"name":"auto-property-outside-current-core-subset","span":{"end":36,"start":35}},{"accepted":false,"expected_accepted":false,"failure_kind":"unexpected_token","matched":true,"name":"expression-bodied-property-outside-current-core-subset","span":{"end":22,"start":21}},{"accepted":false,"expected_accepted":false,"failure_kind":"unexpected_token","matched":true,"name":"parenthesized-goto-invalid-syntax","span":{"end":41,"start":37}},{"accepted":false,"expected_accepted":false,"failure_kind":"early_eof","matched":true,"name":"incomplete-class-invalid-syntax","span":{"end":52,"start":52}},{"accepted":false,"expected_accepted":false,"failure_kind":"lexical_failure","matched":true,"name":"empty-character-literal-invalid-lexical-form","span":{"end":24,"start":23}},{"accepted":false,"expected_accepted":false,"failure_kind":"lexical_failure","matched":true,"name":"multi-character-literal-invalid-lexical-form","span":{"end":24,"start":23}},{"accepted":false,"expected_accepted":false,"failure_kind":"lexical_failure","matched":true,"name":"unrecognized-utf8-scalar","span":{"end":85,"start":81}}],"failed":0,"mode":"corpus","passed":27,"protocol":1}
```

The unknown-scalar witness reports UTF-8 byte span `[81, 85)` for the four-byte glyph. Roslyn's harness reports UTF-16 offsets; those offset units are not interchangeable.

### Preserved parser-generation limits

The wider [`csharp1.pyglot`](csharp1.pyglot) attempt currently reports **23 grammar conflicts** (14 reduce/reduce and 9 shift/reduce). The reported lookaheads include `ABSTRACT`, `IDENTIFIER`, `LPAREN`, `MINUS_MINUS`, `PLUS_PLUS`, `DOT`, and `LBRACKET`. The public `pyglot-lab` diagnostic reports conflict kind/lookahead/participant count, but not the LR state or production identities; this report does not invent them. A grammar-generation conflict is a Pyglot parser-plan limitation, not proof that C# is ambiguous or that a source file is invalid.

Two smaller, reproducible witnesses are retained:

* [`witness-typed-member-prefix.pyglot`](witness-typed-member-prefix.pyglot) keeps separate field/method productions with `Type = INT`, `ReturnType = VOID | Type`, and the shared `IDENTIFIER` member name. `pyglot-lab check ... --format json` reports one shift/reduce conflict at lookahead `IDENTIFIER`. [`fixtures/witness-typed-member-prefix.cs`](fixtures/witness-typed-member-prefix.cs) is the corresponding valid source shape (`class C { int x; int M() { return 0; } }`). The runnable core factors the typed-member prefix once; its check is ready. This demonstrates a grammar factoring remedy for this witness, not a diagnosis of every conflict in the wider attempt.
* [`witness-enum-trailing-comma.pyglot`](witness-enum-trailing-comma.pyglot) is an isolated proposed production `EnumMembers = IDENTIFIER (COMMA IDENTIFIER)* COMMA?`; that optional comma production is **not** present in the wider [`csharp1.pyglot`](csharp1.pyglot) file. `check --format json` returns `Unsupported(RequiresDeterminization { rule: "EnumMembers" })` before a parser plan exists. The corresponding [`fixtures/valid-enum-trailing-comma.cs`](fixtures/valid-enum-trailing-comma.cs) is accepted by Roslyn CSharp1, but the runnable core rejects it at `}` (`unexpected_token`); its enum list deliberately omits the optional trailing comma. This is an isolated EBNF-lowering limitation/witness, not evidence of source ambiguity or invalid C#.

Reproduce the intentionally failing checks from the workspace root (each command should exit nonzero with the documented diagnostic):

```sh
export CARGO_TARGET_DIR="$PWD/experiments/csharp-1.x/.cargo-target"
cargo run --locked -p pyglot-lab -- check experiments/csharp-1.x/csharp1.pyglot --format json
cargo run --locked -p pyglot-lab -- check experiments/csharp-1.x/witness-typed-member-prefix.pyglot --format json
cargo run --locked -p pyglot-lab -- check experiments/csharp-1.x/witness-enum-trailing-comma.pyglot --format json
```

## Optional Roslyn oracle

The project in [`oracle/`](oracle/) pins `Microsoft.CodeAnalysis.CSharp` **2.3.0** in its project and `packages.lock.json`. `Program.cs` accepts `<source.cs> [LanguageVersion]`, defaulting to `CSharp1`; probe commands select later enum values such as `CSharp2`, `CSharp3`, and `CSharp6`. It reports the exact `SyntaxTree.GetDiagnostics()` array and raw `CSharpCompilation.GetDiagnostics()` array, then separately projects structural parse diagnostics, language-version diagnostics, and compiler-only diagnostics. The harness classifies **CS8022 only** as a language-version diagnostic by stable ID (not localized message text), sets invariant culture for reproducible messages, and always retains both raw API arrays. Unrecognized diagnostic IDs remain in those raw outputs and are not guessed to be version gates. `CSharpCompilation` uses the host runtime's trusted platform assemblies and calls `GetDiagnostics()` only; it does not emit or execute code.

Observed version-gating probes with the pinned parser assembly (assembly version `2.3.0.0`):

| Exact source (from oracle working directory) | Language version | `SyntaxTree.GetDiagnostics()` | `CSharpCompilation.GetDiagnostics()` | Current core subset |
| --- | --- | --- | --- | --- |
| `../fixtures/unsupported-generics.cs` | `CSharp1` / `CSharp2` | CSharp1: CS8022 (`generics`); CSharp2: empty | CSharp1 includes CS8022; CSharp2 has no errors | Rejects at `<`; generics are outside this bounded subset. |
| `fixtures/csharp3-auto-property.cs` | `CSharp1` / `CSharp3` | Empty in both | CSharp1: CS8022 appears only in the compilation API (`automatically implemented properties`); CSharp3: no errors | Rejects at the property body; properties are omitted, not asserted invalid under C#1. |
| `../fixtures/expression-bodied-property.cs` | `CSharp1` / `CSharp6` | CSharp1: CS8022 (`expression-bodied property`); CSharp6: empty | CSharp1 compilation includes the same CS8022; CSharp6 has no errors | Rejects `=>`; expression-bodied properties are outside the subset. |
| `../fixtures/var-identifier.cs` | `CSharp1` / `CSharp3` | Empty in both | No errors in either | Accepts; `var` is an ordinary identifier. |
| `../fixtures/var-declared-type.cs` | `CSharp1` / `CSharp3` | Empty in both | No errors in either | Accepts; a declared type named `var` is legal in both modes. |
| `../fixtures/var-inferred-local.cs` | `CSharp1` / `CSharp3` | Empty in both | CSharp1: CS8022 appears only in the compilation API (`implicitly typed local variable`); CSharp3: no errors | Accepts as identifier-type syntax; no binding/contextual-keyword analysis is performed. |

Syntax-vs-binding probes (all with `CSharp1`):

| Exact source | `SyntaxTree.GetDiagnostics()` | `CSharpCompilation.GetDiagnostics()` | Current core subset |
| --- | --- | --- | --- |
| `../fixtures/valid-simple.cs` (contains `left + right * 2`) | Empty | Only hidden CS8019 (`Unnecessary using directive`), no errors | Accepts; the arithmetic precedence production is exercised. |
| `../fixtures/invalid-goto-argument.cs` (`goto(1);`) | CS1001 and CS1002 | Also reports compiler-recovery CS0159 and CS0201 | Rejects as `unexpected_token`; this input is structurally invalid. |
| `../fixtures/return-without-expression.cs` (`int M() { return; }`) | Empty | Compilation-only CS0126 (`An object of a type convertible to 'int' is required`) | Accepts; return-type compatibility is semantic, not in this grammar. |
| `../fixtures/incomplete-class.cs` | CS1513 (`} expected`) | Includes the parse error; no additional compiler-only error | Rejects as `early_eof`. |
| `fixtures/syntax-error.cs` | CS1026 (`) expected`) | Includes CS1026 | Structural parse error. |
| `fixtures/semantic-error.cs` | Empty | Compiler-only CS0246 (`UnknownType`) | Source parses; name binding is not part of Pyglot. |
| `../fixtures/line-terminator-{nel,ls,ps}.cs` | Empty | Compiler-only CS0246 for the `Missing…` sentinel (plus CS0169 warnings) | Accepts; the diagnostics prove CSharp1-mode Roslyn parsed the text after each separator/comment. This is observed Roslyn 2.3.0 behavior, not a claim that the first-edition ECMA text was independently audited for these characters. |
| `../fixtures/valid-foreach.cs`, `../fixtures/valid-enum-trailing-comma.cs` | Empty | No errors | CSharp1 mode accepts these syntax probes; this does not establish 1.2 foreach lowering or full conformance. |

The oracle output lists `CSharp1`, `CSharp2`, etc. but no `CSharp1_2`; **it cannot independently distinguish C# 1.0 from 1.2**. The C#1.2 foreach differences are lowering/runtime behavior and this harness does not emit or execute code. The output confirms the loaded parser assembly is `2.3.0.0`, matching the pinned Roslyn package. The SDK compiler used to build the harness is not the Roslyn assembly used at runtime by `CSharpSyntaxTree`/`CSharpCompilation`; the loaded assembly is `2.3.0.0` because of the package pin, independent of the SDK version. This is a package-pinned test oracle, not the historical compiler or an ECMA conformance suite.

### Isolated restore note

An initial restore using the machine-global NuGet paths failed with ordinary `Read-only file system` errors while writing to the machine-global NuGet cache directories. The tool did **not** report a DSH sandbox-policy denial, and no wider permission was requested. Restore then succeeded with `DOTNET_CLI_HOME`, `NUGET_PACKAGES`, and `NUGET_HTTP_CACHE_PATH` inside this experiment; `<UseAppHost>false</UseAppHost>` avoids apphost-package restore. The optional oracle keeps those NuGet caches and build outputs under its local `oracle/` directory, which [`oracle/.gitignore`](oracle/.gitignore) excludes from version control; these local cache/build directories are not deliverables. A fresh cache requires NuGet package access. The commands below use the locked package graph and local paths; no repo-wide NuGet configuration or root dependency changes are needed.

Run the optional harness from `experiments/csharp-1.x/oracle`:

```sh
export DOTNET_CLI_HOME="$PWD/.dotnet-home"
export NUGET_PACKAGES="$PWD/.nuget/packages"
export NUGET_HTTP_CACHE_PATH="$PWD/.nuget/http-cache"
dotnet restore --locked-mode
dotnet run --no-restore -- ../fixtures/valid-simple.cs CSharp1
dotnet run --no-restore -- ../fixtures/unsupported-generics.cs CSharp1
dotnet run --no-restore -- ../fixtures/unsupported-generics.cs CSharp2
dotnet run --no-restore -- fixtures/csharp3-auto-property.cs CSharp1
dotnet run --no-restore -- fixtures/csharp3-auto-property.cs CSharp3
dotnet run --no-restore -- ../fixtures/expression-bodied-property.cs CSharp1
dotnet run --no-restore -- ../fixtures/expression-bodied-property.cs CSharp6
dotnet run --no-restore -- ../fixtures/return-without-expression.cs CSharp1
```

The oracle can be skipped entirely when only running the Pyglot grammar/corpus experiment.
