//! Concise-authoring acceptance example: mini script.
//!
//! One combined source (`grammars/mini-script-combined.pyglot`) authors a whole
//! small language in the concise surface: bare quoted literal declarations
//! grouped into generic named groups, group-to-rule dominance, fragments with a
//! counted repeat, one skip rule, and a parser section whose quoted literals link
//! to the terminals those groups emit and whose occurrences carry authored roles.
//! There is no named terminal vocabulary to maintain and no split `.pyglot` /
//! `.lex` pair.
//!
//! The witnesses below are the ones a language author actually needs from that
//! surface, not just "it compiles": the emitted terminal identities and their
//! spans, how the keyword boundary is decided, what the counted repeat refuses,
//! a located rejection with its expectation set, that skipped trivia never
//! reaches the token stream, and a role-qualified capture that separates two
//! children of one rule which share a terminal identity.
//!
//! Every route here is the ordinary consumer route: the one-call text product
//! `TextLanguage::build` for recognition, `TextLanguage::build_with` when the
//! authored role projection is wanted, and the lab corpus runner for the
//! command-line route.

use pyglot::lexer::GlobalScanner;
use pyglot::parser::ParseFailureKind;
use pyglot::pilot::types::TokenSource;
use pyglot::structural::{compile_query, query, StructuralDocument, StructuralPlan};
use pyglot::syntax::environment::{BuildOptions, TextLanguage};
use std::process::Command;

const MINI_SCRIPT: &str = include_str!("../grammars/mini-script-combined.pyglot");

/// One scan of `input` through the product's already-validated scanner plan:
/// emitted terminal identity, lexeme and half-open byte span, in stream order.
/// Skipped trivia is visible only as the gaps between these spans.
fn scan(text: &TextLanguage, input: &str) -> Vec<(String, String, (usize, usize))> {
    let mut scanner = GlobalScanner::new(input, text.scanner_plan());
    let mut tokens = Vec::new();
    while let Some(token) = scanner.peek() {
        let span = scanner
            .token_span()
            .map(|span| (span.start, span.end))
            .expect("a scanned token carries its target span");
        tokens.push((
            token.name().to_owned(),
            scanner.current_lexeme().expect("lexeme").to_owned(),
            span,
        ));
        scanner.bump();
    }
    tokens
}

/// Recognition evidence for a refused input: failure category plus the located
/// byte range and the name-only expectation view, as one comparable value.
fn refusal(
    text: &TextLanguage,
    input: &str,
) -> (ParseFailureKind, Option<(usize, usize)>, Vec<String>) {
    let failure = text.recognize(input).expect_err("input is refused");
    (
        failure.kind,
        failure.span.map(|span| (span.start, span.end)),
        failure.expected,
    )
}

/// The one-call route recognises a program, and the skip rule — not a general
/// "ignore whitespace" default — is what makes the layout invisible. The skip
/// class is exactly space, tab, CR and LF: a byte outside it is a lexical
/// failure at that byte rather than something the scanner walks past.
#[test]
fn one_call_build_recognizes_a_program_with_every_skipped_layout() {
    let text = TextLanguage::build(MINI_SCRIPT).expect("one call compiles the description");
    // The default build stays recognition-only: no authored role projection, so
    // role-qualified capture has to be asked for by name (see the role test).
    assert!(text.parser().authored_roles().is_none());

    text.recognize("let threshold = 42;\nlet accent = #1a2b3c;\treturn accent;")
        .expect("newline, tab and space separated statements parse");
    text.recognize("let x = 42;\r\nreturn x;\r\n")
        .expect("CRLF and a trailing skip run are trivia, not tokens");
    text.recognize("let x=42;return x;")
        .expect("the layout is optional: no rule requires whitespace");
    // `Program = Statement*` admits the empty input through the authored
    // repetition, not through a special case in the product.
    text.recognize("").expect("zero statements is a program");

    assert_eq!(
        refusal(&text, "let x = 42 !"),
        (ParseFailureKind::LexicalFailure, Some((11, 12)), Vec::new()),
        "an unskippable byte is refused at that byte, with no action expectation"
    );
}

