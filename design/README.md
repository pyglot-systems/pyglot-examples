# Visual Parser Workbench source and evidence

The native interactive consumer is [pyglot-visualizer](../crates/pyglot-visualizer/README.md). These files are the editable Typst design system and reproducible static views; the downloaded `pyglot-studio-concept.svg` was read as a visual reference only and was not copied or preferred as an authoring format.

## Build the figures

Requires Typst **0.15.1**. The source imports pin Fletcher **0.6.0** and CeTZ **0.5.3**. A cold package cache needs network access to fetch those exact Typst Universe packages; after they are cached, the same build can run without network access. The cache and all render outputs are workspace-local under ignored `target/`.

From the repository root:

```sh
scripts/check-typst-figures.sh
```

`design/render.sh` remains a compatibility entry point for rendering only. The build compiles each registered source to exactly the formats its row lists — SVG and PDF for the design sources, SVG, PDF and PNG for the Kaleidoscope tutorial source — and writes only into the ignored `target/typst` directory. No rendered image is tracked anywhere in this repository, and the tutorial's old preview path `crates/kaleidoscope/tutorial/figures/pyglot-kaleidoscope-pipeline.png` is git-ignored, so a rendering cannot become a tracked asset by accident. `design/check-generated.sh` replays the nested-parentheses input through `pyglot-lab` and compares its actual JSON output with the captured evidence. Re-run the check after changing a grammar, lexer, fixture input, source figure, event output, or pinned compiler/package version.

An optional review helper, `scripts/combine-figure-pdfs.sh`, concatenates every registered figure PDF into `target/figure-review/all-figures.pdf` in registry order. It derives that list from the renderer's generated manifest, so `figures.tsv` remains the single registry; it fails if a registered PDF is missing or empty, and it needs Poppler's `pdfunite` only for this optional step — the regular checks never depend on Poppler. Pass `--render` to rebuild the figures first.

The scripts require the exact Typst version and pin package versions in the source imports. They set a stable creation timestamp for generated metadata; font discovery still depends on the host, so outputs are not promised to be byte-identical across different font installations. GitHub Actions uses the same Typst version and publishes only a seven-day review artifact; it does not deploy or host the figures.

## Source files and claims

Every source below is registered in [`figures.tsv`](figures.tsv), the single list that
`scripts/build-typst-figures.sh` renders, that `scripts/check-typst-figures.sh` verifies,
and that this inventory is checked against. A `.typ` file under `design/` that is absent
from the registry fails the check, so a figure cannot sit in the tree while the build
silently skips it. `visualizer-components.typ` is registered as a library and is never
compiled on its own.

Every figure opens with a provenance stamp. `GENERATED EVIDENCE` means the content is
captured or replayed machine output; `PUBLIC SOURCE BACKED` means every box names a real
public artifact or API; `CONCEPTUAL FIGURE` means the construction is hand-authored to
explain semantics and the implementation may build something else; `COUNTEREXAMPLE` means
the figure exists to show that a plausible inference is invalid. The stamp is part of the
claim, so a conceptual figure cannot be quoted as if it were a rendering of machine data.

