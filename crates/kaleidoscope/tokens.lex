DEF = "def" -> DEF
EXTERN = "extern" -> EXTERN
IF = "if" -> IF
THEN = "then" -> THEN
ELSE = "else" -> ELSE
FOR = "for" -> FOR
IN = "in" -> IN
VAR = "var" -> VAR
NUMBER = ([0-9]+ ("." [0-9]*)? | "." [0-9]+) ([eE] ("+" | "-")? [0-9]+)? -> NUMBER
IDENT = [A-Za-z_] [A-Za-z0-9_]* -> IDENT
PLUS = "+" -> PLUS
MINUS = "-" -> MINUS
STAR = "*" -> STAR
SLASH = "/" -> SLASH
LT = "<" -> LT
ASSIGN = "=" -> ASSIGN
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
FOR > IDENT
IN > IDENT
VAR > IDENT
