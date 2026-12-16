//! Executable evidence for the quickstart binaries.
//!
//! The first group of tests pins the exact stdout of each documented step, so a
//! change in scanner selection, structural capture text, rejection reporting or
//! lexical identity surfaces here as a failing assertion instead of as
//! documentation that quietly stops being true.
//!
//! The rest guard the crate's own claims about itself. The quickstart binaries
//! reach the same lexical model by two documented routes: `scan_and_parse` and
//! `structural_query` build from authored text (`ParserPlan::build` plus
//! `lexer_source::parse`), while `programmatic_spec` builds the same `LexicalSpec`
//! through `LexicalSpec::builder()`. Both routes speak native lexical expressions:
//! the authored files are the authority for the language, and the builder is handed
//! the same expressions as values rather than a regex spelling of them, so no rule in
//! this crate has two notations that merely look alike. The claims are
//! revision-independent by construction: they compare the crate's own files against
//! each other, not against any other repository's documentation.

use std::process::Command;

use pyglot::lexer::{GlobalScanner, GlobalScannerPlan, LexError};
use pyglot::pilot::types::TokenSource;
use pyglot::syntax::lexer as lexer_source;

const GRAMMAR_FILE: &str = include_str!("../language/json-like.pyglot");
const LEXER_FILE: &str = include_str!("../language/json-like.lex");
const IDENTITY_LEXER_FILE: &str = include_str!("../language/lexical-identity.lex");
const SCAN_AND_PARSE_SOURCE: &str = include_str!("../src/bin/scan_and_parse.rs");
const STRUCTURAL_QUERY_SOURCE: &str = include_str!("../src/bin/structural_query.rs");

/// Runs a quickstart binary and requires a clean exit, so a panic or a rejected
/// input cannot be mistaken for the documented output.
fn stdout(program: &str) -> String {
    let exe = match program {
        "scan_and_parse" => env!("CARGO_BIN_EXE_scan_and_parse"),
        "structural_query" => env!("CARGO_BIN_EXE_structural_query"),
        "authored_files" => env!("CARGO_BIN_EXE_authored_files"),
        "lexical_identity" => env!("CARGO_BIN_EXE_lexical_identity"),
        "programmatic_spec" => env!("CARGO_BIN_EXE_programmatic_spec"),
        other => panic!("no such quickstart binary: {other}"),
    };
    let output = Command::new(exe).output().expect("quickstart binary runs");
    assert!(
        output.status.success(),
        "{program} exited with {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("quickstart output is UTF-8")
}

/// The `r#"…"#` body that `marker` introduces, so a binary's inline text can be
/// compared against the file that carries the same rules.
fn raw_string_body(source: &str, marker: &str) -> String {
    let start = source
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker:?} in the binary source"));
    let body = &source[start + marker.len()..];
    let end = body
        .find("\"#")
        .unwrap_or_else(|| panic!("unterminated raw string after {marker:?}"));
    body[..end].to_string()
}

