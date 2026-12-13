#![cfg(feature = "lsp")]

use std::io::{BufRead, BufReader, Read, Write};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use pyglot_lab::query_editor::MAX_QUERY_BYTES;
use serde_json::{json, Value};
use url::Url;

#[path = "lsp_protocol/csharp.rs"]
mod csharp;

static LSP_TEST_LOCK: Mutex<()> = Mutex::new(());

struct ChildGuard(Child);

impl Deref for ChildGuard {
    type Target = Child;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for ChildGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("examples workspace exists")
}

fn file_uri(path: &Path) -> String {
    Url::from_file_path(path)
        .expect("workspace file has a file URI")
        .to_string()
}

fn send(stdin: &mut impl Write, message: Value) {
    let body = serde_json::to_vec(&message).expect("JSON-RPC message serializes");
    write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
    stdin.write_all(&body).unwrap();
    stdin.flush().unwrap();
}

fn read_message(reader: &mut impl BufRead) -> std::io::Result<Value> {
    let mut content_length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "LSP server closed stdout",
            ));
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(std::io::Error::other)?,
            );
        }
    }
    let length = content_length.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "LSP frame omitted Content-Length",
        )
    })?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(std::io::Error::other)
}

fn output_receiver(stdout: impl Read + Send + 'static) -> Receiver<Value> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        while let Ok(message) = read_message(&mut reader) {
            if sender.send(message).is_err() {
                return;
            }
        }
    });
    receiver
}

fn receive_until(receiver: &Receiver<Value>, mut predicate: impl FnMut(&Value) -> bool) -> Value {
    loop {
        let message = receiver
            .recv_timeout(Duration::from_secs(30))
            .expect("timed out waiting for an LSP response/notification");
        if predicate(&message) {
            return message;
        }
    }
}

fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

fn did_open(stdin: &mut impl Write, path: &Path, language: &str, text: String) -> String {
    let uri = file_uri(path);
    send(
        stdin,
        notification(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": language,
                    "version": 1,
                    "text": text
                }
            }),
        ),
    );
    uri
}

fn did_change(stdin: &mut impl Write, uri: &str, version: i32, text: &str) {
    send(
        stdin,
        notification(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": text }]
            }),
        ),
    );
}

fn benchmark_json() -> String {
    let items = (0..40)
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("{{\"items\":[{items}],\"valid\":true}}")
}

fn distribution(samples: &mut [u128]) -> (u128, u128) {
    samples.sort_unstable();
    let median = samples[samples.len() / 2];
    let p95 = samples[(samples.len() * 95).div_ceil(100) - 1];
    (median, p95)
}

fn one_shot_cli_latency(root: &Path, input: &str) -> u128 {
    let binary = std::env::var("CARGO_BIN_EXE_pyglot-lab").expect("Cargo provides the lab CLI");
    let grammar = root.join("crates/pyglot-lab/grammars/json.pyglot");
    let lexer = root.join("crates/pyglot-lab/grammars/json.lex");
    let started = Instant::now();
    let mut child = Command::new(binary)
        .args([
            "parse",
            grammar.to_str().unwrap(),
            "--lexer",
            lexer.to_str().unwrap(),
            "--input",
            "-",
            "--format",
            "json",
        ])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start one-shot Pyglot CLI");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    assert!(
        child.wait().unwrap().success(),
        "one-shot CLI rejected benchmark JSON"
    );
    started.elapsed().as_micros()
}

fn request(stdin: &mut impl Write, id: i64, method: &str, params: Value) {
    send(
        stdin,
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
    );
}

