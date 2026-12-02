# Inspect C# source in the Visualizer

This chapter uses only the C# source inspection features implemented in the
native workbench. The Visualizer delegates recognition to the shared
`CSharpFrontend`; it does not carry a second C# lexer or grammar.

## Launch

From this workspace, run:

```sh
cargo run --locked -p pyglot-visualizer
```

In the top bar, choose **C# frontend**. The first selection is the shared
[`sample.cs`](../fixtures/sample.cs). Use **Shared capability example** to
switch to a case from the capability corpus. The source and its labels are
loaded from the same package-owned fixtures and manifest used by the CLI and
frontend tests.

## Read tokens and structure

The **Tokens** pane shows generated terminal names, token roles, lexemes and
half-open UTF-8 byte ranges. Whitespace and comments remain visible as trivia.
Select a token to highlight its source bytes and show syntax-only navigation
when a frontend navigation target is available.

The **Structure** pane is an observed component/reduction projection. It retains
component names, child order and available token-span hulls. It is not a lossless
CST, full C# AST, or tree of authored grammar-production occurrences. Missing
spans stay missing rather than being inferred from nearby syntax.

**Captures / outline / folds** presents component captures, syntax-only outline
symbols and folding ranges from the shared frontend. These are structural
queries: they do not resolve declarations to references, types, or symbols.

## Interpret status correctly

The left pane keeps distinct fields for C# syntax validity, compiler status,
frontend expected status, and whether semantic analysis was performed. These
labels are static capability-corpus metadata for the selected original fixture;
the workbench does not run Roslyn or another compiler. The tutorial sample is
marked "not independently checked." After editing source, the UI warns that the
selected fixture's metadata no longer describes the edited text.

The top status and **Diagnostics** pane report the current shared frontend run.
`AcceptedSubset` means this grammar accepted the complete source; it is not a
compiler-validity claim. `NotAccepted` means only that the current subset did
not accept the input. A parse rejection may still show the complete scanner
token stream and typed lexical/parser/coverage information, but does not publish
a partial component tree. Coverage issues are separate from parser/compiler
diagnostics.

The corpus intentionally distinguishes syntax-valid but unsupported examples
from syntax-invalid input, and includes a syntax-valid `return;` whose recorded
compiler status is invalid for its return type. Its compiler/oracle record is
evidence attached to that fixture, not a result recomputed by the Visualizer.

## Inspect a preview without applying it

Choose **Preview diff** with the tutorial sample. Select the `target_typed_new`
finding, then inspect its separately presented finding range, named captures,
and edit range/replacement. The adjacent columns show the original snapshot and
computed preview. The edit is display-only: no button applies it, no editor
buffer is replaced automatically, and the Visualizer never writes source files.

The candidate is syntax-pattern evidence only; matching simple type spellings
does not establish semantic type identity or prove equivalence. If a candidate
is selected, its source range is highlighted in the left editor, tied to the
same analyzed revision as the preview.

## Bounds and revision behavior

C# input is limited to 64 KiB. The UI displays at most 10,000 scanner tokens and
5,000 structure rows; the underlying displayed spans remain UTF-8 byte ranges
into the exact current snapshot. Edits coalesce in the background worker and
results from older revisions are discarded. Previous analysis is cleared while
the new revision is pending, so it is never attributed to changed source.
