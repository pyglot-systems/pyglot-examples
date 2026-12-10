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
# JSON excludes unescaped C0 controls and permits only its enumerated escapes.
# A Unicode escape consumes exactly four hexadecimal digits.
# Subsequent hexadecimal characters may be ordinary string content.
STRING = "\"" ([^\" \\ \x00-\x1F] | "\\" (["\"" "\\" "/" "b" "f" "n" "r" "t"] | "u" [0-9A-Fa-f]{4}))* "\"" -> STRING
WHITESPACE = [" " \t \r \n]+ -> skip
