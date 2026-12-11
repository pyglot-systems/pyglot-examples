# Pyglot Visual Parser Workbench

Native Rust/egui workbench that generates plans using Pyglot and displays actual artifacts. From the examples workspace root:

```sh
cargo run --locked -p pyglot-visualizer
```

Edit the authored EBNF, lexical rules, or target input. The left editor pane is resizable and syntax-colored. Its initial width is 430 logical pixels in Grammar mode and 640 in C# and state-machine modes; selecting a scanner token or diagnostic span highlights the exact UTF-8 byte range in the editable input. Definition analysis uses one process-wide worker thread. Each Workbench has a replaceable latest-request slot and a latest-only result slot; scheduling is bounded to **1 active + 4 queued + 4 deferred** snapshots. A session with pending work is in exactly one pending registry (queued or deferred) and keeps only its newest pending request; rapid edits replace that request in place, while the oldest deferred sessions are promoted before newer submissions. If both registries are full, the new submission is visibly refused rather than retained; **Reanalyze current source** lets the user retry. Stale or disposed results are not published. Disposing a Workbench removes its queued/deferred entry and clears its result without waiting for active analysis; that analysis finishes before the worker takes the next session. Structural-query workers have a separate four-worker cap, so these worker types together can use at most five background threads. The previous result is cleared instead of being attributed to new source. Switch between:

Parser preparation is keyed by exact grammar text and scanner preparation by exact lexical-rule text. Grammar edits rebuild the parser plan while reusing the scanner plan; lexer edits rebuild the scanner plan while reusing the parser plan; input edits reuse both plans but still tokenize and parse the full new snapshot. This is plan reuse, not incremental parsing. A stale snapshot is skipped before preparation and checked again after parser/scanner preparation, at most every 64 scanned tokens, and before and after parsing. The public `ParserPlan::build` call itself is non-preemptible: if a newer request arrives during generation, the single worker must wait for that call to return before it can continue. Query-only edits reuse the structural document, and presentation changes do not trigger source parsing.

**Opt-in stress evidence for generation latency and memory** (not a cross-run performance comparison): run `cargo test --locked -p pyglot-visualizer --bin pyglot-visualizer expensive_generation_keeps_admission_responsive_and_coalesces_to_one_latest_recompute -- --ignored --nocapture`. This time-sensitive probe is ignored in normal test runs. Normal coverage includes a small real-generation regression, `stale_real_parser_build_skips_scanner_and_latest_revision_reuses_plan`, which gates after a real parser plan is cached and verifies stale revision 1 stops before scanner preparation while revision 2 reuses that plan and succeeds. The existing Barrier-controlled scheduler tests `source_analysis_coalesces_edits_and_delivers_only_latest_on_one_worker` and `deferred_snapshots_coalesce_and_run_fifo_after_active_work_without_retry` remain normal-suite checks. The stress test retains its full 1,000-rule generation and assertions. An explicit run in this checkout passed in 7.35 s on 1,000 rules / 11,832 definition bytes: parser preparation took 6.705 s, stale work stopped after generation, latest cached reanalysis took 643.646 ms, admission/coalescing of four queued and four deferred sessions plus 63 edits took 53.079 µs, and latest acceptance-to-result took 7.349 s; only revisions `[1, 64]` entered analysis. Logical retention was 11,832 key bytes across two plans. VmRSS samples were 8,417,280 / 24,637,440 / 25,280,512 / 25,346,048 bytes before worker / parser-only / both plans / after worker drop; the post-drop value includes allocator-retained pages and is not the logical cache size. An earlier, different capture used 1,024 rules / 12,168 definition bytes: parser build plus inspection took 11.905 s, admission took 96.58 µs, and latest acceptance-to-result took 12.304 s. These are exploratory samples, not a worst-case bound. Admission latency is not graphical frame/repaint latency, and cross-run differences are not a speedup claim. Environment: AMD Ryzen 7 7840HS, CPU affinity 0–15, `rustc 1.99.0-nightly (504869653 2026-08-03)` / LLVM 22.1.8. The normal real-build gate test and Barrier-controlled scheduler tests retain deterministic correctness coverage. The ignored probe additionally retains integration assertions over a real large `ParserPlan::build`, stale-generation refusal, latest-revision analysis/result, queue/deferred bounds, and overflow refusal; it is opt-in because it waits on the expensive build (up to 30 s) and latest result (up to 60 s) and checks admission completes before generation. It adds scale/latency/RSS evidence without replacing the normal small real-build correctness check.