- `visualizer-concept.typ`: illustrative UI composition. It is not a screenshot or generated parser state graph.
- `grammar-navigation-architecture.typ`: source-backed architecture boundary for the shared Rust grammar-description symbol index and editor adapters. It is not a runtime trace or a claim that either editor builds a second index.
- `observed-derivation.typ`: actual event order captured from the pinned Pyglot parser over the nested-parentheses fixture. Its numbered nodes are timeline positions, not parser states.
- `representation-boundaries.typ`: actual public consumer lifecycle and the fields intentionally omitted from the source observer.
- `cetz-layout-study.typ`: hand-authored procedural layout comparison; not generated output.
- `visualizer-components.typ`: shared palette, page and panel components, plus the provenance stamp and the outcome tints every semantic figure uses.
- `diagnostic-authorities.typ`: the three runtime questions and who owns each — the failing action row (`static_row`, reported as `Diagnostic.expected`) states what the state admits, the diagnostic projection's `Diagnostic.evidence` records where each expectation was authored and how completely it is covered, and the replay probe (`probe_consumability`) states what the deployed executor would actually consume from a reached configuration — and why the runtime deliberately derives no necessity: there is no obligation type, and a consumer that promotes admission, evidence or consumability into “this must be inserted” is phrasing its own inference. Source-backed by the public runtime API, not a trace of one parse.
- `obligation-boundary.typ`: a historical counterexample to the obligation-intersection rule the runtime no longer derives. Two candidate groups `{X}` and `{X, Y}` both satisfy the removed tests — the atom appears in every group and one group admits nothing else — so that rule would have named `X`, yet group 1 can still act on `Y`, which remains possible at the set level, so nothing proves `X` necessary. The groups are synthetic: they show the intersection-plus-singleton inference was invalid, not that such a frame is reachable in a generated ELR, and they are not captured parses.
- `evidence-coverage.typ`: counterexample separating agreement from completeness. Three supporting edges with two agreeing authored pointers still yield `Approximate` and still print a name, while one supporting edge carries no authored pointer at all, so a present name never means every supporting position was examined.
- `continuation-probe-boundary.typ`: replacement-token probes compared at one common acquisition boundary. Over `Start = Item "B"` and `Item = "A"` with prefix `A` consumed, candidate `B` is consumable (acquire, reduce `Item`, shift) while candidate `C` is not consumable under an ordinary rejection. The SHIPPED / NOT ESTABLISHED / UNKNOWN panels separate what the replay probe answers — the consumed prefix plus the candidate, with no semantic observers — from fixed-suffix acceptance, arbitrary-continuation existence and raw scanner realizability, and from invalid prefixes, nonordinary failures and budget refusals, which are unknown rather than ordinary rejection. Conceptual worked example; the replay probe exists, and `FailureContext` is not a resumable stack.
- `lexical-pattern-routes.typ`: the three authored lexical-pattern routes — a literal spelling, a native regular expression, and a raw-regex compatibility input — and why they are distinct source representations converging on one combined recognizer (per-rule HIR, a combined Thompson NFA, an anchored dense DFA) rather than three spellings of one model; literal rules participate in the same construction. The endpoint, context, arbitration and disposition stages keep rule identity separate from emitted-terminal identity, with arbitration by longest extent then direct dominance. Source-backed against the published core; it claims no consolidated expression model, since source and execution representations need not be identical.
- `position-construction.typ`: hand-traced position machine for `INTEGER = [0-9]+` and `DECIMAL = [0-9]+ "." [0-9]+`: the candidate set `{p1, p2}` accepts INTEGER while DECIMAL stays open, dot moves to `{p3}`, a digit to `{p4}`; the digit loops on `{p1, p2}` and `{p4}` are drawn and every transition not shown goes dead; accepting outputs carry the end-of-input (EOI) distinction — a rule output names the accepting subset only when the input ends there — and many generated positions of one repetition resolve back to one authored span. Marked conceptual, because the shipped pipeline emits a bounded anchored dense DFA and its test-only probe states that its positions are not first, last or follow positions. Similar graph topology alone does not establish interchangeable execution semantics.
- `fragment-crosstalk.typ`: counterexample for reusing one accepting endpoint across two uses of a named fragment. With `F = "a"`, the isolated uses `R1 = x F b` and `R2 = y F b` each retain their own exit, but a shared exit lets both prefixes reach both suffixes and wrongly admits `xac` and `yab`, which no whole rule matches; a same-rule suffix `R = x F b | y F b` is safe because continuation and output agree. The three machines are editable native-Typst graphs drawn from `data/fragment-sharing.json`; a widened language may remain deterministic, so ordinary conflict validation cannot repair or check every invalid sharing. Endpoint ownership and per-use continuation keep length/dominance arbitration and continuation identity the two separate mechanisms they are — maximal munch and dominance cannot fix an invented match. Conceptual language constructions, not generated scanner output.
- `data/parentheses-run.json`: version-1 JSON output captured from `pyglot-lab parse` using `crates/pyglot-lab/grammars/parentheses.pyglot`, `.lex`, and `parentheses-valid.txt`.
- `data/fragment-sharing.json`: graph data for the three conceptual automata of `fragment-crosstalk.typ` — states, edges with complete-word rule outputs, and start state — referenced by the figure's relative path.
- `elr-runtime-stack.typ`: the shipped nullable-cycle guard of the standalone recognition runtime — a configuration is the lookahead atom plus the complete frame stack, the chained digest buckets comparisons in O(1) but exact frame equality decides, production records snapshots only before non-consuming steps while a successful real shift clears the table, and a repeat of a recorded configuration is `NullableReductionCycle`, not progress. Source-backed by the public runtime driver; evaluated snapshot-representation variants are deferred and are not shown.
- `common-component-pipeline.typ`: target common-source-AST/environment pipeline, distinguishing terminal positions from Unicode scalar positions and acyclic lexical fragments from recursive grammar calls; the full component position-compiler bridge is not shipped.
- `shared-validation.typ`: shared-BFS budget formula `k=L-s*C`, refusing `floor(k/m)` when `m>0 && k<m*C`; implemented Rust code was differentially checked against product BFS, while finite Python comparisons are not DFA/UTF-8 proof.
- `diagnostic-observations.typ`: a ladder of five distinct queries — the static action row, immediate applicability, consumability after reductions, a complete continuation, and scanner realizability — which are separate questions, not a strict implication chain in every coordinate. The shipped replay `probe_consumability` answers exactly the consumability query: it replays the consumed prefix plus the candidate (a terminal spelling or the typed `EndOfInput`) through the deployed executor and returns Consumable, NotConsumable or Unknown. A resumable-checkpoint / early-stop probe is a proposed design, not shipped: `FailureContext` is not resumable, and the replay may continue after consumption rather than stopping early.
- `authoring-domains.typ`: selected unified authored-description target with optional `lexer`/`parser`, separate units, explicit domain hints, common AST/environment, emitted-terminal linkage, generic groups/defaults, and conservative inference; inline lexical declarations, capture groups, and elaborate escaping remain deferred.
- `scalar-equivalence.typ`: scalar equivalence acceptance for the component-bridge migration: interval partitioning of a shared alphabet under which the product construction accepts exactly the common words of the two sides. Conceptual proof obligation, not deployed scanner output.
- `sequence-frontier.typ`: rolling FOLLOW frontier for sequence components — emit frontier × FIRST, clear the frontier at a nonnullable child, add LAST — against the old child-pair walk. The 4,096-empty-operand control (one edge; 8,394,753 child pairs versus 4,098 children) is analytical control-work evidence, not Rust timing; true dense FOLLOW output still costs work.
- `scanner-construction-comparison.typ`: the two conventional construction routes for `(a | b)c` — a Thompson-style ε-NFA with non-consuming transitions (entry 0, final 6) and a position NFA connecting consuming occurrences directly (entry 0, final 3). Hand-built automata; final deterministic table size, construction costs, Unicode encoding and rule-output sets require separate comparison.
- `diagnostic-deployment.typ`: diagnostic deployment as independent optional evidence — recognition executes from the runtime plan while authored source evidence is verified and loaded separately, augmenting an already captured failure through the same plan identity. Today the embedded sidecar decodes at artifact load; a candidate lazy attachment loads the independent payload only on rejection. Conceptual; `FailureContext` is not a resumable parser checkpoint.

