# Pyglot Visual Parser Workbench

Native Rust/egui workbench that generates plans using Pyglot and displays actual artifacts. From the examples workspace root:

```sh
cargo run --locked -p pyglot-visualizer
```

Edit the authored EBNF, lexical rules, or target input. The left editor pane is resizable and syntax-colored; selecting a scanner token or diagnostic span highlights the exact UTF-8 byte range in the editable input. Definition analysis uses one process-wide worker thread. Each Workbench has a replaceable latest-request slot and a latest-only result slot; the executor holds at most four queued session entries. Rapid edits replace queued work, and stale or disposed results are not published. Disposing a Workbench removes its queued entry and clears its result without waiting for an active analysis; that analysis finishes before the worker takes the next session. Structural-query workers have a separate four-worker cap, so these two worker types together can use at most five background threads. The previous result is cleared instead of being attributed to new source. Switch between:

- **Canonical ELR pilot:** actual generated start state, transitions, candidate machine positions, base/closure and final status, and candidate-indexed static `pi` lookahead. The directed graph uses `egui_graphs`' hierarchical layout, interactive node selection, arrowed transitions, and routed parallel edges/self-loops. Drag empty space to pan, Ctrl+wheel to zoom, and drag nodes to reposition them. Filter by state/component/symbol/lookahead, page through bounded groups of 64 states, or enable a 1–4 hop undirected neighborhood around the selected state. Coordinates remain presentation-only.
- **Tokens:** generated scanner token identities and half-open UTF-8 byte spans; click a token to highlight its input bytes.
- **Observed derivation:** actual component-collapsed source observer events, with exact token spans where the scanner supplies them. Selecting a token event links to its input bytes.
- **Structural query (opt-in):** strict structural matching over a successfully parsed target snapshot. Results retain each embedding as a separate group with its matched target nodes and named captures; clicking a result or capture highlights its available source span.

Examples include nested groups, Unicode-spanned tokens, invalid/incomplete input, and conflicting expression grammar. Definitions and target input are limited to 64 KiB; the UI caps visible tokens at 10,000, retained events at 5,000, and graph pages at 64 states and 2,000 transitions, reporting omitted transitions. Filter matching is cached by the definition, text, and neighborhood query rather than recomputed on every repaint. Rendering limits affect only the view; inspection coordinates are local to the current plan and must not be persisted or compared across builds. The widget's deterministic directed hierarchical DFS layout handles cycles by marking visited nodes; cyclic back-edges remain visible but the layout is not SCC-condensed and may place an edge across layers. Users can drag nodes or open a focused neighborhood.

## Structural query view

Select **Structural query** to create a structural document for the current grammar, lexical rules, and input. This work runs on a background worker; the other views do not construct structural documents. Query-only edits reuse the existing document and schema-bound plan. Grammar, lexer, or target-input edits rebuild the document. Pending edits and result snapshots are coalesced and stale revisions are not published. The structural-query worker is pane-scoped; leaving this view requests its shutdown without joining on the UI thread, so an already-running parser/query operation remains off-thread and its stale result is discarded.

The query editor accepts the pinned public API's strict S-expression subset. For example:

```text
(component:Group (terminal:LEFT) @left (component:Document) @inside (terminal:RIGHT) @right)
```

A pattern node names a grammar component or terminal (`component:` and `terminal:` disambiguate equal spellings). Nested patterns constrain an ordered subsequence of immediate children; descendant search, wildcards, predicates, and tolerant/incremental parsing are not implied. Syntax and schema errors are reported separately from a completed query with zero matches. Search-work or result-limit exhaustion is a separate failure state, and no partial matches are presented as complete. The view limits definitions and target input to 64 KiB, query text to the API's 16 KiB limit, search work to 100,000 units, and complete results to 2,000 embeddings; the UI renders up to 200 embeddings and 32 pattern-node/capture details per group at once, with omitted display counts shown.

Pattern-occurrence IDs are query-revision-local root-first pattern traversal ordinals; target-node IDs belong to one document revision; embedding IDs identify individual query results. Captures remain grouped within their embedding and are associated with pattern occurrences by target-node identity, not capture-list position. Source selection can select every embedding whose matched node spans overlap the selected bytes, so overlapping results are not collapsed. Only spans supplied by the structural API and valid in the exact UTF-8 snapshot are highlighted; unknown spans remain unavailable. Parent spans are bounding ranges and can include skipped text between children. The event-derived tree is not an authored production/provenance tree, and the query API supplies diagnostic text without query-source byte ranges.
 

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

The workspace pins Pyglot to `5dfe3c4079d1bb28204ade40815be846ffe4dc80`, including `ParserPlan::inspect` and the public structural-query API. No local path override is required.