/// The meaningful lines of a grammar or lexer description: authored files carry the
/// comments and the indentation, the inline blocks inside binaries carry the rules.
fn rules(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

#[test]
fn scan_and_parse_accepts_the_quickstart_input() {
    assert_eq!(stdout("scan_and_parse"), "accepted {\"x\": 1}\n");
}

#[test]
fn structural_query_captures_the_member_key_and_value() {
    assert_eq!(stdout("structural_query"), "key: \"x\"\nvalue: 1\n");
}

/// The two `…: }` inputs differ only in whether the key is ASCII, which is what makes
/// the pair load-bearing: the offending `}` sits at byte 7..8 and not at 6..7, so
/// "spans are UTF-8 byte offsets, not character counts" is asserted here rather than
/// merely claimed by the documentation.
#[test]
fn authored_files_accept_the_language_and_locate_every_rejection() {
    assert_eq!(
        stdout("authored_files"),
        concat!(
            "accepted {\"a\": 1, \"b\": 2}\n",
            "accepted {}\n",
            "rejected {\"a\": }: UnexpectedToken at bytes 6..7; expected [\"NUMBER\"]\n",
            "rejected {\"\u{e4}\": }: UnexpectedToken at bytes 7..8; expected [\"NUMBER\"]\n",
            "rejected {\"a\": 1,, \"b\": 2}: UnexpectedToken at bytes 8..9; expected [\"STRING\"]\n",
            "accepted {\"\u{e4}\": 1}\n",
            "rejected {\"a\": 1} @ trailing: LexicalFailure at bytes 9..10; expected []\n",
        )
    );
}

#[test]
fn lexical_identity_separates_rule_identity_from_emitted_terminal() {
    let output = stdout("lexical_identity");
    assert_eq!(
        output,
        concat!(
            "\"value\"  rule KEYWORD  -> terminal KEYWORD\n",
            "\"x1\"     rule IDENT    -> terminal IDENT\n",
            "\"42\"     rule DECIMAL  -> terminal NUMBER\n",
            "\"0x1f\"   rule HEX      -> terminal NUMBER\n",
        )
    );
    // The comment and both whitespace runs are skipped: four tokens, no gaps.
    assert_eq!(output.lines().count(), 4);
}

/// The programmatic `LexicalSpec::builder()` route must recognize exactly what the
/// authored lexer source recognizes, or the claim that both routes lower into one
/// model and pass one validation point would be false. The binary also proves the
/// authored file's `STRING` rule against the streams its pre-native spelling was
/// recorded producing, requires both routes to refuse a backslash whose operand is a
/// line feed while the any-scalar atom accepts it, requires both routes to classify a
/// skip-adjacent lexical failure identically, and shows dominance declared between
/// rule ids. A clean exit plus this exact stream is the evidence for all five.
#[test]
fn programmatic_construction_recognizes_the_authored_language() {
    // Raw string: the second line is the `Debug` rendering of the `"x"` lexeme, so
    // it legitimately contains both quotes and backslashes.
    let expected = r#""{" -> LBRACE
"\"x\"" -> STRING
":" -> COLON
"1" -> NUMBER
"}" -> RBRACE
authored and programmatic routes agree: 5 tokens
native string rules reproduce the recorded pre-migration streams: 6 inputs, both routes
a backslash line feed is refused as intended: no token, stop at byte 0, failure at byte 0..1
[^] would widen the language: "\"a\\\nb\"" is one STRING 0..6 under it
skip adjacency and lexical failure agree: 5 tokens, stop at byte 8, offending byte 10
dominance declared between rule ids resolves what declaration order cannot: [("KEYWORD", "value")]
"#;
    assert_eq!(stdout("programmatic_spec"), expected);
}

/// The `KEYWORD > IDENT` declaration in `language/lexical-identity.lex` is
/// load-bearing.
///
/// Both rules match exactly five bytes of `value`, so maximal munch cannot select one
/// and static validation must reject the specification rather than resolve the
/// competition by declaration order. The fixture is *derived* by removing the
/// dominance line from the text the example scans with — and asserting the line was
/// there to remove — so this test cannot silently outlive the example it defends.
#[test]
fn equal_length_competition_is_rejected_without_explicit_dominance() {
    const DOMINANCE: &str = "KEYWORD > IDENT";
    let declared = IDENTITY_LEXER_FILE
        .lines()
        .filter(|line| line.trim() == DOMINANCE)
        .count();
    assert_eq!(
        declared, 1,
        "the step 4 example no longer declares the dominance this test negates"
    );
    let without_dominance: String = IDENTITY_LEXER_FILE
        .lines()
        .filter(|line| line.trim() != DOMINANCE)
        .map(|line| format!("{line}\n"))
        .collect();

    let spec = lexer_source::parse(&without_dominance).expect("lexer source compiles");
    let error = GlobalScannerPlan::build_default(&spec).expect_err("competition is rejected");
    assert!(matches!(error, LexError::Conflict(_)), "{error}");
    assert!(
        error.to_string().to_lowercase().contains("conflict"),
        "{error}"
    );
}

/// The escape operand of `STRING` excludes the line feed, and that is a decision
/// rather than a default.
///
/// `[^\n]` is the complement of one scalar and `[^]` the complement of no scalar at
/// all, so the two differ on exactly one input shape: a quoted string whose escape
/// operand is an actual U+000A. The authored file chose `[\n]` because that is what
/// the whole-rule regex this rule replaced accepted — `.` excludes U+000A and nothing
/// else, which the recorded streams in `programmatic_spec` document — and this test
/// substitutes the two operands into the shipped file itself, so the claim is about the
/// authored rule rather than about a copy of it.
#[test]
fn the_string_escape_operand_excludes_the_line_feed() {
    const DISCRIMINATOR: &str = "\"a\\\nb\"";

    let plan_from = |text: &str| {
        let spec = lexer_source::parse(text).expect("lexer source compiles");
        GlobalScannerPlan::build_default(&spec).expect("scanner compiles")
    };
    let scan = |plan: &GlobalScannerPlan, input: &str| -> Vec<(String, String)> {
        let mut scanner = GlobalScanner::new(input, plan);
        let mut tokens = Vec::new();
        while let Some(terminal) = scanner.peek() {
            tokens.push((
                terminal.name().to_string(),
                scanner.current_lexeme().expect("lexeme").to_string(),
            ));
            scanner.bump();
        }
        tokens
    };

    // The authored file is taken as shipped; the variant swaps only the escape operand
    // on the rule line, so the comparison is of two operands and not of two files.
    let wider_text: String = LEXER_FILE
        .lines()
        .map(|line| {
            if line.starts_with("STRING = ") {
                line.replace("[^\\n]", "[^]")
            } else {
                line.to_string()
            }
        })
        .map(|line| format!("{line}\n"))
        .collect();
    assert_ne!(
        wider_text, LEXER_FILE,
        "the authored STRING rule no longer excludes one scalar in its escape operand, \
         so the operand this test contrasts is no longer the one the file uses"
    );

    let authored = plan_from(LEXER_FILE);
    let wider = plan_from(&wider_text);
    let one_string = |input: &str| vec![("STRING".to_string(), input.to_string())];

    assert!(
        scan(&authored, DISCRIMINATOR).is_empty(),
        "the authored rule must refuse a backslash whose operand is a line feed"
    );
    assert_eq!(
        scan(&wider, DISCRIMINATOR),
        one_string(DISCRIMINATOR),
        "`[^]` must accept the operand `[\n]` refuses, or the two operands are no longer distinguishable"
    );

    // The scalars a default `.` did match must behave identically under both operands,
    // including the Unicode line separators a "line" intuition would wrongly exclude.
    for escape in ['\r', '\u{c}', '\u{2028}', '\u{85}', '\\', 'x'] {
        let input = format!("\"a\\{escape}b\"");
        assert_eq!(
            scan(&authored, &input),
            scan(&wider, &input),
            "the two escape operands must agree on {escape:?}"
        );
        assert_eq!(
            scan(&authored, &input),
            one_string(&input),
            "escaped {escape:?} must scan"
        );
    }
    // A bare line feed inside a string is a different matter and both accept it: this
    // language is JSON-like, and the recorded streams say so.
    let bare = "\"a\nb\"";
    assert_eq!(scan(&authored, bare), one_string(bare));
    assert_eq!(scan(&wider, bare), one_string(bare));
}

/// The inline grammar and lexer blocks in `scan_and_parse.rs` and
/// `structural_query.rs` are the same language the authored files describe, and that
/// is a claim about three copies of one rule set. Each line must agree apart from the
/// comments and indentation the files add; if a rule changes in one place only, this
/// fails instead of leaving three languages that merely look alike.
#[test]
fn inline_blocks_and_authored_files_describe_one_language() {
    for (source, label) in [
        (SCAN_AND_PARSE_SOURCE, "scan_and_parse.rs"),
        (STRUCTURAL_QUERY_SOURCE, "structural_query.rs"),
    ] {
        let grammar = raw_string_body(source, "let grammar = r#\"");
        let lexer = raw_string_body(source, "let lexer = r#\"");
        assert_eq!(
            rules(&grammar),
            rules(GRAMMAR_FILE),
            "{label} no longer holds the grammar that language/json-like.pyglot describes"
        );
        assert_eq!(
            rules(&lexer),
            rules(LEXER_FILE),
            "{label} no longer holds the lexer that language/json-like.lex describes"
        );
    }
}
