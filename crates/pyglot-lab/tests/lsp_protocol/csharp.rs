use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use url::Url;

struct ChildGuard(Child);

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
        .expect("absolute path has a file URI")
        .to_string()
}

fn send(stdin: &mut impl Write, message: Value) {
    let body = serde_json::to_vec(&message).expect("message serializes");
    write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
    stdin.write_all(&body).unwrap();
    stdin.flush().unwrap();
}

fn read_message(reader: &mut impl BufRead) -> std::io::Result<Value> {
    let mut length = None;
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
            length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(std::io::Error::other)?,
            );
        }
    }
    let mut body = vec![
        0;
        length.ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "missing Content-Length")
        })?
    ];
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

fn receive_until(receiver: &Receiver<Value>, predicate: impl FnMut(&Value) -> bool) -> Value {
    let mut predicate = predicate;
    loop {
        let message = receiver
            .recv_timeout(Duration::from_secs(20))
            .expect("timed out waiting for an LSP message");
        if predicate(&message) {
            return message;
        }
    }
}

fn start_server(
    root: &Path,
    manifest: &str,
    encoding: &str,
) -> (ChildGuard, Receiver<Value>, ChildStdin, Value) {
    let binary = std::env::var("CARGO_BIN_EXE_pyglot-lsp").expect("Cargo provides the LSP binary");
    let mut child = ChildGuard(
        Command::new(binary)
            .args(["--root", root.to_str().unwrap(), "--manifest", manifest])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start local LSP server"),
    );
    let messages = output_receiver(child.0.stdout.take().unwrap());
    let mut stdin = child.0.stdin.take().unwrap();
    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": null,
                "rootUri": file_uri(root),
                "capabilities": { "general": { "positionEncodings": [encoding] } }
            }
        }),
    );
    let initialized = receive_until(&messages, |message| message.get("id") == Some(&json!(1)));
    assert!(
        initialized.get("error").is_none(),
        "initialize failed: {initialized}"
    );
    assert_eq!(
        initialized["result"]["capabilities"]["positionEncoding"],
        encoding
    );
    send(
        &mut stdin,
        json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
    );
    (
        child,
        messages,
        stdin,
        initialized["result"]["capabilities"].clone(),
    )
}

fn did_open(stdin: &mut impl Write, path: &Path, text: &str) -> String {
    let uri = file_uri(path);
    send(
        stdin,
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": { "textDocument": {
                "uri": uri,
                "languageId": "csharp",
                "version": 1,
                "text": text
            } }
        }),
    );
    uri
}

fn request(stdin: &mut impl Write, id: u64, method: &str, params: Value) {
    send(
        stdin,
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
    );
}

fn request_result(
    stdin: &mut impl Write,
    messages: &Receiver<Value>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    request(stdin, id, method, params);
    let response = receive_until(messages, |message| message.get("id") == Some(&json!(id)));
    assert!(
        response.get("error").is_none(),
        "{method} failed: {response}"
    );
    response["result"].clone()
}

fn lsp_position(source: &str, byte_offset: usize, encoding: &str) -> Value {
    let prefix = &source[..byte_offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let mut line_prefix = prefix.rsplit('\n').next().unwrap_or_default();
    if let Some(without_cr) = line_prefix.strip_suffix('\r') {
        line_prefix = without_cr;
    }
    let character = match encoding {
        "utf-8" => line_prefix.len() as u32,
        "utf-16" => line_prefix.encode_utf16().count() as u32,
        "utf-32" => line_prefix.chars().count() as u32,
        _ => unreachable!("test offers a supported encoding"),
    };
    json!({ "line": line, "character": character })
}

fn decoded_tokens(data: &Value, legend: &Value) -> Vec<(u32, u32, u32, String, u32)> {
    let types = legend["tokenTypes"].as_array().unwrap();
    let mut line = 0u32;
    let mut start = 0u32;
    data.as_array()
        .unwrap()
        .chunks_exact(5)
        .map(|encoded| {
            let delta_line = encoded[0].as_u64().unwrap() as u32;
            let delta_start = encoded[1].as_u64().unwrap() as u32;
            line += delta_line;
            start = if delta_line == 0 {
                start + delta_start
            } else {
                delta_start
            };
            (
                line,
                start,
                encoded[2].as_u64().unwrap() as u32,
                types[encoded[3].as_u64().unwrap() as usize]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                encoded[4].as_u64().unwrap() as u32,
            )
        })
        .collect()
}

fn whole_document_range() -> Value {
    json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 100, "character": 0 } })
}

