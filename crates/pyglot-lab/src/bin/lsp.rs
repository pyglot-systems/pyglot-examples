use std::collections::{BTreeSet, HashMap, HashSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::{
    Diagnostic, DiagnosticSeverity, Position, PublishDiagnosticsParams, Range, SymbolKind, Uri,
};
use pyglot_lab::analysis::{
    AnalysisDiagnostic, ByteSpan, ConfigureReport, DefinitionCache, InspectionReport, StructureNode,
};
use pyglot_lab::highlighting::{apply_highlights, HighlightConfiguration};
use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

const BASE_TOKEN_TYPES: &[&str] = &[
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "event",
    "function",
    "method",
    "macro",
    "keyword",
    "modifier",
    "comment",
    "string",
    "number",
    "regexp",
    "operator",
    "decorator",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PositionEncoding {
    Utf8,
    Utf16,
    Utf32,
}

impl PositionEncoding {
    fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf16 => "utf-16",
            Self::Utf32 => "utf-32",
        }
    }

    fn column(self, text: &str) -> u32 {
        match self {
            Self::Utf8 => text.len() as u32,
            Self::Utf16 => text.encode_utf16().count() as u32,
            Self::Utf32 => text.chars().count() as u32,
        }
    }
}

fn negotiate_position_encoding(params: &Value) -> Result<PositionEncoding, Box<dyn Error>> {
    let Some(encodings) = params
        .pointer("/capabilities/general/positionEncodings")
        .and_then(Value::as_array)
    else {
        return Ok(PositionEncoding::Utf16);
    };
    for encoding in encodings.iter().filter_map(Value::as_str) {
        match encoding {
            "utf-8" => return Ok(PositionEncoding::Utf8),
            "utf-16" => return Ok(PositionEncoding::Utf16),
            "utf-32" => return Ok(PositionEncoding::Utf32),
            _ => {}
        }
    }
    Err("client did not offer a supported LSP position encoding".into())
}

#[derive(Deserialize)]
struct Manifest {
    languages: Vec<LanguageConfig>,
    #[serde(default)]
    description_languages: DescriptionLanguages,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct DescriptionLanguages {
    grammar: String,
    lexer: String,
}

#[derive(Clone, Deserialize)]
struct LanguageConfig {
    id: String,
    extensions: Vec<String>,
    #[allow(dead_code)]
    filetype: String,
    grammar: String,
    lexer: String,
    #[allow(dead_code)]
    example: Option<String>,
    highlights: HighlightConfiguration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DocumentRole {
    Grammar,
    Lexer,
    Target,
}

struct LanguageState {
    config: LanguageConfig,
    grammar_path: PathBuf,
    lexer_path: PathBuf,
    grammar_uri: Uri,
    lexer_uri: Uri,
    grammar_source: String,
    lexer_source: String,
}

struct OpenDocument {
    uri: Uri,
    path: PathBuf,
    language: String,
    role: DocumentRole,
    version: i32,
    text: String,
}

struct Workspace {
    position_encoding: PositionEncoding,
    token_types: Vec<String>,
    token_modifiers: Vec<String>,
    description_languages: DescriptionLanguages,
    semantic_tokens_refresh_supported: bool,
    next_refresh_id: i32,
    languages: HashMap<String, LanguageState>,
    cache: DefinitionCache,
    documents: HashMap<String, OpenDocument>,
    inspections: HashMap<String, InspectionReport>,
}

impl Workspace {
    fn load(root: PathBuf, manifest_path: &Path) -> Result<Self, Box<dyn Error>> {
        let root = std::fs::canonicalize(root)?;
        let manifest_text = std::fs::read_to_string(root.join(manifest_path))?;
        let manifest: Manifest = serde_json::from_str(&manifest_text)?;
        let mut ids = HashSet::new();
        let mut extensions = HashSet::new();
        for config in &manifest.languages {
            if !ids.insert(config.id.clone()) {
                return Err(format!("duplicate language id {:?}", config.id).into());
            }
            for extension in &config.extensions {
                if !extensions.insert(extension.clone()) {
                    return Err(format!("duplicate input extension {extension:?}").into());
                }
            }
        }
        let mut token_types = BASE_TOKEN_TYPES
            .iter()
            .map(|token_type| (*token_type).to_owned())
            .collect::<Vec<_>>();
        let mut token_modifiers = BTreeSet::new();
        for config in &manifest.languages {
            for token_type in config.highlights.token_types() {
                if !token_types.contains(&token_type) {
                    token_types.push(token_type);
                }
            }
            token_modifiers.extend(config.highlights.token_modifiers());
        }
        if token_modifiers.len() > u32::BITS as usize {
            return Err(
                "highlight mappings exceed the 32 LSP semantic-token modifier limit".into(),
            );
        }
        let mut workspace = Self {
            position_encoding: PositionEncoding::Utf16,
            token_types,
            token_modifiers: token_modifiers.into_iter().collect(),
            description_languages: manifest.description_languages.clone(),
            semantic_tokens_refresh_supported: false,
            next_refresh_id: -1,
            languages: HashMap::new(),
            cache: DefinitionCache::default(),
            documents: HashMap::new(),
            inspections: HashMap::new(),
        };

        for config in manifest.languages {
            let grammar_path = std::fs::canonicalize(root.join(&config.grammar))?;
            let lexer_path = std::fs::canonicalize(root.join(&config.lexer))?;
            let grammar_source = std::fs::read_to_string(&grammar_path)?;
            let lexer_source = std::fs::read_to_string(&lexer_path)?;
            let grammar_uri = uri_for_path(&grammar_path)?;
            let lexer_uri = uri_for_path(&lexer_path)?;
            workspace
                .cache
                .configure(&config.id, &grammar_source, &lexer_source);
            workspace.languages.insert(
                config.id.clone(),
                LanguageState {
                    config,
                    grammar_path,
                    lexer_path,
                    grammar_uri,
                    lexer_uri,
                    grammar_source,
                    lexer_source,
                },
            );
        }
        Ok(workspace)
    }

