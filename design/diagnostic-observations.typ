#import "visualizer-components.typ": *

#show: body => studio-page("Diagnostic observations · distinct questions", body)
#provenance("conceptual", [The observation ladder distinguishes existing runtime facts from proposed probing; FailureContext is not resumable and probe_next is not shipped.])
#v(0.5em)
#grid(columns: (1fr, 1fr), gutter: 9pt,
  pane("OBSERVATION LEVEL", [
    #mono[1  ACTION row]
    Static row admits an action for atom #mono[a] in state #mono[s].
    #v(0.3em)
    #mono[2  Immediate action]
    Current candidate/configuration permits a control action.
    #v(0.3em)
    #mono[3  Consumability]
    Same executor consumes terminal after finite reductions, or accepts physical EOF.
    #v(0.3em)
    #mono[4  Complete continuation]
    Some remaining suffix reaches acceptance.
    #v(0.3em)
    #mono[5  Scanner realizability]
    Active lexical policy can deliver the terminal from raw input.
  ]),
  pane("PROPOSED EXACT PROBE", [
    #mono[probe_next] would fork an optional pre-acquisition checkpoint, feed a candidate atom, and run the same executor without semantic side effects.
    #v(0.4em)
    #text(fill: warn)[Not shipped.] FailureContext does not contain a resumable full stack/checkpoint.
    #v(0.4em)
    Separate outcomes: #text(fill: ok)[terminal consumed], #text(fill: ok)[EOF accepted], #text(fill: bad)[not consumable], and #text(fill: warn)[unknown / limit].
    #v(0.4em)
    Token replay does not establish raw-scanner realizability; complete continuation is yet another question.
  ]),
)
#v(0.45em)
#note[An ACTION row is not consumability; consumability is not complete continuation; neither proves scanner realizability. Sidecar source evidence explains a machine observation but does not control parsing.]
