//! Quickstart step 5: build one lexical model three ways and prove the routes agree.
//!
//! `lexer_source::parse` is the authoring route; `LexicalSpec::builder()` is the
//! route for a specification that a *program* produces — a language generator, a
//! migration from another scanner description, or a transform that adds or rewrites
//! rules before any text exists. Both lower into the same `LexicalSpec` model, and
//! `GlobalScannerPlan::build` — `build_default` is its default-limits form — is the
//! single validation point a specification passes through, so the two routes are not
//! two scanners. Neither route spells a rule with a regex: the authored file uses
//! native expressions and the builder is handed the same native expressions as
//! [`RegularExpression`] values, so a rule has one language in this crate rather than
//! two notations that merely look alike. The programmatic route also makes identities
//! explicit rather than derived from declaration syntax: each `emit`/`skip` call
//! returns its `LexicalRuleId`, and dominance is declared between those ids.
//!
//! Four claims are checked here instead of asserted in prose:
//!
//! * **Routes.** The authored lexer file and the builder-built specification
//!   recognize the same input identically. Both express `STRING` and `NUMBER` as
//!   native classes, so the two routes meet at one `Pattern::Regular` lowering rather
//!   than at an interoperability spelling.
//! * **Migration.** `STRING`'s language is checked against streams *recorded* from the
//!   regex route this rule used before native expressions became authoritative (see
//!   [`GOLDEN`]). Evidence recorded from a run is a claim about behaviour; a second
//!   expression that restates the same pattern is not.
//! * **Escape operand.** The native spelling of the escape operand is `[^\n]`, one
//!   scalar narrower than the any-scalar atom `[^]`, and that choice is load-bearing:
//!   the two differ on a quoted string holding a backslash followed by an actual line
//!   feed. Both routes must refuse it, and the wider atom must not, so the equivalence
//!   claim covers the escape operand instead of resting on "both match anything".
//! * **Disposition and failure.** A further input ends with a skipped run directly
//!   adjacent to a character no rule admits. Both plans must stop with the same
//!   `no_token_cause()`, and the located span must name the offending character, not
//!   the position where skipping stopped.
//!
//! Rule identity is deliberately excluded from the compared streams below: the
//! routes assign snapshot-local rule ids independently, and only the emitted terminal
//! stream is a parser-facing contract.

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexError, LexicalSpec, RegularExpression};
use pyglot::pilot::types::{NoTokenCause, TokenSource};
use pyglot::syntax::lexer as lexer_source;

const LEXER: &str = include_str!("../../language/json-like.lex");
const INPUT: &str = r#"{"x": 1}"#;

/// The authored file's `STRING` rule, in the file's own native spelling. It is
/// reproduced here only so this program can assert the file still contains it before
/// substituting the wider variant below; the file is the authority, not this constant.
const AUTHORED_STRING_RULE: &str = r#"STRING = "\"" ([^\" \\] | "\\" [^\n])* "\"""#;
/// The same rule with the any-scalar atom `[^]` as its escape operand: a different
/// language, used here only to show that the authored `[^\n]` was chosen and not
/// inherited. `[^]` is the complement of the empty class over the full scalar space,
/// which is genuinely every Unicode scalar — including the line feed.
const WIDER_STRING_RULE: &str = r#"STRING = "\"" ([^\" \\] | "\\" [^])* "\"""#;
/// A backslash whose escape operand is an actual line feed: the only scalar the two
/// operands disagree about. `[^\n]` refuses it, `[^]` scans all six bytes as a string.
const BACKSLASH_LINE_FEED: &str = "\"a\\\nb\"";
/// Two whitespace scalars in a row, then a character no rule of this language admits.
const FAILURE_INPUT: &str = "{\"x\": 1}  @";

/// Token streams recorded from the regex spelling `/"([^"\\]|\\.)*"/` by running it,
/// before native expressions became the authoritative authoring form. This table is
/// the migration evidence for `STRING`: it says what the rule *did*, independently of
/// the expression that replaced it, so a native spelling that quietly changed the
/// language fails here rather than reading as a plausible rewrite.
///
/// The regex's `.` excludes U+000A and nothing else, which is why the escape operand
/// became `[^\n]`: `\` plus a raw line feed is refused (no tokens at all), while `\`
/// plus carriage return, form feed, U+2028 or U+0085 is accepted. A *bare* line feed
/// inside a string was already accepted by `[^"\\]` and still is — this language is
/// JSON-like, not JSON-conformant, and the last row keeps that visible.
const GOLDEN: &[(&str, &[(&str, &str)])] = &[
    (
        r#""ä" "a\"b" 12 "x""#,
        &[
            ("STRING", "\"ä\""),
            ("STRING", "\"a\\\"b\""),
            ("NUMBER", "12"),
            ("STRING", "\"x\""),
        ],
    ),
    (BACKSLASH_LINE_FEED, &[]),
    ("\"a\\\r\nb\"", &[("STRING", "\"a\\\r\nb\"")]),
    ("\"a\\\u{c}b\"", &[("STRING", "\"a\\\u{c}b\"")]),
    ("\"a\\\u{2028}b\"", &[("STRING", "\"a\\\u{2028}b\"")]),
    ("\"a\nb\"", &[("STRING", "\"a\nb\"")]),
];

