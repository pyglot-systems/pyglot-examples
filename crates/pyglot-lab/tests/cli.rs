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
const LUA54_GRAMMAR: &str = "grammars/lua54-subset.pyglot";
const LUA54_LEXER: &str = "grammars/lua54-subset.lex";
const SEARCH_QUERY: &str = "(component:Member (terminal:STRING) @key (component:Value))";

#[test]
fn search_returns_grouped_captures_spans_and_distinct_duplicate_keys() {
    let output = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            SEARCH_QUERY,
            "--input",
            "fixtures/editor-example.json",
            "--format",
            "json",
        ],
        None,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["mode"], "search");
    assert_eq!(report["match_count"], 3);
    let captures = report["matches"][0]["captures"].as_array().unwrap();
    assert_eq!(captures.len(), 1);
    assert_eq!(captures[0]["name"], "key");
    assert_eq!(captures[0]["node"]["text"], "\"name\"");
    assert!(
        captures[0]["node"]["span"]["end"].as_u64().unwrap()
            > captures[0]["node"]["span"]["start"].as_u64().unwrap()
    );
}

#[test]
fn search_distinguishes_no_match_from_invalid_query() {
    let no_match = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Member (terminal:STRING) @key (component:Member))",
            "--input",
            "fixtures/editor-example.json",
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(no_match.status.code(), Some(1));
    let invalid = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:NotAJsonNode)",
            "--input",
            "fixtures/editor-example.json",
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(invalid.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(report["kind"], "query_schema");
}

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
fn manifest_corpus_runs_with_versioned_aggregate_output() {
    let output = run(
        &["corpus", "parentheses-corpus.json", "--format", "json"],
        None,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["mode"], "corpus");
    assert_eq!(report["passed"], 3);
    assert_eq!(report["failed"], 0);
    assert_eq!(report["cases"][2]["failure_kind"], "lexical_failure");
    assert_eq!(report["cases"][2]["span"]["start"], 1);
    assert!(
        String::from_utf8_lossy(&run(&["corpus", "parentheses-corpus.json"], None).stdout)
            .contains("3 passed, 0 failed")
    );
}

#[test]
fn corpus_expectation_mismatch_has_nonzero_status_and_stable_json() {
    let output = run(
        &[
            "corpus",
            "parentheses-mismatch-corpus.json",
            "--format",
            "json",
        ],
        None,
    );
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["mode"], "corpus");
    assert_eq!(report["passed"], 0);
    assert_eq!(report["failed"], 1);
    assert_eq!(report["cases"][0]["matched"], false);
}

