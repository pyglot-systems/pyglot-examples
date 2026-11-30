IDENT = /[A-Za-z_][A-Za-z0-9_]*/ -> IDENT
STRING = /"(?:\\.|[^"\\\r\n])*"/ -> STRING
REGEX = /\/(?:\\.|[^\/\\\r\n]|\[(?:\\.|[^\]\\\r\n])*\])*\// -> REGEX
CHARACTER_CLASS = /\[(?:\\.|[^\]\\\r\n])*\]/ -> CHARACTER_CLASS
EQUALS = "=" -> EQUALS
ARROW = "->" -> ARROW
PIPE = "|" -> PIPE
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
PLUS = "+" -> PLUS
STAR = "*" -> STAR
QUESTION = "?" -> QUESTION
COMMENT = /#[^\r\n]*/ -> COMMENT
NEWLINE = /(?:\r\n|\r|\n)+/ -> NEWLINE
SPACE = /[ \t]+/ -> skip
