# Visual Parser Workbench source and evidence

The native interactive consumer is [pyglot-visualizer](../crates/pyglot-visualizer/README.md). These files are the editable Typst design system and reproducible static views; the downloaded `pyglot-studio-concept.svg` was read as a visual reference only and was not copied or preferred as an authoring format.

## Build the figures

Requires Typst **0.15.1**. The source imports pin Fletcher **0.6.0** and CeTZ **0.5.3**. A cold package cache needs network access to fetch those exact Typst Universe packages; after they are cached, the same build can run without network access. The cache and all render outputs are workspace-local under ignored `target/`.

From the repository root:

```sh
scripts/check-typst-figures.sh
```

`design/render.sh` remains a compatibility entry point for rendering only. The build compiles each standalone design source to SVG and PDF, plus the Kaleidoscope tutorial source to a target-only PNG and SVG; it never writes over the tracked PNG preview. `design/check-generated.sh` replays the nested-parentheses input through `pyglot-lab` and compares its actual JSON output with the captured evidence. Re-run the check after changing a grammar, lexer, fixture input, source figure, event output, or pinned compiler/package version.

The scripts require the exact Typst version and pin package versions in the source imports. They set a stable creation timestamp for generated metadata; font discovery still depends on the host, so outputs are not promised to be byte-identical across different font installations. GitHub Actions uses the same Typst version and publishes only a seven-day review artifact; it does not deploy or host the figures.

## Source files and claims

Every source below is registered in [`figures.tsv`](figures.tsv), the single list that
`scripts/build-typst-figures.sh` renders, that `scripts/check-typst-figures.sh` verifies,
and that this inventory is checked against. A `.typ` file under `design/` that is absent
from the registry fails the check, so a figure cannot sit in the tree while the build
silently skips it. `visualizer-components.typ` is registered as a library and is never
compiled on its own.

- `visualizer-concept.typ`: illustrative UI composition. It is not a screenshot or generated parser state graph.
- `grammar-navigation-architecture.typ`: source-backed architecture boundary for the shared Rust grammar-description symbol index and editor adapters. It is not a runtime trace or a claim that either editor builds a second index.
- `observed-derivation.typ`: actual event order captured from the pinned Pyglot parser over the nested-parentheses fixture. Its numbered nodes are timeline positions, not parser states.
- `representation-boundaries.typ`: actual public consumer lifecycle and the fields intentionally omitted from the source observer.
- `cetz-layout-study.typ`: hand-authored procedural layout comparison; not generated output.
- `visualizer-components.typ`: shared palette, page and panel components.

The actual pilot graph is generated from `ParserPlan::inspect` at runtime in the egui app. The static observed-derivation figure is not mislabeled as that graph.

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