#[test]
fn csharp_lsp_maps_spans_symbols_folds_and_actions_in_all_encodings() {
    let root = workspace_root();
    let source = "class C {\r\n string M() { string s = \"😀\"; Widget item = new Widget(); return s; }\r\n}\r\n";
    let finding_start = source.find("new Widget()").unwrap();
    let finding_end = finding_start + "new Widget()".len();
    let string_start = source.find("\"😀\"").unwrap();

    for encoding in ["utf-8", "utf-16", "utf-32"] {
        let (_child, messages, mut stdin, capabilities) =
            start_server(&root, "crates/pyglot-lab/languages.json", encoding);
        assert_eq!(
            capabilities["codeActionProvider"]["codeActionKinds"][0],
            "refactor.rewrite"
        );
        assert_eq!(capabilities["foldingRangeProvider"], true);
        assert_eq!(capabilities["experimental"]["pyglotCsharpStatus"], true);
        let path = root.join(format!("target/csharp-encoding-{encoding}.cs"));
        let uri = did_open(&mut stdin, &path, source);
        let published = receive_until(&messages, |message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == uri
                && message["params"]["version"] == 1
        });
        assert!(published["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty());

        let status = request_result(
            &mut stdin,
            &messages,
            2,
            "pyglot/csharpStatus",
            json!({ "textDocument": { "uri": uri } }),
        );
        assert_eq!(status["parseStatus"], "AcceptedSubset");
        assert_eq!(status["csharpSyntaxValidity"], "not_checked");
        assert_eq!(status["semanticAnalysis"], "not_performed");
        assert_eq!(status["documentVersion"], 1);

        let token_response = request_result(
            &mut stdin,
            &messages,
            3,
            "textDocument/semanticTokens/full",
            json!({ "textDocument": { "uri": uri } }),
        );
        let tokens = decoded_tokens(
            &token_response["data"],
            &capabilities["semanticTokensProvider"]["legend"],
        );
        assert!(tokens.iter().any(|token| token.3 == "keyword"));
        assert!(tokens.iter().any(|token| token.3 == "type" && token.4 != 0));
        let string_position = lsp_position(source, string_start, encoding);
        let string_token = tokens
            .iter()
            .find(|token| {
                token.3 == "string"
                    && token.0 == string_position["line"]
                    && token.1 == string_position["character"]
            })
            .expect("Unicode string remains a lexical token");
        let expected_string_length = match encoding {
            "utf-8" => 6,
            "utf-16" => 4,
            "utf-32" => 3,
            _ => unreachable!(),
        };
        assert_eq!(string_token.2, expected_string_length);

        let symbols = request_result(
            &mut stdin,
            &messages,
            4,
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": uri } }),
        );
        assert_eq!(symbols[0]["name"], "C");
        assert_eq!(symbols[0]["children"][0]["name"], "M");
        let folds = request_result(
            &mut stdin,
            &messages,
            5,
            "textDocument/foldingRange",
            json!({ "textDocument": { "uri": uri } }),
        );
        assert!(!folds.as_array().unwrap().is_empty());

        let start = lsp_position(source, finding_start, encoding);
        let end = lsp_position(source, finding_end, encoding);
        let actions = request_result(
            &mut stdin,
            &messages,
            6,
            "textDocument/codeAction",
            json!({
                "textDocument": { "uri": uri },
                "range": { "start": start, "end": end },
                "context": { "diagnostics": [], "only": ["refactor.rewrite"] }
            }),
        );
        assert_eq!(actions.as_array().unwrap().len(), 1);
        let action = &actions[0];
        // Unknown configured LangVersion: the candidate is a display-only
        // preview with no applicable edit and no preferred flag, because the
        // transformation is syntactic-only and cannot be verified.
        assert!(action["title"]
            .as_str()
            .unwrap()
            .contains("LangVersion unknown"));
        assert!(action["title"]
            .as_str()
            .unwrap()
            .contains("no semantic verification"));
        assert_eq!(action["kind"], "refactor.rewrite");
        assert_eq!(action["isPreferred"], false);
        assert!(
            action.get("edit").is_none(),
            "unknown LangVersion previews carry no edit"
        );
        assert_eq!(action["data"]["evidence"], "syntactic_pattern_only");
        assert_eq!(action["data"]["semanticAnalysis"], "not_performed");
        assert_eq!(action["data"]["captures"].as_array().unwrap().len(), 4);

        let navigation = request_result(
            &mut stdin,
            &messages,
            7,
            "pyglot/syntaxNavigation",
            json!({
                "textDocument": { "uri": uri },
                "position": start
            }),
        );
        assert_eq!(navigation["uri"], uri);
        assert_eq!(navigation["documentVersion"], 1);
        assert!(!navigation["component"].as_str().unwrap().is_empty());

        let invalid_source = "class C {\r\n void M() { string s = \"😀\"; goto(1); }\r\n}\r\n";
        let goto_start = invalid_source.find("goto(1)").unwrap();
        let invalid_uri = did_open(
            &mut stdin,
            &root.join(format!("target/csharp-invalid-{encoding}.cs")),
            invalid_source,
        );
        let diagnostic_message = receive_until(&messages, |message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == invalid_uri
                && message["params"]["version"] == 1
        });
        let diagnostics = diagnostic_message["params"]["diagnostics"]
            .as_array()
            .unwrap();
        let parse_diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic["code"] == "csharp.parse.unexpected_token")
            .expect("subset rejection uses a parse diagnostic, not a C# compiler error");
        assert_eq!(parse_diagnostic["severity"], 2);
        assert_eq!(
            parse_diagnostic["range"]["start"],
            lsp_position(invalid_source, goto_start, encoding)
        );
        assert!(diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "csharp.coverage.subset_mismatch"));
        assert!(diagnostics
            .iter()
            .all(|diagnostic| diagnostic["severity"] != 1));
        let invalid_status = request_result(
            &mut stdin,
            &messages,
            8,
            "pyglot/csharpStatus",
            json!({ "textDocument": { "uri": invalid_uri } }),
        );
        assert_eq!(invalid_status["parseStatus"], "NotAccepted");
        assert_eq!(invalid_status["csharpSyntaxValidity"], "not_checked");
        assert_eq!(invalid_status["semanticAnalysis"], "not_performed");
    }
}

