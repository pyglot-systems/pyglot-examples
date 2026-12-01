#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge
#import "@preview/cetz:0.5.3"

#show: body => studio-page("Pyglot Studio · visual parser workbench concept", body)

#text(size: 9pt, fill: ink-muted)[Conceptual UI only · generated artifacts below are separate and evidence-backed]
#v(0.7em)
#grid(
  columns: (1.25fr, 1fr, 0.8fr),
  gutter: 9pt,
  pane("01 · AUTHORED SOURCES", [Grammar · parentheses], [#raw("axiom Document\nterminal LEFT\nterminal RIGHT\n\nDocument = Group*\nGroup = LEFT Document RIGHT", block: true)], [Input · bytes], [#raw("(()())")]),
  pane("02 · OBSERVATIONS", [Scanner tokens], [#raw("LEFT  0..1  (\nLEFT  1..2  (\nRIGHT 2..3  )\nLEFT  3..4  (\nRIGHT 4..5  )\nRIGHT 5..6  )", block: true)], [Derivation events], [#raw("read → reduce\nread → reduce\naccepted")]),
  pane("03 · DETAILS", [Selected event], [#raw("terminal LEFT\nUTF-8 bytes 0..1\nSource span: exact from scanner", block: true)], [Build status], [#raw("generated scanner + ParserPlan\nactual errors are retained", block: true)]),
)
#v(0.8em)
#pane("LINKED NAVIGATION", [Select token span ↔ observer event when exact source span exists · filter by token/event · regenerate after edits · invalid definitions replace the current result with a diagnostic (no stale last-good attribution).])
#v(0.5em)
#text(size: 8pt, fill: ink-muted)[Future views are conditional on real public provenance: grammar source spans, recursive machine, candidate-indexed pilot/lookahead, actual backend trace, and compact comparison are not presented as implemented by this concept.]
#v(1em)
#align(center)[#diagram(
  spacing: 2.4em,
  node-stroke: accent,
  node-fill: panel,
  node((0,0), `edit`), edge("-|>"),
  node((1,0), `generate`), edge("-|>"),
  node((2,0), `observe`), edge("-|>"),
  node((3,0), `select`),
)]
