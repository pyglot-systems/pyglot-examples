//! `pyglot-lab grammar-diff` — structural and behavioural comparison of two
//! authored Pyglot grammar definitions.
//!
//! The command compares **snapshots**, never text. Each side is one authored
//! language pair: `NAME.pyglot` plus its sibling `NAME.lex` (the repo's authoring
//! convention). A snapshot is the projection of that pair through the pinned core
//! surfaces: the repo's own Pyglot meta grammars give the authored structure and
//! byte spans, `ParserPlan` gives the executable plan and its structural schema,
//! and `lexer_source::parse` gives the lexical specification (authored rule names
//! through provenance, dispositions, emitted terminals, explicit dominance).
//!
//! ## Definition identity
//!
//! Two definitions are the same definition only when they share an authored name,
//! or when the user said so with `--map OLD_NAME=NEW_NAME`. Identity is never
//! inferred from spelling similarity, declaration order, numeric rule ids, grammar
//! node coordinates, or canonical artifact bytes. Every reported difference names
//! its identity source (`shared_name` or `explicit_map`) so a consumer can see
//! whether the pairing was authored or asserted.
//!
//! ## Witness precedence
//!
//! A structural difference is only a behavioural difference if a synthesized
//! witness shows one. Witnesses are generated deterministically (bounded token
//! enumeration over plain-literal lexemes, increasing token count then byte order)
//! and are evaluated through a fixed precedence ladder; the first decisive
//! observation wins:
//!
//! 1. a side whose plan or scanner is unavailable cannot be probed → `inconclusive`;
//! 2. token streams differ → `lexical_disagreement`;
//! 3. both accept: equal observation sequences → `agree`, otherwise
//!    `both_accept_structure_differs`;
//! 4. both reject: equal `(kind, span, expected)` → `agree`, otherwise
//!    `both_reject_differing_diagnostics`;
//! 5. one side accepts → `old_only` (accepted by OLD only) or `new_only`.
//!
//! Reaching the enumeration bound without a discriminator is reported as
//! `inconclusive` **with the bound stated in the same object**, never silently.
//! Synthesized witnesses are sound-but-incomplete evidence: a pattern that is not
//! a plain literal contributes no lexeme, so absence of a witness is not evidence
//! of equality. That non-claim is carried in the report.
//!
//! ## Commit-1 limitations carried in the report
//!
//! * `lexical_definitions_not_compared` — reusable named lexical definitions
//!   (`fragment`) are inventoried but not compared, and lexical rule identity uses
//!   authored provenance because `LexicalRuleId` is snapshot-local and is never
//!   emitted in output.
//! * `authored_roles_unavailable` — the role section is always empty at pinned
//!   core `ad351a40`, because the repo's meta grammars have no `@role` syntax; an
//!   `@`-annotated authored grammar therefore fails meta parsing and its snapshot
//!   is withheld with a named reason. Re-check at re-pin.

// snapshot projection and comparison in snapshot.rs
pub mod snapshot;
