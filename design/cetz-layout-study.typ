#import "visualizer-components.typ": *
#import "@preview/cetz:0.5.3"

#show: body => studio-page("CeTZ · layout primitive study", body)

#text(size: 9pt, fill: ink-muted)[CeTZ 0.5.3 evaluation · manually positioned graph primitive; this is a layout prototype, not generated pilot output.]
#v(2em)
#align(center)[#cetz.canvas({
  import cetz.draw: *
  circle((0, 0), radius: 0.35, fill: panel, stroke: 2pt + accent)
  line((0.35, 0), (1.65, 0), stroke: 1.5pt + ink-muted)
  circle((2, 0), radius: 0.35, fill: panel, stroke: 2pt + accent)
  line((2.35, 0), (3.65, 0), stroke: 1.5pt + ink-muted)
  circle((4, 0), radius: 0.35, fill: panel, stroke: 2pt + accent)
})]
#align(center)[#raw("state 0      -- LEFT -->      state 1      -- RIGHT -->      state 2")]
#v(1em)
#pane("EVALUATION", [CeTZ offers precise procedural anchors/curves and freeform placement; Fletcher provides concise declarative node/edge DSL with inline labels. The first workbench graph uses egui's direct painter for hover/select and uses a bounded circular fallback layout; print figures use Typst/Fletcher. CeTZ remains a fit for bespoke railroad or source-origin overlays if those views become evidence-backed.])
