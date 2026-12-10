# Whitespace is the four JSON scalars; a broader \s would accept non-JSON input.
LBRACE = "{" -> LBRACE
RBRACE = "}" -> RBRACE
LBRACKET = "[" -> LBRACKET
RBRACKET = "]" -> RBRACKET
COMMA = "," -> COMMA
COLON = ":" -> COLON
TRUE = "true" -> TRUE
FALSE = "false" -> FALSE
NULL = "null" -> NULL
# Enumerated escapes reject malformed JSON strings during generated scanning.
NUMBER = "-"? ("0" | [1-9] [0-9]*) ("." [0-9]+)? ([eE] ("+" | "-")? [0-9]+)? -> NUMBER
# Both gaps this note used to record are closed: `\x00`-`\x1F` names the C0 run inside a class,
# and the `u` escape's four digits are a count. A class member is one scalar, so the escape
# letters are spelled `"b" "f" "n" "r" "t" "/" "\\"`; the rule keeps the raw spelling only until
# it can move with a corpus check of its own.
STRING = /"(?:[^"\\\x00-\x1F]|\\["\\\/bfnrt]|\\u[0-9A-Fa-f]{4})*"/ -> STRING
WHITESPACE = [" " \t \r \n]+ -> skip
