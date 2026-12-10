#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Evidence coverage · agreement and completeness are separate facts", body)

#provenance("counterexample", [One candidate-group and atom pair, hand-built over the public evidence lookup and its agreement rule. The edge counts are illustrative; the four answers are the implementation's.])
#v(0.5em)

#claim[Three supporting edges, two authored pointers that agree, one with nothing behind it — and a name is still printed.]

#v(0.4em)
#grid(
  columns: (1.25fr, 1fr),
  gutter: 10pt,
  pane("ONE PAIR · SUPPORTING EDGES AND WHAT POINTS AT THEM", [
    #align(center)[#diagram(
      spacing: (17em, 4.6em),
      node-stroke: accent,
      node-fill: panel,
      node((0,0.5), name: "pair", body: [
        #text(size: 8pt, fill: ink-muted)[candidate group]
        #v(0.3em)
        #mono[node 3   atom \",\"] \
        #mono[3 supporting edges]
      ]),
      node((1,0), name: "e2", body: mono[grammar edge 2]),
      node((1,1), name: "e5", body: mono[grammar edge 5]),
      node((1,2), name: "e7", body: mono[grammar edge 7]),
      node((2,0), name: "p2", body: [
        #text(size: 8pt, fill: ink-muted)[projection entry]
        #v(0.3em)
        #mono[owner  List \
        symbol  \",\" \
        cause   SequenceBoundary \
        span    41..42 \
        grade   Exact]
      ]),
      node((2,1), name: "p5", body: [
        #text(size: 8pt, fill: ink-muted)[projection entry]
        #v(0.3em)
        #mono[owner  List \
        symbol  \",\" \
        cause   SequenceBoundary \
        span    41..42 \
        grade   Exact]
      ]),
      node((2,2), name: "p7", stroke: bad, inset: 8pt, body: [
        #text(size: 8pt, fill: bad)[projection entry]
        #v(0.3em)
        #text(fill: bad)[none]
      ]),
      edge(vertices: ("pair", "e2"), marks: "-|>"),
      edge(vertices: ("pair", "e5"), marks: "-|>"),
      edge(vertices: ("pair", "e7"), marks: "-|>"),
      edge(vertices: ("e2", "p2"), marks: "-|>", label: [#text(size: 8pt, fill: ok)[pointer]]),
      edge(vertices: ("e5", "p5"), marks: "-|>", label: [#text(size: 8pt, fill: ok)[pointer]]),
      edge(vertices: ("e7", "p7"), marks: "-|>", stroke: bad, label: [#text(size: 8pt, fill: bad)[no pointer]]),
    )]
    #v(0.5em)
    #note[An edge supports the pair when it leaves this node with this symbol #text(fill: accent)[and] the executor has a candidate flow through it here. Both conditions matter: an authored edge the executor cannot flow through is not evidence for this failure.]
  ]),
  pane("TWO INDEPENDENT READINGS OF THE SAME TABLE", [
    #text(fill: ok, weight: "bold")[Do the pointers agree?] #text(size: 10pt)[Both entries name the same owner, symbol, cause and grammar span, so a name #text(fill: ok)[is] printed. Agreement is required field by field; when the entries that exist disagree, the field is left empty rather than resolved by picking one.]

    #v(0.6em)
    #text(fill: warn, weight: "bold")[Does every supporting edge have one?] #text(size: 10pt)[No: two of three. That count travels separately as #mono[support_count], and nothing in the result records which edges were missing.]

    #v(0.6em)
    #text(weight: "bold")[The grade follows the count, not the agreement:]
    #v(0.3em)
    #grid(columns: (auto, 1fr), gutter: 8pt,
      mono[1 entry], [that entry's own grade],
      mono[2+ entries], [Approximate, even when each entry is individually Exact],
      mono[0 entries], [no grade at all; the plain expectation stands],
    )
  ]),
)

#v(0.5em)
#grid(
  columns: (1fr, 1fr, 1fr, 1fr),
  gutter: 7pt,
  pane("THIS FRAME", [
    #mono[grade = Approximate \
count = 3 \
owner = List \
span = 41..42]
    #v(0.4em)
    A name is shown and honestly marked approximate. Coverage is #text(fill: warn)[not] part of the answer, so a name being present does not mean every supporting position was examined.
  ]),
  pane("ONE EDGE, ONE POINTER", [
    #mono[grade = Exact \
count = 1]
    #v(0.4em)
    #text(fill: accent)[Exact means one authored position backs the coordinate] — not "several positions were checked and matched". Agreement and exactness are different axes.
  ]),
  pane("POINTERS DISAGREE", [
    #mono[grade = Approximate \
owner = empty \
span = empty]
    #v(0.4em)
    The fields go empty. Reporting one candidate's authored position as though it explained the whole coordinate is the confidently-wrong output the agreement rule exists to prevent.
  ]),
  pane("NO POINTERS AT ALL", [
    #mono[grade = absent \
count = 3]
    #v(0.4em)
    The expectation still stands; no requirement is grounded. Where no expectation in the frame carries any evidence, nothing is phrased as mandatory even though the candidate intersection still holds.
  ]),
)

#v(0.45em)
#note[End-of-input is the permanent partial-coverage case: it is not an authored symbol, so it names no grammar edge and its evidence is deliberately left unavailable rather than borrowed from an unrelated position. A consumer still sees it in the expected set. Attribution reaches the failing state and nowhere else, because that is where admission happened and the failure trace holds no second admitting state to walk: the runtime states that scoping at its own failure context and pins it with #mono[the_boundary_trace_is_the_failing_state_alone]. Where attribution reaches is a separate question from whether every reachable expectation carries authored grounding, and this panel answers only the first.]
