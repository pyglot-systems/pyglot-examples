#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Position construction · generated positions, one authored span", body)

#provenance("conceptual", [Hand-traced position machine over two authored rules, drawn to make one invariant visible. This is not output the current Rust implementation emits: the shipped pipeline analyses expressions and builds a bounded anchored dense DFA, and its test-only Thompson probe states explicitly that its positions are not first, last or follow positions.])
#v(0.5em)

#grid(
  columns: (1fr, 1.3fr, 1fr),
  gutter: 10pt,
  pane("TWO RULES, FOUR POSITIONS", [
    #mono[INTEGER  = \[0-9\]+ \
    DECIMAL = \[0-9\]+ \".\" \[0-9\]+]
    #v(0.6em)
    #grid(columns: (auto, 1fr), column-gutter: 7pt, row-gutter: 2.5pt,
      text(fill: accent)[p1], [the digit fragment inside #mono[INTEGER]],
      text(fill: accent)[p2], [the leading digit fragment inside #mono[DECIMAL]],
      text(fill: accent)[p3], [the literal #mono[\".\"] of #mono[DECIMAL]],
      text(fill: accent)[p4], [the trailing digit fragment inside #mono[DECIMAL]],
    )
    #v(0.6em)
    #text(size: 10pt)[A position is an #text(fill: accent)[occurrence in the authored expression], so #mono[p1] and #mono[p2] are different positions even though they are the same character class written twice. Nothing about them is interchangeable with a state of the machine below.]
    #v(0.5em)
    #note[Because the two rules share a prefix, one input character can keep two positions live at once. That is the whole reason the machine's states are #text(fill: accent)[sets] of positions rather than positions.]
  ]),
  pane("DETERMINISED CANDIDATE SETS", [
    #align(center)[#diagram(
      spacing: (15em, 3.5em),
      node-stroke: accent,
      node-fill: panel,
      node((0,0), name: "s0", body: [#mono[\{ p1, p2 \}] #v(0.2em) #text(size: 8.5pt, fill: ink-muted)[before any input]]),
      node((1,0), name: "s1", body: [#mono[\{ p1, p2 \}] #v(0.2em) #text(size: 8.5pt, fill: ok)[accepts INTEGER] #v(0.1em) #text(size: 8.5pt, fill: warn)[DECIMAL still open]]),
      node((1,1), name: "s2", stroke: warn, inset: 8pt, body: [#mono[\{ p3 \}] #v(0.2em) #text(size: 8.5pt, fill: bad)[not accepting]]),
      node((1,2), name: "s3", body: [#mono[\{ p4 \}] #v(0.2em) #text(size: 8.5pt, fill: ok)[accepts DECIMAL]]),
      edge(vertices: ("s0", "s1"), marks: "-|>", label: [#text(size: 8.5pt)[digit]], label-pos: 0.5),
      edge(vertices: ("s1", "s1"), marks: "-|>", label: [#text(size: 8.5pt)[digit again: same set, still INTEGER]]),
      edge(vertices: ("s1", "s2"), marks: "-|>", stroke: warn, label: [#text(size: 8.5pt, fill: warn)[dot: INTEGER is over \
      DECIMAL is retained]], label-pos: 0.55),
      edge(vertices: ("s2", "s3"), marks: "-|>", label: [#text(size: 8.5pt)[digit]], label-pos: 0.5),
    )]
    #v(0.8em)
    #text(size: 10pt)[The state after one digit accepts #mono[INTEGER] while #mono[DECIMAL] remains possible, so no decision is taken there: the longest successful match is chosen by the scanner, and only then does one rule own the token. A construction that decided at the first digit has changed the language.]
  ]),
  pane("WHAT THE POSITIONS POINT BACK TO", [
    #align(center)[#diagram(
      spacing: (13em, 2.6em),
      node-stroke: accent,
      node-fill: panel,
      node((0,0), name: "g1", shape: "rect", body: mono[#text(size: 8.5pt)[generated position 1]]),
      node((0,1), name: "g2", shape: "rect", body: mono[#text(size: 8.5pt)[generated position 2]]),
      node((0,2), name: "g3", shape: "rect", body: mono[#text(size: 8.5pt)[generated position 3]]),
      node((0,3), name: "g4", shape: "rect", body: mono[#text(size: 8.5pt)[generated position 4]]),
      node((1,1.5), name: "span", stroke: ok, inset: 9pt, body: [
        #text(size: 8.5pt, fill: ok)[one authored span]
        #v(0.2em)
        #mono[\[0-9\]+]
        #v(0.2em)
        #text(size: 8.5pt, fill: ink-muted)[the repetition the author wrote]
      ]),
      edge(vertices: ("g1", "span"), marks: "-|>"),
      edge(vertices: ("g2", "span"), marks: "-|>"),
      edge(vertices: ("g3", "span"), marks: "-|>"),
      edge(vertices: ("g4", "span"), marks: "-|>"),
    )]
    #v(0.7em)
    #text(size: 10pt)[The invariant this construction must preserve: repetition generates #text(fill: accent)[many] positions and they all resolve to #text(fill: accent)[one] authored span. Cardinality in the machine is not cardinality in the source, and a correspondence layer that stores generated IDs without the authored span behind them cannot answer where an expectation came from.]
    #v(0.5em)
    #note[The durable owner of that invariant is the lexical pipeline's own test, not this page. A figure documents a shape; only an executable check makes "all four point back to one span" a fact rather than a claim.]
  ]),
)

#v(0.6em)
#claim[Sets of positions are a construction over authored occurrences. Accepting, longest-match arbitration and authored provenance are three different things the sets are used for, and none of them follows from the picture.]

#v(0.5em)
#grid(
  columns: (1fr, 1fr),
  gutter: 8pt,
  pane("WHAT THIS PAGE IS NOT EVIDENCE OF", [
    #grid(columns: (auto, 1fr), column-gutter: 7pt, row-gutter: 2.5pt,
      text(fill: bad)[✗], [that the shipped scanner builds these sets. It compiles rule expressions through regex-syntax analysis into a bounded anchored dense DFA],
      text(fill: bad)[✗], [that the test-only probe's positions are first, last or follow positions. Its own documentation says they are not],
      text(fill: bad)[✗], [that these four positions correspond one-to-one with states of the generated DFA. They do not: the states above are #text(fill: accent)[sets] of positions],
    )
  ]),
  pane("WHY TOPOLOGY IS NOT SEMANTICS", [
    #text(size: 10pt)[Several analyses in this system produce graphs that #text(fill: accent)[look] like this one — nullable sets, first and last positions, follow relations, product constructions over two rule automata. Similar graph topology alone does not establish interchangeable execution semantics: which endpoints accept, what is recorded at them, whether the search is anchored, and what a state is allowed to decide all differ, and those differences are the semantics.]
    #v(0.5em)
    #note[A future consolidation therefore has to argue about the four differences named above, not about the picture. Two diagrams that can be drawn with the same primitives may answer mutually exclusive questions.]
  ]),
)