#[test]
fn csharp_lsp_preserves_capability_case_statuses_and_lexical_fallback() {
    let root = workspace_root();
    let (_child, messages, mut stdin, _capabilities) =
        start_server(&root, "crates/pyglot-lab/languages.json", "utf-16");
    // Iterate the complete shared capability manifest instead of a hardcoded
    // case list so corpus additions are covered automatically.
    let manifest_text = std::fs::read_to_string(
        root.join("crates/csharp-modernize/fixtures/capabilities/corpus.json"),
    )
    .unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&manifest_text).unwrap();
    let cases = manifest["cases"].as_array().unwrap();
    for (index, case) in cases.iter().enumerate() {
        let case_id = case["id"].as_str().unwrap();
        let expected_status = case["frontend"]["parse_status"].as_str().unwrap();
        let accepted = expected_status == "AcceptedSubset";
        let path = root.join(format!(
            "crates/csharp-modernize/fixtures/capabilities/{}",
            case["fixture"].as_str().unwrap()
        ));
        let source = std::fs::read_to_string(&path).unwrap();
        let uri = did_open(&mut stdin, &path, &source);
        let id = (index as u64) * 4 + 2;
        let status = request_result(
            &mut stdin,
            &messages,
            id,
            "pyglot/csharpStatus",
            json!({ "textDocument": { "uri": uri } }),
        );
        assert_eq!(status["parseStatus"], expected_status, "{case_id}");
        assert_eq!(status["semanticAnalysis"], "not_performed", "{case_id}");
        assert_eq!(status["csharpSyntaxValidity"], "not_checked", "{case_id}");
        let symbols = request_result(
            &mut stdin,
            &messages,
            id + 1,
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": uri } }),
        );
        assert_eq!(
            !symbols.as_array().unwrap().is_empty(),
            accepted,
            "{case_id}"
        );
        let semantic = request_result(
            &mut stdin,
            &messages,
            id + 2,
            "textDocument/semanticTokens/full",
            json!({ "textDocument": { "uri": uri } }),
        );
        // The lexical fallback: even a stopped lexical pass publishes the
        // token prefix.
        assert!(
            !semantic["data"].as_array().unwrap().is_empty(),
            "lexical tokens survive for {case_id}"
        );
        let actions = request_result(
            &mut stdin,
            &messages,
            id + 3,
            "textDocument/codeAction",
            json!({
                "textDocument": { "uri": uri },
                "range": whole_document_range(),
                "context": { "diagnostics": [] }
            }),
        );
        assert!(
            actions.as_array().unwrap().is_empty(),
            "unexpected modernization candidate for {case_id}"
        );
        // Parse rejections expose a coverage issue; a raw lexical failure is
        // reported as a diagnostic without a coverage issue, so the assertion
        // applies to NotAccepted cases only.
        if expected_status == "NotAccepted" {
            assert!(
                !status["coverageIssueCodes"].as_array().unwrap().is_empty(),
                "missing honest coverage status for {case_id}"
            );
        }
    }
}

