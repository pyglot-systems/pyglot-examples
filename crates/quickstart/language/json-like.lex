# Lexical definitions for the quickstart language.
#
# Rule identity and emitted terminal are separate concerns. Each rule below
# omits the `-> TERMINAL` disposition because its own name is the terminal it
# emits; `crates/calculator/grammars/tokens.lex` shows the explicit form, and
# `src/bin/lexical_identity.rs` shows two rules emitting one terminal.
#
# `STRING` is the one rule of this language whose shape is worth explaining,
# because native expressions are how this file is authored and the obvious
# spelling of its escape operand is wrong:
#
#     STRING = "\"" ([^\" \\] | "\\" [^\n])* "\""
#
# That is a quoted `"`, then a repetition of either a scalar that is neither `"`
# nor `\`, or a `\` followed by any scalar except the line feed, then a closing
# `"`. The operand is `[^\n]` — the complement of one scalar — and not the
# any-scalar atom `[^]`, because the escape operand of this rule is meant to be a
# scalar the language permits after a backslash, and a raw line feed is not one:
# `"a\` followed by an actual U+000A is refused here, while `[^]` would accept it
# as part of the string. `^` complements a class over the full scalar space, so
# `[^\n]` is every scalar but U+000A and `[^]` really is every scalar; the two
# differ on that single input, nothing else in this neighbourhood. Step 5
# (`src/bin/programmatic_spec.rs`) asserts the refusal, asserts what `[^]` would
# have accepted, and checks the rule against streams recorded from the pre/native
# route it replaced. `WS` below shows the other deliberate choice: the four JSON
# whitespace scalars written out rather than a shorthand that would also accept
# Unicode separators this language does not admit.
#
# Class members are single scalars, written as escapes: `\"` is the quotation mark
# and `\\` is the backslash. A bare `"` cannot stand in a class, because inside
# `[...]` a `"` opens a *quoted literal element* — the author reads a class member,
# the parser reads an opening delimiter, and the class then runs past the end of the
# line. A member can also be written as one of those literals, so `"\\"` denotes the
# same scalar as `\\`; the escape spelling is what this repository uses, so a class
# reads as a list of scalars and one language is written one way in every `.lex` file.
# Whitespace between class members is a separator, not a member, so a class that must
# match a space writes it as a literal: `WS` below is `[" " \t \r \n]`, and `[ \t \r \n]`
# would be the same class with its space quietly missing. That is a narrowing no error
# reports — the class still parses, and the language it accepts is just smaller — which
# is why the space is written out even where it looks redundant.
STRING = "\"" ([^\" \\] | "\\" [^\n])* "\""
NUMBER = [0-9]+
LBRACE = "{"
RBRACE = "}"
COLON = ":"
COMMA = ","
# The four JSON whitespace scalars, written out one by one. Any shorthand for
# "whitespace" is a different language here: it also accepts Unicode separators
# this language does not admit.
WS = [" " \t \r \n]+ -> skip
