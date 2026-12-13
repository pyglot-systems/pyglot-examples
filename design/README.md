# Visual Parser Workbench source and evidence

The native interactive consumer is [pyglot-visualizer](../crates/pyglot-visualizer/README.md). These files are the editable Typst design system and reproducible static views; the downloaded `pyglot-studio-concept.svg` was read as a visual reference only and was not copied or preferred as an authoring format.

## Build the figures

Requires Typst **0.15.1**. The source imports pin Fletcher **0.6.0**. A cold package cache needs network access to fetch that exact Typst Universe package; after it is cached, the same build can run without network access. The cache and all render outputs are workspace-local under ignored `target/`.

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
silently skips it. `techdoc-components.typ` is registered as a library and is never
compiled on its own.

This registry holds application-specific illustrations only — the visualizer and editor
architecture, tutorial figures, observed-derivation views and consumer workflows.
Illustrations of Pyglot's public fundamental architecture, algorithms, implementation
contracts and representation boundaries are owned by the pyglot core repository under
`docs/figures/`; language-specific illustrations belong to `pyglot-languages`. The core
repository's `AGENTS.md` records the full four-repository figure-ownership convention;
classify by content, not by convenience.

The shared component toolkit `techdoc-components.typ` is a **vendored copy** of the core
repository's canonical toolkit (`pyglot` → `docs/figures/techdoc-components.typ`, taken at
core change `yqowwuml` / commit `ed3e70db`). It is copy-only: refresh it by re-copying the
canonical source, never by local edits. Local edits here are overwritten at the next sync
and break the single-owner convention. The drift risk is real — the canonical toolkit
evolves with the core figures — so sync deliberately after core toolkit changes and re-run
the figure check.

Every figure opens with a provenance stamp. `GENERATED EVIDENCE` means the content is
captured or replayed machine output; `PUBLIC SOURCE BACKED` means every box names a real
public artifact or API; `CONCEPTUAL FIGURE` means the construction is hand-authored to
explain semantics and the implementation may build something else; `COUNTEREXAMPLE` means
the figure exists to show that a plausible inference is invalid. The stamp is part of the
claim, so a conceptual figure cannot be quoted as if it were a rendering of machine data.

- `techdoc-components.typ`: vendored copy of the pyglot core repository's shared figure
  toolkit — palette, page frame, panels and the provenance badge. Copy-only; the canonical
  owner is `pyglot` → `docs/figures/techdoc-components.typ`. The tinted provenance state is
  part of the claim, not decoration.
- `visualizer-concept.typ`: illustrative UI composition. It is not a screenshot or generated parser state graph.
- `grammar-navigation-architecture.typ`: source-backed architecture boundary for the shared Rust grammar-description symbol index and editor adapters. It is not a runtime trace or a claim that either editor builds a second index.
- `observed-derivation.typ`: actual event order captured from the pinned Pyglot parser over the nested-parentheses fixture. Its numbered nodes are timeline positions, not parser states.
- `byte-offset-versus-span.typ`: the copied-byte span contract of the query-file adapter — a mapped byte offset is not a mapped span, and a retained span must be recovered by per-run intersection (`[2,3)` stays `[2,3)`, not the enclosing hull `[2,6)` across the stripped comment). Source-backed adapter behavior in `crates/pyglot-lab`; zero-width boundaries keep both legitimate anchors and require an explicit affinity choice, never a silent one. Standalone style: no toolkit or package imports.
- `data/parentheses-run.json`: version-1 JSON output captured from `pyglot-lab parse` using `crates/pyglot-lab/grammars/parentheses.pyglot`, `.lex`, and `parentheses-valid.txt`.

The actual pilot graph is generated from `ParserPlan::inspect` at runtime in the egui app. The static observed-derivation figure is not mislabeled as that graph. The counterexample figures that used to live here — obligation boundary, evidence coverage and fragment crosstalk — now belong to the core repository's figure set; this inventory intentionally keeps only figures whose subject is this application.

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
- **CeTZ 0.5.3** was exercised in a small procedurally positioned layout study: its finer coordinate/anchor approach can suit a bespoke railroad or source-origin diagram, but it is more verbose for ordinary directed graphs. The disposable prototype was removed rather than maintained, and no maintained figure imports CeTZ anymore; the evaluation is preserved here as tooling knowledge, and a concise tooling-choice note lives in the core repository's `docs/figures/README.md`.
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