fn position_of(source: &str, needle: &str, occurrence: usize) -> Value {
    let byte = source
        .match_indices(needle)
        .nth(occurrence)
        .expect("source contains requested token")
        .0;
    let prefix = &source[..byte];
    let line = prefix.bytes().filter(|value| *value == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    json!({
        "line": line,
        "character": source[line_start..byte].encode_utf16().count() as u32
    })
}

#[test]
fn persistent_server_handles_multiple_languages_and_live_edits() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = workspace_root();
    let binary = std::env::var("CARGO_BIN_EXE_pyglot-lsp").expect("Cargo provides the LSP binary");
    let startup_started = Instant::now();
    let child = Command::new(binary)
        .args([
            "--root",
            root.to_str().unwrap(),
            "--manifest",
            "crates/pyglot-lab/languages.json",
        ])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start local LSP server");
    let mut child = ChildGuard(child);
    let messages = output_receiver(child.stdout.take().unwrap());
    let mut stdin = child.stdin.take().unwrap();

    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": null,
                "rootUri": file_uri(&root),
                "capabilities": { "general": { "positionEncodings": ["utf-16"] } }
            }
        }),
    );
    let initialized = receive_until(&messages, |message| message.get("id") == Some(&json!(1)));
    let startup_micros = startup_started.elapsed().as_micros();
    assert!(initialized["result"]["capabilities"]["semanticTokensProvider"]["full"] == true);
    assert_eq!(
        initialized["result"]["capabilities"]["positionEncoding"],
        "utf-16"
    );
    send(&mut stdin, notification("initialized", json!({})));

    let grammar_path = root.join("crates/pyglot-lab/grammars/json.pyglot");
    let lexer_path = root.join("crates/pyglot-lab/grammars/json.lex");
    let input_path = root.join("crates/pyglot-lab/fixtures/editor-example.json");
    let grammar_source = std::fs::read_to_string(&grammar_path).unwrap();
    let lexer_source = std::fs::read_to_string(&lexer_path).unwrap();
    let grammar_uri = did_open(&mut stdin, &grammar_path, "pyglot", grammar_source.clone());
    let lexer_uri = did_open(&mut stdin, &lexer_path, "pyglotlex", lexer_source.clone());

    request(
        &mut stdin,
        20,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": grammar_uri},
            "position": position_of(&grammar_source, "Object", 0)
        }),
    );
    let object_definition =
        receive_until(&messages, |message| message.get("id") == Some(&json!(20)));
    assert_eq!(object_definition["result"][0]["range"]["start"]["line"], 16);
    assert_eq!(
        object_definition["result"][0]["range"]["start"]["character"],
        0
    );

    request(
        &mut stdin,
        21,
        "textDocument/references",
        json!({
            "textDocument": {"uri": grammar_uri},
            "position": position_of(&grammar_source, "Object", 0),
            "context": {"includeDeclaration": true}
        }),
    );
    let object_references =
        receive_until(&messages, |message| message.get("id") == Some(&json!(21)));
    assert_eq!(object_references["result"].as_array().unwrap().len(), 2);

    request(
        &mut stdin,
        22,
        "textDocument/hover",
        json!({
            "textDocument": {"uri": grammar_uri},
            "position": position_of(&grammar_source, "Object", 0)
        }),
    );
    let object_hover = receive_until(&messages, |message| message.get("id") == Some(&json!(22)));
    assert!(object_hover["result"]["contents"]["value"]
        .as_str()
        .unwrap()
        .contains("grammar component"));

    request(
        &mut stdin,
        23,
        "textDocument/prepareRename",
        json!({
            "textDocument": {"uri": grammar_uri},
            "position": position_of(&grammar_source, "Object", 0)
        }),
    );
    let prepared_rename = receive_until(&messages, |message| message.get("id") == Some(&json!(23)));
    assert_eq!(prepared_rename["result"]["placeholder"], "Object");

    request(
        &mut stdin,
        24,
        "textDocument/rename",
        json!({
            "textDocument": {"uri": grammar_uri},
            "position": position_of(&grammar_source, "Object", 0),
            "newName": "Map"
        }),
    );
    let object_rename = receive_until(&messages, |message| message.get("id") == Some(&json!(24)));
    assert_eq!(
        object_rename["result"]["documentChanges"][0]["textDocument"]["version"],
        1
    );
    assert_eq!(
        object_rename["result"]["documentChanges"][0]["edits"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    request(
        &mut stdin,
        25,
        "textDocument/rename",
        json!({
            "textDocument": {"uri": grammar_uri},
            "position": position_of(&grammar_source, "Object", 0),
            "newName": "Value"
        }),
    );
    let collision_rename =
        receive_until(&messages, |message| message.get("id") == Some(&json!(25)));
    assert!(collision_rename["result"].is_null());

    request(
        &mut stdin,
        26,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": lexer_uri},
            "position": position_of(&lexer_source, "STRING", 1)
        }),
    );
    let emitted_terminal_definition =
        receive_until(&messages, |message| message.get("id") == Some(&json!(26)));
    assert_eq!(emitted_terminal_definition["result"][0]["uri"], grammar_uri);
    assert_eq!(
        emitted_terminal_definition["result"][0]["range"]["start"]["line"],
        7
    );
    let input_uri = did_open(
        &mut stdin,
        &input_path,
        "json",
        std::fs::read_to_string(&input_path).unwrap(),
    );

    request(
        &mut stdin,
        2,
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": input_uri } }),
    );
    let symbols = receive_until(&messages, |message| message.get("id") == Some(&json!(2)));
    assert_eq!(symbols["result"][0]["name"], "Value");

    request(
        &mut stdin,
        3,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": input_uri } }),
    );
    let tokens = receive_until(&messages, |message| message.get("id") == Some(&json!(3)));
    let token_types = initialized["result"]["capabilities"]["semanticTokensProvider"]["legend"]
        ["tokenTypes"]
        .as_array()
        .unwrap();
    let token_modifiers = initialized["result"]["capabilities"]["semanticTokensProvider"]["legend"]
        ["tokenModifiers"]
        .as_array()
        .unwrap();
    let property_type = token_types
        .iter()
        .position(|value| value == "property")
        .unwrap() as u64;
    let string_type = token_types
        .iter()
        .position(|value| value == "string")
        .unwrap() as u64;
    let declaration_modifier = token_modifiers
        .iter()
        .position(|value| value == "declaration")
        .unwrap();
    let semantic_data = tokens["result"]["data"].as_array().unwrap();
    let property_role = semantic_data.chunks_exact(5).any(|token| {
        token[3].as_u64() == Some(property_type)
            && token[4].as_u64().unwrap_or(0) & (1u64 << declaration_modifier) != 0
    });
    let string_value = semantic_data
        .chunks_exact(5)
        .any(|token| token[3].as_u64() == Some(string_type));
    assert!(
        property_role,
        "same-terminal member name lacked a structural property role"
    );
    assert!(string_value, "string value lost its lexical role");

    did_change(&mut stdin, &input_uri, 2, "[\r\n\"😀\"@\r\n]\r\n");
    let lexical = receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == input_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .is_empty()
    });
    let lexical_diagnostic = &lexical["params"]["diagnostics"][0];
    assert_eq!(lexical_diagnostic["code"], "lexical_failure");
    assert_eq!(lexical_diagnostic["range"]["start"]["line"], 1);
    assert_eq!(lexical_diagnostic["range"]["end"]["line"], 1);
    assert_eq!(lexical_diagnostic["range"]["start"]["character"], 4);
    assert_eq!(lexical_diagnostic["range"]["end"]["character"], 5);

    did_change(&mut stdin, &input_uri, 1, "{\"stale\":true}");
    request(
        &mut stdin,
        4,
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": input_uri } }),
    );
    let partial_symbols = receive_until(&messages, |message| message.get("id") == Some(&json!(4)));
    assert!(partial_symbols["result"].as_array().unwrap().is_empty());
    request(
        &mut stdin,
        5,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": input_uri } }),
    );
    let partial_tokens = receive_until(&messages, |message| message.get("id") == Some(&json!(5)));
    assert!(partial_tokens["result"]["data"].as_array().unwrap().len() >= 10);

    let has_token_type = |response: &Value, name: &str| {
        let token_type = token_types.iter().position(|value| value == name).unwrap() as u64;
        response["result"]["data"]
            .as_array()
            .unwrap()
            .chunks_exact(5)
            .any(|token| token[3].as_u64() == Some(token_type))
    };
    request(
        &mut stdin,
        6,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": grammar_uri } }),
    );
    let grammar_tokens = receive_until(&messages, |message| message.get("id") == Some(&json!(6)));
    assert!(has_token_type(&grammar_tokens, "keyword"));
    assert!(has_token_type(&grammar_tokens, "type"));
    request(
        &mut stdin,
        7,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": lexer_uri } }),
    );
    let lexer_tokens = receive_until(&messages, |message| message.get("id") == Some(&json!(7)));
    assert!(has_token_type(&lexer_tokens, "regexp"));
    assert!(has_token_type(&lexer_tokens, "operator"));
    assert!(has_token_type(&lexer_tokens, "comment"));

    let external_grammar_uri = did_open(
        &mut stdin,
        &root.join("target/editor-description.pyglot"),
        "pyglot",
        std::fs::read_to_string(&grammar_path).unwrap(),
    );
    request(
        &mut stdin,
        10,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": external_grammar_uri } }),
    );
    let external_grammar_tokens =
        receive_until(&messages, |message| message.get("id") == Some(&json!(10)));
    assert!(has_token_type(&external_grammar_tokens, "keyword"));
    let external_lexer_uri = did_open(
        &mut stdin,
        &root.join("target/editor-description.lex"),
        "pyglotlex",
        std::fs::read_to_string(&lexer_path).unwrap(),
    );
    request(
        &mut stdin,
        11,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": external_lexer_uri } }),
    );
    let external_lexer_tokens =
        receive_until(&messages, |message| message.get("id") == Some(&json!(11)));
    assert!(has_token_type(&external_lexer_tokens, "regexp"));

    let meta_grammar_path = root.join("crates/pyglot-lab/grammars/pyglot-grammar.pyglot");
    let meta_grammar_original = std::fs::read_to_string(&meta_grammar_path).unwrap();
    let meta_grammar_uri = did_open(
        &mut stdin,
        &meta_grammar_path,
        "pyglot",
        meta_grammar_original.clone(),
    );
    let reduced_meta_grammar = meta_grammar_original.replace(
        "Expression = Sequence (PIPE Sequence)*",
        "Expression = Sequence",
    );
    assert_ne!(reduced_meta_grammar, meta_grammar_original);
    did_change(&mut stdin, &meta_grammar_uri, 2, &reduced_meta_grammar);
    let dependent_description_error = receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == grammar_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .is_empty()
    });
    let dependent_diagnostics = dependent_description_error["params"]["diagnostics"]
        .as_array()
        .unwrap();
    assert!(dependent_diagnostics
        .iter()
        .any(|diagnostic| diagnostic["code"] != "grammar_source"));
    send(
        &mut stdin,
        notification(
            "textDocument/didClose",
            json!({ "textDocument": { "uri": meta_grammar_uri } }),
        ),
    );
    receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == grammar_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });

    did_change(&mut stdin, &lexer_uri, 2, "X = \"x\" -> X\n@");
    let lexer_error = receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == lexer_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .is_empty()
    });
    let lexer_diagnostics = lexer_error["params"]["diagnostics"].as_array().unwrap();
    assert!(lexer_diagnostics
        .iter()
        .any(|diagnostic| diagnostic["code"] == "lexer_source"));
    assert!(lexer_diagnostics
        .iter()
        .any(|diagnostic| diagnostic["code"] == "lexical_failure"));
    did_change(
        &mut stdin,
        &lexer_uri,
        3,
        &std::fs::read_to_string(&lexer_path).unwrap(),
    );
    receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == lexer_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });

    let incomplete_grammar = "axiom Value\nValue =\n@";
    did_change(&mut stdin, &grammar_uri, 2, incomplete_grammar);
    let grammar_error = receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == grammar_uri
            && !message["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .is_empty()
    });
    let grammar_diagnostics = grammar_error["params"]["diagnostics"].as_array().unwrap();
    assert!(grammar_diagnostics
        .iter()
        .any(|diagnostic| diagnostic["code"] == "grammar_source"));
    assert!(grammar_diagnostics
        .iter()
        .any(|diagnostic| diagnostic["code"] == "lexical_failure"));
    request(
        &mut stdin,
        30,
        "textDocument/definition",
        json!({
            "textDocument": {"uri": grammar_uri},
            "position": position_of(incomplete_grammar, "Value", 0)
        }),
    );
    let incomplete_definition =
        receive_until(&messages, |message| message.get("id") == Some(&json!(30)));
    assert!(incomplete_definition["result"].is_null());
    request(
        &mut stdin,
        8,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": input_uri } }),
    );
    let invalid_grammar_tokens =
        receive_until(&messages, |message| message.get("id") == Some(&json!(8)));
    assert!(
        invalid_grammar_tokens["result"]["data"]
            .as_array()
            .unwrap()
            .len()
            >= 10
    );
    request(
        &mut stdin,
        9,
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": input_uri } }),
    );
    let invalid_grammar_symbols =
        receive_until(&messages, |message| message.get("id") == Some(&json!(9)));
    assert!(invalid_grammar_symbols["result"]
        .as_array()
        .unwrap()
        .is_empty());

    did_change(
        &mut stdin,
        &grammar_uri,
        3,
        &std::fs::read_to_string(&grammar_path).unwrap(),
    );
    receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == grammar_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });
    did_change(&mut stdin, &input_uri, 3, "{\"name\":\"λ\"}\n");
    receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == input_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(Vec::is_empty)
    });

    let benchmark_input = benchmark_json();
    let mut lsp_samples = Vec::new();
    for iteration in 0..20 {
        let version = iteration + 4;
        let started = Instant::now();
        did_change(&mut stdin, &input_uri, version, &benchmark_input);
        receive_until(&messages, |message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == input_uri
                && message["params"]["version"].as_i64() == Some(i64::from(version))
                && message["params"]["diagnostics"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
        });
        lsp_samples.push(started.elapsed().as_micros());
    }
    let mut cli_samples = (0..7)
        .map(|_| one_shot_cli_latency(&root, &benchmark_input))
        .collect::<Vec<_>>();
    let (lsp_median, lsp_p95) = distribution(&mut lsp_samples);
    let (cli_median, cli_p95) = distribution(&mut cli_samples);
    println!(
        "editor latency sample: input_bytes={} JSON items=40; LSP process startup+initialize={}us; one-shot CLI median/p95={}us/{}us (n=7); persistent LSP full-change→diagnostics median/p95={}us/{}us (n=20)",
        benchmark_input.len(), startup_micros, cli_median, cli_p95, lsp_median, lsp_p95
    );

    let paren_grammar_path = root.join("crates/pyglot-lab/grammars/parentheses.pyglot");
    let paren_lexer_path = root.join("crates/pyglot-lab/grammars/parentheses.lex");
    let paren_input_path = root.join("crates/pyglot-lab/fixtures/editor-example.paren");
    let _paren_grammar_uri = did_open(
        &mut stdin,
        &paren_grammar_path,
        "pyglot",
        std::fs::read_to_string(&paren_grammar_path).unwrap(),
    );
    let _paren_lexer_uri = did_open(
        &mut stdin,
        &paren_lexer_path,
        "pyglotlex",
        std::fs::read_to_string(&paren_lexer_path).unwrap(),
    );
    let paren_uri = did_open(
        &mut stdin,
        &paren_input_path,
        "paren",
        std::fs::read_to_string(&paren_input_path).unwrap(),
    );
    request(
        &mut stdin,
        4,
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": paren_uri } }),
    );
    let paren_symbols = receive_until(&messages, |message| message.get("id") == Some(&json!(4)));
    assert_eq!(paren_symbols["result"][0]["name"], "Document");

    // Duplicate declarations have no resolved identity, but their names remain occupied for
    // collision checks and their ambiguity diagnostics must not be hidden with those identities.
    let rule_start = grammar_source.find("Value =").unwrap();
    let mut ambiguous_grammar = grammar_source[..rule_start].to_owned();
    ambiguous_grammar.push_str("terminal DuplicateTerminal\nterminal DuplicateTerminal\n");
    ambiguous_grammar.push_str(&grammar_source[rule_start..]);
    ambiguous_grammar.push_str(
        "\nDuplicateComponent = Value\nDuplicateComponent = Value\nUseDuplicateTerminal = DuplicateTerminal\nUseDuplicateComponent = DuplicateComponent\n",
    );
    let ambiguous_lexer = format!(
        "{lexer_source}\nDuplicateRule = \"x\" -> STRING\nDuplicateRule = \"y\" -> STRING\n"
    );
    did_change(&mut stdin, &grammar_uri, 4, &ambiguous_grammar);
    did_change(&mut stdin, &lexer_uri, 4, &ambiguous_lexer);

    let grammar_duplicate_diagnostics = receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == grammar_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| {
                    diagnostics.iter().any(|diagnostic| {
                        diagnostic["code"] == "symbol_duplicate"
                            && diagnostic["message"]
                                .as_str()
                                .unwrap_or("")
                                .contains("DuplicateTerminal")
                    }) && diagnostics.iter().any(|diagnostic| {
                        diagnostic["code"] == "symbol_duplicate"
                            && diagnostic["message"]
                                .as_str()
                                .unwrap_or("")
                                .contains("DuplicateComponent")
                    }) && diagnostics
                        .iter()
                        .filter(|diagnostic| diagnostic["code"] == "symbol_ambiguous")
                        .count()
                        >= 2
                })
    });
    assert!(grammar_duplicate_diagnostics["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|diagnostic| diagnostic["code"] == "symbol_ambiguous"));
    let lexer_duplicate_diagnostics = receive_until(&messages, |message| {
        message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == lexer_uri
            && message["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| {
                    diagnostics.iter().any(|diagnostic| {
                        diagnostic["code"] == "symbol_duplicate"
                            && diagnostic["message"]
                                .as_str()
                                .unwrap_or("")
                                .contains("DuplicateRule")
                    })
                })
    });
    assert!(lexer_duplicate_diagnostics["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|diagnostic| diagnostic["code"] == "symbol_duplicate"));

    for (id, uri, source, needle, occurrence, new_name) in [
        (
            60,
            grammar_uri.as_str(),
            ambiguous_grammar.as_str(),
            "Object",
            1,
            "DuplicateTerminal",
        ),
        (
            61,
            grammar_uri.as_str(),
            ambiguous_grammar.as_str(),
            "Object",
            1,
            "DuplicateComponent",
        ),
        (
            62,
            lexer_uri.as_str(),
            ambiguous_lexer.as_str(),
            "LBRACE",
            0,
            "DuplicateRule",
        ),
    ] {
        request(
            &mut stdin,
            id,
            "textDocument/rename",
            json!({
                "textDocument": {"uri": uri},
                "position": position_of(source, needle, occurrence),
                "newName": new_name
            }),
        );
        let rename = receive_until(&messages, |message| message.get("id") == Some(&json!(id)));
        assert!(
            rename["result"].is_null(),
            "renamed into occupied name {new_name}"
        );
    }

    request(&mut stdin, 5, "shutdown", json!(null));
    receive_until(&messages, |message| message.get("id") == Some(&json!(5)));
    send(&mut stdin, notification("exit", json!(null)));
    drop(stdin);
    assert!(
        child.wait().unwrap().success(),
        "LSP server exited unsuccessfully"
    );
}

// The shipped manifest registers `pyglot-query` without an authored description, and `.pgq`
// buffers are analyzed through the file-dialect query projection: `#` comments are stripped only
// on the way to the strict compiler, so every position the server hands the editor must be a
// position in the *file*. A single-line comment above code is the easy case that proves nothing:
// the projection keeps the comment's line ending, so file and analyzed line/column pairs come out
// equal. The discriminating documents here are the one whose comment holds a parenthesis and
// swallows a line (`pgq_completion_and_diagnostics_never_reparse_the_stripped_text`) and the
// oversized query whose reported fragment is truncated at a comment edge
// (`pgq_size_limit_counts_analyzed_bytes_and_refuses_completion_past_it`); a server publishing
// analyzed coordinates in either would name a position it can be shown to be wrong about. The
// remaining documents pin the surface and the refusal policy.
//
// No structural schema is associated with query buffers through the shipped manifest — the
// `pyglot-query` entry has no description to compile and declares no `schema_target`, so the
// owner receives `None` and the two consequences are pinned below as policy, not accident:
// schema-phase diagnostics are suppressed at the owner, and kind candidates are limited to the
// schema-independent category prefixes. The manifest-side association that changes this — an
// entry's optional `schema_target` naming another declared language whose compiled schema then
// validates `.pgq` buffers — is pinned by the association tests at the end of this file against
// generated manifests; the shipped catalog sets no target because no single catalog language is
// the right schema for every query buffer.

/// One server on the shipped manifest, initialized with utf-16 columns.
struct QueryServer {
    child: ChildGuard,
    stdin: std::process::ChildStdin,
    messages: Receiver<Value>,
}

impl QueryServer {
    fn start() -> Self {
        Self::start_on("crates/pyglot-lab/languages.json")
    }

    /// One server on an arbitrary `--manifest` argument, resolved against the workspace root the
    /// way the server itself resolves it. Association tests run a generated manifest through
    /// this; `start()` pins the shipped catalog on the same path.
    fn start_on(manifest: &str) -> Self {
        let root = workspace_root();
        let binary =
            std::env::var("CARGO_BIN_EXE_pyglot-lsp").expect("Cargo provides the LSP binary");
        let child = Command::new(binary)
            .args(["--root", root.to_str().unwrap(), "--manifest", manifest])
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start local LSP server");
        let mut child = ChildGuard(child);
        let messages = output_receiver(child.stdout.take().unwrap());
        let mut stdin = child.stdin.take().unwrap();
        send(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "processId": null,
                    "rootUri": file_uri(&root),
                    "capabilities": { "general": { "positionEncodings": ["utf-16"] } }
                }
            }),
        );
        let initialized = receive_until(&messages, |message| message.get("id") == Some(&json!(1)));
        assert!(
            initialized["result"]["capabilities"]["completionProvider"].is_object(),
            "the server advertises completion, because a refused completion answers with an empty \
             list rather than with \"not supported\""
        );
        send(&mut stdin, notification("initialized", json!({})));
        Self {
            child,
            stdin,
            messages,
        }
    }

    fn open(&mut self, path: &Path, text: &str) -> String {
        did_open(&mut self.stdin, path, "pyglot-query", text.to_owned())
    }

    fn change(&mut self, uri: &str, version: i32, text: &str) {
        did_change(&mut self.stdin, uri, version, text);
    }

    /// The diagnostics published for `uri` at `version`. The server handles messages in order, so
    /// waiting on the version also proves this change was the one analyzed.
    fn published(&mut self, uri: &str, version: i32) -> Value {
        receive_until(&self.messages, |message| {
            message["method"] == json!("textDocument/publishDiagnostics")
                && message["params"]["uri"] == json!(uri)
                && message["params"]["version"] == json!(version)
        })["params"]
            .clone()
    }

    /// The `result` of response `id`, skipping anything published before it.
    fn response(&mut self, id: i64) -> Value {
        receive_until(&self.messages, |message| {
            message.get("id") == Some(&json!(id))
        })["result"]
            .clone()
    }

    /// Consume messages until `sentinel` matches, collecting the URI of every
    /// `publishDiagnostics` notification seen on the way. An *absence* assertion cannot go
    /// through `published`: that helper discards everything it does not match, so the very
    /// unexpected publish that would prove spurious churn is exactly what it throws away.
    /// The sentinel is a request response, and the server handles messages in order, so once
    /// the response is on the stream every notification the preceding events produced —
    /// including a query-buffer refresh, had there been one — has already been observed.
    fn published_uris_until(&mut self, sentinel: impl Fn(&Value) -> bool) -> Vec<String> {
        let mut uris = Vec::new();
        loop {
            let message = self
                .messages
                .recv_timeout(Duration::from_secs(30))
                .expect("timed out waiting for the sentinel message");
            if message["method"] == json!("textDocument/publishDiagnostics") {
                uris.push(
                    message["params"]["uri"]
                        .as_str()
                        .expect("publishDiagnostics names its document")
                        .to_owned(),
                );
            }
            if sentinel(&message) {
                return uris;
            }
        }
    }

    /// Completion items for a file position. Every answer is a list, including a refusal's.
    fn completions(&mut self, id: i64, uri: &str, position: &Value) -> Vec<Value> {
        request(
            &mut self.stdin,
            id,
            "textDocument/completion",
            json!({ "textDocument": { "uri": uri }, "position": position }),
        );
        let result = self.response(id);
        assert_eq!(
            result["isIncomplete"],
            json!(false),
            "the candidate list the projection produced is complete for the cursor it analyzed"
        );
        result["items"]
            .as_array()
            .expect("completion answers with an item list, never a null result")
            .clone()
    }

    /// Drive the session to a clean exit: the server neither panicked nor wedged on the buffers.
    fn shutdown(mut self) {
        request(&mut self.stdin, 9999, "shutdown", json!(null));
        receive_until(&self.messages, |message| {
            message.get("id") == Some(&json!(9999))
        });
        send(&mut self.stdin, notification("exit", json!({})));
        drop(self.stdin);
        assert!(
            self.child.wait().unwrap().success(),
            "LSP server exited unsuccessfully"
        );
    }
}

