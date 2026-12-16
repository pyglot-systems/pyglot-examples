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

struct TestDirectory(std::path::PathBuf);

impl TestDirectory {
    fn new(label: &str) -> Self {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "pyglot-search-test-{}-{nonce}-{label}",
            std::process::id()
        ));
        std::fs::create_dir(&path).expect("create unique test directory");
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let expected_parent = std::env::temp_dir();
        let safe_name = self
            .0
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("pyglot-search-test-"));
        if self.0.parent() == Some(expected_parent.as_path()) && safe_name {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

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
fn progressive_json_queries_preserve_grouped_captures_spans_and_schema() {
    let queries = [
        ("(component:Member) @member", vec!["member"]),
        ("(component:Member (terminal:STRING) @key)", vec!["key"]),
        (
            "(component:Member (terminal:STRING) @key (component:Value) @value)",
            vec!["key", "value"],
        ),
    ];
    for (query, expected_captures) in queries {
        let output = run(
            &[
                "search",
                "--grammar",
                JSON_GRAMMAR,
                "--lexer",
                JSON_LEXER,
                "--query",
                query,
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
        assert_eq!(report["protocol"], 1);
        assert_eq!(report["match_count"], 3);
        assert_eq!(report["matches"].as_array().unwrap().len(), 3);
        let mut keys = report
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        keys.sort();
        assert_eq!(keys, ["match_count", "matches", "mode", "ok", "protocol"]);
        let first = report["matches"][0]["captures"].as_array().unwrap();
        assert_eq!(
            first
                .iter()
                .map(|capture| capture["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            expected_captures
        );
        let starts = report["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|matched| matched["root"]["span"]["start"].as_u64().unwrap())
            .collect::<Vec<_>>();
        assert!(starts.windows(2).all(|pair| pair[0] <= pair[1]));

        let mut text_args = vec![
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            query,
            "--input",
            "fixtures/editor-example.json",
        ];
        if expected_captures.len() == 1 {
            text_args.push("--captures-only");
        }
        let text_output = run(&text_args, None);
        assert!(text_output.status.success());
        let text = String::from_utf8(text_output.stdout).unwrap();
        match expected_captures.as_slice() {
            ["member"] => {
                assert_eq!(text.lines().count(), 3);
                assert!(
                    text.contains("Pyglot")
                        && text.contains("parentheses")
                        && text.contains("true")
                );
            }
            ["key"] => {
                assert_eq!(text.lines().count(), 3);
                assert!(
                    text.contains("name") && text.contains("languages") && text.contains("valid")
                );
            }
            ["key", "value"] => {
                assert_eq!(
                    text.lines().next(),
                    Some("fixtures/editor-example.json:4..20 Member")
                );
                assert!(text.contains("@key bytes 4..10"));
                assert!(text.contains("@value bytes 12..20"));
                assert!(text.contains("Pyglot"));
            }
            _ => unreachable!("all tutorial stages provide their expected capture labels"),
        }
    }
}

#[test]
fn cli_orders_nested_members_by_span_without_changing_core_postorder() {
    use pyglot::lexer::GlobalScannerPlan;
    use pyglot::parser::ParserPlan;
    use pyglot::structural::{compile_query, query, StructuralDocument, StructuralPlan};

    let source = include_str!("fixtures/nested-members.json");
    let parser = ParserPlan::build(include_str!("../grammars/json.pyglot")).unwrap();
    let lexer = pyglot::syntax::lexer::parse(include_str!("../grammars/json.lex")).unwrap();
    let scanner = GlobalScannerPlan::build_default(&lexer).unwrap();
    let structural = StructuralPlan::new(&parser);
    let syntax = compile_query("(component:Member)").unwrap();
    let prepared = structural.prepare_query(&syntax).unwrap();
    let document = StructuralDocument::parse(&structural, &scanner, source).unwrap();
    let tree = document.tree();
    // The core query follows node-construction postorder; the CLI sorts roots by source span.
    let core_starts = query(tree, &prepared)
        .unwrap()
        .iter()
        .map(|matched| tree.node(matched.root).unwrap().span().unwrap().start)
        .collect::<Vec<_>>();
    assert_eq!(core_starts, [10, 1, 21]);

    let output = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Member)",
            "--input",
            "tests/fixtures/nested-members.json",
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(output.status.code(), Some(0));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["match_count"], 3);
    let cli_starts = report["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|matched| matched["root"]["span"]["start"].as_u64().unwrap() as usize)
        .collect::<Vec<_>>();
    assert_eq!(cli_starts, [1, 10, 21]);
    assert_ne!(core_starts, cli_starts);
}

#[test]
fn search_returns_complete_immediate_child_embeddings_only() {
    let repeated = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Elements (component:Value) @first (component:Value) @second)",
            "--input",
            "-",
            "--format",
            "json",
        ],
        Some("[true,false,null]"),
    );
    assert_eq!(repeated.status.code(), Some(0));
    let report: serde_json::Value = serde_json::from_slice(&repeated.stdout).unwrap();
    assert_eq!(report["match_count"], 3);
    let pairs = report["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|matched| {
            matched["captures"]
                .as_array()
                .unwrap()
                .iter()
                .map(|capture| capture["node"]["text"].as_str().unwrap())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        pairs,
        [
            vec!["true", "false"],
            vec!["true", "null"],
            vec!["false", "null"]
        ]
    );

    let impossible_suffix = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Elements (component:Value) @prefix (terminal:STRING))",
            "--input",
            "-",
            "--format",
            "json",
        ],
        Some("[true,false,null]"),
    );
    assert_eq!(impossible_suffix.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&impossible_suffix.stdout).unwrap();
    assert_eq!(report["match_count"], 0);
    assert!(report["matches"].as_array().unwrap().is_empty());
}

