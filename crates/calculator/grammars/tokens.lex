NUMBER = ("0" | [1-9] [0-9]*) ("." [0-9]+)? ([eE] ("+" | "-")? [0-9]+)? -> NUMBER
PLUS = "+" -> PLUS
MINUS = "-" -> MINUS
TIMES = "*" -> TIMES
DIVIDE = "/" -> DIVIDE
LEFT_PAREN = "(" -> LEFT_PAREN
RIGHT_PAREN = ")" -> RIGHT_PAREN
WHITESPACE = [" " \t \r \n]+ -> skip