/// The byte offset an LSP position names in `text`, counting columns in utf-16 code units the way
/// this session negotiated. A column inside a surrogate pair, or past the end of its line, names
/// no byte here: the helper panics instead of clamping, so a wrong server-side column fails the
/// test rather than quietly matching a different span.
fn byte_of_position(text: &str, position: &Value) -> usize {
    let line = position["line"].as_u64().expect("position has a line") as usize;
    let character = position["character"]
        .as_u64()
        .expect("position has a character") as usize;
    let line_start = text
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum::<usize>();
    let line_text = text[line_start..].split('\n').next().unwrap_or_default();
    let mut units = 0;
    for (offset, value) in line_text.char_indices() {
        if units == character {
            return line_start + offset;
        }
        units += value.len_utf16();
        assert!(
            units <= character,
            "column {character} falls inside `{value}` on line {line}, which is not a position"
        );
    }
    assert!(
        units >= character,
        "column {character} is past the end of line {line}"
    );
    line_start + line_text.len()
}

/// The document text an LSP range selects.
fn text_in_range(text: &str, range: &Value) -> String {
    text[byte_of_position(text, &range["start"])..byte_of_position(text, &range["end"])].to_owned()
}

/// Apply a completion edit the way a client does: splice `newText` over the edit's range.
fn apply_completion(text: &str, item: &Value) -> String {
    let edit = &item["textEdit"];
    let start = byte_of_position(text, &edit["range"]["start"]);
    let end = byte_of_position(text, &edit["range"]["end"]);
    let mut edited = String::with_capacity(text.len());
    edited.push_str(&text[..start]);
    edited.push_str(edit["newText"].as_str().expect("edit carries text"));
    edited.push_str(&text[end..]);
    edited
}