#[test]
fn search_expands_directories_and_mixed_inputs_deterministically() {
    use std::fs;

    let temporary = TestDirectory::new("inputs");
    let root = temporary.path().join("sources");
    fs::create_dir_all(root.join("nested")).unwrap();
    let json = include_str!("../fixtures/editor-example.json");
    let a = root.join("a.json");
    let nested = root.join("nested/c.json");
    let z = root.join("z.json");
    for path in [&a, &nested, &z] {
        fs::write(path, json).unwrap();
    }
    let root_text = root.to_str().unwrap();

    let run_directory = || {
        run(
            &[
                "search",
                "--grammar",
                JSON_GRAMMAR,
                "--lexer",
                JSON_LEXER,
                "--query",
                SEARCH_QUERY,
                "--input",
                root_text,
                "--format",
                "json",
            ],
            None,
        )
    };
    let output = run_directory();
    assert!(output.status.success());
    let first: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let repeated: serde_json::Value = serde_json::from_slice(&run_directory().stdout).unwrap();
    assert_eq!(first["matches"], repeated["matches"]);
    let sources = first["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|matched| matched["source"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let expected = [&a, &nested, &z]
        .into_iter()
        .flat_map(|path| std::iter::repeat_n(path.to_str().unwrap().to_owned(), 3))
        .collect::<Vec<_>>();
    assert_eq!(sources, expected);

    let mixed = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            SEARCH_QUERY,
            "--input",
            z.to_str().unwrap(),
            "--input",
            root_text,
            "--format",
            "json",
        ],
        None,
    );
    assert!(mixed.status.success());
    let mixed: serde_json::Value = serde_json::from_slice(&mixed.stdout).unwrap();
    let sources = mixed["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|matched| matched["source"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        sources,
        [
            z.to_str().unwrap(),
            z.to_str().unwrap(),
            z.to_str().unwrap(),
            a.to_str().unwrap(),
            a.to_str().unwrap(),
            a.to_str().unwrap(),
            nested.to_str().unwrap(),
            nested.to_str().unwrap(),
            nested.to_str().unwrap(),
            z.to_str().unwrap(),
            z.to_str().unwrap(),
            z.to_str().unwrap(),
        ]
    );
}

