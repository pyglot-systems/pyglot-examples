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
# A Lua string is a quote, a run of ordinary scalars or escapes, and the same quote.
# Each escape is written as the characters the source contains — a backslash and a
# member of the escape set — and the counted forms state their width the way the
# reference manual does: a decimal escape of at most three digits, `\x` with exactly
# two hex digits, `\u{…}` with one or more. `\z` skips the run of whitespace that
# follows it, and a CRLF pair is one newline for Lua's purposes.
fragment LUAESCMEMBER = [a b f n r t v \" \\ ']
fragment LUADECESC = [0-9]{1,3}
fragment LUAHEXESC = "x" [0-9A-Fa-f]{2}
fragment LUAUBRACESC = "u" "{" [0-9A-Fa-f]+ "}"
fragment LUAZWSESC = "z" [" " \t \r \n \v \f]*
fragment LUAESCAPE =
    "\\" (LUAESCMEMBER | LUADECESC | LUAHEXESC | LUAUBRACESC | LUAZWSESC
          | "\r"? "\n" | "\r")
STRING = ("\"" ([^\" \\ \r \n] | LUAESCAPE)* "\"" | "'" ([^' \\ \r \n] | LUAESCAPE)* "'") -> STRING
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
