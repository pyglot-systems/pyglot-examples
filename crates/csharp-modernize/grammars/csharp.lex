# The scanner only owns tokenization; unsupported syntax is preserved as OTHER.
NEW = "new" -> NEW
EQUALS = "=" -> EQUALS
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
SEMICOLON = ";" -> SEMICOLON
BLOCK_COMMENT = /\/\*(?:[^*]|\*[^\/])*\*\// -> skip
LINE_COMMENT = /\/\/[^\r\n]*/ -> skip
# Cover regular, verbatim, and interpolated string spellings so embedded semicolons
# cannot be mistaken for statement boundaries. C# raw strings are handled as opaque.
STRING = /(?:\$@|@\$|@|\$)?"(?:\\.|""|[^"\\])*"/ -> STRING
CHARACTER = /'(?:\\.|[^'\\\r\n])'/ -> CHARACTER
NUMBER = /[0-9]+/ -> NUMBER
IDENT = /[A-Za-z_][A-Za-z_0-9]*/ -> IDENT
RAW_STRING = /"{3,}(?s:.*)"{3,}/ -> RAW_STRING
WHITESPACE = /[ \t\r\n]+/ -> skip
SLASH = "/" -> SLASH
OTHER = /[^A-Za-z_0-9 \t\r\n;=()"'\/]/ -> OTHER
NEW > IDENT
RAW_STRING > STRING
