#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Observed derivation · nested parentheses", body)

#text(size: 9pt, fill: ink-muted)[Actual output from the pinned Pyglot parser, not a pilot-state graph. Input: `(()())`. Event order and spans: `data/parentheses-run.json`.]
#v(1em)
#pane("AUTHORED GRAMMAR", [#raw("Document = Group*\nGroup = LEFT Document RIGHT", block: true)])
#v(1em)
#pane("SOURCE INPUT · HALF-OPEN UTF-8 BYTE SPANS", [#set text(font: "DejaVu Sans Mono", size: 16pt)
#text(fill: accent)[(]#text(fill: rgb("e7eef7"))[(]#text(fill: rgb("f1b85a"))[)]#text(fill: rgb("e7eef7"))[(]#text(fill: rgb("f1b85a"))[)]#text(fill: accent)[)]] )
#v(0.5em)
#text(size: 9pt, fill: ink-muted)[LEFT 0..1 · LEFT 1..2 · RIGHT 2..3 · LEFT 3..4 · RIGHT 4..5 · RIGHT 5..6]
#v(1.2em)
#pane("OBSERVER EVENT ORDER · POSTORDER COMPONENT REDUCTIONS", [#diagram(
  spacing: 1.4em,
  node-stroke: accent,
  node-fill: panel,
  node((0,0), `0 L 0..1`), edge("-|>"),
  node((1,0), `1 L 1..2`), edge("-|>"),
  node((2,0), `2 Document/0`), edge("-|>"),
  node((3,0), `3 R 2..3`), edge("-|>"),
  node((4,0), `4 Group/3`), edge("-|>"),
  node((5,0), `5 L 3..4`), edge("-|>"),
  node((6,0), `6 Document/0`),
)
#v(0.8em)
#diagram(
  spacing: 1.4em,
  node-stroke: accent,
  node-fill: panel,
  node((0,0), `7 R 4..5`), edge("-|>"),
  node((1,0), `8 Group/3`), edge("-|>"),
  node((2,0), `9 Document/2`), edge("-|>"),
  node((3,0), `10 R 5..6`), edge("-|>"),
  node((4,0), `11 Group/3`), edge("-|>"),
  node((5,0), `12 Document/1`), edge("-|>"),
  node((6,0), `13 accepted`),
)])
#v(0.8em)
#text(size: 9pt, fill: ink-muted)[Arity is the observed number of child symbols. It does not identify a source occurrence tree; consecutive event nodes are timeline positions, not parser control states.]