    fn role_for(&self, path: &Path) -> Option<(String, DocumentRole)> {
        for (id, language) in &self.languages {
            if path == language.grammar_path {
                return Some((id.clone(), DocumentRole::Grammar));
            }
            if path == language.lexer_path {
                return Some((id.clone(), DocumentRole::Lexer));
            }
        }
        let extension = path.extension().and_then(|value| value.to_str());
        for (id, language) in &self.languages {
            if extension.is_some_and(|extension| {
                language
                    .config
                    .extensions
                    .iter()
                    .any(|candidate| candidate == extension)
            }) {
                return Some((id.clone(), DocumentRole::Target));
            }
        }
        None
    }

    fn open_or_change(
        &mut self,
        uri: Uri,
        version: i32,
        text: String,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error>> {
        let path = uri_to_path(&uri)?;
        let Some((language, role)) = self.role_for(&path) else {
            return Ok(());
        };
        let key = uri.as_str().to_owned();
        if self
            .documents
            .get(&key)
            .is_some_and(|document| version <= document.version)
        {
            return Ok(());
        }
        self.documents.insert(
            key.clone(),
            OpenDocument {
                uri: uri.clone(),
                path: path.clone(),
                language: language.clone(),
                role,
                version,
                text: text.clone(),
            },
        );

        match role {
            DocumentRole::Grammar | DocumentRole::Lexer => {
                let report = {
                    let state = self
                        .languages
                        .get_mut(&language)
                        .expect("role has a language");
                    if role == DocumentRole::Grammar {
                        state.grammar_source = text;
                    } else {
                        state.lexer_source = text;
                    }
                    self.cache
                        .configure(&language, &state.grammar_source, &state.lexer_source)
                };
                self.analyze_description(&key);
                self.reanalyze_open_targets(&language, connection)?;
                self.reanalyze_open_descriptions(&language, connection)?;
                self.publish_configuration(&language, &report, connection)?;
                self.refresh_semantic_tokens(connection)?;
            }
            DocumentRole::Target => self.analyze_document(&key, connection)?,
        }
        Ok(())
    }

    fn close(&mut self, uri: Uri, connection: &Connection) -> Result<(), Box<dyn Error>> {
        let key = uri.as_str().to_owned();
        let Some(document) = self.documents.remove(&key) else {
            return Ok(());
        };
        self.inspections.remove(&key);
        publish_diagnostics(
            connection,
            document.uri.clone(),
            Some(document.version),
            Vec::new(),
        )?;

        if document.role == DocumentRole::Grammar || document.role == DocumentRole::Lexer {
            let language = document.language.clone();
            let report = {
                let state = self
                    .languages
                    .get_mut(&language)
                    .expect("open document has a language");
                let disk_text = std::fs::read_to_string(&document.path)?;
                if document.role == DocumentRole::Grammar {
                    state.grammar_source = disk_text;
                } else {
                    state.lexer_source = disk_text;
                }
                self.cache
                    .configure(&language, &state.grammar_source, &state.lexer_source)
            };
            self.reanalyze_open_targets(&language, connection)?;
            self.reanalyze_open_descriptions(&language, connection)?;
            self.publish_configuration(&language, &report, connection)?;
            self.refresh_semantic_tokens(connection)?;
        }
        Ok(())
    }

    fn publish_configuration(
        &self,
        language_id: &str,
        report: &ConfigureReport,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error>> {
        let state = self
            .languages
            .get(language_id)
            .expect("configured language exists");
        let grammar_meta = self.inspections.get(state.grammar_uri.as_str());
        let lexer_meta = self.inspections.get(state.lexer_uri.as_str());
        let mut grammar_diagnostics = Vec::new();
        let mut lexer_diagnostics = Vec::new();
        let mut grammar_seen = HashSet::new();
        let mut lexer_seen = HashSet::new();

        for diagnostic in &report.diagnostics {
            let (uri, text, output, seen) = if diagnostic.category.starts_with("lexer_")
                || diagnostic.category.starts_with("scanner_")
            {
                (
                    &state.lexer_uri,
                    &state.lexer_source,
                    &mut lexer_diagnostics,
                    &mut lexer_seen,
                )
            } else {
                (
                    &state.grammar_uri,
                    &state.grammar_source,
                    &mut grammar_diagnostics,
                    &mut grammar_seen,
                )
            };
            append_analysis_diagnostic(
                output,
                seen,
                diagnostic,
                uri,
                text,
                self.position_encoding,
                connection,
            )?;
        }

        for (uri, text, description, output, seen) in [
            (
                &state.grammar_uri,
                &state.grammar_source,
                grammar_meta,
                &mut grammar_diagnostics,
                &mut grammar_seen,
            ),
            (
                &state.lexer_uri,
                &state.lexer_source,
                lexer_meta,
                &mut lexer_diagnostics,
                &mut lexer_seen,
            ),
        ] {
            if let Some(description) = description {
                for diagnostic in description
                    .diagnostics
                    .iter()
                    .chain(&description.lexical_diagnostics)
                {
                    append_analysis_diagnostic(
                        output,
                        seen,
                        diagnostic,
                        uri,
                        text,
                        self.position_encoding,
                        connection,
                    )?;
                }
            }
        }

        if let Some(version) = self.document_version(state.grammar_uri.as_str()) {
            publish_diagnostics(
                connection,
                state.grammar_uri.clone(),
                Some(version),
                grammar_diagnostics,
            )?;
        }
        if let Some(version) = self.document_version(state.lexer_uri.as_str()) {
            publish_diagnostics(
                connection,
                state.lexer_uri.clone(),
                Some(version),
                lexer_diagnostics,
            )?;
        }
        Ok(())
    }

    fn reanalyze_open_targets(
        &mut self,
        language_id: &str,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error>> {
        let targets = self
            .documents
            .iter()
            .filter(|(_, document)| {
                document.language == language_id && document.role == DocumentRole::Target
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in targets {
            self.analyze_document(&key, connection)?;
        }
        Ok(())
    }

    fn description_language_for_role(&self, role: DocumentRole) -> Option<&str> {
        let language = match role {
            DocumentRole::Grammar => &self.description_languages.grammar,
            DocumentRole::Lexer => &self.description_languages.lexer,
            DocumentRole::Target => return None,
        };
        (!language.is_empty()).then_some(language.as_str())
    }

    fn analyze_description(&mut self, key: &str) {
        let Some((role, source)) = self
            .documents
            .get(key)
            .map(|document| (document.role, document.text.clone()))
        else {
            return;
        };
        let Some(language) = self.description_language_for_role(role).map(str::to_owned) else {
            return;
        };
        if !self.languages.contains_key(&language) {
            return;
        }
        let report = self.cache.inspect_description(&language, &source);
        self.inspections.insert(key.to_owned(), report);
    }

    fn reanalyze_open_descriptions(
        &mut self,
        language_id: &str,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error>> {
        let keys = self
            .documents
            .iter()
            .filter(|(_, document)| {
                self.description_language_for_role(document.role) == Some(language_id)
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let mut owners = BTreeSet::new();
        for key in keys {
            if let Some(document) = self.documents.get(&key) {
                owners.insert(document.language.clone());
            }
            self.analyze_description(&key);
        }
        for owner in owners {
            if owner == language_id {
                continue;
            }
            if let Some(report) = self.cache.status(&owner) {
                self.publish_configuration(&owner, &report, connection)?;
            }
        }
        Ok(())
    }

    fn refresh_semantic_tokens(&mut self, connection: &Connection) -> Result<(), Box<dyn Error>> {
        if !self.semantic_tokens_refresh_supported {
            return Ok(());
        }
        let request = Request::new(
            RequestId::from(self.next_refresh_id),
            "workspace/semanticTokens/refresh".into(),
            json!({}),
        );
        self.next_refresh_id = self.next_refresh_id.saturating_sub(1);
        connection.sender.send(Message::Request(request))?;
        Ok(())
    }

    fn analyze_document(
        &mut self,
        key: &str,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error>> {
        let Some(document) = self.documents.get(key) else {
            return Ok(());
        };
        let is_description = document.language == self.description_languages.grammar
            || document.language == self.description_languages.lexer;
        let report = if is_description {
            self.cache
                .inspect_description(&document.language, &document.text)
        } else {
            self.cache.inspect(&document.language, &document.text)
        };
        let mut seen_diagnostics = HashSet::new();
        let report_diagnostics = report
            .diagnostics
            .iter()
            .chain(&report.lexical_diagnostics)
            .filter(|diagnostic| {
                seen_diagnostics.insert((diagnostic.category.clone(), diagnostic.span))
            })
            .collect::<Vec<_>>();
        let diagnostics = report_diagnostics
            .iter()
            .filter_map(|diagnostic| {
                to_lsp_diagnostic(diagnostic, &document.text, self.position_encoding)
            })
            .collect::<Vec<_>>();
        for diagnostic in report_diagnostics {
            if diagnostic.span.is_none() {
                log_message(
                    connection,
                    format!(
                        "{}: {} (no target range is available)",
                        document.uri.as_str(),
                        diagnostic.message
                    ),
                )?;
            }
        }
        self.inspections.insert(key.to_owned(), report);
        publish_diagnostics(
            connection,
            document.uri.clone(),
            Some(document.version),
            diagnostics,
        )?;
        Ok(())
    }

    fn document_version(&self, uri: &str) -> Option<i32> {
        self.documents.get(uri).map(|document| document.version)
    }

    fn document_symbols(&self, uri: &str) -> Value {
        let Some(report) = self.inspections.get(uri) else {
            return json!([]);
        };
        let Some(document) = self.documents.get(uri) else {
            return json!([]);
        };
        if !report.accepted {
            return json!([]);
        }
        Value::Array(
            report
                .structure
                .iter()
                .filter_map(|node| symbol_value(node, &document.text, self.position_encoding))
                .collect(),
        )
    }

    fn semantic_tokens(&self, uri: &str) -> Value {
        let Some(report) = self.inspections.get(uri) else {
            return json!({ "data": [] });
        };
        let Some(document) = self.documents.get(uri) else {
            return json!({ "data": [] });
        };
        let Some(language) = self.languages.get(&report.language) else {
            return json!({ "data": [] });
        };
        let highlights = apply_highlights(&report.lexical_tokens, &language.config.highlights);
        let mut data = Vec::new();
        let mut previous_line = 0u32;
        let mut previous_start = 0u32;
        let mut first = true;
        for token in highlights {
            let Some(span) = token.span else { continue };
            let start = byte_position(&document.text, span.start, self.position_encoding);
            let end = byte_position(&document.text, span.end, self.position_encoding);
            // LSP semantic tokens are single-line; skip any authored token spanning a newline.
            if start.line != end.line || end.character <= start.character {
                continue;
            }
            let Some(token_type) = self
                .token_types
                .iter()
                .position(|candidate| candidate == &token.token_type)
            else {
                continue;
            };
            let modifier_bits = token
                .modifier
                .as_ref()
                .and_then(|modifier| {
                    self.token_modifiers
                        .iter()
                        .position(|name| name == modifier)
                })
                .map(|index| 1u32 << index)
                .unwrap_or(0);
            let delta_line = if first {
                start.line
            } else {
                start.line - previous_line
            };
            let delta_start = if first || delta_line > 0 {
                start.character
            } else {
                start.character - previous_start
            };
            data.extend([
                delta_line,
                delta_start,
                end.character - start.character,
                token_type as u32,
                modifier_bits,
            ]);
            previous_line = start.line;
            previous_start = start.character;
            first = false;
        }
        json!({ "data": data })
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let (root, manifest) = parse_args()?;
    let mut workspace = Workspace::load(root, &manifest)?;
    let (connection, io_threads) = Connection::stdio();
    let (initialize_id, params) = connection.initialize_start()?;
    let position_encoding = match negotiate_position_encoding(&params) {
        Ok(encoding) => encoding,
        Err(error) => {
            connection.sender.send(
                Response::new_err(
                    initialize_id,
                    ErrorCode::InvalidParams as i32,
                    error.to_string(),
                )
                .into(),
            )?;
            return Ok(());
        }
    };
    workspace.position_encoding = position_encoding;
    workspace.semantic_tokens_refresh_supported = params
        .pointer("/capabilities/workspace/semanticTokens/refreshSupport")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let capabilities = json!({
        "positionEncoding": position_encoding.name(),
        "textDocumentSync": { "openClose": true, "change": 1 },
        "documentSymbolProvider": true,
        "semanticTokensProvider": {
            "legend": {
                "tokenTypes": &workspace.token_types,
                "tokenModifiers": &workspace.token_modifiers
            },
            "full": true
        }
    });
    connection.initialize_finish(
        initialize_id,
        json!({
            "capabilities": capabilities,
            "serverInfo": { "name": "pyglot-lsp", "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;

    for message in &connection.receiver {
        match message {
            Message::Notification(notification) => {
                handle_notification(&mut workspace, &connection, notification)?;
            }
            Message::Request(request) => {
                if connection.handle_shutdown(&request)? {
                    break;
                }
                handle_request(&workspace, &connection, request)?;
            }
            Message::Response(_) => {}
        }
    }
    drop(connection);
    io_threads.join()?;
    Ok(())
}

fn handle_notification(
    workspace: &mut Workspace,
    connection: &Connection,
    notification: Notification,
) -> Result<(), Box<dyn Error>> {
    match notification.method.as_str() {
        "textDocument/didOpen" => {
            let params: lsp_types::DidOpenTextDocumentParams =
                serde_json::from_value(notification.params)?;
            workspace.open_or_change(
                params.text_document.uri,
                params.text_document.version,
                params.text_document.text,
                connection,
            )?;
        }
        "textDocument/didChange" => {
            let params: lsp_types::DidChangeTextDocumentParams =
                serde_json::from_value(notification.params)?;
            if let Some(change) = params.content_changes.last() {
                if change.range.is_some() {
                    log_message(
                        connection,
                        "ignoring ranged text change; this server negotiated full synchronization"
                            .into(),
                    )?;
                    return Ok(());
                }
                workspace.open_or_change(
                    params.text_document.uri,
                    params.text_document.version,
                    change.text.clone(),
                    connection,
                )?;
            }
        }
        "textDocument/didClose" => {
            let params: lsp_types::DidCloseTextDocumentParams =
                serde_json::from_value(notification.params)?;
            workspace.close(params.text_document.uri, connection)?;
        }
        _ => {}
    }
    Ok(())
}

fn handle_request(
    workspace: &Workspace,
    connection: &Connection,
    request: Request,
) -> Result<(), Box<dyn Error>> {
    let result = match request.method.as_str() {
        "textDocument/documentSymbol" => {
            let uri = request_uri(&request.params)?;
            Some(workspace.document_symbols(uri.as_str()))
        }
        "textDocument/semanticTokens/full" => {
            let uri = request_uri(&request.params)?;
            Some(workspace.semantic_tokens(uri.as_str()))
        }
        _ => None,
    };
    match result {
        Some(value) => connection
            .sender
            .send(Response::new_ok(request.id, value).into())?,
        None => connection.sender.send(
            Response::new_err(
                request.id,
                ErrorCode::MethodNotFound as i32,
                "unsupported request".into(),
            )
            .into(),
        )?,
    }
    Ok(())
}

fn request_uri(params: &Value) -> Result<Uri, Box<dyn Error>> {
    let value = params
        .get("textDocument")
        .and_then(|document| document.get("uri"))
        .and_then(Value::as_str)
        .ok_or("request omitted textDocument.uri")?;
    Ok(Uri::from_str(value)?)
}

fn parse_args() -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let mut root = None;
    let mut manifest = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--manifest" => manifest = args.next().map(PathBuf::from),
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    Ok((
        root.ok_or("missing --root")?,
        manifest.unwrap_or_else(|| PathBuf::from("crates/pyglot-lab/languages.json")),
    ))
}

fn uri_for_path(path: &Path) -> Result<Uri, Box<dyn Error>> {
    let url = Url::from_file_path(path).map_err(|_| "path cannot be encoded as a file URI")?;
    Ok(Uri::from_str(url.as_str())?)
}

fn uri_to_path(uri: &Uri) -> Result<PathBuf, Box<dyn Error>> {
    Url::parse(uri.as_str())?
        .to_file_path()
        .map_err(|_| "document URI is not a local file URI".into())
}

fn publish_diagnostics(
    connection: &Connection,
    uri: Uri,
    version: Option<i32>,
    diagnostics: Vec<Diagnostic>,
) -> Result<(), Box<dyn Error>> {
    let params = PublishDiagnosticsParams::new(uri, diagnostics, version);
    connection.sender.send(
        Notification {
            method: "textDocument/publishDiagnostics".into(),
            params: serde_json::to_value(params)?,
        }
        .into(),
    )?;
    Ok(())
}

fn append_analysis_diagnostic(
    output: &mut Vec<Diagnostic>,
    seen: &mut HashSet<(String, Option<ByteSpan>)>,
    diagnostic: &AnalysisDiagnostic,
    uri: &Uri,
    text: &str,
    encoding: PositionEncoding,
    connection: &Connection,
) -> Result<(), Box<dyn Error>> {
    if !seen.insert((diagnostic.category.clone(), diagnostic.span)) {
        return Ok(());
    }
    if let Some(converted) = to_lsp_diagnostic(diagnostic, text, encoding) {
        output.push(converted);
    } else {
        log_message(
            connection,
            format!(
                "{}: {} (no source range is available)",
                uri.as_str(),
                diagnostic.message
            ),
        )?;
    }
    Ok(())
}

fn log_message(connection: &Connection, message: String) -> Result<(), Box<dyn Error>> {
    connection.sender.send(
        Notification {
            method: "window/logMessage".into(),
            params: json!({ "type": 1, "message": message }),
        }
        .into(),
    )?;
    Ok(())
}

fn to_lsp_diagnostic(
    diagnostic: &AnalysisDiagnostic,
    text: &str,
    encoding: PositionEncoding,
) -> Option<Diagnostic> {
    let span = diagnostic.span?;
    Some(Diagnostic::new(
        range_for_span(text, span, encoding),
        Some(DiagnosticSeverity::ERROR),
        Some(lsp_types::NumberOrString::String(
            diagnostic.category.clone(),
        )),
        Some("Pyglot generated analysis".into()),
        format!("{}: {}", diagnostic.category, diagnostic.message),
        None,
        None,
    ))
}

fn range_for_span(text: &str, span: ByteSpan, encoding: PositionEncoding) -> Range {
    Range::new(
        byte_position(text, span.start, encoding),
        byte_position(text, span.end, encoding),
    )
}

fn byte_position(text: &str, byte_offset: usize, encoding: PositionEncoding) -> Position {
    let offset = byte_offset.min(text.len());
    let boundary = (0..=offset)
        .rev()
        .find(|candidate| text.is_char_boundary(*candidate))
        .unwrap_or(0);
    let prefix = &text[..boundary];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let mut current_line = &prefix[line_start..];
    if let Some(without_cr) = current_line.strip_suffix('\r') {
        current_line = without_cr;
    }
    Position::new(line, encoding.column(current_line))
}

fn symbol_value(node: &StructureNode, text: &str, encoding: PositionEncoding) -> Option<Value> {
    let span = node.span?;
    let range = range_for_span(text, span, encoding);
    let kind = if node.kind == "component" {
        SymbolKind::OBJECT
    } else {
        SymbolKind::KEY
    };
    let children = node
        .children
        .iter()
        .filter_map(|child| symbol_value(child, text, encoding))
        .collect::<Vec<_>>();
    Some(json!({
        "name": node.name,
        "detail": node.kind,
        "kind": kind,
        "range": range,
        "selectionRange": range,
        "children": children
    }))
}

fn main() {
    if let Err(error) = run() {
        eprintln!("pyglot-lsp: {error}");
        std::process::exit(1);
    }
}
