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
# Gap, not a preference: native expressions have no `{n,m}` repetition, no `\xHH`/`\u{…}` scalar
# escape and no `\p{…}` property class yet, so this rule keeps the raw-regex interop spelling.
STRING = /"(?:[^"\\\x00-\x1F]|\\["\\\/bfnrt]|\\u[0-9A-Fa-f]{4})*"/ -> STRING
WHITESPACE = [" " \t \r \n]+ -> skip