fn temp_buffer(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("pyglot-pgq-{name}-{}.pgq", std::process::id()))
}

/// A comment-bearing `.pgq` document gets its diagnostics at file byte positions, the publish is
/// refreshed on every change, and the definition-driven features stay empty because a query file
/// has no grammar symbols.
#[test]
fn pgq_diagnostics_are_published_at_file_byte_positions() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server = QueryServer::start();
    let buffer = temp_buffer("unclosed");
    let text = "# heading comment\n(A\n";
    let uri = server.open(&buffer, text);

    let params = server.published(&uri, 1);
    assert_eq!(
        params["version"],
        json!(1),
        "the publish carries the document version"
    );
    let diagnostics = params["diagnostics"].as_array().unwrap();
    assert_eq!(
        diagnostics.len(),
        1,
        "one unclosed pattern: {diagnostics:?}"
    );
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic["code"], json!("unclosed_pattern"));
    assert_eq!(
        diagnostic["message"],
        json!("query pattern is not closed (expected a closing delimiter)"),
        "the expectation the projection states travels in the message"
    );
    assert_eq!(
        diagnostic["severity"],
        json!(1),
        "a rejection of the query the compiler would receive is an error"
    );
    assert_eq!(diagnostic["source"], json!("Pyglot query file"));
    // The reported byte is the pattern opener. On the code line, with a single-line comment in
    // front of it, file and analyzed coordinates happen to agree; the comment-dependent proof is
    // the multi-line case in `pgq_completion_and_diagnostics_never_reparse_the_stripped_text`.
    assert_eq!(
        diagnostic["range"],
        json!({ "start": position_of(text, "(A", 0), "end": { "line": 1, "character": 1 } }),
        "the range is the opener's own byte in file coordinates"
    );
    assert_eq!(
        text_in_range(text, &diagnostic["range"]),
        "(",
        "the published range selects the query byte it diagnoses"
    );

    // A change re-analyzes and republishes. This text is syntactically complete and would produce
    // an `unknown_kind` diagnostic only if a grammar were associated; no schema is associated, so
    // the owner suppresses schema-phase diagnostics and the refreshed publish is empty.
    server.change(&uri, 2, "(component:Member)\n");
    let refreshed = server.published(&uri, 2);
    assert_eq!(
        refreshed["diagnostics"],
        json!([]),
        "schema-phase diagnostics are suppressed at the owner when no schema is associated"
    );

    // The query surface adds no definition-driven features: a query file has no grammar symbols,
    // so an empty answer is honest where a guessed symbol would not be.
    request(
        &mut server.stdin,
        30,
        "textDocument/documentSymbol",
        json!({ "textDocument": { "uri": uri } }),
    );
    assert_eq!(
        server.response(30),
        json!([]),
        "a query buffer has no grammar symbols to list"
    );
    request(
        &mut server.stdin,
        31,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": { "uri": uri } }),
    );
    assert_eq!(
        server.response(31),
        json!({ "data": [] }),
        "semantic tokens are the definition-driven surface and stay empty for a query buffer"
    );
    let _ = std::fs::remove_file(&buffer);
    server.shutdown();
}