#[test]
fn tutorial_query_file_and_recursive_input_directory_are_executable() {
    let output = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query-file",
            "../../docs/tutorial/structural-search/member-query.scm",
            "--input",
            "../../docs/tutorial/structural-search/inputs",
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
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["match_count"], 4);
    assert_eq!(
        report["matches"][0]["source"],
        "../../docs/tutorial/structural-search/inputs/basic.json"
    );
    assert_eq!(
        report["matches"][2]["source"],
        "../../docs/tutorial/structural-search/inputs/nested/settings.json"
    );
    assert_eq!(report["matches"][0]["captures"][0]["name"], "key");
    assert_eq!(report["matches"][0]["captures"][1]["name"], "value");
}

#[test]
fn search_query_file_comments_and_capture_extraction_are_safe() {
    use std::fs;

    let temporary = TestDirectory::new("capture");
    let root = temporary.path().join("inputs");
    fs::create_dir_all(root.join("sub")).unwrap();
    let input = root.join("sub/value.json");
    fs::write(&input, "{\n  \"one\":\n    1\n}\n").unwrap();
    let query_file = temporary.path().join("members.scm");
    fs::write(
        &query_file,
        "# query files permit comments\n(component:Member # root\n (terminal:STRING) @key # key\n (component:Value) @value)\n",
    )
    .unwrap();

    let output = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query-file",
            query_file.to_str().unwrap(),
            "--input",
            root.to_str().unwrap(),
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
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["match_count"], 1);
    let captures = report["matches"][0]["captures"].as_array().unwrap();
    assert_eq!(captures[0]["name"], "key");
    assert_eq!(captures[1]["name"], "value");

    let text = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Member (terminal:STRING) @key (component:Value) @value)",
            "--input",
            input.to_str().unwrap(),
        ],
        None,
    );
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("@key bytes "));
    assert!(text.contains("= \"one\""));
    assert!(text.contains("@value bytes "));
    assert!(!text.contains("String(\""));

    let captures_only = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Member) @member",
            "--input",
            input.to_str().unwrap(),
            "--captures-only",
        ],
        None,
    );
    assert_eq!(captures_only.status.code(), Some(0));
    let captured = "\"one\":\n    1";
    assert_eq!(
        String::from_utf8(captures_only.stdout).unwrap(),
        format!("{captured:?}\n")
    );

    let captures_json = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Member) @member",
            "--input",
            input.to_str().unwrap(),
            "--captures-only",
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(captures_json.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_slice(&captures_json.stdout).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 5);
    assert_eq!(json["mode"], "search");
    assert_eq!(json["match_count"], 1);
}

