#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Named fragments · one name does not license one shared exit", body)

#provenance("counterexample", [Three hand-built strings over two hand-built rules. The point is a construction that admits strings no rule describes, so both columns of the comparison are constructions, not captures: nothing here is scanner output.])
#v(0.5em)

#grid(
  columns: (1fr, 1.25fr, 1fr),
  gutter: 10pt,
  pane("AUTHORED WITH ONE NAMED FRAGMENT", [
    #text(size: 9.5pt)[#raw(block: true, "fragment F = \"a\"\nR1 = \"x\" F \"b\"\nR2 = \"y\" F \"c\"")]
    #v(0.7em)
    #text(fill: accent, weight: "bold")[What the name is for.] #text(size: 10pt)[A named fragment carries a reusable regular-language #text(fill: accent)[identity] (#mono[LexicalDefinitionId]): one authored thing to point at from provenance, to rename, to explain. It says nothing about execution states, because it is not an execution-level concept.]
    #v(0.6em)
    #text(size: 10pt)[Read as two rules, the languages are #mono[xab] and #mono[yac]. Read with a shared fragment exit, the same three lines also describe #mono[xac] and #mono[yab] — which is a different language, and the author never wrote it.]
    #v(0.5em)
    #note[The repository already states the protected property in its own authored material: the quickstart lexer declaring the #mono[ALPHA] and #mono[ALNUM] fragments says that fragments are reusable names in their own namespace and are not tokens (#mono[crates/quickstart/language/lexical-identity.lex]). The trap is that the shared-exit version is smaller, and a smaller construction looks like a better construction to anything that measures states rather than languages.]
  ]),
  pane("THE SHARED-EXIT CONSTRUCTION", [
    #align(center)[#diagram(
      spacing: (14em, 3.4em),
      node-stroke: accent,
      node-fill: panel,
      node((0,0), name: "x", body: mono[x]),
      node((0,2), name: "y", body: mono[y]),
      node((1,1), name: "exit", stroke: bad, inset: 9pt, body: [
        #text(size: 8.5pt, fill: bad)[one exit shared by both uses]
        #v(0.2em)
        #mono[F]
      ]),
      node((2,0), name: "b", body: mono[b]),
      node((2,2), name: "c", body: mono[c]),
      edge(vertices: ("x", "exit"), marks: "-|>", label: [#text(size: 8.5pt)[a]], label-pos: 0.5),
      edge(vertices: ("y", "exit"), marks: "-|>", label: [#text(size: 8.5pt)[a]], label-pos: 0.5),
      edge(vertices: ("exit", "b"), marks: "-|>", stroke: bad, label: [#text(size: 8.5pt, fill: bad)[reachable after x: xab accepted \
      and, from the same exit, xac is \
      tried as a candidate too]], label-pos: 0.6),
      edge(vertices: ("exit", "c"), marks: "-|>", stroke: bad, label: [#text(size: 8.5pt, fill: bad)[reachable after y: yac accepted \
      and yab becomes reachable as well]], label-pos: 0.6),
    )]
    #v(0.9em)
    #text(size: 10pt)[Nothing in this picture is a typo of the rules. Every edge spells a piece of something someone authored. What went wrong is the #text(fill: bad)[merge of two accepting endpoints], which silently unions the #text(fill: accent)[continuations] that belong to the two uses of #mono[F].]
    #v(0.5em)
    #text(size: 10pt, fill: ink-muted)[Crosstalk is not the fragment behaving badly. It is an identity that was legitimate at the naming level being reused at the execution level.]
  ]),
  pane("WHAT KEEPS THE CONTINUATIONS APART", [
    #grid(columns: (auto, 1fr), column-gutter: 7pt, row-gutter: 3pt,
      text(fill: accent)[1.], [an accepting endpoint belongs to a #text(fill: accent)[rule]. The per-rule recognizer plan is anchored and records participation at every accepting endpoint, so which rule owns an endpoint is a question with an answer],
      text(fill: accent)[2.], [rules are composed afterwards, with all rules participating together in one global scanner plan, so arbitration happens between whole-rule matches],
      text(fill: accent)[3.], [that plan is statically validated as deterministic, and the failure output is the shortest source-attributed conflict witness rather than a silently merged automaton],
    )
    #v(0.7em)
    #text(fill: bad, weight: "bold")[Length and dominance do not repair a shared exit.] #text(size: 10pt)[Maximal munch and explicit dominance choose between candidate #text(fill: accent)[matches]. A shared exit does not create a competing match; it creates strings that no rule matched at all, and the arbitrator will happily rank them. Two mechanisms, two problems.]
  ]),
)

#v(0.6em)
#claim[A named fragment shares its meaning across uses, never its accepting state. Where a fragment is used twice, the continuation after it belongs to the rule that used it, and an automaton that forgets which use it is in describes a language the author did not write.]

#v(0.5em)
#grid(
  columns: (1fr, 1fr, 1fr, 1fr),
  gutter: 8pt,
  pane("xab", [#text(fill: ok)[#strong[Accept · R1]] #text(size: 9.5pt)[under both constructions. The discriminating cases are the other three.]]),
  pane("yac", [#text(fill: ok)[#strong[Accept · R2]] #text(size: 9.5pt)[under both constructions.]]),
  pane("xac", [#text(fill: bad)[#strong[Reject]] #text(size: 9.5pt)[#text(fill: bad)[admitted] by the shared-exit construction: R1's prefix, R2's continuation.]]),
  pane("yab", [#text(fill: bad)[#strong[Reject]] #text(size: 9.5pt)[#text(fill: bad)[admitted] by the shared-exit construction: R2's prefix, R1's continuation.]]),
)

#v(0.5em)
#note[#text(fill: accent)[Not claimed.] This page does not describe how the current lowering handles a fragment definition, and it is not evidence that any shipped scanner admits #mono[xac]. It states the property a construction must preserve — endpoint ownership and per-use continuation — because that property is what makes the four cells above decidable without inspecting the automaton's internals.]