The two counterexample figures constrain how a diagnostic may be *phrased*; their configurations are hand-built over the public decision and evidence rules, not captured parses. The actual pilot graph is generated from `ParserPlan::inspect` at runtime in the egui app. The static observed-derivation figure is not mislabeled as that graph.

## Extending the inventory

Add the source, then add one tab-separated row to `figures.tsv`: kind (`figure` or
`library`), path, hyphen-separated output formats, and the string that must appear in this
document. Nothing else needs editing: the build renders exactly what the registry lists,
the check requires the produced artifact set to equal the registered set, and it fails if
this document stops naming a registered source. Rendered SVG, PNG and PDF output stays out
of the commit — the registry exists so no list is maintained twice, not so that generated
files can be tracked.

## Diagramming evaluation (2026-11)

- **Typst** is the source-first document/layout system: reusable style components, code/data labels, versioned imports, local render, and direct SVG/PNG/PDF output. It is not the interactive application runtime.
- **Fletcher 0.6.0** is used for compact declarative labeled node/edge diagrams; it is a Typst Universe package, not an external geometry service.
- **CeTZ 0.5.3** is exercised in a small procedurally positioned layout study. Its finer coordinate/anchor approach can suit a bespoke railroad or source-origin diagram; it is more verbose for ordinary directed graphs.
- **D2** was evaluated as a standalone diagram scripting tool and can deliver simple text-to-diagram layout, but would create a second source/runtime pipeline here. **Graphviz** was not available (`dot` absent) and was not installed.
- **Graph visualization:** [`egui_graphs 0.32.0`](https://docs.rs/egui_graphs/0.32.0/egui_graphs/) was adopted after checking its API and dependency graph. Its egui widget provides directed graphs, node/edge selection and labels, zoom/pan, hierarchical and force layouts, and dedicated routing for parallel edges and self-loops. It uses egui 0.36, so the visualizer pins eframe 0.36.2 rather than keeping 0.37 and paying for duplicate incompatible egui types. The chosen hierarchical layout is deterministic and cycle-tolerant (visited-node fallback), but not SCC-condensed; back-edges can span layers, and users may reposition nodes. The graph data itself remains a bounded view derived from Pyglot's owned inspection DTO.
- [`petgraph`](https://docs.rs/petgraph/latest/petgraph/) is a graph data structure/algorithm library and is used transitively by the widget; by itself it does not provide an egui viewport, node hit testing, or edge routing. [`layout-rs`](https://docs.rs/layout-rs/latest/layout/) offers Graphviz-style static layout, but not a native interactive viewport and its published release is older. [`graphviz-rust`](https://docs.rs/graphviz-rust/latest/graphviz_rust/) interfaces with the external Graphviz renderer; `dot` was not available and was not installed. These options were not chosen for the interactive consumer.

The official package pages list [CeTZ 0.5.3](https://typst.app/universe/package/cetz) and [Fletcher 0.6.0](https://typst.app/universe/package/fletcher); the [CeTZ getting-started guide](https://cetz-package.github.io/docs/getting-started) documents its canvas/drawing scope. The [D2 tour](https://d2lang.com/tour/intro/) describes its declarative text-to-diagram model. The inspected package pages assert the latest package versions at time of research; the source itself pins exact versions.

## Visual boundaries

The current consumer uses only real generated artifacts and real source spans. It does not show grammar-source span provenance, railroad lowering, runtime `rho`/origin restoration, a per-action debugger trace, a source-occurrence tree, or a compact/merged ELR comparison; those are not surfaced as supported by the pinned public API. The candidate `pi` displayed in the graph tab is the canonical pilot's static candidate lookahead and is not the runtime's active `rho`.

## Hosted figure publication

Persistent figure hosting is deferred until the publication model is settled.
Derive the publishable asset set from the existing figure registry, retain
editable Typst sources as the authority, and exclude unregistered generated
outputs. Publication must be an explicit maintainer operation.

Revision-qualified image URLs are not durable merely because they contain a
commit identifier: replacing the deployed site can remove earlier assets.
Any permanent documentation embeds require a hosting and retention strategy
that actually preserves those revisions. Until then, tracked source links
remain the durable reference.