/// Recognizes `input` and returns the `(terminal name, lexeme)` stream.
fn scan(plan: &GlobalScannerPlan, input: &str) -> Vec<(String, String)> {
    let mut scanner = GlobalScanner::new(input, plan);
    let mut tokens = Vec::new();
    while let Some(terminal) = scanner.peek() {
        let lexeme = scanner
            .current_lexeme()
            .expect("a peeked token has a lexeme");
        tokens.push((terminal.name().to_string(), lexeme.to_string()));
        scanner.bump();
    }
    tokens
}

/// Recognizes `input` to exhaustion and returns its tokens, why scanning stopped,
/// and the offset it stopped at.
fn scan_to_stop(
    plan: &GlobalScannerPlan,
    input: &str,
) -> (Vec<(String, String)>, NoTokenCause, usize) {
    let mut scanner = GlobalScanner::new(input, plan);
    let mut tokens = Vec::new();
    while let Some(terminal) = scanner.peek() {
        let lexeme = scanner
            .current_lexeme()
            .expect("a peeked token has a lexeme");
        tokens.push((terminal.name().to_string(), lexeme.to_string()));
        scanner.bump();
    }
    (tokens, scanner.no_token_cause(), scanner.offset())
}

/// The `KEYWORD`/`IDENT` competition, with dominance declared only when asked.
///
/// Both specs come from their own builder because a `LexicalRuleId` names a rule in
/// one specification's snapshot: ids are snapshot-local, so one construction's ids
/// say nothing about another's. The core records that as a usage contract rather than
/// an enforced impossibility, so an id carried into another spec stays type-compatible
/// and is not rejected at compile time — it just denotes an unrelated rule.
fn competing_spec(dominance: bool) -> LexicalSpec {
    let mut builder = LexicalSpec::builder();
    let identifier = builder.emit(
        RegularExpression::sequence([
            RegularExpression::character_class([('A', 'Z'), ('a', 'z'), ('_', '_')]),
            RegularExpression::character_class([('A', 'Z'), ('a', 'z'), ('0', '9'), ('_', '_')])
                .zero_or_more(),
        ]),
        "IDENT",
    );
    let keyword = builder.emit_literal("value", "KEYWORD");
    if dominance {
        builder.dominates(keyword, identifier);
    }
    builder.build()
}

/// `STRING` as a value of the native expression model: the authored file's rule,
/// assembled from the same atoms in the same order.
fn string_rule() -> RegularExpression {
    RegularExpression::sequence([
        RegularExpression::literal("\""),
        RegularExpression::alternation([
            RegularExpression::negated_character_class(['"', '\\']),
            RegularExpression::sequence([
                RegularExpression::literal("\\"),
                RegularExpression::negated_character_class(['\n']),
            ]),
        ])
        .zero_or_more(),
        RegularExpression::literal("\""),
    ])
}

/// Builds the specification the authored language corresponds to, in code.
fn programmatic_spec() -> LexicalSpec {
    let mut builder = LexicalSpec::builder();
    builder.emit(string_rule(), "STRING");
    builder.emit(
        RegularExpression::character_class([('0', '9')]).one_or_more(),
        "NUMBER",
    );
    builder.emit_literal("{", "LBRACE");
    builder.emit_literal("}", "RBRACE");
    builder.emit_literal(":", "COLON");
    builder.emit_literal(",", "COMMA");
    builder.skip(RegularExpression::character_class([' ', '\t', '\r', '\n']).one_or_more());
    builder.build()
}