A historical pre-separation full visualizer-suite run (`cargo test --locked -p pyglot-visualizer -- --nocapture --test-threads=1`, 50 passed, including the stress probe before it was marked ignored) on the same CPU/affinity/compiler measured parser preparation at 8.096 s, latest cached reanalysis at 234.1 ms, and latest acceptance-to-result at 8.330 s. The same run's four-case cache matrix measured initial analysis 1.884 ms, input-only edit 74.4 µs, grammar-only edit 928.7 µs, and lexer-only edit 369.7 µs; parser preparation totaled 2.134 ms and scanner preparation 729.5 µs, with two hits and two misses per cache and revisions `[1, 2, 3, 4]`. The UI-side admission/coalescing probe took 25.507 µs for four queued, four deferred, and 63 edits. This run's RSS samples also remained above baseline after worker drop; the figures are allocator/process measurements, not logical cache size. These exploratory samples ran under different concurrent system load, so they do not establish percentage changes or a general latency bound.

### C# frontend test preparation

The visualizer C# unit-test modules share one test-local immutable `CSharpFrontend`; `csharp-modernize` uses one `cfg(test)` accessor across its frontend and Roslyn-adapter test modules. The `csharp-modernize` test for its public `modernize()` convenience entry point still exercises that entry point's own preparation. Shared test frontends do not cross package or test-process boundaries. Each parse invocation has input-local scanner/token-source and report/diagnostic state; when lexical scanning permits parsing, it also creates parser-observer and tree state. Tests that exercise grammar construction keep their direct `ParserPlan::build` calls and distinct grammars.

The visualizer measurement command was `cargo test --locked -p pyglot-visualizer --bin pyglot-visualizer csharp_mode::tests` (six tests). Before reuse, a fresh target compiled in 43.40 s and ran tests in 3.80 s (47.262 s wall); two warm pre-change runs took 4.80 and 3.80 s in tests (4.965 and 4.133 s wall). After reuse, two runs took 3.17 and 3.25 s in tests (1.45 and 0.10 s incremental compile; 4.676 and 3.395 s wall).

The `csharp-modernize` measurement command was `cargo test --locked -p csharp-modernize --lib` (24 tests). Before consolidating the two module-local locks, the first fresh-target run compiled in 6.12 s and ran tests in 6.44 s (12.590 s wall); a warm run took 6.36 s in tests (0.05 s compile; 6.451 s wall). After consolidation, the first changed-target run took 3.07 s in tests (0.44 s incremental compile; 3.551 s wall); a warm run took 3.12 s in tests (0.05 s compile; 3.203 s wall). These few wall-time observations are noisy, not a general speedup claim. Environment for both workloads: `rustc`/`cargo` 1.99.0-nightly, x86_64 Linux, 16 CPUs in process affinity.

These are whole-target measurements, not separate phase timings: `CSharpFrontend::new` builds both scanner and parser plans; `parse` includes scanner acquisition, token-source preparation, parser/observer execution, tree construction, and result/diagnostic assembly. The current C# frontend API does not expose those as independent measurement boundaries, and these packages have no artifact encode/decode path. Do not infer a parser-only or artifact-codec timing from these test commands. Direct parser-generation tests remain separate and continue to validate their specific grammar conflict/success cases.

- **Canonical ELR pilot:** actual generated start state, transitions, candidate machine positions, base/closure and final status, and candidate-indexed static `pi` lookahead. The directed graph uses `egui_graphs`' hierarchical layout, interactive node selection, arrowed transitions, and routed parallel edges/self-loops. Drag empty space to pan, Ctrl+wheel to zoom, and drag nodes to reposition them. Filter by state/component/symbol/lookahead, page through bounded groups of 64 states, or enable a 1–4 hop undirected neighborhood around the selected state. A startup can open the pane with one state already selected, through `--state` in the startup options below. Coordinates remain presentation-only.
- **Tokens:** generated scanner token identities and half-open UTF-8 byte spans; click a token to highlight its input bytes.
- **Observed derivation:** actual component-collapsed source observer events, with exact token spans where the scanner supplies them. Selecting a token event links to its input bytes.
- **Structural query (opt-in):** strict structural matching over a successfully parsed target snapshot. Results retain each embedding as a separate group with its matched target nodes and named captures; clicking a result or capture highlights its available source span.
- **Recipe results (explicit):** load one saved recipe pack by path and inspect bounded typed outcomes, rule metadata, captures, and source spans against the current grammar/lexer/input snapshot.