// One explicit file-dialect adapter, two explicit modes: `--query-file` strips `#` comments to
// their line endings while `--query` keeps exact bytes, where `#` is an ordinary name character.
// The identical bytes therefore mean different things per mode, and the stripped file text must
// produce captures byte-identical to its inline equivalent — compared as captures, not exits.
#[test]
fn query_file_dialect_strips_comments_where_inline_mode_keeps_exact_bytes() {
    use std::fs;

    let temporary = TestDirectory::new("dialect");
    let input = temporary.path().join("value.json");
    fs::write(&input, "{\n  \"one\":\n    1\n}\n").unwrap();
    let input_path = input.to_str().unwrap();
    // The query-file names carry no language extension on purpose: `--query-file` reads any
    // path, and the mode — file dialect, never inferred from bytes or extension — decides how
    // it is interpreted. (`.scm` remains a supported explicit CLI input; editors deliberately
    // do not claim it.)
    let query_file = temporary.path().join("commented-query");
    let commented = "# capture the key and value\n(component:Member (terminal:STRING) @key # the immediate STRING child\n (component:Value) @value)\n";
    fs::write(&query_file, commented).unwrap();

    let search = |source: (&str, &str)| {
        run(
            &[
                "search",
                "--grammar",
                JSON_GRAMMAR,
                "--lexer",
                JSON_LEXER,
                source.0,
                source.1,
                "--input",
                input_path,
                "--format",
                "json",
            ],
            None,
        )
    };

    let file_output = search(("--query-file", query_file.to_str().unwrap()));
    assert!(
        file_output.status.success(),
        "{}",
        String::from_utf8_lossy(&file_output.stderr)
    );
    let file_report: serde_json::Value = serde_json::from_slice(&file_output.stdout).unwrap();
    assert_eq!(file_report["match_count"], 1);

    // Inline mode receives the identical bytes unstripped: `#` is an ordinary name character
    // there, so the text is not valid query syntax and fails at the syntax stage.
    let inline_same_bytes = search(("--query", commented));
    assert_eq!(inline_same_bytes.status.code(), Some(2));
    let inline_error: serde_json::Value =
        serde_json::from_slice(&inline_same_bytes.stdout).unwrap();
    assert_eq!(inline_error["kind"], "query_syntax");

    // The stripped file text compiles to captures byte-identical to the inline equivalent:
    // comment removal preserves match and capture coordinates exactly.
    let stripped = pyglot_lab::query_file::QueryFileSource::from_file_text(commented).into_text();
    let inline_stripped = search(("--query", &stripped));
    assert!(
        inline_stripped.status.success(),
        "{}",
        String::from_utf8_lossy(&inline_stripped.stderr)
    );
    let inline_report: serde_json::Value = serde_json::from_slice(&inline_stripped.stdout).unwrap();
    assert_eq!(
        inline_report["matches"][0]["captures"], file_report["matches"][0]["captures"],
        "stripped file text must capture identically to the inline equivalent"
    );

    // Divergence controls at the CLI boundary. `(#) ` and `(X) @#` clear inline syntax (where
    // `#` is an ordinary name character) and then fail schema validation against the grammar;
    // in the file dialect `#` introduces a comment, so both files degrade into invalid query
    // syntax. Same exit code, different failure stage — the mode, not the bytes, decides.
    let hash_inline = search(("--query", "(#)"));
    assert_eq!(hash_inline.status.code(), Some(2));
    let hash_inline_error: serde_json::Value = serde_json::from_slice(&hash_inline.stdout).unwrap();
    assert_eq!(hash_inline_error["kind"], "query_schema");

    let hash_file = temporary.path().join("hash-only");
    fs::write(&hash_file, "(#)\n").unwrap();
    let hash_file_output = search(("--query-file", hash_file.to_str().unwrap()));
    assert_eq!(hash_file_output.status.code(), Some(2));
    let hash_file_error: serde_json::Value =
        serde_json::from_slice(&hash_file_output.stdout).unwrap();
    assert_eq!(hash_file_error["kind"], "query_syntax");

    let capture_inline = search(("--query", "(X) @#"));
    assert_eq!(capture_inline.status.code(), Some(2));
    let capture_inline_error: serde_json::Value =
        serde_json::from_slice(&capture_inline.stdout).unwrap();
    assert_eq!(capture_inline_error["kind"], "query_schema");

    let capture_file = temporary.path().join("capture-hash");
    fs::write(&capture_file, "(X) @#\n").unwrap();
    let capture_file_output = search(("--query-file", capture_file.to_str().unwrap()));
    assert_eq!(capture_file_output.status.code(), Some(2));
    let capture_file_error: serde_json::Value =
        serde_json::from_slice(&capture_file_output.stdout).unwrap();
    assert_eq!(capture_file_error["kind"], "query_syntax");
}

