# Identifier boundaries follow Unicode XID, so this language accepts the same
# identifier spellings in Greek, Cyrillic, Han and other scripts without
# declaring a script-specific charset. Membership is decided per Unicode scalar
# value on the raw bytes: no NFC/NFD normalization and no case folding happens
# here, so "é" precomposed and "e" + U+0301 are two different spellings that
# both lex legally but never compare equal implicitly.
#
# The underscore policy is explicit: allow it at either identifier position.
# A leading combining mark is therefore not a legal start, which is exactly the
# distinction the paired fixture pins: it is a lexical boundary decision here,
# not a bidi, script or text-security claim.
# Gap, not a preference: `\p{XID_Start}`/`\p{XID_Continue}` need a property class that native
# expressions do not have yet, and enumerating scripts by hand would change the language.
IDENT = /[_\p{XID_Start}][_\p{XID_Continue}]*/ -> IDENT
EQUALS = "=" -> EQUALS
# This deliberately small quoted-string token permits escapes but not raw control characters.
# Excluding the C0 range keeps an unterminated string from silently swallowing
# the rest of a line, so a missing closing quote still yields a diagnosable
# lexical failure at a bounded position rather than a parse failure far away.
# The string body is kept byte-for-byte: escapes are not decoded and supplementary
# scalars (emoji sequences) are stored as authored, so later span reporting can
# remain exact.
# Gap, not a preference: the C0 exclusion needs `\x00-\x1F`, for which native expressions have
# no scalar escape yet. `[^\" \\ \n \r]` is a different language, not a narrower spelling.
STRING = /"([^"\\\x00-\x1F]|\\.)*"/ -> STRING
# Whitespace is skipped, never repositioned: CRLF remains two bytes in the
# target input, so every reported span stays a byte offset into the untouched
# source rather than a line/column or post-normalization coordinate.
WHITESPACE = [" " \t \r \n]+ -> skip