Examples include nested groups, Unicode-spanned tokens, invalid/incomplete input, and conflicting expression grammar. Definitions and target input are limited to 64 KiB; the UI caps visible tokens at 10,000, retained events at 5,000, and graph pages at 64 states and 2,000 transitions, reporting omitted transitions. Filter matching is cached by the definition, text, and neighborhood query rather than recomputed on every repaint. Rendering limits affect only the view; inspection coordinates are local to the current plan and must not be persisted or compared across builds. The widget's deterministic directed hierarchical DFS layout handles cycles by marking visited nodes; cyclic back-edges remain visible but the layout is not SCC-condensed and may place an edge across layers. Users can drag nodes or open a focused neighborhood.

## Command-line startup options

Every option only seeds the workbench's initial state and its initial window. Analysis semantics, worker admission limits and the panes' own rendering limits are unchanged, and an option-free run still starts on the compiled-in parentheses grammar, lexical rules and input in **Grammar** mode with the **Canonical ELR pilot** pane and the original 1280×820 window.

- `--mode grammar|csharp|state-machine` — selects the top-bar mode. The mode keeps its own default pane and, in C# and state-machine mode, its own default source.
- `--pane <pane>` — selects the central-panel tab: `pilot`, `tokens`, `derivation`, `tree`, `structural-query`, `captures`, `diagnostics`, `preview`, `recipe-results`, `state-machine`. A pane the selected mode renders no view for falls back to that mode's default pane, so the window never opens on an empty central panel.
- `--grammar PATH`, `--lexer PATH`, `--input PATH` — replace the corresponding editor buffer with the file's exact contents.
- `--query TEXT` — sets the structural-query editor text, up to the pane's own 16384-byte query limit. No query is invented when the option is absent, and a query the selected pane cannot display is not submitted.
- `--state <N>` — selects pilot state `m<N>` in the **Canonical ELR pilot** pane, so a captured frame can show one state's candidates and transitions. The number is the pilot's own state number, the one the pane prints in its `m<N>` node labels and in its `m<N> candidates` heading, and the one clicking a state stores — not a position in the state list, and not a position on a page. It is judged against the pilot the startup's grammar generates; a number that pilot does not contain is one line on stderr naming the state and the states the definition generates, and no window opens. Outside **Grammar** mode's pilot pane the option stores nothing and is not judged — the selection is that pane's, so a startup opening **Tokens**, a C# or state-machine view, or any other pane accepts even a state number the grammar's pilot would reject — and it says so rather than going silently unused: the startup prints one `pyglot-visualizer: warning:` line naming the option it could not use and continues, and a warning changes no exit status. A `--pane` the selected mode falls back from to the pilot pane *is* the pilot pane, and the state applies there. The selection survives into the first analysed frame on the state-list page that addresses it, and a later source edit or mode switch clears it exactly as those transitions clear a selection made by clicking a state.
- `--size WxH` — initial inner window size in logical pixels, for example `--size 1600x900`. The window never shrinks below its 760×520 minimum, so a smaller request is raised to it: a size that is meant to come back unchanged in a later capture has to be at least 760×520.
- `--fullscreen` — start fullscreen, so a single-window capture is unambiguous on a tiled compositor.
- `--help` — print usage and exit 0.

Grammar, lexer and input paths are read as UTF-8 and must fit the workbench's existing 64 KiB source limits, and the query text must fit the structural-query pane's own 16 KiB limit. A missing or unreadable path, an oversized file or query, an unknown flag, a repeated flag or a malformed size is one line on stderr and exit 1; nothing falls back to a default source and nothing is truncated. Each option is accepted once, and the whole invocation is checked before any path is opened, so a repeated flag is reported even when an earlier occurrence of it named a file the filesystem would have rejected first. What that first check decides is spelling, not meaning: a `--state` number is judged against the pilot the whole invocation selects, which is why a `--grammar` written after `--state` still decides the state's range, and a definition that builds no pilot leaves the state unapplied with that same single warning rather than failing the startup — the definition's own diagnostic belongs to the panes, like every other source problem's. A replaced source goes through the same transition a keystroke uses: the snapshot revision advances, the previous result is cleared rather than re-attributed to the new source, and the analysis worker publishes the new result through the ordinary staleness checks. Every option that changes what is analysed is applied in one startup pass, so a startup advances the snapshot revision and re-queues the analysis once, however many options it names. Diagnostics about the supplied sources therefore appear in the workbench panes, not on the terminal.

