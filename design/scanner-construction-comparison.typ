#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge
#show: body => studio-page("Lexical construction · two routes", body)
#provenance("conceptual", [Hand-built automata for (a | b)c; not measured backend output.])
#claim[Thompson uses non-consuming transitions; position construction connects consuming occurrences directly.]
#align(center)[#diagram(spacing: (4em, 2.8em), node-fill: panel, node-stroke: accent,
  node((0,1), name:"s", body:[0]), node((1,0), name:"u", body:[1]), node((1,2), name:"v", body:[2]),
  node((2,0), name:"a", body:[3]), node((2,2), name:"b", body:[4]), node((3,1), name:"j", body:[5]), node((4,1), name:"f", body:[6 ✓]),
  edge(vertices:("s","u"), marks:"-|>", label:[ε]), edge(vertices:("s","v"), marks:"-|>", label:[ε]),
  edge(vertices:("u","a"), marks:"-|>", label:[a]), edge(vertices:("v","b"), marks:"-|>", label:[b]),
  edge(vertices:("a","j"), marks:"-|>", label:[ε]), edge(vertices:("b","j"), marks:"-|>", label:[ε]),
  edge(vertices:("j","f"), marks:"-|>", label:[c]),
)]
#align(center)[Thompson-style epsilon NFA. Entry 0, final 6.]
#v(.7em)
#align(center)[#diagram(spacing: (6em, 3em), node-fill: panel, node-stroke: accent,
  node((0,1), name:"s", body:[0]), node((1,0), name:"a", body:[1]), node((1,2), name:"b", body:[2]), node((2,1), name:"f", body:[3 ✓]),
  edge(vertices:("s","a"), marks:"-|>", label:[a]), edge(vertices:("s","b"), marks:"-|>", label:[b]),
  edge(vertices:("a","f"), marks:"-|>", label:[c]), edge(vertices:("b","f"), marks:"-|>", label:[c]),
)]
#align(center)[Position NFA. Entry 0, final 3. Both recognize ac and bc.]
#note[Final deterministic table size, construction costs, Unicode encoding and rule-output sets require separate comparison.]
