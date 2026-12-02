# Independent C# 1.x lexer experiment, mapped to ECMA-334 first-edition §9.
# This is a generated-scanner input, not a complete C# lexical implementation.

# C# identifiers use Unicode letter/combining/digit/connector categories here.
# Unicode escapes inside identifiers and normalization-aware keyword recognition
# are outside the stateless-regex scanner's current contract.
IDENTIFIER = /@?(?:_|\p{L}|\p{Nl})(?:_|\p{L}|\p{Nl}|\p{Nd}|\p{Pc}|\p{Mn}|\p{Mc}|\p{Cf})*/ -> IDENTIFIER

# Integer and real literal tokenization is bounded; value/range/suffix validation
# belongs to semantic analysis and is not attempted by this scanner.
REAL = /(?:(?:[0-9]+\.[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?|[0-9]+[eE][+-]?[0-9]+)(?:[fFdDmM])?|[0-9]+[fFdDmM]/ -> REAL
INTEGER = /(?:0[xX][0-9A-Fa-f]+|[0-9]+)(?:[uU](?:[lL])?|[lL](?:[uU])?)?/ -> INTEGER
CHARACTER = /'(?:[^'\\\r\n]|\\(?:['"?\\0abfnrtv]|x[0-9A-Fa-f]{1,4}|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8}))'/ -> CHARACTER
STRING = /"(?:[^"\\\r\n]|\\(?:['"?\\0abfnrtv]|x[0-9A-Fa-f]{1,4}|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8}))*"/ -> STRING
VERBATIM_STRING = /@"(?:[^"]|"")*"/ -> STRING

# C# 1.x reserved words. Contextual words such as get/set remain identifiers;
# the current scanner cannot recognize them only in accessor contexts.
ABSTRACT = "abstract" -> ABSTRACT
AS = "as" -> AS
BASE = "base" -> BASE
BOOL = "bool" -> BOOL
BREAK = "break" -> BREAK
BYTE = "byte" -> BYTE
CASE = "case" -> CASE
CATCH = "catch" -> CATCH
CHAR = "char" -> CHAR
CHECKED = "checked" -> CHECKED
CLASS = "class" -> CLASS
CONST = "const" -> CONST
CONTINUE = "continue" -> CONTINUE
DECIMAL = "decimal" -> DECIMAL
DEFAULT = "default" -> DEFAULT
DELEGATE = "delegate" -> DELEGATE
DO = "do" -> DO
DOUBLE = "double" -> DOUBLE
ELSE = "else" -> ELSE
ENUM = "enum" -> ENUM
EVENT = "event" -> EVENT
EXPLICIT = "explicit" -> EXPLICIT
EXTERN = "extern" -> EXTERN
FALSE = "false" -> FALSE
FINALLY = "finally" -> FINALLY
FIXED = "fixed" -> FIXED
FLOAT = "float" -> FLOAT
FOR = "for" -> FOR
FOREACH = "foreach" -> FOREACH
GOTO = "goto" -> GOTO
IF = "if" -> IF
IMPLICIT = "implicit" -> IMPLICIT
IN = "in" -> IN
INT = "int" -> INT
INTERFACE = "interface" -> INTERFACE
INTERNAL = "internal" -> INTERNAL
IS = "is" -> IS
LOCK = "lock" -> LOCK
LONG = "long" -> LONG
NAMESPACE = "namespace" -> NAMESPACE
NEW = "new" -> NEW
NULL = "null" -> NULL
OBJECT = "object" -> OBJECT
OPERATOR = "operator" -> OPERATOR
OUT = "out" -> OUT
OVERRIDE = "override" -> OVERRIDE
PARAMS = "params" -> PARAMS
PRIVATE = "private" -> PRIVATE
PROTECTED = "protected" -> PROTECTED
PUBLIC = "public" -> PUBLIC
READONLY = "readonly" -> READONLY
REF = "ref" -> REF
RETURN = "return" -> RETURN
SBYTE = "sbyte" -> SBYTE
SEALED = "sealed" -> SEALED
SHORT = "short" -> SHORT
SIZEOF = "sizeof" -> SIZEOF
STACKALLOC = "stackalloc" -> STACKALLOC
STATIC = "static" -> STATIC
STRING_KW = "string" -> STRING_KW
STRUCT = "struct" -> STRUCT
SWITCH = "switch" -> SWITCH
THIS = "this" -> THIS
THROW = "throw" -> THROW
TRUE = "true" -> TRUE
TRY = "try" -> TRY
TYPEOF = "typeof" -> TYPEOF
UINT = "uint" -> UINT
ULONG = "ulong" -> ULONG
UNCHECKED = "unchecked" -> UNCHECKED
UNSAFE = "unsafe" -> UNSAFE
USHORT = "ushort" -> USHORT
USING = "using" -> USING
VIRTUAL = "virtual" -> VIRTUAL
VOID = "void" -> VOID
VOLATILE = "volatile" -> VOLATILE
WHILE = "while" -> WHILE

# Operators and punctuation use longest-match rules for compound forms.
PLUS_PLUS = "++" -> PLUS_PLUS
MINUS_MINUS = "--" -> MINUS_MINUS
ARROW = "->" -> ARROW
EQUAL_EQUAL = "==" -> EQUAL_EQUAL
BANG_EQUAL = "!=" -> BANG_EQUAL
LESS_EQUAL = "<=" -> LESS_EQUAL
GREATER_EQUAL = ">=" -> GREATER_EQUAL
AND_AND = "&&" -> AND_AND
OR_OR = "||" -> OR_OR
LESS_LESS = "<<" -> LESS_LESS
GREATER_GREATER = ">>" -> GREATER_GREATER
PLUS_EQUAL = "+=" -> PLUS_EQUAL
MINUS_EQUAL = "-=" -> MINUS_EQUAL
STAR_EQUAL = "*=" -> STAR_EQUAL
SLASH_EQUAL = "/=" -> SLASH_EQUAL
PERCENT_EQUAL = "%=" -> PERCENT_EQUAL
AMPERSAND_EQUAL = "&=" -> AMPERSAND_EQUAL
BAR_EQUAL = "|=" -> BAR_EQUAL
CARET_EQUAL = "^=" -> CARET_EQUAL
LESS_LESS_EQUAL = "<<=" -> LESS_LESS_EQUAL
GREATER_GREATER_EQUAL = ">>=" -> GREATER_GREATER_EQUAL

LBRACE = "{" -> LBRACE
RBRACE = "}" -> RBRACE
LBRACKET = "[" -> LBRACKET
RBRACKET = "]" -> RBRACKET
LPAREN = "(" -> LPAREN
RPAREN = ")" -> RPAREN
DOT = "." -> DOT
COMMA = "," -> COMMA
COLON = ":" -> COLON
SEMICOLON = ";" -> SEMICOLON
QUESTION = "?" -> QUESTION
PLUS = "+" -> PLUS
MINUS = "-" -> MINUS
STAR = "*" -> STAR
SLASH = "/" -> SLASH
PERCENT = "%" -> PERCENT
AMPERSAND = "&" -> AMPERSAND
BAR = "|" -> BAR
CARET = "^" -> CARET
BANG = "!" -> BANG
TILDE = "~" -> TILDE
EQUALS = "=" -> EQUALS
LESS = "<" -> LESS
GREATER = ">" -> GREATER

LINE_COMMENT = /\/\/[^\r\n\u0085\u2028\u2029]*/ -> skip
BLOCK_COMMENT = /\/\*(?:[^*]|\*+[^*\/])*\*+\// -> skip
WHITESPACE = /(?:\p{Zs}|[\t\n\v\f\r\u0085\u2028\u2029])+/ -> skip

# Reserved-word tokens win over IDENTIFIER only at equal source spellings.
ABSTRACT > IDENTIFIER
AS > IDENTIFIER
BASE > IDENTIFIER
BOOL > IDENTIFIER
BREAK > IDENTIFIER
BYTE > IDENTIFIER
CASE > IDENTIFIER
CATCH > IDENTIFIER
CHAR > IDENTIFIER
CHECKED > IDENTIFIER
CLASS > IDENTIFIER
CONST > IDENTIFIER
CONTINUE > IDENTIFIER
DECIMAL > IDENTIFIER
DEFAULT > IDENTIFIER
DELEGATE > IDENTIFIER
DO > IDENTIFIER
DOUBLE > IDENTIFIER
ELSE > IDENTIFIER
ENUM > IDENTIFIER
EVENT > IDENTIFIER
EXPLICIT > IDENTIFIER
EXTERN > IDENTIFIER
FALSE > IDENTIFIER
FINALLY > IDENTIFIER
FIXED > IDENTIFIER
FLOAT > IDENTIFIER
FOR > IDENTIFIER
FOREACH > IDENTIFIER
GOTO > IDENTIFIER
IF > IDENTIFIER
IMPLICIT > IDENTIFIER
IN > IDENTIFIER
INT > IDENTIFIER
INTERFACE > IDENTIFIER
INTERNAL > IDENTIFIER
IS > IDENTIFIER
LOCK > IDENTIFIER
LONG > IDENTIFIER
NAMESPACE > IDENTIFIER
NEW > IDENTIFIER
NULL > IDENTIFIER
OBJECT > IDENTIFIER
OPERATOR > IDENTIFIER
OUT > IDENTIFIER
OVERRIDE > IDENTIFIER
PARAMS > IDENTIFIER
PRIVATE > IDENTIFIER
PROTECTED > IDENTIFIER
PUBLIC > IDENTIFIER
READONLY > IDENTIFIER
REF > IDENTIFIER
RETURN > IDENTIFIER
SBYTE > IDENTIFIER
SEALED > IDENTIFIER
SHORT > IDENTIFIER
SIZEOF > IDENTIFIER
STACKALLOC > IDENTIFIER
STATIC > IDENTIFIER
STRING_KW > IDENTIFIER
STRUCT > IDENTIFIER
SWITCH > IDENTIFIER
THIS > IDENTIFIER
THROW > IDENTIFIER
TRUE > IDENTIFIER
TRY > IDENTIFIER
TYPEOF > IDENTIFIER
UINT > IDENTIFIER
ULONG > IDENTIFIER
UNCHECKED > IDENTIFIER
UNSAFE > IDENTIFIER
USHORT > IDENTIFIER
USING > IDENTIFIER
VIRTUAL > IDENTIFIER
VOID > IDENTIFIER
VOLATILE > IDENTIFIER
WHILE > IDENTIFIER
