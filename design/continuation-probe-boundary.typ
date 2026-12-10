#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Continuation questions · what the shipped failure context can answer", body)

#provenance("source", [Every field and rule named on the left and in the claim is the public runtime surface: the executor's failure context, its boundary-state convention and its dynamic expectation. Nothing here is a trace of one parse.])
#v(0.25em)
#provenance("conceptual", [The centre configuration \{ Start = Item B; Item = A \} is hand-built to expose one distinction. There is no shipped continuation probe in this repository to compare it against; the right-hand column states obligations such a probe would have to meet, not code that meets them.])
#v(0.5em)

#grid(
  columns: (1fr, 1.25fr, 1fr),
  gutter: 10pt,
  pane("WHAT THE RUNTIME ANSWERS TODAY", [
    #mono[FailureContext \
    #h(0.9em)state_id, observed \
    #h(0.9em)boundary_states, candidates]
    #v(0.5em)
    #text(fill: accent, weight: "bold")[Boundary states are an ordered pair of ends.] #text(size: 10pt)[Entry 0 is the frame immediately after the last shift, so it is the pre-lookahead boundary; the last entry is the failing state. A vector longer than one means the failing row is a #text(fill: accent)[post-lookahead] view of the same failure, not a second failure.]
    #v(0.6em)
    #text(fill: accent, weight: "bold")[The dynamic expectation answers consumability.] #text(size: 10pt)[An atom is listed when its row is actionable for this state #text(fill: accent)[and] a surviving candidate has candidate flow for it; end of input is listed only when the state sits in the dynamic rho. It answers "what can be consumed in this configuration", not "what leads to eventual acceptance".]
    #v(0.6em)
    #note[It does not fork the stack and does not replay lookahead-conditioned reductions. That is a stated limit of the shipped answer, not an oversight to be fixed by rephrasing the message.]
  ]),
  pane("THE CONFIGURATION THAT SHOWS THE GAP", [
    #align(center)[#diagram(
      spacing: (15em, 3.4em),
      node-stroke: accent,
      node-fill: panel,
      node((0,0), name: "shift", body: [
        #text(size: 8pt, fill: ink-muted)[after shifting the one token]
        #v(0.2em)
        #mono[Item -> A ·]
      ]),
      node((0,1), name: "fail", body: [
        #text(size: 8pt, fill: ink-muted)[the failing row, observed end of input]
        #v(0.2em)
        #mono[Start -> Item · B]
        #v(0.2em)
        #text(size: 8.5pt, fill: warn)[expected here: B]
      ]),
      node((1,1), name: "fixed", stroke: warn, inset: 8pt, body: [
        #text(size: 8pt, fill: warn)[hypothetical remainder held fixed]
        #v(0.2em)
        #mono[Start -> Item B ·]
        #v(0.2em)
        #text(size: 8.5pt)[accept, and nothing follows]
      ]),
      node((0,2), name: "other", stroke: bad, inset: 8pt, body: [
        #text(size: 8pt, fill: bad)[the same question for another atom]
        #v(0.2em)
        #mono[no transition on C]
      ]),
      edge(vertices: ("shift", "fail"), label: [#text(size: 8.5pt)[reduce Item -> A]], label-pos: 0.5),
      edge(vertices: ("fail", "fixed"), marks: "-|>", stroke: warn, label: [#text(size: 8.5pt, fill: warn)[the probe's own shift \
      already inside the answer]], label-pos: 0.5),
      edge(vertices: ("fail", "other"), marks: "-|>", stroke: bad, label: [#text(size: 8.5pt, fill: bad)[reject]], label-pos: 0.5),
    )]
    #v(0.8em)
    #text(size: 10pt)[Holding #mono[B] fixed through the reduction of #mono[Item] lands in an accepting state, so a probe built that way reports #text(fill: ok)[accept] — and then reports what comes #text(fill: accent)[after] #mono[B], which is nothing. The configuration it describes is one the parser was never in: the shift it needed is the shift that never happened.]
    #v(0.5em)
    #text(size: 10pt)[Asked differently — is #mono[C] an acceptable continuation? — the same construction answers #text(fill: bad)[reject], correctly. The failure is not the verdict. It is that a fixed hypothetical remainder silently changes which question is being answered.]
  ]),
  pane("WHAT AN EXACT PROBE WOULD HAVE TO HOLD FIXED", [
    #grid(columns: (auto, 1fr), column-gutter: 7pt, row-gutter: 3pt,
      text(fill: accent)[1.], [the stack shape #text(fill: accent)[at] the failing configuration, not the stack after the reduction the failure prevented],
      text(fill: accent)[2.], [the lookahead already consumed. A probe that re-reads it re-runs a different parse and cannot be compared with the failing row],
      text(fill: accent)[3.], [item sets #text(fill: accent)[before] lookahead-conditioned reductions, because those reductions are exactly what the boundary-state pair distinguishes],
      text(fill: accent)[4.], [an explicit budget. Continuation search is bounded work on a bounded artifact; unbounded means it is not a diagnostic step],
    )
    #v(0.7em)
    #text(size: 10pt, fill: ink-muted)[Meeting all four makes the answer comparable to the failing row. Meeting one makes it a story about a different parser state.]
  ]),
)

#v(0.6em)
#claim[The shipped answer is "consumable in this configuration". "Acceptable if the rest of the input were held fixed" is a different question, and printing the second under the first label turns a diagnostic into a repair suggestion that the parser contradicts.]

#v(0.5em)
#grid(
  columns: (1fr, 1fr, 1fr),
  gutter: 8pt,
  pane("ACCEPT", [
    #text(size: 10pt)[Some continuation of the hypothetical remainder reaches acceptance. Reportable as advice only when the remainder is the user's actual input tail, never when it was supplied to make the probe terminate.]
  ]),
  pane("REJECT", [
    #text(size: 10pt)[No continuation reaches acceptance. Strongest of the three answers, and the only one that survives being read as a negative theorem about the grammar.]
  ]),
  pane("UNKNOWN · BUDGET EXHAUSTED", [
    #text(size: 10pt, fill: warn)[The bounded search stopped. This is a third outcome, not a rejection with softer wording: printed as reject it makes a budget look like a proof, and a consumer that offers repairs on rejection starts refusing valid input.]
  ]),
)

#v(0.5em)
#note[#text(fill: accent)[Why this figure exists at all.] The shipped expectation is deliberately cheap and deliberately narrow, and the boundary-state convention already says how much lookahead the failing row absorbed. A continuation probe is a separate authority with separate obligations. Drawing it here, unstroked as implementation, would let a reader conclude that the runtime can already rank repairs by eventual acceptance; it cannot, and this page is stamped conceptual for exactly that reason.]
