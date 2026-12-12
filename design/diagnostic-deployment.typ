#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge
#show: body => studio-page("Diagnostic deployment · independent optional evidence", body)
#provenance("conceptual", [Current embedded sidecar, proposed separate lazy attachment.])
#claim[The recognition plan is sufficient for execution; authored evidence augments an already captured failure.]
#align(center)[#diagram(spacing: (8em, 3.2em), node-fill: panel, node-stroke: accent,
  node((1,0), name:"build", body:[Generate from grammar]),
  node((0,1), name:"plan", body:[Runtime plan]), node((2,1), name:"side", body:[Source evidence]),
  node((0,2), name:"exec", body:[Execute tokens]), node((2,2), name:"load", body:[Verify / load]),
  node((0,3), name:"err", body:[Failure context]), node((2,3), name:"diag", body:[Explain]),
  edge(vertices:("build","plan"), marks:"-|>"), edge(vertices:("build","side"), marks:"-|>"),
  edge(vertices:("plan","exec"), marks:"-|>"), edge(vertices:("side","load"), marks:"-|>"),
  edge(vertices:("exec","err"), marks:"-|>", label:[rejection]), edge(vertices:("load","diag"), marks:"-|>"),
  edge(vertices:("err","diag"), marks:"-|>", label:[same plan identity]),
)]
#pane("OPTIONAL LOAD POLICY", [Today: decode embedded evidence at artifact load. Candidate: load the independent payload only on rejection, attach after verification. Base recognition and base errors do not require evidence.])
#note[FailureContext is not a resumable parser checkpoint. Source excerpts additionally require the matching authored text identity.]
