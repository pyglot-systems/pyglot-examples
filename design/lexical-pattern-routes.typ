#import "visualizer-components.typ": *
#import "@preview/fletcher:0.6.0": diagram, node, edge

#show: body => studio-page("Lexical pattern routes · three identities that share analysis, not a source model", body)

#provenance("source", [Every name on this page is the public surface of the lexical pipeline: the pattern enum, the rule and definition identities, the builder methods, the authored .lex frontend's lowering, and the two compilation stages. This is an architecture map of shipped code, not a proposal.])
#v(0.5em)

#grid(
  columns: (1fr, 1.15fr, 1fr),
  gutter: 10pt,
  pane("AUTHORED, THROUGH EITHER FRONTEND", [
    #text(fill: accent, weight: "bold")[Two frontends, one pattern type.] #text(size: 10pt)[The Rust builder takes patterns directly (#mono[emit_literal], #mono[skip_literal], #mono[emit_regex], #mono[skip_regex], #mono[emit], #mono[skip]) and attaches identity separately (#mono[rule_with_provenance], #mono[dominates], #mono[define]). The authored #mono[.lex] frontend parses its own expression syntax and lowers into the same type.]
    #v(0.6em)
    #mono[.lex lowering \
    #h(0.8em)SourcePattern.Regex \{ source \} \
    #h(2.6em)-> Pattern.Regex \
    #h(0.8em)SourcePattern.Regular(expr) \
    #h(2.6em)-> Pattern.Literal  if lone literal \
    #h(2.6em)-> Pattern.Regular otherwise]
    #v(0.6em)
    #note[The lone-literal collapse is a real reduction, not a formatting choice: a regular expression that can match exactly one string has no automaton to build, and keeping it as a literal route makes the equality check the thing a reader must trust.]
    #v(0.5em)
    #text(size: 10pt, fill: ink-muted)[Identity travels beside the pattern, never inside it: #mono[LexicalRuleId] names a rule, #mono[LexicalDefinitionId] names a reusable regular-language fragment, #mono[Disposition] says emit or skip, and dominance is explicit, directed and non-transitive.]
  ]),
  pane("THE THREE ROUTES AND WHAT EACH ONE KEEPS", [
    #align(center)[#diagram(
      spacing: (16em, 3.2em),
      node-stroke: accent,
      node-fill: panel,
      node((0,0), name: "lit", body: [
        #mono[Pattern.Literal]
        #v(0.2em)
        #text(size: 8.5pt)[exact bytes. No matching automaton exists for this rule at all.]
      ]),
      node((0,1), name: "re", body: [
        #mono[Pattern.Regex]
        #v(0.2em)
        #text(size: 8.5pt)[keeps the authored regex #text(fill: accent)[source text] as its identity; analysis consumes that text.]
      ]),
      node((0,2), name: "reg", body: [
        #mono[Pattern.Regular]
        #v(0.2em)
        #text(size: 8.5pt)[keeps pyglot-owned expression #text(fill: accent)[structure], lowered straight to the regex-syntax HIR without printing and reparsing a regex.]
      ]),
    )]
    #v(0.7em)
    #text(size: 10pt)[The three differ in #text(fill: accent)[identity domain], which is why they cannot be collapsed by renaming one of them. Two of them reach the same analyser; only one of them ever had regex source text.]
    #v(0.5em)
    #note[A rule's route is part of what a reader must know to predict behaviour, and all three are populated in this repository's own authored lexers: #text(size: 9.5pt)[#raw("DEF = \"def\" -> DEF")] is exact bytes, #text(size: 9.5pt)[#raw("IDENT = [A-Za-z_] [A-Za-z0-9_]* -> IDENT")] is pyglot-owned structure, #text(size: 9.5pt)[#raw("IDENT = /[_\p{XID_Start}][_\p{XID_Continue}]*/ -> IDENT")] keeps the authored pattern text as its identity. The first two lines are from #mono[crates/kaleidoscope/fixtures/functions-calls.lex] and the third from #mono[crates/pyglot-lab/grammars/unicode-assignment.lex], so the two rules named #mono[IDENT] differ in identity domain rather than in spelling.]
  ]),
  pane("SHARED ANALYSIS, THEN GLOBAL ARBITRATION", [
    #text(fill: accent, weight: "bold")[Per rule: the recognizer plan.] #text(size: 10pt)[Regex-syntax AST and HIR analysis, then a bounded anchored dense DFA: #mono[MatchKind.All], #mono[StartKind.Anchored], #mono[WhichCaptures.None]. Participation is recorded at every accepting endpoint, so which endpoint matched is a question with an answer.]
    #v(0.6em)
    #text(fill: accent, weight: "bold")[Across rules: the global scanner plan.] #text(size: 10pt)[All rules participate together. Length is decided first by maximal munch, then by explicit dominance, and #mono[undominated()] is computed from direct pairwise relations only. The plan is statically validated as deterministic; otherwise the shortest source-attributed conflict witness is the error.]
    #v(0.6em)
    #grid(columns: (1fr, 1fr), gutter: 6pt,
      pane("LENGTH FIRST", [#text(size: 9.5pt)[A longer match wins regardless of how the pattern was authored.]]),
      pane("DOMINANCE SECOND", [#text(size: 9.5pt)[Only declared relations, never inferred transitivity.]]),
    )
  ]),
)

#v(0.6em)
#claim[Three routes over two compilation stages is the shipped shape. Shared #text(fill: accent)[analysis] is not a shared #text(fill: accent)[source model], and the figure deliberately stops at what exists.]

#v(0.5em)
#grid(
  columns: (1.35fr, 1fr),
  gutter: 8pt,
  pane("NOT CLAIMED BY THIS FIGURE", [
    #grid(columns: (auto, 1fr), column-gutter: 7pt, row-gutter: 2.5pt,
      text(fill: bad)[✗], [that a single consolidated semantic expression model exists. #mono[Pattern.Regex] still retains authored regex source text as its identity, and nothing in the pipeline reduces it to the #mono[Regular] structure],
      text(fill: bad)[✗], [that the #mono[.lex] frontend and the builder agree on surface syntax. They agree on the lowered pattern type only],
      text(fill: bad)[✗], [that route choice is observable in the token stream. It is observable in provenance, conflict witnesses and what has to be printed and reparsed, which is exactly where it matters later],
    )
  ]),
  pane("WHERE THE OPEN QUESTION LIVES", [
    #text(size: 10pt)[Whether the three routes should become one expression model is an unresolved design decision, and an unresolved decision is not an architecture a public figure may present as built. It stays in design discussion; this page documents the boundary a consolidation would have to preserve — identity domains on the left, shared analysis on the right.]
    #v(0.5em)
    #note[Reading order is the argument: authored identity, then route, then shared analysis, then global arbitration. A reader who skips the middle panel concludes the three routes are three spellings of one thing, which is the mistake this figure exists to prevent.]
  ]),
)
