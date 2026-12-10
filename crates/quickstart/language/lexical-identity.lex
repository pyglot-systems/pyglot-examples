# Step 4's lexer: one input that separates rule identity, emitted terminal and skip.
#
# `src/bin/lexical_identity.rs` includes this text and prints one line per emitted
# token; `tests/quickstart_cli.rs` derives its negative dominance fixture by removing
# the `KEYWORD > IDENT` line from this same text, so the negative case cannot silently
# outlive the example it defends.
#
# Fragments are reusable names in their own namespace; they are not tokens.
fragment ALPHA = [A-Za-z_]
fragment ALNUM = [A-Za-z0-9_]

IDENT = ALPHA ALNUM*
KEYWORD = "value"
# Same matched length on `value`: maximal munch cannot decide, so say so.
KEYWORD > IDENT

# Two rules, one emitted parser terminal. `0x1f` is HEX, `42` is DECIMAL, and the
# parser downstream sees NUMBER for both.
DECIMAL = [0-9]+ -> NUMBER
HEX = "0x" [0-9a-fA-F]+ -> NUMBER

# Skip consumes the match and continues scanning: no token, no span, no event.
COMMENT = "#" [^\n]* -> skip
WS = [" " \t \r \n]+ -> skip