/// Bare literal declarations and group members emit their own decoded spelling
/// as the terminal identity, and each keeps its own rule and span. This is the
/// identity a consumer sees; nothing here had to be named `KW_LET` or `LBRACE`.
#[test]
fn bare_literals_and_groups_own_their_emitted_terminal_identities() {
    let text = TextLanguage::build(MINI_SCRIPT).expect("builds");
    assert_eq!(
        scan(&text, "let x = 42;"),
        vec![
            ("let".to_owned(), "let".to_owned(), (0, 3)),
            ("NAME".to_owned(), "x".to_owned(), (4, 5)),
            ("=".to_owned(), "=".to_owned(), (6, 7)),
            ("NUMBER".to_owned(), "42".to_owned(), (8, 10)),
            (";".to_owned(), ";".to_owned(), (10, 11)),
        ]
    );

    // Skip evidence: no whitespace token appears anywhere, and each gap between
    // consecutive spans is exactly the consumed skip run.
    let layout = "let\tx\t=\t42 ;\nreturn x;";
    let tokens = scan(&text, layout);
    assert_eq!(
        tokens
            .iter()
            .map(|(name, _, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["let", "NAME", "=", "NUMBER", ";", "return", "NAME", ";"],
        "the skipped class contributes no token at all"
    );
    assert_eq!(tokens[0].2, (0, 3));
    assert_eq!(
        tokens[1].2,
        (4, 5),
        "the tab is skipped, not lexed as a token"
    );
    assert_eq!(tokens[4].2, (11, 12), "the space before `;` is skipped");
    assert_eq!(tokens[5].2, (13, 19), "the newline is skipped");

    // The role of `WS` as trivia is visible in the token stream, not in the
    // grammar: the same bytes with the skip run removed still parse.
    text.recognize(layout).expect("the layout program parses");
}

/// `Reserved > NAME` decides the keyword boundary by arbitration between two
/// rules over the same bytes. It is not a text predicate on a `NAME` payload:
/// a `let` in a name position is the literal terminal `let`, and the parser
/// refuses it there because it needs `NAME`.
#[test]
fn group_dominance_decides_the_keyword_boundary() {
    let text = TextLanguage::build(MINI_SCRIPT).expect("builds");
    assert_eq!(
        scan(&text, "let"),
        vec![("let".to_owned(), "let".to_owned(), (0, 3))],
        "a lone keyword spelling is the literal terminal, not a NAME"
    );
    assert_eq!(
        scan(&text, "letx"),
        vec![("NAME".to_owned(), "letx".to_owned(), (0, 4))],
        "maximal munch still wins: dominance arbitrates equal spans, it does not truncate NAME"
    );
    assert_eq!(
        scan(&text, "letx = 1;"),
        vec![
            ("NAME".to_owned(), "letx".to_owned(), (0, 4)),
            ("=".to_owned(), "=".to_owned(), (5, 6)),
            ("NUMBER".to_owned(), "1".to_owned(), (7, 8)),
            (";".to_owned(), ";".to_owned(), (8, 9)),
        ]
    );

    assert_eq!(
        refusal(&text, "let let = 1;"),
        (
            ParseFailureKind::UnexpectedToken,
            Some((4, 7)),
            vec!["NAME".to_owned()]
        ),
        "the reserved word occupies the name slot as the literal terminal `let`"
    );
    assert_eq!(
        refusal(&text, "return return;"),
        (
            ParseFailureKind::UnexpectedToken,
            Some((7, 13)),
            vec!["NAME".to_owned()]
        ),
        "and the same holds for the other group member"
    );
}

/// `COLOR = "#" HEX{6}` bounds exactly one primary, so six hex digits is the
/// whole token: five digits leave no token at that byte at all (there is no
/// rule for a lone `#`), and a seventh digit is a separate `NAME` that the
/// parser then refuses where it wants `;`.
#[test]
fn counted_repeat_admits_exactly_six_hex_digits() {
    let text = TextLanguage::build(MINI_SCRIPT).expect("builds");
    assert_eq!(
        scan(&text, "#a1b2c3"),
        vec![("COLOR".to_owned(), "#a1b2c3".to_owned(), (0, 7))]
    );
    assert_eq!(
        scan(&text, "#A1B2C3"),
        vec![("COLOR".to_owned(), "#A1B2C3".to_owned(), (0, 7))],
        "the fragment class, not a lowercasing rule, admits both hex cases"
    );
    assert_eq!(
        scan(&text, "#a1b2c3d"),
        vec![
            ("COLOR".to_owned(), "#a1b2c3".to_owned(), (0, 7)),
            ("NAME".to_owned(), "d".to_owned(), (7, 8)),
        ],
        "the count stops the token; it does not swallow the seventh digit"
    );

    text.recognize("let accent = #1a2b3c;")
        .expect("six hex digits is a value");
    assert_eq!(
        refusal(&text, "let x = #a1b2c;"),
        (ParseFailureKind::LexicalFailure, Some((8, 9)), Vec::new()),
        "five hex digits is not a shorter colour token: nothing matches at `#`"
    );
    assert_eq!(
        refusal(&text, "let x = #a1b2c3d;"),
        (
            ParseFailureKind::UnexpectedToken,
            Some((15, 16)),
            vec![";".to_owned()]
        ),
        "the seventh digit became a separate token the statement cannot use"
    );
}

/// A concise vocabulary does not weaken the diagnostic: the refusal carries the
/// failing token's byte range and the terminal identities the parser wanted
/// there, named in vocabulary order. The expected set names the emitted
/// terminals — including the punctuation identities `;` produced by a group
/// member — exactly as authored.
#[test]
fn refusals_report_the_byte_and_the_expected_terminal_identities() {
    let text = TextLanguage::build(MINI_SCRIPT).expect("builds");
    let failure = text
        .recognize("let x = ;")
        .expect_err("a statement needs a value");
    assert_eq!(failure.kind, ParseFailureKind::UnexpectedToken);
    assert_eq!(
        failure.span.map(|span| (span.start, span.end)),
        Some((8, 9))
    );
    assert_eq!(failure.expected, ["COLOR", "NUMBER"]);

    let failure = text
        .recognize("return x")
        .expect_err("the statement is incomplete");
    assert_eq!(failure.kind, ParseFailureKind::EarlyEof);
    assert_eq!(
        failure.span.map(|span| (span.start, span.end)),
        Some((8, 8)),
        "end of input is a zero-width coordinate, not a token"
    );
    assert_eq!(
        failure.expected,
        [";"],
        "the expectation names the terminal a group member emits"
    );
}

/// What the authored roles are for: `Statement` has two `NAME` children in
/// different alternatives, so a positional child pattern cannot say which one a
/// consumer means. `@name`, `@value` and `@result` make that askable, and the
/// one-call `build_with` is what puts the projection inside the plan.
#[test]
fn authored_roles_separate_slots_that_share_a_terminal_identity() {
    let text = TextLanguage::build_with(
        MINI_SCRIPT,
        BuildOptions {
            authored_roles: true,
            ..BuildOptions::default()
        },
    )
    .expect("the opt-in build embeds the authored role projection");
    assert!(text.parser().authored_roles().is_some());

    let structural = StructuralPlan::new(text.parser());
    let source = "let x = 42;\nlet accent = #1a2b3c;\nreturn x;";
    let document = StructuralDocument::parse(&structural, text.scanner_plan(), source.to_owned())
        .expect("the same description drives structural observation");

    let capture = |query_source: &str| -> Vec<Vec<String>> {
        let pattern = compile_query(query_source).expect("query syntax");
        let prepared = structural.prepare_query(&pattern).expect("query prepares");
        query(document.tree(), &prepared)
            .expect("matching runs")
            .into_iter()
            .map(|matched| {
                matched
                    .captures
                    .iter()
                    .map(|(name, node)| format!("{name}={}", document.text(*node).unwrap_or("")))
                    .collect()
            })
            .collect()
    };

    // Positional form: every NAME child of every statement, all three slots.
    assert_eq!(
        capture("(Statement (NAME) @any)"),
        vec![
            vec!["any=x".to_owned()],
            vec!["any=accent".to_owned()],
            vec!["any=x".to_owned()]
        ]
    );
    // Role form: the bound name only, in source order.
    assert_eq!(
        capture("(Statement name: (NAME) @bound)"),
        vec![vec!["bound=x".to_owned()], vec!["bound=accent".to_owned()]]
    );
    // …and the returned name only.
    assert_eq!(
        capture("(Statement result: (NAME) @returned)"),
        [vec!["returned=x".to_owned()]]
    );
    // `@value` labels the `Value` component, so the assigned value is captured
    // as one unit whichever alternative matched, with its own span.
    assert_eq!(
        capture("(Statement name: (NAME) @bound value: (Value) @value)"),
        vec![
            vec!["bound=x".to_owned(), "value=42".to_owned()],
            vec!["bound=accent".to_owned(), "value=#1a2b3c".to_owned()]
        ]
    );
    let value_capture = {
        let pattern = compile_query("(Statement value: (Value) @value)").expect("query syntax");
        let prepared = structural.prepare_query(&pattern).expect("query prepares");
        let matched = query(document.tree(), &prepared).expect("matching runs");
        matched[0]
            .captures
            .iter()
            .map(|(_, node)| {
                document
                    .tree()
                    .node(*node)
                    .and_then(|node| node.span())
                    .map(|span| (span.start, span.end))
                    .expect("component capture carries its span")
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        value_capture[0],
        (8, 10),
        "the value capture is the `42` slot, not the statement"
    );

    // A role name is scoped to its owning component, so asking a component for a
    // role it never authored is a refusal rather than a silent empty match —
    // and so is the same query against the recognition-only build.
    let unknown_owner = compile_query("(Program name: (NAME) @n)").expect("query syntax");
    assert_eq!(
        structural
            .prepare_query(&unknown_owner)
            .expect_err("Program authors no roles")
            .to_string(),
        "unknown authored role \"name\" for component \"Program\""
    );
    let recognition_only_product =
        TextLanguage::build(MINI_SCRIPT).expect("recognition-only build");
    let recognition_only = StructuralPlan::new(recognition_only_product.parser());
    let role_query = compile_query("(Statement name: (NAME) @bound)").expect("query syntax");
    assert_eq!(
        recognition_only
            .prepare_query(&role_query)
            .expect_err("a plan without the projection cannot resolve a role field")
            .to_string(),
        "unknown authored role \"name\" for component \"Statement\""
    );
}

/// The same description is also usable through the lab's command-line route with
/// no lexer argument: one combined file, three refusals with their located
/// categories, all through `corpus mini-script-corpus.json`.
#[test]
fn corpus_runner_drives_the_bare_literal_description() {
    let output = Command::new(env!("CARGO_BIN_EXE_pyglot-lab"))
        .args(["corpus", "mini-script-corpus.json", "--format", "json"])
        .output()
        .expect("run pyglot-lab corpus");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("protocol-1 corpus JSON");
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["failed"], 0, "{report}");
    assert_eq!(report["passed"], 5);
    let case = |name: &str| {
        report["cases"]
            .as_array()
            .expect("case rows")
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("case {name:?} missing from {report}"))
            .clone()
    };
    let span = |name: &str| {
        let row = case(name);
        (
            row["span"]["start"].as_u64().unwrap(),
            row["span"]["end"].as_u64().unwrap(),
        )
    };
    assert_eq!(case("program")["accepted"], true);
    assert_eq!(
        (
            case("missing-value")["failure_kind"].as_str(),
            span("missing-value")
        ),
        (Some("unexpected_token"), (8, 9))
    );
    assert_eq!(
        (
            case("short-color")["failure_kind"].as_str(),
            span("short-color")
        ),
        (Some("lexical_failure"), (8, 9))
    );
    assert_eq!(
        (
            case("keyword-in-name-slot")["failure_kind"].as_str(),
            span("keyword-in-name-slot")
        ),
        (Some("unexpected_token"), (4, 7))
    );
    assert_eq!(
        (
            case("incomplete-return")["failure_kind"].as_str(),
            span("incomplete-return")
        ),
        (Some("early_eof"), (8, 8))
    );
}
