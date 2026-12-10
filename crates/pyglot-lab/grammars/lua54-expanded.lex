# Second-stage Lua 5.4 lexer; independently authored to pair with expanded grammar.
LOCAL = "local" -> LOCAL
FUNCTION = "function" -> FUNCTION
IF = "if" -> IF
THEN = "then" -> THEN
ELSEIF = "elseif" -> ELSEIF
ELSE = "else" -> ELSE
WHILE = "while" -> WHILE
REPEAT = "repeat" -> REPEAT
UNTIL = "until" -> UNTIL
FOR = "for" -> FOR
IN = "in" -> IN
DO = "do" -> DO
END = "end" -> END
BREAK = "break" -> BREAK
GOTO = "goto" -> GOTO
RETURN = "return" -> RETURN
NIL = "nil" -> NIL
TRUE = "true" -> TRUE
FALSE = "false" -> FALSE
AND = "and" -> AND
OR = "or" -> OR
NOT = "not" -> NOT
NAME = [A-Za-z_] [A-Za-z_0-9]* -> NAME
NUMBER = ("0" [xX] [0-9A-Fa-f]+ ("." [0-9A-Fa-f]*)? ([pP] ("+" | "-")? [0-9]+)?
          | [0-9]+ ("." [0-9]*)? ([eE] ("+" | "-")? [0-9]+)?
          | "." [0-9]+ ([eE] ("+" | "-")? [0-9]+)?) -> NUMBER
# Gap, not a preference: native expressions have no `{n,m}` repetition, no `\xHH`/`\u{…}` scalar
# escape and no `\p{…}` property class yet, so this rule keeps the raw-regex interop spelling.
STRING = /"(?:[^"\\\r\n]|\\(?:[abfnrtv"'\\]|[0-9]{1,3}|x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f]+\}|z[ \t\r\n\v\f]*|\r?\n|\r))*"|'(?:[^'\\\r\n]|\\(?:[abfnrtv"'\\]|[0-9]{1,3}|x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f]+\}|z[ \t\r\n\v\f]*|\r?\n|\r))*'/ -> STRING
LINE_COMMENT = "--" [^\r \n]* -> skip
ELLIPSIS = "..." -> ELLIPSIS
CONCAT = ".." -> CONCAT
DBLCOLON = "::" -> DBLCOLON
IDIV = "//" -> IDIV
LE = "<=" -> LE
GE = ">=" -> GE
NE = "~=" -> NE
SHL = "<<" -> SHL
SHR = ">>" -> SHR
EQ = "==" -> EQ
POW = "^" -> POW
BAND = "&" -> BAND
BOR = "|" -> BOR
BITWISE = "~" -> BITWISE
LT = "<" -> LT
GT = ">" -> GT
ASSIGN = "=" -> ASSIGN
PLUS = "+" -> PLUS
MINUS = "-" -> MINUS
STAR = "*" -> STAR
SLASH = "/" -> SLASH
MOD = "%" -> MOD
LENGTH = "#" -> LENGTH
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
LBRACKET = "[" -> LBRACKET
RBRACKET = "]" -> RBRACKET
LBRACE = "{" -> LBRACE
RBRACE = "}" -> RBRACE
COMMA = "," -> COMMA
DOT = "." -> DOT
COLON = ":" -> COLON
SEMI = ";" -> SEMI
WHITESPACE = [" " \t \r \n]+ -> skip

LOCAL > NAME
FUNCTION > NAME
IF > NAME
THEN > NAME
ELSEIF > NAME
ELSE > NAME
WHILE > NAME
REPEAT > NAME
UNTIL > NAME
FOR > NAME
IN > NAME
DO > NAME
END > NAME
BREAK > NAME
GOTO > NAME
RETURN > NAME
NIL > NAME
TRUE > NAME
FALSE > NAME
AND > NAME
OR > NAME
NOT > NAME
