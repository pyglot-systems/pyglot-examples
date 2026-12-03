// End-to-end pins for the Unicode source-fidelity chapter. These drive the real
// CLI rather than library internals because the chapter's promise is about what
// a user observes: the accepted/rejected decision, and the byte spans reported
// for the untouched input file. Fixture paths are relative to the crate because
// the tutorial documents exactly these commands.
use std::process::{Command, Output};

const GRAMMAR: &str = "grammars/unicode-assignment.pyglot";
const LEXER: &str = "grammars/unicode-assignment.lex";
const VALID: &str = "fixtures/unicode/valid-source.pg";
const INVALID_START: &str = "fixtures/unicode/invalid-leading-combining.pg";
// The captures name the two Unicode-bearing positions separately on purpose:
// these are query-level bindings, not authored grammar roles (this grammar has no
// role annotations), and their names remain distinct from the nodes' byte spans.
const QUERY: &str = "(component:Assignment (terminal:IDENT) @name (terminal:STRING) @value)";

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pyglot-lab"))
        .args(args)
        .output()
        .expect("run pyglot-lab")
}

#[test]
fn unicode_assignment_grammar_recognizes_source_without_normalizing_it() {
    let output = run(&["parse", GRAMMAR, "--lexer", LEXER, "--input", VALID]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("CLI output is UTF-8");
    assert!(stdout.contains("terminal IDENT bytes 72..75"), "{stdout}");
    assert!(stdout.contains("terminal STRING bytes 78..83"), "{stdout}");
    assert!(stdout.contains("terminal STRING bytes 91..121"), "{stdout}");
    assert!(stdout.ends_with("accepted\n"));

    let source = include_str!("../fixtures/unicode/valid-source.pg");
    for (start, end, spelling) in [(62, 64, "é"), (72, 75, "é"), (84, 88, "name")] {
        assert_eq!(&source[start..end], spelling, "spans are UTF-8 byte ranges");
    }
}

#[test]
fn structural_search_returns_exact_utf8_capture_spans() {
    let output = run(&[
        "search",
        "--grammar",
        GRAMMAR,
        "--lexer",
        LEXER,
        "--query",
        QUERY,
        "--input",
        VALID,
        "--format",
        "text",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("CLI output is UTF-8");
    assert!(
        stdout.contains("valid-source.pg:0..17 Assignment"),
        "{stdout}"
    );
    assert!(
        stdout.contains("valid-source.pg:72..83 Assignment"),
        "{stdout}"
    );
    assert!(
        stdout.contains("valid-source.pg:84..121 Assignment"),
        "{stdout}"
    );
    assert!(stdout.contains("@name bytes 0..6 = 变量"), "{stdout}");
    assert!(stdout.contains("@value bytes 9..17 = \"你好\""), "{stdout}");
    assert!(
        stdout.contains("@name bytes 72..75 = \"e\\u{301}\""),
        "{stdout}"
    );
    assert!(
        stdout.contains("@value bytes 78..83 = \"\\\"e\\u{301}\\\"\""),
        "{stdout}"
    );
    assert!(stdout.contains("@name bytes 84..88 = name"), "{stdout}");
    assert!(
        stdout.contains("@value bytes 91..121 = \"\\\"👩🏽\\u{200d}💻 🇩🇪 x\\u{304}\\\"\""),
        "{stdout}"
    );

    let json_output = run(&[
        "search",
        "--grammar",
        GRAMMAR,
        "--lexer",
        LEXER,
        "--query",
        QUERY,
        "--input",
        VALID,
        "--format",
        "json",
    ]);
    assert!(
        json_output.status.success(),
        "{}",
        String::from_utf8_lossy(&json_output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["matches"][0]["captures"][0]["node"]["text"], "变量");
    assert_eq!(
        report["matches"][0]["captures"][1]["node"]["text"],
        "\"你好\""
    );
    assert_eq!(
        report["matches"][4]["captures"][0]["node"]["text"],
        "e\u{0301}"
    );
    assert_eq!(
        report["matches"][4]["captures"][1]["node"]["text"],
        "\"e\u{0301}\""
    );

    // The byte spans intentionally overlap and count bytes, not Unicode scalar
    // values, grapheme clusters, UTF-16 code units, or display columns.
    let source = include_str!("../fixtures/unicode/valid-source.pg");
    assert_eq!(&source[72..83], "é = \"é\"");
}

#[test]
fn combining_mark_is_valid_after_but_not_before_identifier_start() {
    let valid = "é = \"ok\"\n";
    let mut command = Command::new(env!("CARGO_BIN_EXE_pyglot-lab"));
    command
        .args(["parse", GRAMMAR, "--lexer", LEXER, "--input", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("start stdin parse");
    use std::io::Write;
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(valid.as_bytes())
        .expect("write input");
    assert!(child.wait_with_output().expect("collect").status.success());

    let output = run(&["parse", GRAMMAR, "--lexer", LEXER, "--input", INVALID_START]);
    assert!(!output.status.success());
    let diagnostic = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(diagnostic.contains("bytes 0..2"), "{diagnostic}");
}

#[test]
fn line_endings_preserve_target_byte_offsets() {
    let input = "α = \"a\"\r\n变量 = \"你好\"\r\n";
    let mut child = Command::new(env!("CARGO_BIN_EXE_pyglot-lab"))
        .args(["parse", GRAMMAR, "--lexer", LEXER, "--input", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("start CRLF parse");
    use std::io::Write;
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write input");
    let output = child.wait_with_output().expect("collect output");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("CLI output is UTF-8");
    assert!(stdout.contains("terminal IDENT bytes 10..16"), "{stdout}");
    assert!(stdout.contains("terminal STRING bytes 19..27"), "{stdout}");
}

#[test]
fn one_unicode_source_has_distinct_byte_scalar_and_utf16_coordinates() {
    // These byte cuts are independently taken from the unchanged UTF-8 input;
    // they are not display columns or editor-protocol positions.
    let source = "a👩🏽‍💻e\u{0301}\r\n变量";
    assert_eq!(&source[0..1], "a");
    assert_eq!(&source[1..16], "👩🏽‍💻");
    assert_eq!(&source[16..19], "e\u{0301}");
    assert_eq!(&source[19..21], "\r\n");
    assert_eq!(&source[21..27], "变量");

    let first_line_before_crlf = &source[..19];
    assert_eq!(first_line_before_crlf.chars().count(), 7);
    assert_eq!(first_line_before_crlf.encode_utf16().count(), 10);
    assert_eq!(first_line_before_crlf.len(), 19);
    assert!(
        !source.is_char_boundary(2),
        "byte 2 is inside a supplementary scalar"
    );
}
