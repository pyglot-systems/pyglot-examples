#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Obligation boundary · what the intersection rule does not prove", body)

#provenance("counterexample", [The configurations are hand-built over the public decision rule the shipped executor applies to a failing frame. They constrain how a requirement may be phrased; they are not captured parses.])
#v(0.5em)

#grid(
  columns: (1fr, 1.35fr),
  gutter: 10pt,
  pane("THE RULE · ONE PLACE, ONE SHAPE", [
    An expected atom is phrased as #mono[Mandatory] exactly when both hold:

    #v(0.4em)
    #grid(columns: (auto, 1fr), gutter: 8pt,
      text(fill: accent)[1.], [the atom is present in #text(fill: accent)[every] surviving candidate group],
      text(fill: accent)[2.], [#text(fill: accent)[some] group admits #text(fill: accent)[nothing else], which is what separates a genuine convergence from a shared vocabulary],
    )

    #v(0.5em)
    A group is one candidate node: one authored continuation the executor still considers viable. Alternatives already eliminated by rho are not in the input, so the intersection cannot resurrect one.

    #v(0.5em)
    #note[A third answer precedes both: when no expectation in the frame carries authored evidence, nothing is phrased as a requirement and the plain expected set stands. The intersection stays provable while being unfit to report, because reporting an obligation promises authored grounding.]
  ]),
  pane("A FRAME WITH TWO SURVIVING GROUPS", [
    #align(center)[#diagram(
      spacing: (14em, 3.6em),
      node-stroke: accent,
      node-fill: panel,
      node((0,0), name: "g0", body: [
        #text(size: 8pt, fill: ink-muted)[group 0]
        #v(0.3em)
        #mono[\{ X \}]
        #v(0.2em)
        #text(size: 8.5pt, fill: warn)[sole atom]
      ]),
      node((0,1), name: "g1", body: [
        #text(size: 8pt, fill: ink-muted)[group 1]
        #v(0.3em)
        #mono[\{ X , Y \}]
      ]),
      edge(vertices: ("g0", "g1"), label: [
        #text(size: 8.5pt, fill: warn)[intersection \{ X \}] \
        #text(size: 8.5pt, fill: warn)[one group is a singleton]
      ], label-pos: 0.5),
    )]
    #v(1em)
    Both tests hold, so the executor answers #mono[Mandatory \{ atom: X \}] — a singleton group's atom, present in every group.

    #v(0.5em)
    #text(fill: bad, weight: "bold")[Group 1 can still act on #mono[Y].] The evidence never says every viable continuation consumes #mono[X]. It says no surviving group escapes #mono[X] while acting on the atoms it currently admits.
  ]),
)

#v(0.5em)
#claim[Intersection plus a singleton is a licence to name #mono[X], not a theorem that #mono[X] is necessary.]

#v(0.4em)
#grid(
  columns: (1fr, 1fr, 1fr),
  gutter: 8pt,
  pane("NOT ESTABLISHED", [
    #grid(columns: (auto, 1fr), gutter: 6pt,
      text(fill: bad)[✗], [the continuation must consume #mono[X] — #mono[Y] stays open in group 1],
      text(fill: bad)[✗], [inserting #mono[X] makes the input valid; the obligation type states that non-claim itself],
      text(fill: bad)[✗], [#mono[X] is required at the next position, or at the pre-lookahead boundary of the same failure],
    )
  ]),
  pane("ESTABLISHED", [
    #grid(columns: (auto, 1fr), gutter: 6pt,
      text(fill: ok)[✓], [no surviving group's current expectation avoids #mono[X], so naming it cannot point at an alternative the executor already killed],
      text(fill: ok)[✓], [the requirement is grounded in an authored position and travels with that evidence, instead of being invented from a token list],
    )
  ]),
  pane("THE SAME TEST ON OTHER FRAMES", [
    #grid(columns: (1.35fr, 1fr), column-gutter: 8pt, row-gutter: 1.5pt,
      text(size: 8pt, fill: ink-muted)[groups], text(size: 8pt, fill: ink-muted)[answer],
      mono[\{X\}   \|   \{X\}], mono[Mandatory X],
      mono[\{X\}   \|   \{X,Y\}], text(fill: warn)[Mandatory X],
      mono[\{X\}   \|   \{Y\}], mono[OneOf X, Y],
      mono[\{X,Y\}   \|   \{X,Y\}], mono[OneOf X, Y],
    )
    #v(0.4em)
    #note[Row two is the case this figure argues about. Rows three and four show the two tests really do discriminate, so the singleton condition is not decorative.]
  ]),
)

#v(0.4em)
#note[#mono[OneOf] is not a weaker verdict about the parser; it is the honest shape when viable candidates diverge. A consumer that promotes #mono[OneOf] to #mono[Mandatory] by picking the first alternative has rebuilt the second obligation interpreter this design refuses to have.]
