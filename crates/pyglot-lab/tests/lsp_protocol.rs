#![cfg(feature = "lsp")]

use std::io::{BufRead, BufReader, Read, Write};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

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

// The proposed `.pgq` registration routes editor filetypes to `pyglot-query`, but that manifest
// entry carries no authored description yet, so the server must treat `.pgq` buffers as
// unanalyzed: the document is never stored, nothing is published for it, and symbol/token
// requests degrade to empty results instead of panicking or guessing. This pins the
// proposal's "registration only" boundary until a description exists.
#[test]
fn pgq_buffers_are_routed_but_never_analyzed() {
    let _test_guard = LSP_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = workspace_root();
    let binary = std::env::var("CARGO_BIN_EXE_pyglot-lsp").expect("Cargo provides the LSP binary");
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
    assert!(
        initialized.get("result").is_some(),
        "the server initializes with the manifest carrying the description-less entry"
    );
    send(&mut stdin, notification("initialized", json!({})));

    // A `.pgq` buffer in the editor's proposed language. The file need not exist for the
    // server's path-based classification; it is written anyway so the probe is realistic.
    let buffer = std::env::temp_dir().join(format!("pyglot-pgq-probe-{}.pgq", std::process::id()));
    std::fs::write(&buffer, "(component:Member)\n").unwrap();
    let uri = did_open(
        &mut stdin,
        &buffer,
        "pyglot-query",
        "(component:Member)\n".to_owned(),
    );

    // The server processes messages in order, so anything published in response to didOpen
    // arrives before the answer to a later request. Consume everything up to the symbol
    // response and assert that nothing targeted the buffer.
    request(
        &mut stdin,
        30,
        "textDocument/documentSymbol",
        json!({ "textDocument": {"uri": uri} }),
    );
    let mut seen = Vec::new();
    loop {
        let message = messages
            .recv_timeout(Duration::from_secs(30))
            .expect("timed out waiting for the documentSymbol response");
        if message.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
        {
            assert_ne!(
                message["params"]["uri"].as_str(),
                Some(uri.as_str()),
                "the proposed language must not receive diagnostics until a description exists"
            );
        }
        let is_response = message.get("id") == Some(&json!(30));
        seen.push(message);
        if is_response {
            break;
        }
    }
    assert_eq!(
        seen.last().unwrap()["result"],
        json!([]),
        "an unanalyzed buffer yields no document symbols"
    );

    request(
        &mut stdin,
        31,
        "textDocument/semanticTokens/full",
        json!({ "textDocument": {"uri": uri} }),
    );
    let tokens = receive_until(&messages, |message| message.get("id") == Some(&json!(31)));
    assert_eq!(
        tokens["result"],
        json!({ "data": [] }),
        "an unanalyzed buffer yields no semantic tokens"
    );

    // Clean shutdown proves the server neither panicked nor wedged on the unanalyzed buffer.
    request(&mut stdin, 5, "shutdown", json!(null));
    receive_until(&messages, |message| message.get("id") == Some(&json!(5)));
    send(&mut stdin, notification("exit", json!(null)));
    drop(stdin);
    let _ = std::fs::remove_file(&buffer);
    assert!(
        child.wait().unwrap().success(),
        "LSP server exited unsuccessfully"
    );
}
