# State references resolve during validation; event identifiers label transitions.
IDENTIFIER = [A-Za-z_] [A-Za-z0-9_]* -> IDENTIFIER
MACHINE = "machine" -> MACHINE
STATE = "state" -> STATE
INITIAL = "initial" -> INITIAL
TRANSITION = "transition" -> TRANSITION
ON = "on" -> ON
ARROW = "->" -> ARROW
LBRACE = "{" -> LBRACE
RBRACE = "}" -> RBRACE
SEMICOLON = ";" -> SEMICOLON
LINE_COMMENT = "//" [^\r \n]* -> skip
WHITESPACE = [" " \t \r \n]+ -> skip

# A keyword wins only for an equal-length exact spelling, not as an identifier prefix.
MACHINE > IDENTIFIER
STATE > IDENTIFIER
INITIAL > IDENTIFIER
TRANSITION > IDENTIFIER
ON > IDENTIFIER