#[cfg(unix)]
#[test]
fn search_text_escapes_untrusted_paths_but_json_preserves_them() {
    use std::fs;

    let temporary = TestDirectory::new("unsafe-path");
    let mut filename = String::from("unsafe");
    for codepoint in [10, 0x1b, 0x85, 0x2028, 0x2029] {
        filename.push(char::from_u32(codepoint).unwrap());
    }
    filename.push_str(".json");
    let input = temporary.path().join(filename);
    fs::write(&input, r#"{"key":1}"#).unwrap();
    let input_path = input.to_str().unwrap();

    let text_output = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Member)",
            "--input",
            input_path,
        ],
        None,
    );
    assert_eq!(text_output.status.code(), Some(0));
    let text = String::from_utf8(text_output.stdout).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.starts_with('"'));
    assert!(text.contains(r"\n"));
    let header = text.strip_suffix('\n').unwrap();
    for codepoint in [10, 0x1b, 0x85, 0x2028, 0x2029] {
        assert!(
            !header.contains(char::from_u32(codepoint).unwrap()),
            "text header contains U+{codepoint:04X}: {header:?}"
        );
    }
    for escaped in [r"\u{1b}", r"\u{85}", r"\u{2028}", r"\u{2029}"] {
        assert!(text.contains(escaped));
    }

    let json_output = run(
        &[
            "search",
            "--grammar",
            JSON_GRAMMAR,
            "--lexer",
            JSON_LEXER,
            "--query",
            "(component:Member)",
            "--input",
            input_path,
            "--format",
            "json",
        ],
        None,
    );
    assert_eq!(json_output.status.code(), Some(0));
    let report: serde_json::Value = serde_json::from_slice(&json_output.stdout).unwrap();
    assert_eq!(report.as_object().unwrap().len(), 5);
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["matches"][0]["source"], input_path);
}

