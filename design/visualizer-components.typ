#let ink = rgb("17263b")
#let ink-muted = rgb("89a0b7")
#let accent = rgb("57d6c3")
#let paper = rgb("0c1421")
#let panel = rgb("152235")

#let studio-page(title, content) = {
  set page(width: 1200pt, height: 760pt, margin: 34pt, fill: paper)
  set text(font: "DejaVu Sans", size: 11pt, fill: rgb("e7eef7"))
  align(left)[
    #text(size: 22pt, weight: "bold", fill: accent)[#title]
    #v(0.35em)
    #content
  ]
}

#let pane(label, ..contents) = {
  block(fill: panel, stroke: rgb("30465f"), radius: 5pt, inset: 12pt)[
    #text(size: 9pt, weight: "bold", fill: accent)[#label]
    #v(0.6em)
    #for content in contents.pos() { content }
  ]
}