/// Query diagnostics publish columns in the position encoding the client negotiated. The emoji is
/// one character, two UTF-16 code units and four UTF-8 bytes, so the published width says which
/// one the server used. The trailing comment on the same line pins that the range was measured
/// against the file's own bytes rather than re-derived on the comment-free text.
#[test]
fn pgq_diagnostics_use_the_negotiated_position_encoding() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server = QueryServer::start();
    let buffer = temp_buffer("encoding");
    let text = "# heading comment\n(A) \u{1f600} # trailing\n";
    let uri = server.open(&buffer, text);

    let params = server.published(&uri, 1);
    let diagnostics = params["diagnostics"].as_array().unwrap();
    assert_eq!(
        diagnostics.len(),
        1,
        "the emoji is the only query token the language rejects: {diagnostics:?}"
    );
    assert_eq!(diagnostics[0]["code"], json!("unexpected_token"));
    let start = position_of(text, "\u{1f600}", 0);
    assert_eq!(diagnostics[0]["range"]["start"], start);
    assert_eq!(
        diagnostics[0]["range"]["end"]["character"],
        start["character"].as_u64().unwrap() + 2,
        "two UTF-16 code units wide: a byte column would report four, a character column one"
    );
    assert_eq!(
        text_in_range(text, &diagnostics[0]["range"]),
        "\u{1f600}",
        "the published range selects the token it names"
    );
    let _ = std::fs::remove_file(&buffer);
    server.shutdown();
}

