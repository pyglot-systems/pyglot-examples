#import "visualizer-components.typ": *

#show: body => studio-page("Diagnostic observations · distinct questions", body)
#provenance("conceptual", [The ladder separates five distinct runtime observations. The replay oracle is shipped; the resumable-checkpoint/early-stop probe is a proposed design, not shipped. FailureContext is not resumable.])
#v(0.5em)

#claim[Five distinct questions — and the shipped replay answers exactly one of them.]

#v(0.5em)
#pane("OBSERVATION LADDER · FIVE DISTINCT QUERIES", [
  #table(columns: (auto, 1fr), inset: 8pt, stroke: hair,
    [#text(size: 9pt, fill: ink-muted)[observation]], [#text(size: 9pt, fill: ink-muted)[question it answers]],
    [#text(fill: accent)[1 · ACTION row]], [the static action row admits atom #mono[a] in state #mono[s] — #mono[expected_atoms] / #mono[static_row]],
    [#text(fill: accent)[2 · immediate action]], [the actual configuration permits the next control action on #mono[a]],
    [#text(fill: accent)[3 · consumability] #text(size: 8pt, fill: ink-muted)[(shipped replay)]], [the executor consumes #mono[a] after finitely many reductions, or accepts at genuine end-of-input],
    [#text(fill: accent)[4 · complete continuation]], [some fully accepted continuation starting with #mono[a] exists — strictly stronger than 3 for a terminal],
    [#text(fill: accent)[5 · scanner realizability]], [the active scanner can supply #mono[a] from raw input — a scanner-side fact name replay cannot reach],
  )
])

#v(0.6em)
#grid(
  columns: (1fr, 1fr),
  gutter: 10pt,
  pane("SHIPPED · TOKEN REPLAY", [
    #mono[probe_consumability] answers observation 3: it replays the consumed prefix plus the candidate — a #mono[Terminal] spelling or the typed #mono[EndOfInput] — through the deployed executor.
    #v(0.4em)
    Outcomes: #mono[Consumable], #mono[NotConsumable], #mono[Unknown] (#mono[PrefixRejected] / #mono[ProgressRefused] / #mono[NonOrdinaryFailure]).
    #v(0.4em)
    #note[Name-based: it never reaches observation 5. No own step budget, no semantic observers, no spans. Replay may continue after consumption — a classified observation, not early-stop.]
  ]),
  pane("PROPOSED · RESUMABLE CHECKPOINT (NOT SHIPPED)", [
    An explicit-budget production probe over executor checkpoints — forking a resumable configuration, feeding a candidate, and stopping at consumption or a budget — is a separate design.
    #v(0.4em)
    #text(fill: warn)[Not shipped.] #mono[FailureContext] is not a resumable stack or checkpoint, so the runtime cannot fork one today.
    #v(0.4em)
    The shipped replay is the reference such a probe is checked against; it does not implement it.
  ]),
)

#v(0.45em)
#note[The ladder is not a strict implication chain in every coordinate. Consumability (3) does not establish a complete continuation (4) — the replay stops at consumption — although #mono[NotConsumable] refutes (4), and for end-of-input #mono[Consumable] is exactly acceptance. Compare observations at the same acquisition configuration and source policy: a replay is valid only when the original parse consumed exactly that prefix under the same plan and the token source supplied the same spellings.]