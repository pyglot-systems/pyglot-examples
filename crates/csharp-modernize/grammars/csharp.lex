# C# 12.0-oriented lexical subset. Every emitted token keeps its exact source span.
# Trivia is emitted for lex-only consumers; the parser adapter filters it.

# Comments and whitespace are trivia, never discarded by the public lexer.
BLOCK_COMMENT = /\/\*(?:[^*]|\*[^\/])*\*\// -> BLOCK_COMMENT
# C# line comments terminate at CR, LF, NEL, LINE SEPARATOR, or PARAGRAPH SEPARATOR.
LINE_COMMENT = /\/\/[^\r\n\u0085\u2028\u2029]*/ -> LINE_COMMENT
WHITESPACE = /[\t\r\n\f\u000B\u0085\u2028\u2029\p{Zs}]+/ -> WHITESPACE

# Interpolations and raw literals are opaque/unsupported by the syntax grammar.
# The raw-string opener is reported as a coverage boundary before its contents can
# be mistaken for C# tokens; matching its delimiter count requires stateful lexing.
RAW_STRING_UNSUPPORTED = /\$*"{3,}/ -> RAW_STRING_UNSUPPORTED
INTERPOLATED_STRING = /(?:\$@|@\$|\$)"(?:\\.|""|[^"\\])*"/ -> INTERPOLATED_STRING
VERBATIM_STRING = /@"(?:""|[^"])*"/ -> STRING_LITERAL
STRING_LITERAL = /"(?:\\.|[^"\\\r\n])*"/ -> STRING_LITERAL
CHARACTER_LITERAL = /'(?:\\.|[^'\\\r\n])'/ -> CHARACTER_LITERAL

# Decimal, hexadecimal, and binary numeric literals with common separators/suffixes.
NUMBER = /(?:0[xX][0-9A-Fa-f](?:_?[0-9A-Fa-f])*(?:[uU](?:[lL])?|[lL][uU]?)?|0[bB][01](?:_?[01])*(?:[uU](?:[lL])?|[lL][uU]?)?|[0-9](?:_?[0-9])*(?:\.(?:[0-9](?:_?[0-9])*)?)?(?:[eE][+-]?[0-9](?:_?[0-9])*)?(?:[fFdDmMuUlL]+)?)/ -> NUMBER

# C# identifier-start/part categories and Unicode escapes. @-escaped spellings
# remain one IDENTIFIER token; selected contextual spellings use explicit terminals.
IDENTIFIER = /@?(?:[_\p{L}\p{Nl}]|\\u[0-9A-Fa-f]{4}|\\U[0-9A-Fa-f]{8})(?:[_\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}\p{Cf}]|\\u[0-9A-Fa-f]{4}|\\U[0-9A-Fa-f]{8})*/ -> IDENTIFIER

# Reserved and contextual spellings used by this grammar subset have distinct
# terminals. Current IdentifierName productions intentionally accept IDENTIFIER
# only, so these contextual spellings are reserved in identifier positions here.
USING = "using" -> USING
NAMESPACE = "namespace" -> NAMESPACE
CLASS = "class" -> CLASS
STRUCT = "struct" -> STRUCT
INTERFACE = "interface" -> INTERFACE
RECORD = "record" -> RECORD
NEW = "new" -> NEW
RETURN = "return" -> RETURN
IF = "if" -> IF
ELSE = "else" -> ELSE
WHILE = "while" -> WHILE
TRUE = "true" -> TRUE
FALSE = "false" -> FALSE
NULL = "null" -> NULL
PUBLIC = "public" -> PUBLIC
PRIVATE = "private" -> PRIVATE
PROTECTED = "protected" -> PROTECTED
INTERNAL = "internal" -> INTERNAL
STATIC = "static" -> STATIC
READONLY = "readonly" -> READONLY
SEALED = "sealed" -> SEALED
VIRTUAL = "virtual" -> VIRTUAL
OVERRIDE = "override" -> OVERRIDE
ABSTRACT = "abstract" -> ABSTRACT
PARTIAL = "partial" -> PARTIAL
ASYNC = "async" -> ASYNC
CONST = "const" -> CONST
VOID = "void" -> VOID
BOOL = "bool" -> BOOL
BYTE = "byte" -> BYTE
CHAR = "char" -> CHAR
DECIMAL = "decimal" -> DECIMAL
DOUBLE = "double" -> DOUBLE
FLOAT = "float" -> FLOAT
INT = "int" -> INT
LONG = "long" -> LONG
OBJECT = "object" -> OBJECT
SBYTE = "sbyte" -> SBYTE
SHORT = "short" -> SHORT
STRING = "string" -> STRING
UINT = "uint" -> UINT
ULONG = "ulong" -> ULONG
USHORT = "ushort" -> USHORT
GET = "get" -> GET
SET = "set" -> SET
INIT = "init" -> INIT

