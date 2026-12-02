# Pyglot Visual Parser Workbench

Native Rust/egui workbench that generates plans using Pyglot and displays actual artifacts. From the examples workspace root:

```sh
cargo run --locked -p pyglot-visualizer
```

Edit the authored EBNF, lexical rules, or target input. The left editor pane is resizable and syntax-colored; selecting a scanner token or diagnostic span highlights the exact UTF-8 byte range in the editable input. The definition revision is analyzed in a background worker; edits coalesce briefly, stale results are discarded, and the previous result is cleared instead of being assigned to new source. Switch between:

- **Canonical ELR pilot:** actual generated start state, transitions, candidate machine positions, base/closure and final status, and candidate-indexed static `pi` lookahead. The directed graph uses `egui_graphs`' hierarchical layout, interactive node selection, arrowed transitions, and routed parallel edges/self-loops. Drag empty space to pan, Ctrl+wheel to zoom, and drag nodes to reposition them. Filter by state/component/symbol/lookahead, page through bounded groups of 64 states, or enable a 1–4 hop undirected neighborhood around the selected state. Coordinates remain presentation-only.
- **Tokens:** generated scanner token identities and half-open UTF-8 byte spans; click a token to highlight its input bytes.
- **Observed derivation:** actual component-collapsed source observer events, with exact token spans where the scanner supplies them. Selecting a token event links to its input bytes.

Examples include nested groups, Unicode-spanned tokens, invalid/incomplete input, and conflicting expression grammar. Definition/target input size, visible token count, event retention, and graph size per page are bounded to 64 states and 2,000 transitions; the UI reports how many transitions on that page are omitted by the cap. Filter matching is cached by the definition, text, and neighborhood query rather than recomputed on every repaint. Rendering limits affect only the view; inspection coordinates are local to the current plan and must not be persisted or compared across builds. The widget's deterministic directed hierarchical DFS layout handles cycles by marking visited nodes; cyclic back-edges remain visible but the layout is not SCC-condensed and may place an edge across layers. Users can drag nodes or open a focused neighborhood.

## Semantic limits

The pilot is a canonical ELR(1) control graph, **not** a source-occurrence graph. Candidate `pi` is static pilot lookahead; it is not the active caller-local runtime `rho`. The public inspection DTO does not expose proof provenance/source spans or runtime origins/restoration. The source-facing observer reports terminal reads, component name and child arity, and parse outcome; it is not a full source-occurrence tree or per-shift/reduction execution trace. A generation conflict is not itself proof of source ambiguity. The app marks these limits in each view.

## C# source inspection

From the examples workspace root, launch the same native workbench with:

```sh
cargo run --locked -p pyglot-visualizer
```

Choose **C# frontend** in the top bar. The left pane loads the evolving sample
and selectable capability fixtures from the shared
[`csharp-modernize` corpus](../csharp-modernize/fixtures/capabilities/corpus.json).
For the exact guided walk-through and interpretation limits, see the
[C# Visualizer tutorial](../csharp-modernize/tutorial/visualizer.md).

The C# views reuse `CSharpFrontend` for lexical and strict full-input parsing.
They show retained trivia and generated tokens, a component/reduction
projection, syntax-only outline/navigation and folding ranges, typed
lexical/parser/coverage findings, and source-preserving modernization preview.
The structure is **not** a lossless CST, complete AST, or EBNF production tree.
Clicking source-backed spans highlights exact UTF-8 bytes in the selected
snapshot. The preview is read-only: it does not apply edits or write files.

Keep three separate facts in view: corpus C# syntax validity, optional compiler
status/diagnostics, and this frontend's `AcceptedSubset` result. The grammar is a
subset; acceptance does not prove compiler validity, and rejection does not
prove invalid C#. Compiler labels are static corpus metadata for the original
fixture, not a compiler run. Editing a fixture explicitly marks its metadata as
belonging to the original source only. The shared sample is labeled
"not independently checked". No semantic analysis is run by the Visualizer.

## Dependency

The workspace pins Pyglot to `fdac296439945db564f053d7dddf646f041004c0`, including `ParserPlan::inspect`. No local path override is required.