fn main() {
    let authored = lexer_source::parse(LEXER).expect("lexer source compiles");

    // The wider variant is derived from the file's own text line by line, so the
    // demonstration is only evidence about the file if it is the file's rule that gets
    // replaced — and not the copy of that spelling quoted in the file's header comment.
    let rule_lines: Vec<&str> = LEXER
        .lines()
        .filter(|line| line.trim_end() == AUTHORED_STRING_RULE)
        .collect();
    assert_eq!(
        rule_lines.len(),
        1,
        "the authored file must state this native rule exactly once as a rule, found {}",
        rule_lines.len()
    );
    let wider_text: String = LEXER
        .lines()
        .map(|line| {
            if line.trim_end() == AUTHORED_STRING_RULE {
                WIDER_STRING_RULE
            } else {
                line
            }
        })
        .map(|line| format!("{line}\n"))
        .collect();
    let wider = lexer_source::parse(&wider_text).expect("any-scalar spelling of STRING compiles");

    let authored_plan = GlobalScannerPlan::build_default(&authored).expect("scanner compiles");
    let wider_plan = GlobalScannerPlan::build_default(&wider).expect("scanner compiles");
    let programmatic_plan =
        GlobalScannerPlan::build_default(&programmatic_spec()).expect("scanner compiles");

    let from_authored = scan(&authored_plan, INPUT);
    let from_programmatic = scan(&programmatic_plan, INPUT);
    assert_eq!(
        from_authored, from_programmatic,
        "authored lexer source and programmatic construction must recognize one language"
    );
    for (terminal, lexeme) in &from_programmatic {
        println!("{lexeme:?} -> {terminal}");
    }
    println!(
        "authored and programmatic routes agree: {} tokens",
        from_programmatic.len()
    );

    // Every recorded stream must be reproduced by both routes. This is the claim that
    // the native `STRING` recognizes the language its predecessor recognized.
    for (input, expected) in GOLDEN {
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(terminal, lexeme)| (terminal.to_string(), lexeme.to_string()))
            .collect();
        assert_eq!(
            scan(&authored_plan, input),
            expected,
            "the authored native rule no longer recognizes {input:?} as recorded"
        );
        assert_eq!(
            scan(&programmatic_plan, input),
            expected,
            "the programmatic native rule no longer recognizes {input:?} as recorded"
        );
    }
    println!(
        "native string rules reproduce the recorded pre-migration streams: {} inputs, both routes",
        GOLDEN.len()
    );

    // The one input the recorded table exists to pin down is refused, located, and
    // refused identically by both routes; the any-scalar atom must *not* refuse it,
    // which is what makes `[^\n]` a chosen operand rather than a stylistic one.
    let (regex_lf, regex_lf_cause, regex_lf_stop) =
        scan_to_stop(&authored_plan, BACKSLASH_LINE_FEED);
    let (native_lf, native_lf_cause, native_lf_stop) =
        scan_to_stop(&programmatic_plan, BACKSLASH_LINE_FEED);
    assert!(
        regex_lf.is_empty(),
        "the authored rule must refuse a backslash whose operand is a line feed: {regex_lf:?}"
    );
    assert_eq!(
        regex_lf, native_lf,
        "the programmatic rule must refuse exactly what the authored rule refuses"
    );
    assert_eq!(
        format!("{regex_lf_cause:?}"),
        format!("{native_lf_cause:?}"),
        "both routes must classify the refused string as the same kind of no-token cause"
    );
    assert_eq!(
        regex_lf_stop, native_lf_stop,
        "both routes must stop scanning at the same byte on the refused input"
    );
    let NoTokenCause::LexicalFailure { span: Some(span) } = regex_lf_cause else {
        panic!("a refused string must be located, not reported as end of input");
    };
    assert_eq!(
        (span.start, span.end),
        (0, 1),
        "the opening quote is where the refusal is located"
    );
    assert_eq!(
        scan(&wider_plan, BACKSLASH_LINE_FEED),
        vec![("STRING".to_string(), BACKSLASH_LINE_FEED.to_string())],
        "[^] is expected to accept the operand [^\n] refuses; if this fails, the complement \
         semantics this program documents have changed in the scanner"
    );
    println!(
        "a backslash line feed is refused as intended: no token, stop at byte {regex_lf_stop}, failure at byte {}..{}",
        span.start, span.end
    );
    println!(
        "[^] would widen the language: {BACKSLASH_LINE_FEED:?} is one STRING 0..{} under it",
        BACKSLASH_LINE_FEED.len()
    );

    let (regex_tokens, regex_cause, regex_stop) = scan_to_stop(&authored_plan, FAILURE_INPUT);
    let (programmatic_tokens, programmatic_cause, programmatic_stop) =
        scan_to_stop(&programmatic_plan, FAILURE_INPUT);
    assert_eq!(
        regex_tokens, programmatic_tokens,
        "skip runs must be consumed identically by both routes"
    );
    assert_eq!(
        format!("{regex_cause:?}"),
        format!("{programmatic_cause:?}"),
        "both routes must classify the same input as the same kind of no-token cause"
    );
    assert_eq!(
        regex_stop, programmatic_stop,
        "both routes must stop scanning at the same offset"
    );
    let NoTokenCause::LexicalFailure { span: Some(span) } = regex_cause else {
        panic!("a character no rule admits must be located, not reported as end of input");
    };
    let offending = FAILURE_INPUT.len() - 1;
    assert_eq!(
        (span.start, span.end),
        (offending, FAILURE_INPUT.len()),
        "the span must name the offending character, not where skipping stopped"
    );
    println!(
        "skip adjacency and lexical failure agree: {} tokens, stop at byte {regex_stop}, offending byte {}",
        regex_tokens.len(),
        span.start
    );

    // Dominance is the one relation the programmatic route cannot borrow from
    // declaration syntax: `KEYWORD > IDENT` in authored text is `dominates(keyword,
    // ident)` between the ids the builder returned. The pair below is the positive
    // and negative fixture for that relation, so the identity-based claim is not
    // resting on authored syntax alone.
    let error = GlobalScannerPlan::build_default(&competing_spec(false))
        .expect_err("equal-length competition is rejected without dominance");
    assert!(matches!(error, LexError::Conflict(_)), "{error}");
    let declared_plan = GlobalScannerPlan::build_default(&competing_spec(true))
        .expect("dominance resolves the competition");
    println!(
        "dominance declared between rule ids resolves what declaration order cannot: {:?}",
        scan(&declared_plan, "value")
    );
}
