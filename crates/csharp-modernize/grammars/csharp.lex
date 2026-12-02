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
# Ordinary C# literals accept only simple, Unicode, and hexadecimal escape forms.
# Regular string/character literals cannot contain C# line terminators (CR, LF,
# NEL, LINE SEPARATOR, PARAGRAPH SEPARATOR).
VERBATIM_STRING = /@"(?:""|[^"])*"/ -> STRING_LITERAL
STRING_LITERAL = /"(?:\\(?:['"\\0abfnrtv]|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8}|x[0-9A-Fa-f]{1,4})|[^"\\\r\n\u0085\u2028\u2029])*"/ -> STRING_LITERAL
# A C# character literal holds exactly one UTF-16 code unit: the simple
# character branch is restricted to the BMP (supplementary scalars are two
# UTF-16 code units), and the \U escape must decode to a non-surrogate BMP
# code point. The \u branch stays any four hex digits (one UTF-16 code unit);
# lone-surrogate \u escapes remain a known subset laxity, not a C# validity
# claim.
CHARACTER_LITERAL = /'(?:\\(?:['"\\0abfnrtv]|u[0-9A-Fa-f]{4}|U0{4}(?:[0-9A-C][0-9A-Fa-f]{3}|D[0-7][0-9A-Fa-f]{2}|[E-F][0-9A-Fa-f]{3})|x[0-9A-Fa-f]{1,4})|[^'\\\r\n\u0085\u2028\u2029\u{10000}-\u{10FFFF}])'/ -> CHARACTER_LITERAL

# Decimal/hex/binary integers and real literals with C#-shaped separators/suffixes.
NUMBER = /(?:0[xX][0-9A-Fa-f](?:_?[0-9A-Fa-f])*(?:[uU](?:[lL])?|[lL][uU]?)?|0[bB][01](?:_?[01])*(?:[uU](?:[lL])?|[lL][uU]?)?|[0-9](?:_?[0-9])*(?:[uU](?:[lL])?|[lL][uU]?)?|[0-9](?:_?[0-9])*\.(?:[0-9](?:_?[0-9])*)?(?:[eE][+-]?[0-9](?:_?[0-9])*)?(?:[fFdDmM])?|\.[0-9](?:_?[0-9])*(?:[eE][+-]?[0-9](?:_?[0-9])*)?(?:[fFdDmM])?|[0-9](?:_?[0-9])*(?:[eE][+-]?[0-9](?:_?[0-9])*)[fFdDmM]?|[0-9](?:_?[0-9])*[fFdDmM])/ -> NUMBER

# C# identifier-start/part categories for literal Unicode source characters.
# @-escaped spellings remain one IDENTIFIER token. Unicode escape identifiers are
# recognized conservatively as unsupported until decoded codepoint categories can be checked.
IDENTIFIER = /@?[_\p{L}\p{Nl}][_\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}\p{Cf}]*/ -> IDENTIFIER
UNSUPPORTED_IDENTIFIER_ESCAPE = /@?(?:\\u[0-9A-Fa-f]{4}|\\U[0-9A-Fa-f]{8})/ -> UNSUPPORTED_IDENTIFIER_ESCAPE

# Reserved keywords used by the grammar have dedicated terminals; the remaining
# C# reserved spellings share one unsupported terminal. Contextual words stay separate.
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

# Reserved words not modeled by the grammar remain opaque significant tokens.
UNSUPPORTED_RESERVED_KEYWORD = /(?:as|base|break|case|catch|checked|continue|default|delegate|do|enum|event|explicit|extern|finally|fixed|for|foreach|goto|implicit|in|is|lock|operator|out|params|ref|sizeof|stackalloc|switch|this|throw|try|typeof|unchecked|unsafe|volatile)/ -> UNSUPPORTED_RESERVED_KEYWORD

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
UNSUPPORTED_IDENTIFIER_ESCAPE > IDENTIFIER
UNSUPPORTED_RESERVED_KEYWORD > IDENTIFIER

# Opaque/unsupported strings must not be reinterpreted as ordinary literals.
RAW_STRING_UNSUPPORTED > INTERPOLATED_STRING
RAW_STRING_UNSUPPORTED > STRING_LITERAL
INTERPOLATED_STRING > STRING_LITERAL
VERBATIM_STRING > STRING_LITERAL
