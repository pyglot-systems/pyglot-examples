DEF = "def" -> DEF
EXTERN = "extern" -> EXTERN
IF = "if" -> IF
THEN = "then" -> THEN
ELSE = "else" -> ELSE
IDENT = [A-Za-z_] [A-Za-z0-9_]* -> IDENT
NUMBER = ([0-9]+ ("." [0-9]*)? | "." [0-9]+) ([eE] ("+" | "-")? [0-9]+)? -> NUMBER
PLUS = "+" -> PLUS
MINUS = "-" -> MINUS
STAR = "*" -> STAR
SLASH = "/" -> SLASH
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
COMMA = "," -> COMMA
COMMENT = "#" [^\n]* -> skip
SPACE = [" " \t \r \n]+ -> skip
DEF > IDENT
EXTERN > IDENT
IF > IDENT
THEN > IDENT
ELSE > IDENT
