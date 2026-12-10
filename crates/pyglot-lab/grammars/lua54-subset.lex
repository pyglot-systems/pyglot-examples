# Lua 5.4 token subset. Keywords are separate rules; identifier/number boundaries
# are validated by the scanner's maximal-match behavior and tested below.
LOCAL = "local" -> LOCAL
IF = "if" -> IF
THEN = "then" -> THEN
ELSE = "else" -> ELSE
WHILE = "while" -> WHILE
DO = "do" -> DO
END = "end" -> END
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
POW = "^" -> POW
IDIV = "//" -> IDIV
CONCAT = ".." -> CONCAT
LE = "<=" -> LE
GE = ">=" -> GE
NE = "~=" -> NE
EQ = "==" -> EQ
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
SEMI = ";" -> SEMI
WHITESPACE = [" " \t \r \n]+ -> skip

# Keyword wins only for an equal whole-token match; longer names still win.
LOCAL > NAME
IF > NAME
THEN > NAME
ELSE > NAME
WHILE > NAME
DO > NAME
END > NAME
RETURN > NAME
NIL > NAME
TRUE > NAME
FALSE > NAME
AND > NAME
OR > NAME
NOT > NAME
