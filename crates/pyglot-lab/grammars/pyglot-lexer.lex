IDENT = [A-Za-z_] [A-Za-z0-9_]* -> IDENT
STRING = "\"" ("\\" [^\n] | [^\" \\ \r \n])* "\"" -> STRING
REGEX = "/" ("\\" [^\n] | [^/ \\ \r \n] | "[" ("\\" [^\n] | [^\] \\ \r \n])* "]")* "/" -> REGEX
CHARACTER_CLASS = "[" ("\\" [^\n] | [^\] \\ \r \n])* "]" -> CHARACTER_CLASS
EQUALS = "=" -> EQUALS
ARROW = "->" -> ARROW
PIPE = "|" -> PIPE
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
PLUS = "+" -> PLUS
STAR = "*" -> STAR
QUESTION = "?" -> QUESTION
COUNTED_REPEAT = "{" [0-9]+ ("," [0-9]*)? "}" -> COUNTED_REPEAT
COMMENT = "#" [^\r \n]* -> COMMENT
NEWLINE = ("\r" "\n" | "\r" | "\n")+ -> NEWLINE
SPACE = [" " \t]+ -> skip
