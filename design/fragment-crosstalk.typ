#import "visualizer-components.typ": *
#show: body => studio-page("Fragment sharing · preserve the continuation", body)
#provenance("counterexample", [Conceptual language constructions, not generated scanner output.])
#claim[Share meaning, and share execution states only where continuation and outputs agree.]
#grid(columns:(1fr,1fr,1fr), gutter:12pt,
 pane("ISOLATED USES", [#raw(block:true,"F = a\nR1: x → a → b → R1\nR2: y → a → c → R2")
 Correct: each call retains its own exit.]),
 pane("UNSAFE SHARED EXIT", [#raw(block:true,"x ─┐         ┌─ b\n   ├─ a ─ q ┤\ny ─┘         └─ c")
 Both prefixes can now reach both suffixes.]),
 pane("SAFE SAME-RULE SUFFIX", [#raw(block:true,"x ─┐\n   ├─ a ─ b ─ R\ny ─┘")
 R = x F b | y F b. Same continuation and output.]))
#v(0.6em)
#table(columns:(1fr,1fr,1fr), inset:8pt, stroke:hair,
  [Input], [Required whole-rule match], [Unsafe shared exit],
  [xab], [R1], [Admitted], [yac], [R2], [Admitted],
  [xac], [#text(fill:bad)[None]], [#text(fill:bad)[Wrongly admitted]],
  [yab], [#text(fill:bad)[None]], [#text(fill:bad)[Wrongly admitted]])
#note[Separate rule outputs must remain distinct even if two rules emit the same terminal. Maximal munch and dominance cannot fix invented matches.]
