IDENT = [A-Za-z_] [A-Za-z0-9_]* -> IDENT
STRING = "\"" ("\\" [^\n] | [^\" \\ \r \n])* "\"" -> STRING
EQUALS = "=" -> EQUALS
PIPE = "|" -> PIPE
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
OPTIONAL = "?" -> OPTIONAL
STAR = "*" -> STAR
PLUS = "+" -> PLUS
COMMENT = "#" [^\r \n]* -> COMMENT
NEWLINE = ("\r" "\n" | "\r" | "\n")+ -> NEWLINE
SPACE = [" " \t]+ -> skip
