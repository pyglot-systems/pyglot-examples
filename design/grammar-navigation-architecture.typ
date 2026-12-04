#import "visualizer-components.typ": *

#show: body => studio-page("Grammar navigation · shared LSP architecture", body)

#text(size: 9pt, fill: ink-muted)[Source-backed symbol navigation · the clients are adapters, not independent indexers]
#v(1em)

#grid(
  columns: (1fr, 0.18fr, 1fr, 0.18fr, 1fr, 0.18fr, 1fr),
  gutter: 4pt,
  pane("SOURCES", [Grammar + lexer pair]),
  align(center)[#text(size: 20pt, fill: accent)[→]],
  pane("OBSERVATIONS", [Generated meta-language roles and exact byte spans]),
  align(center)[#text(size: 20pt, fill: accent)[→]],
  pane("INDEX", [Owner-scoped snapshot; no spelling-only identity]),
  align(center)[#text(size: 20pt, fill: accent)[→]],
  pane("LSP", [Shared navigation providers and diagnostics]),
)

#v(1.2em)
#grid(
  columns: (1fr, 1fr, 1fr),
  gutter: 10pt,
  pane("IDENTITY", [A grammar component, terminal identity, and lexer-rule name occupy distinct roles. A lexer rule's emitted token target links to the grammar terminal, even when its spelling differs from the rule name.]),
  pane("RESOLUTION", [Only a fully accepted current grammar/lexer pair resolves names. Duplicate, undefined, and ambiguous occurrences retain their authored spans as evidence; incomplete descriptions expose recovered roles without invented links.]),
  pane("EDIT SAFETY", [Definition, references, hover, and rename use one owner snapshot. Rename requires an unambiguous identity, a valid non-colliding name, and versioned open documents for every affected occurrence.]),
)

#v(1em)
#pane("CONSUMERS", [VS Code and Neovim send document text to the same Rust process. The process owns the index and semantic roles; neither client parses grammar descriptions or guesses identity by matching names. Target-language documents continue through their existing generated scanner/parser path.])

#v(0.7em)
#text(size: 8pt, fill: ink-muted)[Architecture boundary, not a runtime trace. Regex token coloring comes from scanner-provided REGEX spans and structural pattern scanning; VS Code bracket-pair behavior is a separate editor subsystem.]