#[test]
fn search_reuses_shared_csharp1x_and_lua_grammars() {
    let csharp = run(
        &[
            "search",
            "--grammar",
            "../../experiments/csharp-1.x/csharp1-core.pyglot",
            "--lexer",
            "../../experiments/csharp-1.x/csharp1.lex",
            "--query",
            "(component:ClassDeclaration (terminal:IDENTIFIER) @name)",
            "--input",
            "../../experiments/csharp-1.x/fixtures/valid-simple.cs",
        ],
        None,
    );
    assert!(
        csharp.status.success(),
        "{}",
        String::from_utf8_lossy(&csharp.stderr)
    );
    let csharp_text = String::from_utf8(csharp.stdout).unwrap();
    assert_eq!(csharp_text.lines().count(), 2);
    assert!(csharp_text.starts_with(
        "../../experiments/csharp-1.x/fixtures/valid-simple.cs:33..155 ClassDeclaration"
    ));
    assert!(csharp_text.contains("@name bytes 39..49 = Calculator"));

    let lua = run(
        &[
            "search",
            "--grammar",
            LUA54_GRAMMAR,
            "--lexer",
            LUA54_LEXER,
            "--query",
            "(component:LocalDecl (terminal:NAME) @name)",
            "--input",
            "fixtures/lua54-valid.lua",
            "--captures-only",
        ],
        None,
    );
    assert!(
        lua.status.success(),
        "{}",
        String::from_utf8_lossy(&lua.stderr)
    );
    let lua = String::from_utf8(lua.stdout).unwrap();
    let names = lua.lines().collect::<Vec<_>>();
    assert_eq!(&names[..3], ["total", "hex_fraction", "quotient"]);
    assert_eq!(names.len(), 9);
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
fn combined_description_matches_the_split_pair_evidence_and_verdicts() {
    let combined = run(
        &[
            "corpus",
            "parentheses-combined-corpus.json",
            "--evidence",
            "tokens",
            "--format",
            "json",
        ],
        None,
    );
    assert!(
        combined.status.success(),
        "{}",
        String::from_utf8_lossy(&combined.stdout)
    );
    let split = run(
        &[
            "corpus",
            "parentheses-corpus.json",
            "--evidence",
            "tokens",
            "--format",
            "json",
        ],
        None,
    );
    assert!(split.status.success());
    let combined: serde_json::Value = serde_json::from_slice(&combined.stdout).unwrap();
    let split: serde_json::Value = serde_json::from_slice(&split.stdout).unwrap();
    // The combined source and the split pair author one language with one
    // identity vocabulary, so every evidence class — verdicts (accept, failure
    // kind, span) plus the token observations (terminal and authored rule
    // identities, spans, lexemes, stop records) — must be exactly equal.
    // Differing identities would be comparable only under a consumer-declared
    // mapping; this fixture pair pins the identity-preserving case.
    assert_eq!(combined, split);
    assert_eq!(combined["passed"], 3);
    assert_eq!(combined["failed"], 0);
    // Evidence is opt-in: the verdict-only protocol output carries no scanner record.
    let plain = run(
        &[
            "corpus",
            "parentheses-combined-corpus.json",
            "--format",
            "json",
        ],
        None,
    );
    let plain: serde_json::Value = serde_json::from_slice(&plain.stdout).unwrap();
    for case in plain["cases"].as_array().expect("plain corpus cases") {
        assert!(case.get("scanner").is_none(), "unexpected evidence: {case}");
    }
}

#[test]
fn corpus_description_entry_and_evidence_selector_are_validated() {
    use std::fs;
    let directory = TestDirectory::new("corpus-entry");
    fs::create_dir_all(directory.path().join("grammars")).unwrap();
    fs::create_dir_all(directory.path().join("fixtures")).unwrap();
    fs::copy(
        "grammars/parentheses.pyglot",
        directory.path().join("grammars/g.pyglot"),
    )
    .unwrap();
    fs::copy(
        "grammars/parentheses.lex",
        directory.path().join("grammars/l.lex"),
    )
    .unwrap();
    fs::copy(
        "fixtures/parentheses-valid.txt",
        directory.path().join("fixtures/v.txt"),
    )
    .unwrap();
    let manifest = directory.path().join("manifest.json");
    let one_case = serde_json::json!([{"name":"v","input":"fixtures/v.txt","accepted":true}]);
    let invalid_entries = [
        serde_json::json!({"language":"grammars/g.pyglot","grammar":"grammars/g.pyglot","lexer":"grammars/l.lex","cases":one_case}),
        serde_json::json!({"language":"grammars/g.pyglot","grammar":"grammars/g.pyglot","cases":one_case}),
        serde_json::json!({"grammar":"grammars/g.pyglot","cases":one_case}),
        serde_json::json!({"cases":one_case}),
    ];
    for entry in invalid_entries {
        fs::write(&manifest, entry.to_string()).unwrap();
        let report = run(
            &["corpus", manifest.to_str().unwrap(), "--format", "json"],
            None,
        );
        assert!(!report.status.success());
        let report: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
        assert_eq!(report["kind"], "corpus_format", "{report}");
    }
    // An unknown evidence selector is a usage error (exit 2, stderr), never a
    // silently ignored flag that would downgrade evidence to verdicts.
    let unknown = run(
        &[
            "corpus",
            "parentheses-corpus.json",
            "--evidence",
            "structure",
        ],
        None,
    );
    assert!(!unknown.status.success());
    assert!(
        String::from_utf8_lossy(&unknown.stderr).contains("unsupported corpus evidence selector"),
        "{}",
        String::from_utf8_lossy(&unknown.stderr)
    );
    let _ = fs::remove_dir_all(directory.path());
}

#[test]
fn corpus_refuses_combined_source_without_a_lexer_section() {
    use std::fs;
    let directory = TestDirectory::new("corpus-no-lexer");
    fs::create_dir_all(directory.path().join("fixtures")).unwrap();
    fs::copy(
        "fixtures/parentheses-valid.txt",
        directory.path().join("fixtures/v.txt"),
    )
    .unwrap();
    // A parser-only combined source is a legitimate host-token unit (declared
    // terminals, no lexical producer); it is not a corpus executable, because
    // corpus cases are scanned from raw input.
    fs::write(
        directory.path().join("description.pyglot"),
        "parser\naxiom Document\nterminal LEFT\nDocument = LEFT*\n",
    )
    .unwrap();
    let manifest = directory.path().join("manifest.json");
    fs::write(
        &manifest,
        serde_json::json!({"language":"description.pyglot","cases":[{"name":"v","input":"fixtures/v.txt","accepted":true}]}).to_string(),
    )
    .unwrap();
    let report = run(
        &["corpus", manifest.to_str().unwrap(), "--format", "json"],
        None,
    );
    assert!(!report.status.success());
    let report: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["kind"], "corpus_format", "{report}");
    assert!(
        report["message"]
            .as_str()
            .is_some_and(|m| m.contains("no lexer section")),
        "{report}"
    );
    let _ = fs::remove_dir_all(directory.path());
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
