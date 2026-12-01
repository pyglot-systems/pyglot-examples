#set page(width: 1320pt, height: 620pt, margin: 32pt, fill: rgb("0c1421"))
#set text(font: "DejaVu Sans", size: 12pt, fill: rgb("e7eef7"))

#let panel(title, body) = block(
  width: 100%,
  fill: rgb("152235"),
  stroke: rgb("30465f"),
  radius: 5pt,
  inset: 14pt,
)[
  #text(size: 12pt, weight: "bold", fill: rgb("87e6d3"))[#title]
  #v(8pt)
  #body
]

#align(center)[
  #text(size: 22pt, weight: "bold", fill: rgb("87e6d3"))[Kaleidoscope through Pyglot]
  #v(4pt)
  #text(size: 11pt, fill: rgb("a9bbcc"))[Conceptual source-to-consumer boundary map · not a parser-state graph or runtime trace]
]
#v(20pt)

#grid(
  columns: (1.15fr, 0.18fr, 1fr, 0.18fr, 1fr, 0.18fr, 1.05fr, 0.18fr, 1fr),
  gutter: 8pt,
  align: top,
  panel("01 · Authored sources", [
    #raw("tokens.lex\nDEF / EXTERN / IF / THEN / ELSE / FOR / IN / VAR\nNUMBER · IDENT · < · = · punctuation", block: true)
    #v(8pt)
    #raw("grammar.pyglot\nTopLevel = Definition | External | Expr\nExpr = Conditional | For | Var | Assign | Comparison", block: true)
  ]),
  align(center + horizon)[#text(size: 20pt, fill: rgb("57d6c3"))[→]],
  panel("02 · Generated plans", [
    #raw("LexicalSpec\nGlobalScannerPlan\n\nAuthored grammar\nParserPlan (ELR)\n\none top-level item / parse", block: true)
    #v(8pt)
    #text(size: 10pt, fill: rgb("a9bbcc"))[Built from source descriptions; current example rebuilds plans per parse call.]
  ]),
  align(center + horizon)[#text(size: 20pt, fill: rgb("57d6c3"))[→]],
  panel("03 · Public observations", [
    #raw("TerminalRead\nterminal + UTF-8 byte span\n\nComponentReduced\nname + child arity", block: true)
    #v(8pt)
    #text(size: 10pt, fill: rgb("a9bbcc"))[Not a per-action backend trace; authored EBNF occurrence identity is collapsed.]
  ]),
  align(center + horizon)[#text(size: 20pt, fill: rgb("57d6c3"))[→]],
  panel("04 · Application AST", [
    #raw("Definition · External · Call\nConditional · For · Var/Assign · Comparison\n\nSourceRange\nhalf-open UTF-8 bytes", block: true)
    #v(8pt)
    #text(size: 10pt, fill: rgb("a9bbcc"))[Application-owned nodes retain source ranges.]
  ]),
  align(center + horizon)[#text(size: 20pt, fill: rgb("57d6c3"))[→]],
  panel("05 · Consumers", [
    #raw("Rust REPL\nfunctions · calls · for/in · var/in\n\nLLVM IR emitter\narithmetic · < · if / phi\n\nOptional expression JIT\n(no loops/functions/mutation)", block: true)
  ]),
)

#v(20pt)
#panel("Executable slice", [
  #raw("repl: def add(x, y) x + y\nrepl: add(2, 3 * 4)  →  14\nrepl: extern putchard(x)\nrepl: for i = 0, i < 3 in putchard(48 + i)  →  0120\nrun: if 0 then 1 else 2  →  2\nrun: var x = 1 in x = x + 2  →  3\nLLVM JIT: 1 < 2  →  1", block: true)
  #v(6pt)
  #text(size: 10pt, fill: rgb("a9bbcc"))[Only the final line requires LLVM 23.1.x. Loops, functions, and mutation are interpreter-only; the shown outputs have CLI regression tests.]
])