/// Completion in a comment-bearing document edits at file byte positions, so applying an item is
/// a plain splice of the document the editor holds.
#[test]
fn pgq_completion_edits_apply_at_file_byte_positions() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server = QueryServer::start();
    let buffer = temp_buffer("complete");
    let text = "# component:Member, no code above\n(\n";
    let uri = server.open(&buffer, text);
    server.published(&uri, 1);

    // The cursor is right after the opener, on the code line, and the replacement is zero-width:
    // for a single-line comment ahead of it, file and analyzed coordinates agree, so what this
    // case pins is that the edit is the cursor's own file position and the splice lands on the
    // code line with the comment bytes untouched.
    let cursor = json!({ "line": 1, "character": 1 });
    let items = server.completions(40, &uri, &cursor);
    let labels = items
        .iter()
        .map(|item| item["label"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        vec!["component:", "terminal:"],
        "with no schema associated only the schema-independent category prefixes are offered; the \
         comment's `component:Member` contributes nothing because comment bytes are not query text"
    );
    for item in &items {
        let label = item["label"].as_str().unwrap();
        assert_eq!(
            item["textEdit"]["range"],
            json!({ "start": cursor, "end": cursor }),
            "the replacement is the zero-width file position the cursor is at"
        );
        assert_eq!(
            item["textEdit"]["newText"],
            json!(label),
            "the edit inserts the candidate's own spelling"
        );
    }
    assert_eq!(
        apply_completion(text, &items[0]),
        "# component:Member, no code above\n(component:\n",
        "applying the edit splices the document the client holds, with nothing to re-parse"
    );

    // Inside the comment there is nothing to complete: the comment's own name fragment is not a
    // completion site, even though the same spelling appears there.
    let refused = server.completions(41, &uri, &json!({ "line": 0, "character": 2 }));
    assert!(
        refused.is_empty(),
        "a cursor inside a comment refuses to a list with no items: {refused:?}"
    );
    let _ = std::fs::remove_file(&buffer);
    server.shutdown();
}

/// A refusal is an empty list, never an error and never a relocated completion.
#[test]
fn pgq_completion_inside_a_comment_is_refused_as_an_empty_list() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server = QueryServer::start();
    let buffer = temp_buffer("comment");
    let text = "#\n(\n";
    let uri = server.open(&buffer, text);
    server.published(&uri, 1);

    // The refusal carries an anchor at the comment's boundary, which is advisory context for the
    // caller and never a completion site: completing at the position beside it would splice a
    // candidate against comment bytes. So the answer is empty, and the answer is a result rather
    // than an error because LSP completion has no "nothing to propose" failure.
    let refused = server.completions(50, &uri, &json!({ "line": 0, "character": 0 }));
    assert!(
        refused.is_empty(),
        "the cursor in the comment's only byte gets no candidates: {refused:?}"
    );

    // The same document, same request, one line down does answer: the empty list above is this
    // refusal, not a disabled or broken completion path.
    let items = server.completions(51, &uri, &json!({ "line": 1, "character": 1 }));
    assert_eq!(
        items
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["component:", "terminal:"],
        "the code position beside the comment completes"
    );
    let _ = std::fs::remove_file(&buffer);
    server.shutdown();
}

/// The empty list is the documented answer for malformed and non-query requests too: LSP
/// completion has no "nothing to propose" failure, and server-internal state must not surface
/// as a failed request. A never-opened uri and a params object without a position are the two
/// protocol-reachable shapes of that promise (the non-boundary byte refusal is library-level
/// only, because the shared position conversion snaps negotiated columns first).
#[test]
fn pgq_completion_answers_the_empty_list_for_requests_naming_no_analyzable_position() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server = QueryServer::start();
    let buffer = temp_buffer("malformed");
    let open_uri = server.open(&buffer, "(\n");
    server.published(&open_uri, 1);

    // A uri the server never opened: not an open query buffer, so the answer is the empty
    // list — while the same request shape on the open buffer still answers with items.
    let ghost = file_uri(&temp_buffer("ghost"));
    let items = server.completions(60, &ghost, &json!({ "line": 0, "character": 1 }));
    assert!(
        items.is_empty(),
        "a never-opened uri gets the empty list, not an error: {items:?}"
    );
    let items = server.completions(61, &open_uri, &json!({ "line": 0, "character": 1 }));
    assert!(
        !items.is_empty(),
        "the open buffer's own code position still completes"
    );

    // Params naming no position at all: still a result with an empty list, never an error
    // response.
    request(
        &mut server.stdin,
        62,
        "textDocument/completion",
        json!({ "textDocument": { "uri": open_uri } }),
    );
    let result = server.response(62);
    assert_eq!(
        result,
        json!({ "isIncomplete": false, "items": [] }),
        "a position-less completion is answered, not rejected"
    );

    let _ = std::fs::remove_file(&buffer);
    server.shutdown();
}

/// Nothing re-analyzes the stripped text as the document: a parenthesis inside a comment is not
/// query syntax, and the code's positions survive the comment bytes in front of it.
#[test]
fn pgq_completion_and_diagnostics_never_reparse_the_stripped_text() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server = QueryServer::start();
    let buffer = temp_buffer("stripped");
    let text = "# (\n(A\n";
    let uri = server.open(&buffer, text);

    let params = server.published(&uri, 1);
    let diagnostics = params["diagnostics"].as_array().unwrap();
    assert_eq!(
        diagnostics.len(),
        1,
        "only the real pattern is unclosed; the commented parenthesis is not query syntax: \
         {diagnostics:?}"
    );
    assert_eq!(
        text_in_range(text, &diagnostics[0]["range"]),
        "(",
        "the one diagnostic points at the code's opener, past the comment bytes"
    );

    // The analyzed text is "(\n(A\n": its name sits at line 0 column 2, so an analyzed-coordinate
    // answer would replace a byte on the comment line.
    let items = server.completions(60, &uri, &position_of(text, "A", 0));
    assert_eq!(items.len(), 2, "candidates are offered at the code's name");
    assert_eq!(
        items[0]["textEdit"]["range"],
        json!({ "start": position_of(text, "A", 0), "end": { "line": 1, "character": 2 } }),
        "the replacement covers the whole name fragment in file coordinates"
    );
    assert_eq!(
        apply_completion(text, &items[0]),
        "# (\n(component:\n",
        "the splice replaces the typed name, comment bytes untouched"
    );
    let _ = std::fs::remove_file(&buffer);
    server.shutdown();
}

/// The size bound counts analyzed bytes, not file bytes, and past it the document still publishes
/// its first-fragment diagnostic while completion answers with nothing.
#[test]
fn pgq_size_limit_counts_analyzed_bytes_and_refuses_completion_past_it() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut server = QueryServer::start();

    // One byte of query text past the bound, with a comment immediately after the bound so the
    // oversized run straddles it. The projection reports the first fragment — the byte where the
    // problem begins, truncated at the comment edge — and the hull swallowing "\nC)" would name a
    // range the analyzed text does not contain.
    let oversized_buffer = temp_buffer("oversized");
    let oversized = format!("(A{}B# c\nC)", "x".repeat(MAX_QUERY_BYTES - 2));
    let uri = server.open(&oversized_buffer, &oversized);
    let params = server.published(&uri, 1);
    let diagnostics = params["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], json!("query_too_large"));
    assert_eq!(
        diagnostics[0]["message"],
        json!(format!("query exceeds the {MAX_QUERY_BYTES}-byte limit"))
    );
    assert_eq!(
        text_in_range(&oversized, &diagnostics[0]["range"]),
        "B",
        "the first fragment only: the byte just past the analyzed bound"
    );

    // Past the bound there is no analyzed position to complete at, and inside the comment the
    // cursor is not a code position: both answer with an empty list on the same live document.
    for (id, needle, reason) in [
        (
            70,
            "C",
            "past the analyzed bound there is nothing to complete in",
        ),
        (
            71,
            "#",
            "inside a comment the cursor is not a code position",
        ),
    ] {
        let refused = server.completions(id, &uri, &position_of(&oversized, needle, 0));
        assert!(refused.is_empty(), "{reason}: {refused:?}");
    }

    // The other direction of the same boundary: this file is larger than the bound in *file* bytes
    // and stays under it once comments are stripped, so no size refusal is published at all.
    let control_buffer = temp_buffer("bounded");
    let control = format!("(A{}# comment\n)", "x".repeat(MAX_QUERY_BYTES - 11));
    assert!(
        control.len() > MAX_QUERY_BYTES,
        "the control file must exceed the bound in file bytes: {}",
        control.len()
    );
    let control_uri = server.open(&control_buffer, &control);
    assert_eq!(
        server.published(&control_uri, 1)["diagnostics"],
        json!([]),
        "the bound counts analyzed bytes; comment bytes do not push a document over it"
    );

    for buffer in [oversized_buffer, control_buffer] {
        let _ = std::fs::remove_file(buffer);
    }
    server.shutdown();
}