#[test]
fn csharp_lsp_suppresses_modernization_for_configured_pre_csharp9() {
    let root = workspace_root();
    let manifest_relative = format!("target/csharp-lsp-v8-{}.json", std::process::id());
    std::fs::create_dir_all(root.join("target")).unwrap();
    std::fs::write(
        root.join(&manifest_relative),
        serde_json::to_vec(&json!({
            "languages": [],
            "csharp": { "extensions": ["cs"], "language_version": 8 }
        }))
        .unwrap(),
    )
    .unwrap();
    let (_child, messages, mut stdin, _capabilities) =
        start_server(&root, &manifest_relative, "utf-16");
    let source = "class C { void M() { Widget item = new Widget(); } }";
    let uri = did_open(&mut stdin, &root.join("target/csharp-v8.cs"), source);
    let status = request_result(
        &mut stdin,
        &messages,
        2,
        "pyglot/csharpStatus",
        json!({ "textDocument": { "uri": uri } }),
    );
    assert_eq!(status["parseStatus"], "AcceptedSubset");
    let actions = request_result(
        &mut stdin,
        &messages,
        3,
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": uri },
            "range": whole_document_range(),
            "context": { "diagnostics": [] }
        }),
    );
    assert!(actions.as_array().unwrap().is_empty());
}

#[test]
fn csharp_lsp_offers_executable_modernization_only_for_configured_csharp9_or_later() {
    let root = workspace_root();
    let manifest_relative = format!("target/csharp-lsp-v9-{}.json", std::process::id());
    std::fs::create_dir_all(root.join("target")).unwrap();
    std::fs::write(
        root.join(&manifest_relative),
        serde_json::to_vec(&json!({
            "languages": [],
            "csharp": { "extensions": ["cs"], "language_version": 9 }
        }))
        .unwrap(),
    )
    .unwrap();
    let (_child, messages, mut stdin, _capabilities) =
        start_server(&root, &manifest_relative, "utf-16");
    let source = "class C { void M() { Widget item = new Widget(); } }";
    let uri = did_open(&mut stdin, &root.join("target/csharp-v9.cs"), source);
    let status = request_result(
        &mut stdin,
        &messages,
        2,
        "pyglot/csharpStatus",
        json!({ "textDocument": { "uri": uri } }),
    );
    assert_eq!(status["parseStatus"], "AcceptedSubset");
    let actions = request_result(
        &mut stdin,
        &messages,
        3,
        "textDocument/codeAction",
        json!({
            "textDocument": { "uri": uri },
            "range": whole_document_range(),
            "context": { "diagnostics": [] }
        }),
    );
    let actions = actions.as_array().unwrap();
    assert_eq!(
        actions.len(),
        1,
        "configured C# 9 offers the executable candidate"
    );
    let action = &actions[0];
    assert!(action["title"]
        .as_str()
        .unwrap()
        .contains("configured C# 9"));
    assert!(action["title"]
        .as_str()
        .unwrap()
        .contains("no semantic verification"));
    // The transformation is syntactic-only, so it is never preferred even
    // when the configured version supports target-typed new.
    assert_eq!(action["isPreferred"], false);
    let edit = &action["edit"]["documentChanges"][0];
    assert_eq!(edit["textDocument"]["uri"], uri);
    assert_eq!(edit["textDocument"]["version"], 1);
    assert_eq!(edit["edits"][0]["newText"], "new()");
}
