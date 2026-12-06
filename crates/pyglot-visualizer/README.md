# Pyglot Visual Parser Workbench

Native Rust/egui workbench that generates plans using Pyglot and displays actual artifacts. From the examples workspace root:

```sh
cargo run --locked -p pyglot-visualizer
```

Edit the authored EBNF, lexical rules, or target input. The left editor pane is resizable and syntax-colored; selecting a scanner token or diagnostic span highlights the exact UTF-8 byte range in the editable input. Definition analysis uses one process-wide worker thread. Each Workbench has a replaceable latest-request slot and a latest-only result slot; scheduling is bounded to **1 active + 4 queued + 4 deferred** snapshots. A session with pending work is in exactly one pending registry (queued or deferred) and keeps only its newest pending request; rapid edits replace that request in place, while the oldest deferred sessions are promoted before newer submissions. If both registries are full, the new submission is visibly refused rather than retained; **Reanalyze current source** lets the user retry. Stale or disposed results are not published. Disposing a Workbench removes its queued/deferred entry and clears its result without waiting for active analysis; that analysis finishes before the worker takes the next session. Structural-query workers have a separate four-worker cap, so these worker types together can use at most five background threads. The previous result is cleared instead of being attributed to new source. Switch between:

Parser preparation is keyed by exact grammar text and scanner preparation by exact lexical-rule text. Grammar edits rebuild the parser plan while reusing the scanner plan; lexer edits rebuild the scanner plan while reusing the parser plan; input edits reuse both plans but still tokenize and parse the full new snapshot. This is plan reuse, not incremental parsing. A stale snapshot is skipped before preparation and checked again after parser/scanner preparation, at most every 64 scanned tokens, and before and after parsing. The public `ParserPlan::build` call itself is non-preemptible: if a newer request arrives during generation, the single worker must wait for that call to return before it can continue. Query-only edits reuse the structural document, and presentation changes do not trigger source parsing.

**Exploratory-under-load latency and memory evidence** (not a cross-run performance comparison): `cargo test --locked -p pyglot-visualizer expensive_generation_keeps_admission_responsive_and_coalesces_to_one_latest_recompute -- --nocapture --test-threads=1` used a generated 1,024-rule chain and 12,168 bytes of grammar/lexer definitions. `ParserPlan::build` plus inspection took 11.905 s (highest captured build time, not a worst-case bound); the active stale task stopped after that build, then the cached latest reanalysis took 399.6 ms. While that call was running, the UI-side submission/coalescing path admitted four queued and four deferred sessions plus 63 edits to the active session in 96.58 µs; only revisions 1 and 64 entered analysis, and the newest accepted revision produced a result 12.304 s later. This measures the submission path, not graphical frame/repaint latency. The worker cache retained 12,168 bytes of exact definition keys and two prepared plans. Process VmRSS was 5.17 MiB before the worker, 18.03 MiB after parser preparation, 18.46 MiB with both plans, and still 18.46 MiB after worker exit; the post-drop value includes allocator-retained pages and is not the logical cache-retention size. Environment: AMD Ryzen 7 7840HS, CPU affinity 0–15, `rustc 1.99.0-nightly (504869653 2026-08-03)` / LLVM 22.1.8, JJ revision `a5b94696963a852adc9ee10ef281805b47302196`, and six agents active (lead, this builder, unicode-gap-builder, pyglot-public-reviewer, structure-diagnostics-researcher, runtime-artifact-builder).

A second full visualizer-suite run (`cargo test --locked -p pyglot-visualizer -- --nocapture --test-threads=1`, 50 passed) on the same CPU/affinity/compiler but at JJ revision `0b1952304d85549951beccc1570d398eff120ddd` with five agents active measured parser preparation at 8.096 s, latest cached reanalysis at 234.1 ms, and latest acceptance-to-result at 8.330 s. The same run's four-case cache matrix measured initial analysis 1.884 ms, input-only edit 74.4 µs, grammar-only edit 928.7 µs, and lexer-only edit 369.7 µs; parser preparation totaled 2.134 ms and scanner preparation 729.5 µs, with two hits and two misses per cache and revisions `[1, 2, 3, 4]`. The UI-side admission/coalescing probe took 25.507 µs for four queued, four deferred, and 63 edits. This run's RSS samples also remained above baseline after worker drop; the figures are allocator/process measurements, not logical cache size. These exploratory samples have different agent load and JJ revisions, so they do not establish percentage changes or a general latency bound.

- **Canonical ELR pilot:** actual generated start state, transitions, candidate machine positions, base/closure and final status, and candidate-indexed static `pi` lookahead. The directed graph uses `egui_graphs`' hierarchical layout, interactive node selection, arrowed transitions, and routed parallel edges/self-loops. Drag empty space to pan, Ctrl+wheel to zoom, and drag nodes to reposition them. Filter by state/component/symbol/lookahead, page through bounded groups of 64 states, or enable a 1–4 hop undirected neighborhood around the selected state. Coordinates remain presentation-only.
- **Tokens:** generated scanner token identities and half-open UTF-8 byte spans; click a token to highlight its input bytes.
- **Observed derivation:** actual component-collapsed source observer events, with exact token spans where the scanner supplies them. Selecting a token event links to its input bytes.
- **Structural query (opt-in):** strict structural matching over a successfully parsed target snapshot. Results retain each embedding as a separate group with its matched target nodes and named captures; clicking a result or capture highlights its available source span.
- **Recipe results (explicit):** load one saved recipe pack by path and inspect bounded typed outcomes, rule metadata, captures, and source spans against the current grammar/lexer/input snapshot.