# Operators and punctuation. Maximal munch selects the longest spelling.
ARROW = "=>" -> ARROW
EQUAL_EQUAL = "==" -> EQUAL_EQUAL
NOT_EQUAL = "!=" -> NOT_EQUAL
LESS_EQUAL = "<=" -> LESS_EQUAL
GREATER_EQUAL = ">=" -> GREATER_EQUAL
AND_AND = "&&" -> AND_AND
OR_OR = "||" -> OR_OR
PLUS_PLUS = "++" -> PLUS_PLUS
MINUS_MINUS = "--" -> MINUS_MINUS
PLUS_EQUAL = "+=" -> PLUS_EQUAL
MINUS_EQUAL = "-=" -> MINUS_EQUAL
STAR_EQUAL = "*=" -> STAR_EQUAL
SLASH_EQUAL = "/=" -> SLASH_EQUAL

LBRACE = "{" -> LBRACE
RBRACE = "}" -> RBRACE
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
LBRACKET = "[" -> LBRACKET
RBRACKET = "]" -> RBRACKET
SEMICOLON = ";" -> SEMICOLON
COMMA = "," -> COMMA
DOT = "." -> DOT
COLON = ":" -> COLON
QUESTION = "?" -> QUESTION
EQUALS = "=" -> EQUALS
PLUS = "+" -> PLUS
MINUS = "-" -> MINUS
STAR = "*" -> STAR
SLASH = "/" -> SLASH
PERCENT = "%" -> PERCENT
BANG = "!" -> BANG
AMPERSAND = "&" -> AMPERSAND
PIPE = "|" -> PIPE
LESS = "<" -> LESS
GREATER = ">" -> GREATER
TILDE = "~" -> TILDE
HASH = "#" -> HASH

# Keywords win ties against identifiers; longer identifiers still win by length.
USING > IDENTIFIER
NAMESPACE > IDENTIFIER
CLASS > IDENTIFIER
STRUCT > IDENTIFIER
INTERFACE > IDENTIFIER
RECORD > IDENTIFIER
NEW > IDENTIFIER
RETURN > IDENTIFIER
IF > IDENTIFIER
ELSE > IDENTIFIER
WHILE > IDENTIFIER
TRUE > IDENTIFIER
FALSE > IDENTIFIER
NULL > IDENTIFIER
PUBLIC > IDENTIFIER
PRIVATE > IDENTIFIER
PROTECTED > IDENTIFIER
INTERNAL > IDENTIFIER
STATIC > IDENTIFIER
READONLY > IDENTIFIER
SEALED > IDENTIFIER
VIRTUAL > IDENTIFIER
OVERRIDE > IDENTIFIER
ABSTRACT > IDENTIFIER
PARTIAL > IDENTIFIER
ASYNC > IDENTIFIER
CONST > IDENTIFIER
VOID > IDENTIFIER
BOOL > IDENTIFIER
BYTE > IDENTIFIER
CHAR > IDENTIFIER
DECIMAL > IDENTIFIER
DOUBLE > IDENTIFIER
FLOAT > IDENTIFIER
INT > IDENTIFIER
LONG > IDENTIFIER
OBJECT > IDENTIFIER
SBYTE > IDENTIFIER
SHORT > IDENTIFIER
STRING > IDENTIFIER
UINT > IDENTIFIER
ULONG > IDENTIFIER
USHORT > IDENTIFIER
GET > IDENTIFIER
SET > IDENTIFIER
INIT > IDENTIFIER

# Opaque/unsupported strings must not be reinterpreted as ordinary literals.
RAW_STRING_UNSUPPORTED > INTERPOLATED_STRING
RAW_STRING_UNSUPPORTED > STRING_LITERAL
INTERPOLATED_STRING > STRING_LITERAL
VERBATIM_STRING > STRING_LITERAL