#[test]
fn corpus_rejects_external_absolute_parent_and_symlink_paths() {
    use std::{fs, path::PathBuf};
    let root = std::env::temp_dir().join(format!("pyglot-corpus-path-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let outside = root.with_extension("sentinel");
    fs::write(&outside, "sentinel must not be consumed").unwrap();
    let manifest = root.join("manifest.json");
    for (field, value) in [
        ("grammar", outside.to_string_lossy().to_string()),
        ("grammar", "../sentinel".into()),
    ] {
        let source = format!(r#"{{"grammar":{value:?},"lexer":"missing","cases":[]}}"#);
        fs::write(&manifest, source).unwrap();
        let out = run(
            &["corpus", manifest.to_str().unwrap(), "--format", "json"],
            None,
        );
        assert!(!out.status.success());
        let response: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            response["kind"], "corpus_format",
            "field={field}: {response}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link = root.join("escape");
        symlink(&outside, &link).unwrap();
        fs::write(
            &manifest,
            r#"{"grammar":"escape","lexer":"missing","cases":[]}"#,
        )
        .unwrap();
        let out = run(
            &["corpus", manifest.to_str().unwrap(), "--format", "json"],
            None,
        );
        assert!(!out.status.success());
        let response: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(response["kind"], "corpus_path");
    }
    let _ = fs::remove_file(outside);
    let _ = fs::remove_dir_all(PathBuf::from(root));
}

#[test]
fn corpus_schema_and_expectations_are_validated_before_execution() {
    use std::fs;
    let root = std::env::current_dir()
        .unwrap()
        .join(format!("corpus-validation-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("grammars")).unwrap();
    fs::create_dir_all(root.join("fixtures")).unwrap();
    for (from, to) in [
        ("grammars/parentheses.pyglot", "grammars/parentheses.pyglot"),
        ("grammars/parentheses.lex", "grammars/parentheses.lex"),
        ("fixtures/parentheses-valid.txt", "fixtures/valid.txt"),
        ("fixtures/parentheses-invalid.txt", "fixtures/unicode.txt"),
    ] {
        fs::copy(from, root.join(to)).unwrap();
    }
    let invalid_cases = [
        serde_json::json!([{"name":" ","input":"fixtures/valid.txt","accepted":true}]),
        serde_json::json!([{"name":"same","input":"fixtures/valid.txt","accepted":true},{"name":"same","input":"fixtures/valid.txt","accepted":true}]),
        serde_json::json!([{"name":"contradiction","input":"fixtures/valid.txt","accepted":true,"failure_kind":"early_eof"}]),
        serde_json::json!([{"name":"missing-kind","input":"fixtures/valid.txt","accepted":false}]),
        serde_json::json!([{"name":"bad-kind","input":"fixtures/valid.txt","accepted":false,"failure_kind":"not-a-kind"}]),
        serde_json::json!([{"name":"reversed","input":"fixtures/valid.txt","accepted":false,"failure_kind":"early_eof","span":{"start":4,"end":3}}]),
        serde_json::json!([{"name":"outside","input":"fixtures/valid.txt","accepted":false,"failure_kind":"early_eof","span":{"start":0,"end":99}}]),
        serde_json::json!([{"name":"utf8-interior","input":"fixtures/unicode.txt","accepted":false,"failure_kind":"lexical_failure","span":{"start":2,"end":2}}]),
        serde_json::json!([{"name":"unknown","input":"fixtures/valid.txt","accepted":true,"surprise":true}]),
    ];
    for cases in invalid_cases {
        let manifest = root.join("manifest.json");
        fs::write(&manifest, serde_json::json!({"grammar":"grammars/parentheses.pyglot","lexer":"grammars/parentheses.lex","cases":cases}).to_string()).unwrap();
        let output = run(
            &["corpus", manifest.to_str().unwrap(), "--format", "json"],
            None,
        );
        assert!(!output.status.success());
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["kind"], "corpus_format", "{report}");
    }
    let _ = fs::remove_dir_all(root);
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

#[test]
fn lua54_subset_corpus_separates_acceptance_from_scanner_limits() {
    let arguments = [
        "parse",
        LUA54_GRAMMAR,
        "--lexer",
        LUA54_LEXER,
        "--input",
        "fixtures/lua54-valid.lua",
    ];
    let valid = run(&arguments, None);
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );
    assert!(String::from_utf8_lossy(&valid.stdout).ends_with("accepted\n"));

    let keyword_prefix = run(
        &["scan", LUA54_LEXER, "--input", "-", "--format", "json"],
        Some("ifx"),
    );
    assert!(keyword_prefix.status.success());
    let keyword_tokens: serde_json::Value = serde_json::from_slice(&keyword_prefix.stdout).unwrap();
    assert_eq!(keyword_tokens["tokens"][0]["terminal"], "NAME");

    let unicode = run(
        &["scan", LUA54_LEXER, "--input", "-", "--format", "json"],
        Some("\"λ\""),
    );
    assert!(unicode.status.success());
    let unicode_tokens: serde_json::Value = serde_json::from_slice(&unicode.stdout).unwrap();
    assert_eq!(unicode_tokens["tokens"][0]["span"]["start"], 0);
    assert_eq!(unicode_tokens["tokens"][0]["span"]["end"], 4);

    let escaped_line_endings = format!(
        "local cr = \"left\\{cr}right\"\nlocal crlf = \"left\\{cr}{lf}right\"\nlocal whitespace = \"left\\z {vt}{ff}{cr}{lf}right\"\nreturn cr;",
        cr = '\r',
        lf = '\n',
        vt = '\u{000b}',
        ff = '\u{000c}',
    );
    let escape_boundaries = run(
        &[
            "parse",
            LUA54_GRAMMAR,
            "--lexer",
            LUA54_LEXER,
            "--input",
            "-",
        ],
        Some(&escaped_line_endings),
    );
    assert!(
        escape_boundaries.status.success(),
        "{}",
        String::from_utf8_lossy(&escape_boundaries.stderr)
    );

    let generated = run(
        &[
            "parse",
            LUA54_GRAMMAR,
            "--lexer",
            LUA54_LEXER,
            "--input",
            "fixtures/lua54-generated-workload.lua",
        ],
        None,
    );
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    assert!(String::from_utf8_lossy(&generated.stdout).ends_with("accepted\n"));
    let workload = std::fs::read_to_string("fixtures/lua54-generated-workload.lua").unwrap();
    assert_eq!(workload.matches("  if item_").count(), 32);
    assert_eq!(workload.len(), 4748);

    for (fixture, expected_kind, eof_span) in [
        ("fixtures/lua54-invalid.lua", "early_eof", Some(69)),
        (
            "fixtures/lua54-invalid-return-followed.lua",
            "unexpected_token",
            None,
        ),
        ("fixtures/lua54-invalid-escape.lua", "lexical_failure", None),
    ] {
        let output = run(
            &[
                "parse",
                LUA54_GRAMMAR,
                "--lexer",
                LUA54_LEXER,
                "--input",
                fixture,
                "--format",
                "json",
            ],
            None,
        );
        assert!(!output.status.success(), "accepted {fixture}");
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["kind"], expected_kind, "{fixture}: {response}");
        if let Some(span) = eof_span {
            assert_eq!(response["span"]["start"], span);
            assert_eq!(response["span"]["end"], span);
        }
    }

    let unsupported = run(
        &[
            "parse",
            LUA54_GRAMMAR,
            "--lexer",
            LUA54_LEXER,
            "--input",
            "fixtures/lua54-unsupported-long-bracket.lua",
            "--format",
            "json",
        ],
        None,
    );
    assert!(!unsupported.status.success());
    let response: serde_json::Value = serde_json::from_slice(&unsupported.stdout).unwrap();
    assert_eq!(response["kind"], "lexical_failure");
    assert_eq!(response["span"]["start"], 97);
    assert_eq!(response["span"]["end"], 98);

    let long_comment = run(
        &[
            "parse",
            LUA54_GRAMMAR,
            "--lexer",
            LUA54_LEXER,
            "--input",
            "fixtures/lua54-unsupported-long-comment.lua",
            "--format",
            "json",
        ],
        None,
    );
    assert!(!long_comment.status.success());
    let response: serde_json::Value = serde_json::from_slice(&long_comment.stdout).unwrap();
    assert_eq!(response["kind"], "unexpected_token");
    assert_eq!(response["span"]["start"], 82);
    assert_eq!(response["span"]["end"], 89);

    let repeat_return = run(
        &[
            "check",
            "grammars/lua54-return-as-repeating-statement.pyglot",
        ],
        None,
    );
    assert!(!repeat_return.status.success());
    let conflict = String::from_utf8_lossy(&repeat_return.stderr);
    assert!(conflict.contains("grammar_conflict"), "{conflict}");
    assert!(conflict.contains("ShiftReduce"), "{conflict}");
    assert!(conflict.contains("lookahead: \"NAME\""), "{conflict}");
}