Examples include nested groups, Unicode-spanned tokens, invalid/incomplete input, and conflicting expression grammar. Definitions and target input are limited to 64 KiB; the UI caps visible tokens at 10,000, retained events at 5,000, and graph pages at 64 states and 2,000 transitions, reporting omitted transitions. Filter matching is cached by the definition, text, and neighborhood query rather than recomputed on every repaint. Rendering limits affect only the view; inspection coordinates are local to the current plan and must not be persisted or compared across builds. The widget's deterministic directed hierarchical DFS layout handles cycles by marking visited nodes; cyclic back-edges remain visible but the layout is not SCC-condensed and may place an edge across layers. Users can drag nodes or open a focused neighborhood.

## Structural query view

Select **Structural query** to create a structural document for the current grammar, lexical rules, and input. This work runs on a background worker; the other views do not construct structural documents. Query-only edits reuse the existing document and schema-bound plan. Grammar, lexer, or target-input edits rebuild the document. Pending edits and result snapshots are coalesced and stale revisions are not published. The structural-query worker is pane-scoped; leaving this view requests its shutdown without joining on the UI thread, so an already-running parser/query operation remains off-thread and its stale result is discarded.

The query editor accepts the pinned public API's strict S-expression subset. For example:

```text
(component:Group (terminal:LEFT) @left (component:Document) @inside (terminal:RIGHT) @right)
```

A pattern node names a grammar component or terminal (`component:` and `terminal:` disambiguate equal spellings). Nested patterns constrain an ordered subsequence of immediate children; descendant search, wildcards, predicates, and tolerant/incremental parsing are not implied. Syntax and schema errors are reported separately from a completed query with zero matches. Search-work or result-limit exhaustion is a separate failure state, and no partial matches are presented as complete. The view limits definitions and target input to 64 KiB, query text to the API's 16 KiB limit, search work to 100,000 units, and complete results to 2,000 embeddings; the UI renders up to 200 embeddings and 32 pattern-node/capture details per group at once, with omitted display counts shown.

Pattern-occurrence IDs are query-revision-local root-first pattern traversal ordinals; target-node IDs belong to one document revision; embedding IDs identify individual query results. Captures remain grouped within their embedding and are associated with pattern occurrences by target-node identity, not capture-list position. Source selection can select every embedding whose matched node spans overlap the selected bytes, so overlapping results are not collapsed. Only spans supplied by the structural API and valid in the exact UTF-8 snapshot are highlighted; unknown spans remain unavailable. Parent spans are bounding ranges and can include skipped text between children. The event-derived tree is not an authored production/provenance tree, and the query API supplies diagnostic text without query-source byte ranges.
 

## Saved recipe results

In **Grammar** mode, choose **Recipe results**, enter one recipe-pack path in the left pane, then click **Load selected file**. The panel never discovers or scans recipe files; the public `pyglot_lab::recipe` typed API loads the explicit pack and runs it in-process against the current grammar, lexer, and input snapshot on the bounded analysis worker—there is no CLI subprocess or second recipe engine. From the workspace root, the included example path is `crates/pyglot-visualizer/recipes/parentheses-groups.recipe.json`. Its expected grammar/lexer are the default parentheses example; another schema may correctly report a typed query/schema error.

Each result group reports the canonical selected file path, pack id/version, rule id/query revision, authored query or bounded pattern, severity/evidence, total and visible match counts, and effective result/work/page caps. Root and capture rows show half-open UTF-8 byte spans and source text; capture-contract, guard, candidate-validation, transformation, batch-member, and batch outcomes remain distinct typed states. Rejected, unavailable, invalid-edit, validation-limit, batch-rejected, and preview-validated outcomes are not collapsed into “no match.” Results show at most 50 rows per page and the API's effective caps clamp both the recipe's limits and this UI's lower limits; the included pack declares larger caps so the displayed clamp is observable. Before calling the facade's synchronous run (which prepares grammar/lexer before query work/result caps apply), the analysis worker checks all three source buffers against the workbench's 64 KiB byte limits. An oversized grammar, lexer, or input yields a typed `SourceLimitExceeded` panel outcome and the recipe facade is not run. Budget/limit failures are reported without presenting partial matches as complete. Empty grammar/lexer buffers are typed **withheld** inputs, distinct from malformed nonempty sources. Recipe transforms remain previews: this pane does not apply or write edits.

A selected root/capture highlights only a nonempty, valid UTF-8 span from the exact current input. The visualizer checks the immutable document-buffer identity, caller source revision, and separate grammar/lexer schema token before publishing a span; equal text in a later snapshot does not revive an old result. This is the same provenance discipline used by graph state/transition identities: graph positions are layout-only, and transition event rename plans edit only the captured identifier token, reparse/revalidate the candidate and expected one-event semantic delta, then publish the source and validated machine together; undo restores the exact source snapshot at a new revision. See the [state-machine DSL guide](../state-machine-dsl/README.md#interactive-graph) for its edit contract.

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

The workspace manifest and lockfile pin Pyglot, including `ParserPlan::inspect` and the public structural-query API. No local path override is required.