/// One generated association-test manifest, written under the ignored `target/` directory the
/// way the C# protocol tests write their temporary manifests (pid-suffixed, so concurrent
/// checkouts cannot collide). It declares the repository's real JSON grammar plus a
/// description-less `pyglot-query` entry routed to `.pgq`; `schema_target` is added to that
/// entry only when `target` is `Some`, which makes the association tests discriminating on the
/// field itself rather than on any other difference between the manifests.
fn temp_schema_manifest(name: &str, target: Option<&str>) -> String {
    let root = workspace_root();
    let manifest_relative = format!("target/pgq-schema-{name}-{}.json", std::process::id());
    std::fs::create_dir_all(root.join("target")).unwrap();
    let query_entry = match target {
        Some(target) => json!({
            "id": "pyglot-query",
            "extensions": ["pgq"],
            "filetype": "pyglot-query",
            "schema_target": target
        }),
        None => json!({
            "id": "pyglot-query",
            "extensions": ["pgq"],
            "filetype": "pyglot-query"
        }),
    };
    std::fs::write(
        root.join(&manifest_relative),
        serde_json::to_vec(&json!({
            "languages": [
                {
                    "id": "json",
                    "extensions": ["json"],
                    "filetype": "json",
                    "grammar": "crates/pyglot-lab/grammars/json.pyglot",
                    "lexer": "crates/pyglot-lab/grammars/json.lex"
                },
                query_entry
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    manifest_relative
}

/// A `schema_target` association makes the target language's structural schema validate `.pgq`
/// buffers: a kind absent from that schema publishes `unknown_kind` at its own spelling, a kind
/// the schema carries publishes nothing, kind completion draws its candidates from the schema
/// instead of only offering the schema-independent category prefixes, and edits to the target's
/// grammar re-publish the associated buffer with the cache's last-good discipline (no schema on
/// a rejected definition, schema again on exact-source restoration).
#[test]
fn pgq_schema_target_association_publishes_unknown_kind() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let manifest = temp_schema_manifest("fire", Some("json"));
    let mut server = QueryServer::start_on(&manifest);
    let buffer = temp_buffer("assoc");
    let text = "(component:NoSuchKind)\n";
    let uri = server.open(&buffer, text);

    let params = server.published(&uri, 1);
    let diagnostics = params["diagnostics"].as_array().unwrap();
    assert_eq!(
        diagnostics.len(),
        1,
        "the target schema is associated, so the unresolved kind is diagnosed, not suppressed: \
         {diagnostics:?}"
    );
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic["code"], json!("unknown_kind"));
    assert_eq!(
        diagnostic["message"],
        json!(
            "unknown node kind \"NoSuchKind\" in this grammar schema (expected a component kind)"
        ),
        "the schema-phase message states the grammar-relative claim the association made sound"
    );
    assert_eq!(
        diagnostic["severity"],
        json!(1),
        "a kind the target grammar cannot resolve is a rejection the strict compiler would confirm"
    );
    assert_eq!(diagnostic["source"], json!("Pyglot query file"));
    assert_eq!(
        text_in_range(text, &diagnostic["range"]),
        "NoSuchKind",
        "the range is the unresolved spelling itself, not the pattern or the category prefix"
    );

    // Kind completion now draws from the target schema: the typed name `Object` completes to the
    // JSON grammar's `Object` component, where the unassociated document offers nothing at an
    // explicit category. `Object` is itself schema-valid, so this buffer also proves the
    // association accepts kinds its schema carries: without that, the firing above could be
    // explained by "a schema is present, everything fires".
    let kind_text = "(component:Object)\n";
    let kind_buffer = temp_buffer("assockind");
    let kind_uri = server.open(&kind_buffer, kind_text);
    assert_eq!(
        server.published(&kind_uri, 1)["diagnostics"],
        json!([]),
        "a kind the target schema carries is not diagnosed"
    );
    let items = server.completions(80, &kind_uri, &json!({ "line": 0, "character": 17 }));
    let labels = items
        .iter()
        .map(|item| item["label"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        vec!["Object"],
        "the candidates are the schema's component kinds filtered by the typed prefix"
    );
    assert_eq!(
        items[0]["textEdit"]["newText"],
        json!("Object"),
        "under an explicit category the candidate inserts the bare kind name"
    );

    // The same association accepts what its schema carries on the diagnosed buffer too.
    server.change(&uri, 2, "(component:Member)\n");
    assert_eq!(
        server.published(&uri, 2)["diagnostics"],
        json!([]),
        "a kind the target schema carries is not diagnosed"
    );

    // The association makes the target language's definition a dependency of the query buffer,
    // with the cache's full last-good discipline: opening the target's grammar re-publishes the
    // associated buffer; a rejected definition exposes no last-good schema, so the unknown-kind
    // claim becomes undefined (suppressed) rather than judged against the previous plan; and
    // restoring the exact source restores the schema and the firing.
    let grammar_path = workspace_root().join("crates/pyglot-lab/grammars/json.pyglot");
    let grammar_source = std::fs::read_to_string(&grammar_path).unwrap();
    let grammar_uri = did_open(
        &mut server.stdin,
        &grammar_path,
        "pyglot",
        grammar_source.clone(),
    );
    assert_eq!(
        server.published(&uri, 2)["diagnostics"],
        json!([]),
        "opening the associated language's grammar refreshes the query buffer, which stays clean \
         on the accepted definition"
    );
    server.change(&uri, 3, "(component:NoSuchKind)\n");
    let firing = server.published(&uri, 3);
    assert_eq!(firing["diagnostics"].as_array().unwrap().len(), 1);
    did_change(
        &mut server.stdin,
        &grammar_uri,
        2,
        &format!("{grammar_source}\nBroken = MissingTerminal\n"),
    );
    assert_eq!(
        server.published(&uri, 3)["diagnostics"],
        json!([]),
        "an invalid definition exposes no last-good schema: the association resolves to absence, \
         not to the previously prepared plan"
    );
    did_change(&mut server.stdin, &grammar_uri, 3, &grammar_source);
    let refired = server.published(&uri, 3);
    assert_eq!(
        refired["diagnostics"].as_array().unwrap().len(),
        1,
        "the exact-source restoration restores the schema and the kind claim with it"
    );
    assert_eq!(refired["diagnostics"][0]["code"], json!("unknown_kind"));

    for buffer in [buffer, kind_buffer] {
        let _ = std::fs::remove_file(buffer);
    }
    server.shutdown();
}

/// The field boundary itself: the same manifest without `schema_target` keeps the association
/// absent, so the identical unknown-kind document publishes nothing and completion offers no
/// schema kind names — the owner-suppressed `None` contract, now pinned as a consequence of the
/// field's absence rather than of the manifest's shape.
#[test]
fn pgq_absent_schema_target_keeps_schema_phase_diagnostics_suppressed() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let manifest = temp_schema_manifest("absent", None);
    let mut server = QueryServer::start_on(&manifest);
    let buffer = temp_buffer("noassoc");
    let text = "(component:NoSuchKind)\n";
    let uri = server.open(&buffer, text);

    assert_eq!(
        server.published(&uri, 1)["diagnostics"],
        json!([]),
        "a compiled JSON entry is present in the manifest but not referenced: with no \
         `schema_target` no grammar is associated and the unknown kind is undefined, not false"
    );

    // Same cursor the association test completes at: an explicit category with no schema draws
    // candidates from nothing, so the answer is the empty list, not a prefix guess.
    let kind_text = "(component:Object)\n";
    let kind_buffer = temp_buffer("noassockind");
    let kind_uri = server.open(&kind_buffer, kind_text);
    let items = server.completions(81, &kind_uri, &json!({ "line": 0, "character": 17 }));
    assert!(
        items.is_empty(),
        "without an association, kind completion proposes no names: {items:?}"
    );

    for buffer in [buffer, kind_buffer] {
        let _ = std::fs::remove_file(buffer);
    }
    server.shutdown();
}

/// An unknown `schema_target` id is a manifest defect, not a runtime state: startup stops before
/// the protocol begins with the existing manifest-error path, naming both the carrying entry and
/// the unknown target. It is not silently dropped into schema absence — a typo must not look
/// like the honest unassociated state.
#[test]
fn pgq_unknown_schema_target_stops_startup_with_a_named_diagnostic() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let manifest = temp_schema_manifest("unknown", Some("nosuchlanguage"));
    let root = workspace_root();
    let binary = std::env::var("CARGO_BIN_EXE_pyglot-lsp").expect("Cargo provides the LSP binary");
    let mut child = Command::new(binary)
        .args(["--root", root.to_str().unwrap(), "--manifest", &manifest])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the server on the rejected manifest");
    // Closing stdin bounds the wait deterministically: a manifest the server wrongly accepts
    // reaches `initialize_start`, sees the closed pipe instead of an `initialize` request, and
    // exits with an initialize failure whose stderr lacks the schema_target wording — so the
    // assertion below still fails rather than hanging on a server waiting for input.
    drop(child.stdin.take());
    let output = child
        .wait_with_output()
        .expect("run the server on the rejected manifest");
    assert!(
        !output.status.success(),
        "a manifest with an unknown schema_target must stop startup"
    );
    let stderr = String::from_utf8(output.stderr).expect("startup diagnostics are UTF-8");
    assert!(
        stderr.contains("pyglot-query")
            && stderr.contains("schema_target")
            && stderr.contains("nosuchlanguage"),
        "the startup failure names the carrying entry and the unknown target: {stderr}"
    );
}

/// A `schema_target` naming a declared language that never enters the definition cache — the
/// C# frontend entry owns a frontend, not a compiled plan — resolves to schema absence exactly
/// like an absent field: nothing is fabricated, no compile is triggered for the target, and the
/// owner keeps suppressing schema-phase diagnostics. "Configured but not compiled" and "absent"
/// share the `None` contract; only an unknown id is a startup defect.
#[test]
fn pgq_schema_target_without_compiled_schema_behaves_as_absence() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = workspace_root();
    let manifest_relative = format!("target/pgq-schema-dead-{}.json", std::process::id());
    std::fs::create_dir_all(root.join("target")).unwrap();
    std::fs::write(
        root.join(&manifest_relative),
        serde_json::to_vec(&json!({
            "languages": [
                {
                    "id": "json",
                    "extensions": ["json"],
                    "filetype": "json",
                    "grammar": "crates/pyglot-lab/grammars/json.pyglot",
                    "lexer": "crates/pyglot-lab/grammars/json.lex"
                },
                {
                    "id": "pyglot-query",
                    "extensions": ["pgq"],
                    "filetype": "pyglot-query",
                    "schema_target": "csharp"
                }
            ],
            "csharp": { "extensions": ["cs"], "language_version": null }
        }))
        .unwrap(),
    )
    .unwrap();
    let mut server = QueryServer::start_on(&manifest_relative);
    let buffer = temp_buffer("deadtarget");
    let text = "(component:NoSuchKind)\n";
    let uri = server.open(&buffer, text);

    assert_eq!(
        server.published(&uri, 1)["diagnostics"],
        json!([]),
        "a declared target without a compiled schema associates nothing; the unknown kind stays \
         undefined, not false"
    );
    let _ = std::fs::remove_file(buffer);
    server.shutdown();
}

/// The association filter is a churn promise, not just a correctness one: a grammar event
/// re-publishes only the query buffers whose manifest association points at it. An open
/// `.pgq` buffer with no `schema_target` must see no `publishDiagnostics` at all when an
/// unrelated grammar is opened or edited — its schema answer is absence whatever that
/// grammar compiles to, so a refresh would churn a publish without adding information.
/// The absence is asserted on the message stream (a response sentinel bounds each window
/// because the server handles messages in order), and the same window is required to
/// contain the grammar document's own publish so the window cannot pass vacuously.
#[test]
fn pgq_grammar_event_republishes_only_associated_query_buffers() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let manifest = temp_schema_manifest("churn", None);
    let mut server = QueryServer::start_on(&manifest);
    let buffer = temp_buffer("churn");
    let uri = server.open(&buffer, "(component:NoSuchKind)\n");
    assert_eq!(server.published(&uri, 1)["diagnostics"], json!([]));

    let grammar_path = workspace_root().join("crates/pyglot-lab/grammars/json.pyglot");
    let grammar_source = std::fs::read_to_string(&grammar_path).unwrap();
    let grammar_uri = did_open(
        &mut server.stdin,
        &grammar_path,
        "pyglot",
        grammar_source.clone(),
    );
    request(
        &mut server.stdin,
        997,
        "textDocument/completion",
        json!({
            "textDocument": { "uri": grammar_uri },
            "position": { "line": 0, "character": 0 }
        }),
    );
    let on_open = server.published_uris_until(|message| message.get("id") == Some(&json!(997)));
    assert!(
        on_open.contains(&grammar_uri),
        "the grammar's own open published, so the absence window below is real: {on_open:?}"
    );
    assert!(
        !on_open.contains(&uri),
        "a buffer without a schema_target holds no dependency on this grammar; refreshing it \
         would churn publishes whose content cannot change: {on_open:?}"
    );

    did_change(
        &mut server.stdin,
        &grammar_uri,
        2,
        &format!("{grammar_source}\nBroken = MissingTerminal\n"),
    );
    request(
        &mut server.stdin,
        996,
        "textDocument/completion",
        json!({
            "textDocument": { "uri": grammar_uri },
            "position": { "line": 0, "character": 0 }
        }),
    );
    let on_change = server.published_uris_until(|message| message.get("id") == Some(&json!(996)));
    assert!(
        on_change.contains(&grammar_uri),
        "the rejected definition published for the grammar document itself: {on_change:?}"
    );
    assert!(
        !on_change.contains(&uri),
        "a grammar edit reaches only associated query buffers; this one declares no target: \
         {on_change:?}"
    );

    let _ = std::fs::remove_file(buffer);
    server.shutdown();
}
