#import "visualizer-components.typ": *

#show: body => studio-page("Diagnostic semantic authorities", body)

#provenance("source", [Each box names a public API in the shipped runtime executor: the failure context, the diagnostic projection and the produced diagnostic. Not a trace of one parse.])
#v(0.7em)

#claim[Three questions, three owners — and no fourth component that decides necessity on its own.]

#v(0.5em)
#grid(
  columns: (1fr, 0.07fr, 1fr, 0.07fr, 1fr),
  gutter: 6pt,
  pane("EXECUTOR FACTS · WHAT CAN HAPPEN", [
    #mono[FailureContext] carries the state coordinate, the states acted on since the last consuming shift, and the candidates that survived rho filtering.

    #v(0.5em)
    Entry 0 of that chain is the frame reached immediately after the last shift: the pre-lookahead boundary. A longer chain means the failing row is a #text(fill: warn)[post-lookahead] view.

    #v(0.5em)
    #mono[dynamic_expected] lists an atom only when the row is actionable for it #text(fill: accent)[and] a surviving candidate has a candidate flow for it. End-of-input appears only when some candidate carries it in its dynamic rho.

    #v(0.5em)
    #note[Answers "can be consumed in this configuration". It forks no stack and replays no lookahead-conditioned reduction, so it is not an acceptance oracle.]
  ]),
  align(center)[#text(size: 18pt, fill: accent)[→]],
  pane("AUTHORED CORRESPONDENCE · WHERE IT ORIGINATED", [
    #mono[DiagnosticProjection] maps one grammar-edge ordinal to the authored position behind it: owning component name, authored symbol name (which may differ from the executable spelling), cause, evidence grade, and a span in the #text(fill: accent)[grammar file] — never a span in the target input.

    #v(0.5em)
    It rides as an optional second section of the same artifact envelope and decodes without the generator, so it deploys where generation does not.

    #v(0.5em)
    Identity is byte-exact: a digest over the exact serialized plan payload plus the coordinate counts is verified before any evidence is served. #mono[Absent], #mono[Malformed], foreign bytes and a stale sidecar are four different answers, and none of them denies the plan beside it.
  ]),
  align(center)[#text(size: 18pt, fill: accent)[→]],
  pane("PRESENTATION · WHAT IS SAFE TO SAY", [
    #mono[Diagnostic] keeps the dynamically narrowed expectation #text(fill: accent)[and] the failing state's full action row, so a consumer can show the narrowing instead of asserting it.

    #v(0.5em)
    #mono[Obligation] is one of three shapes:

    #v(0.4em)
    #grid(columns: (1fr,), gutter: 3pt,
      mono[Mandatory \{ atom, evidence \}],
      mono[OneOf \{ alternatives \}],
      mono[Unavailable],
    )

    #v(0.5em)
    Every atom keeps its own grade: #mono[Exact], #mono[Approximate] when several authored positions support one executable coordinate, or absent when nothing authored backs it — end-of-input names no grammar edge, so its evidence is left unavailable rather than borrowed from an unrelated position.
  ]),
)

#v(0.7em)
#pane("NO INDEPENDENT OBLIGATION INTERPRETER", [
  #grid(columns: (1fr, 1fr, 1fr), gutter: 12pt,
    [The requirement is phrased by #text(fill: accent)[one] rule in one place: the intersection test over surviving candidate groups, guarded by a single fallback that phrases nothing unless at least one expectation carries authored evidence.],
    [A consumer must not re-derive a requirement from the expected-atom list, and there is deliberately no second analyzer that consults the executor facts alone to declare something mandatory. The intersection is provable without a sidecar, but reporting it as an obligation would promise authored grounding the artifact does not provide.],
    [One rule is one place to audit. Two rules would let the phrasing drift apart depending on which component answered, which is exactly the failure the byte-exact binding above exists to prevent.],
  )
])

#v(0.5em)
#note[The figure does not claim a diagnostic proves the input invalid, that every expectation has authored evidence, or that the projection can be paired with any build of the plan: a stale sidecar is a typed mismatch, not a fallback.]