`--grammar`, `--lexer` and `--query` are grammar-mode state: the authored-grammar and lexical-rules editors are the left pane of **Grammar** mode, and the structural-query view is a **Grammar**-mode tab. In C# and state-machine mode the left pane holds one source editor and the central tabs are that mode's own views, so in those modes the three options store what they were given — the buffers are still there after a switch back to **Grammar** mode — without any widget rendering them, and they take no part in the analysis, which reads only the mode's own source. `--input` is the exception: it is the edited source in all three modes. `--state` is narrower still — it is the pilot pane's selection, and a startup that ends on any other pane stores none of it and warns about the option.

Reproducible demonstrations, from the examples workspace root:

```sh
# Canonical ELR pilot graph: the checked-in JSON grammar over the checked-in JSON input.
cargo run --locked -p pyglot-visualizer -- \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --input crates/pyglot-lab/fixtures/editor-example.json

# The same pilot with one state selected, so the details panel shows that state's
# candidates and their static π lookahead. Counted as the π entries a state's
# candidates carry in total, m14 and its sibling m34 are the widest states this
# pinned JSON grammar generates — five candidates over nine π entries each; counted
# as candidates alone, m4 ties them at five but carries only eight π entries. These
# numbers measure the pilot this grammar text generates at the pinned Pyglot
# revision, and `cargo test --locked -p pyglot-visualizer --test startup_demo_cli`
# re-measures them, the m0-to-m48 range, and both demo numbers on every run.
cargo run --locked -p pyglot-visualizer -- \
  --state 14 \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --input crates/pyglot-lab/fixtures/editor-example.json

# Structural query view over the same definitions and input, with the
# member/key/value query documented in the structural-search tutorial.
cargo run --locked -p pyglot-visualizer -- \
  --pane structural-query \
  --grammar crates/pyglot-lab/grammars/json.pyglot \
  --lexer crates/pyglot-lab/grammars/json.lex \
  --input crates/pyglot-lab/fixtures/editor-example.json \
  --query '(component:Member (terminal:STRING) @key (component:Value) @value)'

# C# frontend over one corpus fixture.
cargo run --locked -p pyglot-visualizer -- \
  --mode csharp --input crates/csharp-modernize/fixtures/sample.cs

# State-machine mode over one valid DSL fixture.
cargo run --locked -p pyglot-visualizer -- \
  --mode state-machine --input crates/state-machine-dsl/fixtures/valid/turnstile.sm
```

The state-machine mode's built-in source *is* `crates/state-machine-dsl/fixtures/valid/turnstile.sm`, so that last `--input` states the default explicitly; it is what switches the same view onto another fixture, such as one under `crates/state-machine-dsl/fixtures/invalid/`. C# mode opens on **Tokens**; add `--pane tree`, `--pane captures`, `--pane diagnostics` or `--pane preview` to open a specific view. These commands need a display; `--size` and `--fullscreen` are what make a captured frame of them reproducible. Run headless, each of them still accepts its options and reads its paths, and then stops at the windowing layer with `neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set.` — a cheap way to tell a stale option or path from a missing display. A machine with no display server running is therefore not a failed demo: `--state` is judged before any window exists, so on such a machine a state the grammar generates exits 1 with only the windowing line, and a state it does not generate exits 1 earlier with the line naming the states the definition generates — the two refusals cannot be confused for each other. A `--state` number is a coordinate into the pilot one specific grammar generates, valid only while that grammar's text and the pinned Pyglot revision are unchanged: after a grammar edit or a dependency move, a number that is still in range names whatever state the new pilot happens to hold at that number — so re-check it against the pane's `m<N>` labels, or let a refusal name the new range — and the demo test above re-pins every number in this section for the current checkout.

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

Choose **C# frontend** in the top bar, or start there directly with `--mode csharp`
(see [Command-line startup options](#command-line-startup-options)).
The left pane loads the evolving sample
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

The Pyglot dependency pinned in the workspace manifest provides `ParserPlan::inspect` and the public structural-query API. No local path override is required.
