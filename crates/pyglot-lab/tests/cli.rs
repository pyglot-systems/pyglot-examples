use std::process::{Command, Output};

fn run(arguments: &[&str], stdin: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pyglot-lab"));
    command.args(arguments);
    if let Some(input) = stdin {
        use std::io::Write;
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().expect("start pyglot-lab");
        child
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(input.as_bytes())
            .expect("write target input");
        return child.wait_with_output().expect("collect process output");
    }
    command.output().expect("run pyglot-lab")
}

const GRAMMAR: &str = "grammars/parentheses.pyglot";
const LEXER: &str = "grammars/parentheses.lex";
const INPUT: &str = "fixtures/parentheses-valid.txt";
const JSON_GRAMMAR: &str = "grammars/json.pyglot";
const JSON_LEXER: &str = "grammars/json.lex";

#[test]
fn help_and_check_report_ready_grammar() {
    let help = run(&["--help"], None);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("pyglot-lab check"));

    let checked = run(&["check", GRAMMAR], None);
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&checked.stdout),
        "ELR(1) parser generation: ready\n"
    );

    let conflict = run(&["check", "grammars/ambiguous-expression.pyglot"], None);
    assert!(!conflict.status.success());
    let diagnostic = String::from_utf8_lossy(&conflict.stderr);
    assert!(diagnostic.contains("Conflict"), "{diagnostic}");
    assert!(diagnostic.contains("ShiftReduce"), "{diagnostic}");
    assert!(conflict.stdout.is_empty());
}

#[test]
fn scan_and_parse_report_tokens_spans_and_reductions() {
    let scanned = run(&["scan", LEXER, "--input", INPUT], None);
    assert!(
        scanned.status.success(),
        "{}",
        String::from_utf8_lossy(&scanned.stderr)
    );
    let tokens = String::from_utf8(scanned.stdout).unwrap();
    assert!(tokens.contains("token LEFT"));
    assert!(tokens.contains("bytes 0..1 lexeme \"(\""));
    assert!(tokens.contains("token RIGHT"));

    let parsed = run(
        &["parse", GRAMMAR, "--lexer", LEXER, "--input", INPUT],
        None,
    );
    assert!(
        parsed.status.success(),
        "{}",
        String::from_utf8_lossy(&parsed.stderr)
    );
    let events = String::from_utf8(parsed.stdout).unwrap();
    assert!(events.contains("reduce Group"));
    assert!(events.contains("reduce Document"));
    assert!(events.ends_with("accepted\n"));
}

#[test]
fn stdin_and_invalid_inputs_have_real_process_status_and_stderr() {
    let stdin = run(
        &["parse", GRAMMAR, "--lexer", LEXER, "--input", "-"],
        Some("(())"),
    );
    assert!(
        stdin.status.success(),
        "{}",
        String::from_utf8_lossy(&stdin.stderr)
    );
    assert!(String::from_utf8_lossy(&stdin.stdout).ends_with("accepted\n"));

    let lexical = run(
        &["scan", LEXER, "--input", "fixtures/parentheses-invalid.txt"],
        None,
    );
    assert!(!lexical.status.success());
    let lexical_error = String::from_utf8_lossy(&lexical.stderr);
    assert!(lexical_error.contains("lexical_failure"), "{lexical_error}");
    assert!(lexical_error.contains("bytes 1..3"), "{lexical_error}");
    assert!(lexical.stdout.is_empty());

    let incomplete = run(
        &[
            "parse",
            GRAMMAR,
            "--lexer",
            LEXER,
            "--input",
            "fixtures/parentheses-incomplete.txt",
        ],
        None,
    );
    assert!(!incomplete.status.success());
    let incomplete_error = String::from_utf8_lossy(&incomplete.stderr);
    assert!(incomplete_error.contains("early_eof"), "{incomplete_error}");
    assert!(incomplete.stdout.is_empty());
}

#[test]
fn structured_mode_covers_check_scan_and_parse() {
    let checked = run(&["check", JSON_GRAMMAR, "--format", "json"], None);
    assert!(checked.status.success());
    let check: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(check["protocol"], 1);
    assert_eq!(check["ok"], true);
    assert_eq!(check["parser"], "ELR(1)");

    let conflict = run(
        &[
            "check",
            "grammars/ambiguous-expression.pyglot",
            "--format",
            "json",
        ],
        None,
    );
    assert!(!conflict.status.success());
    let conflict_report: serde_json::Value = serde_json::from_slice(&conflict.stdout).unwrap();
    assert_eq!(conflict_report["kind"], "grammar_conflict");
    assert_eq!(
        conflict_report["details"]["conflicts"][0]["kind"],
        "shift_reduce"
    );

    let scanned = run(
        &["scan", JSON_LEXER, "--input", "-", "--format", "json"],
        Some(r#"{"a":"λ"}"#),
    );
    assert!(scanned.status.success());
    let scan: serde_json::Value = serde_json::from_slice(&scanned.stdout).unwrap();
    assert_eq!(scan["mode"], "scan");
    assert_eq!(scan["tokens"][0]["terminal"], "LBRACE");
    assert_eq!(scan["tokens"][3]["span"]["start"], 5);

    let parsed = run(
        &[
            "parse",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--input",
            "-",
            "--format",
            "json",
        ],
        Some("[1,"),
    );
    assert!(!parsed.status.success());
    let failure: serde_json::Value = serde_json::from_slice(&parsed.stdout).unwrap();
    assert_eq!(failure["protocol"], 1);
    assert_eq!(failure["mode"], "parse");
    assert_eq!(failure["kind"], "early_eof");
    assert_eq!(failure["span"]["start"], 3);
    assert_eq!(failure["span"]["end"], 3);
    assert!(parsed.stderr.is_empty());
}

#[test]
fn authored_generated_json_frontend_matches_the_handwritten_reference_corpus() {
    let valid = [
        "null",
        "true",
        "-0.125E+9",
        r#""λ""#,
        r#""a\/b""#,
        r#"{"a":[1,true,null],"unicode":"\uD834\uDD1E"}"#,
    ];
    let invalid = ["[1,]", "01", r#""\x""#, "{\"x\":", "@"];
    let arguments = [
        "parse",
        JSON_GRAMMAR,
        "--lexer",
        JSON_LEXER,
        "--input",
        "-",
        "--format",
        "json",
    ];

    for source in valid {
        assert!(
            pyglot::json::parse(source).is_ok(),
            "reference rejected {source:?}"
        );
        let output = run(&arguments, Some(source));
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["ok"], true, "{source:?}: {response}");
        assert_eq!(response["mode"], "parse");
        assert_eq!(
            response["events"].as_array().unwrap().last().unwrap()["type"],
            "accepted"
        );
    }

    for source in invalid {
        assert!(
            pyglot::json::parse(source).is_err(),
            "reference accepted {source:?}"
        );
        let output = run(&arguments, Some(source));
        assert!(
            !output.status.success(),
            "generated frontend accepted {source:?}"
        );
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["ok"], false, "{source:?}: {response}");
        assert!(response["kind"].is_string(), "{source:?}: {response}");
    }
}
