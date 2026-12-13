use std::collections::{BTreeSet, HashMap, HashSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use csharp_modernize::{
    ByteSpan as CSharpByteSpan, CSharpFrontend, CoverageIssue, CoverageIssueKind,
    Diagnostic as CSharpDiagnostic, DiagnosticSeverity as CSharpDiagnosticSeverity,
    LexStatus as CSharpLexStatus, OutlineSymbol, ParseReport as CSharpParseReport,
    ParseStatus as CSharpParseStatus, SymbolKind as CSharpSymbolKind, TokenClass,
};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, Diagnostic, DiagnosticSeverity,
    Position, PublishDiagnosticsParams, Range, SymbolKind, TextEdit, Uri,
};
use pyglot::structural::StructuralSchema;
use pyglot_lab::analysis::{
    AnalysisDiagnostic, ByteSpan, ConfigureReport, DefinitionCache, InspectionReport, StructureNode,
};
use pyglot_lab::grammar_symbols::{
    DescriptionDocument, GrammarSymbolIndex, OccurrenceRole, Resolution,
    SymbolKind as GrammarSymbolKind,
};
use pyglot_lab::highlighting::{apply_highlights, HighlightConfiguration};
use pyglot_lab::query_editor::{
    ExpectedCategory, QueryCompletionKind, QueryDiagnostic, QueryDiagnosticKind, QueryEditor,
};
use pyglot_lab::query_file::{QueryFileAnalysis, QueryFileCompletion};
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

const CSHARP_LANGUAGE_ID: &str = "csharp";

/// The manifest language whose buffers are query sources in the file dialect (`.pgq`).
/// Extension routing is manifest-driven; this names the language that owns the two
/// query-specific features (published diagnostics, completion) rather than a grammar.
const QUERY_SOURCE: &str = "pyglot-query";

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

    fn character_width(self, character: char) -> u32 {
        match self {
            Self::Utf8 => character.len_utf8() as u32,
            Self::Utf16 => character.len_utf16() as u32,
            Self::Utf32 => 1,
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
    #[serde(default)]
    csharp: Option<CSharpLanguageConfig>,
}

#[derive(Clone, Deserialize)]
struct CSharpLanguageConfig {
    extensions: Vec<String>,
    #[serde(default)]
    language_version: Option<u16>,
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
    /// Authored description sources. A manifest entry may omit them: the `pyglot-query`
    /// language routes editor filetypes without a grammar/lexer of its own, and the server
    /// then offers no definition-driven features for those files — query sources are analyzed
    /// through the file-dialect query projection instead. The optionality is load-bearing for
    /// that language, not a general license to ship description-less languages.
    grammar: Option<String>,
    lexer: Option<String>,
    #[allow(dead_code)]
    example: Option<String>,
    #[serde(default)]
    highlights: HighlightConfiguration,
    /// Optional cross-language schema reference: the id of another declared manifest language
    /// whose structural schema validates this entry's query buffers. Core's authored-role
    /// machinery is intra-grammar child-position naming, not a cross-language reference, so
    /// this manifest field is the only way to express "this query entry validates against
    /// language X". It is consumed only by [`Workspace::query_schema`]; absent means no
    /// cross-reference and today's own-id lookup, which is `None` for the description-less
    /// query entry (the owner then suppresses schema-phase diagnostics). Resolution is one
    /// hop: a self-referential or cyclic `schema_target` is accepted and inert, because the
    /// target's own `schema_target` is never followed. The target must name a
    /// declared language id — an unknown id stops startup in [`Workspace::load`] with the
    /// target named in the error, the same failure path as duplicate ids and extensions. A
    /// declared target whose language has no compiled schema yet (a description-less entry such
    /// as the C# frontend, or a definition that has not compiled) resolves to absence like an
    /// absent reference: nothing is fabricated and nothing is eagerly compiled.
    schema_target: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DocumentRole {
    Grammar,
    Lexer,
    Target,
    /// A source in the query file dialect (`.pgq`): analyzed through the file-mode query
    /// projection, never through the target-language recognition path.
    Query,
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
    /// Manifest entries without authored descriptions. Only the query language's extensions
    /// route to a document role; the others stay unrouted until descriptions exist.
    routing_only: Vec<LanguageConfig>,
    cache: DefinitionCache,
    csharp_config: Option<CSharpLanguageConfig>,
    csharp_frontend: Option<CSharpFrontend>,
    documents: HashMap<String, OpenDocument>,
    inspections: HashMap<String, InspectionReport>,
    symbol_indexes: HashMap<String, GrammarSymbolIndex>,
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
        if let Some(config) = &manifest.csharp {
            if !ids.insert(CSHARP_LANGUAGE_ID.to_owned()) {
                return Err(format!("language id {CSHARP_LANGUAGE_ID:?} is reserved").into());
            }
            if config.extensions.is_empty() {
                return Err("C# manifest entry must declare at least one extension".into());
            }
            if config.language_version == Some(0) {
                return Err("C# language_version must be a positive version or null".into());
            }
            for extension in &config.extensions {
                if !extensions.insert(extension.clone()) {
                    return Err(format!("duplicate input extension {extension:?}").into());
                }
            }
        }
        // `ids` now holds every declared language id (the `languages` entries plus the reserved
        // C# id when that section is present), so a `schema_target` reference is checked against
        // the complete declaration set. An unknown reference is a manifest defect, not a runtime
        // state: like the duplicate-id and duplicate-extension checks above it stops startup
        // before any capability is advertised, and the error names both sides so the operator
        // sees which entry carries the broken reference. A *declared* target that has no
        // compiled schema is deliberately not rejected here — that is a transient or structural
        // property of the target (an entry without a description never compiles; an invalid
        // definition may compile later), and `query_schema` resolves it to schema absence, the
        // same owner-suppressed contract as no reference at all.
        for config in &manifest.languages {
            if let Some(target) = &config.schema_target {
                if !ids.contains(target) {
                    return Err(format!(
                        "language {:?} declares schema_target {target:?}, which is not a declared language id",
                        config.id
                    )
                    .into());
                }
            }
        }
        let mut token_types = BASE_TOKEN_TYPES
            .iter()
            .map(|token_type| (*token_type).to_owned())
            .collect::<Vec<_>>();
        let mut token_modifiers =
            BTreeSet::from(["declaration".to_owned(), "reference".to_owned()]);
        if manifest.csharp.is_some() {
            token_modifiers.insert("declaration".to_owned());
        }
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
        let csharp_config = manifest.csharp;
        let csharp_frontend = if csharp_config.is_some() {
            Some(
                CSharpFrontend::new()
                    .map_err(|error| std::io::Error::other(format!("C# frontend: {error}")))?,
            )
        } else {
            None
        };
        let mut workspace = Self {
            position_encoding: PositionEncoding::Utf16,
            token_types,
            token_modifiers: token_modifiers.into_iter().collect(),
            description_languages: manifest.description_languages.clone(),
            semantic_tokens_refresh_supported: false,
            next_refresh_id: -1,
            languages: HashMap::new(),
            routing_only: Vec::new(),
            cache: DefinitionCache::default(),
            csharp_config,
            csharp_frontend,
            documents: HashMap::new(),
            inspections: HashMap::new(),
            symbol_indexes: HashMap::new(),
        };

        for config in manifest.languages {
            // Languages without authored descriptions stay out of the definition-driven path:
            // the query language routes editor filetypes but has no grammar/lexer of its own,
            // so its buffers get the file-dialect query analysis, not grammar-driven features.
            let (Some(grammar), Some(lexer)) = (&config.grammar, &config.lexer) else {
                workspace.routing_only.push(config);
                continue;
            };
            let grammar_path = std::fs::canonicalize(root.join(grammar))?;
            let lexer_path = std::fs::canonicalize(root.join(lexer))?;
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
        let owners = workspace.languages.keys().cloned().collect::<Vec<_>>();
        for owner in owners {
            workspace.rebuild_symbol_index(&owner);
        }
        Ok(workspace)
    }

    fn rebuild_symbol_index(&mut self, owner: &str) {
        let Some(state) = self.languages.get(owner) else {
            return;
        };
        let grammar_source = state.grammar_source.clone();
        let lexer_source = state.lexer_source.clone();
        let grammar_meta = self.description_languages.grammar.clone();
        let lexer_meta = self.description_languages.lexer.clone();
        if grammar_meta.is_empty() || lexer_meta.is_empty() {
            self.symbol_indexes.remove(owner);
            return;
        }
        let grammar = self
            .cache
            .inspect_description(&grammar_meta, &grammar_source);
        let lexer = self.cache.inspect_description(&lexer_meta, &lexer_source);
        self.symbol_indexes.insert(
            owner.to_owned(),
            GrammarSymbolIndex::build(&grammar_source, &grammar, &lexer_source, &lexer),
        );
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
        if self.csharp_config.as_ref().is_some_and(|config| {
            extension.is_some_and(|extension| {
                config
                    .extensions
                    .iter()
                    .any(|candidate| candidate == extension)
            })
        }) {
            return Some((CSHARP_LANGUAGE_ID.to_owned(), DocumentRole::Target));
        }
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
        // The query language has no authored description (a query file dialect needs no
        // grammar of its own), so it never enters the definition-driven routing above. Its
        // buffers are analyzed through the file-dialect query projection instead. Any other
        // description-less manifest entry keeps the proposed-registration boundary: its
        // extensions are not routed at all until a description exists.
        for config in &self.routing_only {
            if config.id != QUERY_SOURCE {
                continue;
            }
            if extension.is_some_and(|extension| {
                config
                    .extensions
                    .iter()
                    .any(|candidate| candidate == extension)
            }) {
                return Some((config.id.clone(), DocumentRole::Query));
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
                self.rebuild_symbol_index(&language);
                self.reanalyze_open_targets(&language, connection)?;
                self.reanalyze_open_query_dependents(&language, connection)?;
                self.reanalyze_open_descriptions(&language, connection)?;
                self.publish_configuration(&language, &report, connection)?;
                self.refresh_semantic_tokens(connection)?;
            }
            DocumentRole::Target => self.analyze_document(&key, connection)?,
            DocumentRole::Query => self.analyze_query_document(&key, connection)?,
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
            self.rebuild_symbol_index(&language);
            self.reanalyze_open_targets(&language, connection)?;
            self.reanalyze_open_query_dependents(&language, connection)?;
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

        if let Some(index) = self
            .symbol_indexes
            .get(language_id)
            .filter(|index| index.matches_snapshot(&state.grammar_source, &state.lexer_source))
        {
            for symbol_diagnostic in &index.diagnostics {
                let (uri, text, output, seen) = match symbol_diagnostic.document {
                    DescriptionDocument::Grammar => (
                        &state.grammar_uri,
                        &state.grammar_source,
                        &mut grammar_diagnostics,
                        &mut grammar_seen,
                    ),
                    DescriptionDocument::Lexer => (
                        &state.lexer_uri,
                        &state.lexer_source,
                        &mut lexer_diagnostics,
                        &mut lexer_seen,
                    ),
                };
                let diagnostic = AnalysisDiagnostic {
                    category: symbol_diagnostic.category.to_owned(),
                    message: symbol_diagnostic.message.clone(),
                    span: Some(symbol_diagnostic.span),
                };
                append_analysis_diagnostic(
                    output,
                    seen,
                    &diagnostic,
                    uri,
                    text,
                    self.position_encoding,
                    connection,
                )?;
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

    /// Re-publish open query buffers whose manifest association points at a language whose
    /// definition just changed. A `schema_target` makes that language's schema a definition
    /// dependency of the query buffer exactly as it is for a target document of that language:
    /// leaving the buffer alone would keep published `unknown_kind` diagnostics claiming a
    /// schema the author has just replaced, and the next refresh would arrive only at the
    /// query buffer's own next edit. Query buffers without an association pointing here are
    /// skipped: their schema answer is absence whatever this language compiles to, so
    /// re-analyzing them would churn publishes without adding information.
    fn reanalyze_open_query_dependents(
        &mut self,
        language_id: &str,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error>> {
        let dependents = self
            .documents
            .iter()
            .filter(|(_, document)| {
                document.role == DocumentRole::Query
                    && self.schema_target_for(&document.language) == Some(language_id)
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in dependents {
            self.analyze_query_document(&key, connection)?;
        }
        Ok(())
    }

    fn description_language_for_role(&self, role: DocumentRole) -> Option<&str> {
        let language = match role {
            DocumentRole::Grammar => &self.description_languages.grammar,
            DocumentRole::Lexer => &self.description_languages.lexer,
            DocumentRole::Target | DocumentRole::Query => return None,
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
            let owner = self
                .documents
                .get(&key)
                .map(|document| document.language.clone());
            if let Some(owner) = owner {
                owners.insert(owner.clone());
                self.analyze_description(&key);
                self.rebuild_symbol_index(&owner);
            }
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
        if document.language == CSHARP_LANGUAGE_ID {
            let report = self
                .csharp_frontend
                .as_ref()
                .expect("C# documents require an enabled frontend")
                .parse(&document.text);
            let diagnostics = csharp_lsp_diagnostics(&report, self.position_encoding);
            publish_diagnostics(
                connection,
                document.uri.clone(),
                Some(document.version),
                diagnostics,
            )?;
            return Ok(());
        }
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

    /// The structural schema a query document is analyzed against, resolved through the
    /// manifest-side cross-language association.
    ///
    /// The routed entry's optional [`LanguageConfig::schema_target`] names another declared
    /// manifest language; the schema is that language's entry in the definition cache
    /// (`DefinitionCache::structural_schema`, which prepares the schema lazily from the
    /// language's last-good compiled plan on first request and returns `None` when that
    /// language has no compiled plan — an unknown id never reaches this point because
    /// [`Workspace::load`] rejects unknown references at startup). With no `schema_target`,
    /// the entry's own id is looked up, which is the pre-association behavior: `None` for the
    /// shipped `pyglot-query` entry, because it carries no authored description and the cache
    /// never holds a plan for it.
    ///
    /// Every `None` result means no grammar is associated — undefined, not false — and the
    /// owner (`QueryEditor`) suppresses schema-phase diagnostics and kind-name completion
    /// accordingly. That includes a configured target whose language has no compiled schema:
    /// a description-less entry such as the C# frontend never enters the cache, and an invalid
    /// definition intentionally exposes no last-good schema. This method never fabricates a
    /// schema and never triggers a compile itself; the cache's existing lazy preparation is
    /// the only compile trigger. Deciding which schema an individual buffer targets beyond the
    /// manifest association (a header, the active target buffer) stays role-aware schema
    /// selection outside this server; the association this method follows is per manifest
    /// entry, and the shipped manifest intentionally sets none (no single catalog language is
    /// the right schema for every `.pgq` buffer).
    ///
    /// The schema is cloned out per analysis rather than cached in the workspace so a definition
    /// edit that replaces the last-good schema shows up in the next query analysis — and a
    /// description edit of the *referenced* language re-publishes associated query buffers
    /// through [`Workspace::reanalyze_open_query_dependents`] instead of waiting for the query
    /// buffer's own next edit.
    fn query_schema(&mut self, language: &str) -> Option<StructuralSchema> {
        let target = self.schema_target_for(language).map(str::to_owned);
        self.cache
            .structural_schema(target.as_deref().unwrap_or(language))
            .cloned()
    }

    /// The manifest `schema_target` of the entry routed to this document language, if any.
    /// Both entry collections are searched because routing decides the collection, not the
    /// reference: the shipped query entry lives in `routing_only`, while an entry that ever
    /// gains a description moves to `languages` without its reference changing meaning.
    fn schema_target_for(&self, language: &str) -> Option<&str> {
        self.languages
            .get(language)
            .and_then(|state| state.config.schema_target.as_deref())
            .or_else(|| {
                self.routing_only
                    .iter()
                    .find(|config| config.id == language)
                    .and_then(|config| config.schema_target.as_deref())
            })
    }

    /// Analyze one query document through the file-dialect query projection and publish the
    /// diagnostics with their mapped file-byte ranges.
    ///
    /// The document text is analyzed exactly as the client holds it: the projection strips the
    /// file dialect's `#` comments internally and translates every diagnostic span back into
    /// file bytes, so the published ranges index the *document*, never the stripped text the
    /// strict compiler receives. That stripped text is handed only to the projection and to the
    /// compiler behind it; treating it as the document would publish ranges inside comment
    /// bytes and desynchronize every client-side application of an edit.
    fn analyze_query_document(
        &mut self,
        key: &str,
        connection: &Connection,
    ) -> Result<(), Box<dyn Error>> {
        let Some(language) = self
            .documents
            .get(key)
            .map(|document| document.language.clone())
        else {
            return Ok(());
        };
        // The schema lookup takes the cache mutably, so the document is read from the map again
        // afterwards rather than held across it.
        let schema = self.query_schema(&language);
        let Some(document) = self.documents.get(key) else {
            return Ok(());
        };
        let analysis = QueryEditor::new(schema.as_ref()).analyze_file(&document.text);
        let diagnostics = query_lsp_diagnostics(
            &analysis,
            &document.text,
            self.position_encoding,
            connection,
            &document.uri,
        );
        publish_diagnostics(
            connection,
            document.uri.clone(),
            Some(document.version),
            diagnostics,
        )
    }

    /// Answer one `textDocument/completion` for a query buffer through the file-mode projection.
    ///
    /// Every refusal becomes an empty completion list — never a protocol error and never a
    /// relocated completion:
    ///
    /// * A cursor inside a comment is refused with its adjacent anchor. That anchor is
    ///   advisory caller-visible context, never a completion site: completing at the position
    ///   beside a comment would invent a location the user did not choose and splice a
    ///   candidate into or against comment bytes, so the anchor is not consulted here.
    /// * A cursor that is not on a character boundary of the file is refused by the projection.
    ///   Over the protocol this branch is unreachable: `byte_offset_for_position` snaps every
    ///   negotiated encoding to a boundary before a byte offset is ever formed, so it guards
    ///   library-level callers only. Snapping or widening a raw non-boundary offset would
    ///   splice across bytes the user did not point at.
    /// * A cursor past the file's end has no analyzed position to complete at. Past the size
    ///   limit it is the ANALYZED position that runs out: cursors whose analyzed offset is
    ///   still under the bound complete normally even in a file whose stripped text is over
    ///   it, because the bound and the cursor live in the same stripped coordinate space.
    ///
    /// An empty list is also the answer for any document that is not an open query buffer:
    /// LSP completion has no "nothing to propose" error, and a server-internal state must not
    /// surface to the user as a failed request.
    fn query_completion(&mut self, params: &Value) -> Value {
        let empty = || json!({ "isIncomplete": false, "items": [] });
        let Ok(uri) = request_uri(params) else {
            return empty();
        };
        let position = params
            .get("position")
            .cloned()
            .and_then(|value| serde_json::from_value::<Position>(value).ok());
        // Only open query buffers have a file-dialect projection; any other document, or a
        // request without a usable position, gets the empty list. The cursor enters the
        // projection as a file-byte offset converted with the encoding this client negotiated;
        // the projection validates that coordinate and refuses ones it did not derive, which is
        // the check that keeps a splice out of the middle of a multi-byte character.
        let Some((language, cursor, text)) = position.and_then(|position| {
            let document = self
                .documents
                .get(uri.as_str())
                .filter(|document| document.role == DocumentRole::Query)?;
            Some((
                document.language.clone(),
                byte_offset_for_position(&document.text, position, self.position_encoding),
                document.text.clone(),
            ))
        }) else {
            return empty();
        };
        let schema = self.query_schema(&language);
        let Ok(completion) = QueryEditor::new(schema.as_ref())
            .analyze_file(&text)
            .complete(cursor)
        else {
            return empty();
        };
        json!({
            "isIncomplete": false,
            "items": query_completion_items(&completion, &text, self.position_encoding),
        })
    }

    fn document_version(&self, uri: &str) -> Option<i32> {
        self.documents.get(uri).map(|document| document.version)
    }

    fn document_symbols(&self, uri: &str) -> Value {
        let Some(document) = self.documents.get(uri) else {
            return json!([]);
        };
        if document.language == CSHARP_LANGUAGE_ID {
            let frontend = self
                .csharp_frontend
                .as_ref()
                .expect("C# documents require an enabled frontend");
            let report = frontend.parse(&document.text);
            let symbols = frontend.outline_symbols(&report);
            return csharp_document_symbols(&symbols, &document.text, self.position_encoding);
        }
        let Some(report) = self.inspections.get(uri) else {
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

    fn symbol_context(&self, params: &Value) -> Option<(String, DescriptionDocument, usize)> {
        let uri = request_uri(params).ok()?;
        let key = uri.as_str();
        let document = self.documents.get(key)?;
        let symbol_document = match document.role {
            DocumentRole::Grammar => DescriptionDocument::Grammar,
            DocumentRole::Lexer => DescriptionDocument::Lexer,
            DocumentRole::Target | DocumentRole::Query => return None,
        };
        let position = serde_json::from_value::<Position>(params.get("position")?.clone()).ok()?;
        let byte = byte_offset_for_position(&document.text, position, self.position_encoding);
        let index = self.symbol_indexes.get(&document.language)?;
        let state = self.languages.get(&document.language)?;
        if !index.matches_snapshot(&state.grammar_source, &state.lexer_source) {
            return None;
        }
        let occurrence_index = index.occurrences.iter().position(|occurrence| {
            occurrence.document == symbol_document
                && occurrence.span.start <= byte
                && byte < occurrence.span.end
        })?;
        Some((document.language.clone(), symbol_document, occurrence_index))
    }

    fn symbol_locations(
        &self,
        owner: &str,
        occurrences: impl Iterator<Item = (DescriptionDocument, ByteSpan)>,
    ) -> Value {
        let Some(state) = self.languages.get(owner) else {
            return json!([]);
        };
        Value::Array(occurrences.map(|(document, span)| {
            let (uri, source) = match document {
                DescriptionDocument::Grammar => (&state.grammar_uri, &state.grammar_source),
                DescriptionDocument::Lexer => (&state.lexer_uri, &state.lexer_source),
            };
            json!({"uri": uri.as_str(), "range": range_for_span(source, span, self.position_encoding)})
        }).collect())
    }

    fn symbol_definition(&self, params: &Value) -> Value {
        let Some((owner, _, occurrence_index)) = self.symbol_context(params) else {
            return Value::Null;
        };
        let Some(index) = self.symbol_indexes.get(&owner) else {
            return Value::Null;
        };
        let Some(symbol) = index.occurrences[occurrence_index].symbol else {
            return Value::Null;
        };
        let declaration_index = index.declarations[symbol];
        let declaration = &index.occurrences[declaration_index];
        self.symbol_locations(
            &owner,
            std::iter::once((declaration.document, declaration.span)),
        )
    }

    fn symbol_references(&self, params: &Value) -> Value {
        let Some((owner, _, occurrence_index)) = self.symbol_context(params) else {
            return Value::Null;
        };
        let Some(index) = self.symbol_indexes.get(&owner) else {
            return Value::Null;
        };
        let Some(symbol) = index.occurrences[occurrence_index].symbol else {
            return Value::Null;
        };
        let include_declaration = params
            .pointer("/context/includeDeclaration")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.symbol_locations(
            &owner,
            index
                .related_occurrences(symbol)
                .filter(|occurrence| {
                    include_declaration || occurrence.role != OccurrenceRole::Declaration
                })
                .map(|occurrence| (occurrence.document, occurrence.span)),
        )
    }

    fn symbol_hover(&self, params: &Value) -> Value {
        let Some((owner, _, occurrence_index)) = self.symbol_context(params) else {
            return Value::Null;
        };
        let Some(index) = self.symbol_indexes.get(&owner) else {
            return Value::Null;
        };
        let occurrence = &index.occurrences[occurrence_index];
        let kind = match occurrence.kind {
            GrammarSymbolKind::Component => "grammar component",
            GrammarSymbolKind::Terminal => "emitted terminal",
            GrammarSymbolKind::LexerRule => "lexer rule",
            GrammarSymbolKind::UnknownReference => "grammar symbol reference",
        };
        let resolution = match occurrence.resolution {
            Resolution::Resolved | Resolution::Declaration => {
                "resolved in the current accepted owner scope"
            }
            Resolution::Undefined => "undefined in the current accepted owner scope",
            Resolution::Ambiguous => "ambiguous in the current accepted owner scope",
            Resolution::Recovered => {
                "recovered lexical/parser evidence only; references are not resolved"
            }
        };
        let Some(uri) = request_uri(params).ok() else {
            return Value::Null;
        };
        let Some(document) = self.documents.get(uri.as_str()) else {
            return Value::Null;
        };
        json!({"contents": {"kind": "markdown", "value": format!("**{kind}** `{}`\\n\\n{resolution}.", occurrence.name)}, "range": range_for_span(
            &document.text,
            occurrence.span,
            self.position_encoding
        )})
    }

    fn rename_symbol(&self, params: &Value, new_name: Option<&str>, prepare: bool) -> Value {
        let Some((owner, _, occurrence_index)) = self.symbol_context(params) else {
            return Value::Null;
        };
        let Some(index) = self.symbol_indexes.get(&owner) else {
            return Value::Null;
        };
        let occurrence = &index.occurrences[occurrence_index];
        let Some(symbol) = occurrence.symbol else {
            return Value::Null;
        };
        let declaration_index = index.declarations[symbol];
        let declaration = &index.occurrences[declaration_index];
        if !matches!(
            occurrence.resolution,
            Resolution::Resolved | Resolution::Declaration
        ) {
            return Value::Null;
        }
        if index.related_occurrences(symbol).any(|item| {
            self.document_version_for_symbol(&owner, item.document)
                .is_none()
        }) {
            return Value::Null;
        }
        if prepare {
            let Some(source) = self.source_for_symbol(&owner, occurrence.document) else {
                return Value::Null;
            };
            return json!({
                "range": range_for_span(source, occurrence.span, self.position_encoding),
                "placeholder": occurrence.name
            });
        };
        let Some(new_name) = new_name else {
            return Value::Null;
        };
        if !is_identifier(new_name) || matches!(new_name, "axiom" | "terminal" | "skip") {
            return Value::Null;
        }
        let declaration_kind = declaration.kind;
        // Collision detection must inspect the full occupied namespace, not just unique resolved
        // identities: duplicate declarations deliberately have no symbol id but still reserve names.
        let collision = index.occurrences.iter().any(|other| {
            other.role == OccurrenceRole::Declaration
                && other.name == new_name
                && other.symbol != Some(symbol)
                && (declaration_kind != GrammarSymbolKind::LexerRule
                    || other.kind == GrammarSymbolKind::LexerRule)
        });
        if collision {
            return Value::Null;
        }
        let Some(state) = self.languages.get(&owner) else {
            return Value::Null;
        };
        let mut edits = HashMap::<String, (Uri, i32, Vec<(ByteSpan, Value)>)>::new();
        for item in index.related_occurrences(symbol) {
            let (uri, source) = match item.document {
                DescriptionDocument::Grammar => (&state.grammar_uri, &state.grammar_source),
                DescriptionDocument::Lexer => (&state.lexer_uri, &state.lexer_source),
            };
            let Some(version) = self.document_version(uri.as_str()) else {
                return Value::Null;
            };
            edits
                .entry(uri.as_str().to_owned())
                .or_insert_with(|| (uri.clone(), version, Vec::new()))
                .2
                .push((
                    item.span,
                    json!({
                        "range": range_for_span(source, item.span, self.position_encoding),
                        "newText": new_name
                    }),
                ));
        }
        let mut document_changes = Vec::new();
        for (_, (uri, version, mut document_edits)) in edits {
            document_edits.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
            document_changes.push(json!({
                "textDocument": {"uri": uri.as_str(), "version": version},
                "edits": document_edits.into_iter().map(|(_, edit)| edit).collect::<Vec<_>>()
            }));
        }
        json!({"documentChanges": document_changes})
    }

    fn source_for_symbol(&self, owner: &str, document: DescriptionDocument) -> Option<&str> {
        let state = self.languages.get(owner)?;
        Some(match document {
            DescriptionDocument::Grammar => &state.grammar_source,
            DescriptionDocument::Lexer => &state.lexer_source,
        })
    }

    fn document_version_for_symbol(
        &self,
        owner: &str,
        document: DescriptionDocument,
    ) -> Option<i32> {
        let state = self.languages.get(owner)?;
        let uri = match document {
            DescriptionDocument::Grammar => &state.grammar_uri,
            DescriptionDocument::Lexer => &state.lexer_uri,
        };
        self.document_version(uri.as_str())
    }

    fn semantic_tokens(&self, uri: &str) -> Value {
        let Some(document) = self.documents.get(uri) else {
            return json!({ "data": [] });
        };
        if document.language == CSHARP_LANGUAGE_ID {
            let frontend = self
                .csharp_frontend
                .as_ref()
                .expect("C# documents require an enabled frontend");
            let report = frontend.parse(&document.text);
            let symbols = if report.status == CSharpParseStatus::AcceptedSubset {
                frontend.outline_symbols(&report)
            } else {
                Vec::new()
            };
            return csharp_semantic_tokens(
                &report,
                &symbols,
                &document.text,
                self.position_encoding,
                &self.token_types,
                &self.token_modifiers,
            );
        }
        let Some(report) = self.inspections.get(uri) else {
            return json!({ "data": [] });
        };
        let Some(language) = self.languages.get(&report.language) else {
            return json!({ "data": [] });
        };
        let mut highlights = apply_highlights(&report.lexical_tokens, &language.config.highlights);
        let description_document = match document.role {
            DocumentRole::Grammar => Some(DescriptionDocument::Grammar),
            DocumentRole::Lexer => Some(DescriptionDocument::Lexer),
            DocumentRole::Target | DocumentRole::Query => None,
        };
        if let (Some(description_document), Some(index)) = (
            description_document,
            self.symbol_indexes.get(&document.language),
        ) {
            let current_snapshot = self.languages.get(&document.language).is_some_and(|state| {
                index.matches_snapshot(&state.grammar_source, &state.lexer_source)
            });
            if current_snapshot {
                for token in &mut highlights {
                    let Some(span) = token.span else { continue };
                    let Some(occurrence) = index.occurrences.iter().find(|occurrence| {
                        occurrence.document == description_document && occurrence.span == span
                    }) else {
                        continue;
                    };
                    token.token_type = match occurrence.resolution {
                        Resolution::Undefined | Resolution::Ambiguous | Resolution::Recovered => {
                            "variable"
                        }
                        Resolution::Resolved | Resolution::Declaration => match occurrence.kind {
                            GrammarSymbolKind::Component => "type",
                            GrammarSymbolKind::Terminal => "enumMember",
                            GrammarSymbolKind::LexerRule => "function",
                            GrammarSymbolKind::UnknownReference => "variable",
                        },
                    }
                    .to_owned();
                    token.modifier = match occurrence.resolution {
                        Resolution::Declaration => Some("declaration".to_owned()),
                        Resolution::Resolved => Some("reference".to_owned()),
                        Resolution::Undefined | Resolution::Ambiguous | Resolution::Recovered => {
                            None
                        }
                    };
                    token.structural = true;
                    token.group = format!("@lsp.type.{}", token.token_type);
                }
            }
        }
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

    fn folding_ranges(&self, uri: &str) -> Value {
        let Some(document) = self.documents.get(uri) else {
            return json!([]);
        };
        if document.language == CSHARP_LANGUAGE_ID {
            let frontend = self
                .csharp_frontend
                .as_ref()
                .expect("C# documents require an enabled frontend");
            let report = frontend.parse(&document.text);
            let ranges = frontend.folding_ranges(&report);
            return csharp_folding_ranges(&ranges, &document.text, self.position_encoding);
        }
        let Some(report) = self.inspections.get(uri) else {
            return json!([]);
        };
        if !report.accepted {
            return json!([]);
        }
        generic_folding_ranges(&report.structure, &document.text, self.position_encoding)
    }

    fn code_actions(&self, params: &Value) -> Value {
        let Ok(uri) = request_uri(params) else {
            return json!([]);
        };
        let Some(document) = self.documents.get(uri.as_str()) else {
            return json!([]);
        };
        if document.language != CSHARP_LANGUAGE_ID {
            return json!([]);
        }
        let Some(config) = self.csharp_config.as_ref() else {
            return json!([]);
        };
        if config.language_version.is_some_and(|version| version < 9) {
            return json!([]);
        }
        let Some(request_range) = params
            .get("range")
            .cloned()
            .and_then(|value| serde_json::from_value::<Range>(value).ok())
        else {
            return json!([]);
        };
        let only = params
            .pointer("/context/only")
            .and_then(Value::as_array)
            .map(|kinds| kinds.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .unwrap_or_default();
        let action_kind = "refactor.rewrite";
        if !only.is_empty()
            && !only
                .iter()
                .any(|kind| action_kind == *kind || action_kind.starts_with(&format!("{kind}.")))
        {
            return json!([]);
        }
        let frontend = self
            .csharp_frontend
            .as_ref()
            .expect("C# documents require an enabled frontend");
        let report = frontend.parse(&document.text);
        let candidates = frontend.modernization_candidates(&report);
        csharp_code_actions(
            candidates,
            &document.uri,
            document.version,
            &document.text,
            self.position_encoding,
            config.language_version,
            &request_range,
        )
    }

    fn csharp_status(&self, uri: &str) -> Value {
        let Some(document) = self.documents.get(uri) else {
            return Value::Null;
        };
        if document.language != CSHARP_LANGUAGE_ID {
            return Value::Null;
        }
        let frontend = self
            .csharp_frontend
            .as_ref()
            .expect("C# documents require an enabled frontend");
        let report = frontend.parse(&document.text);
        json!({
            "uri": document.uri,
            "documentVersion": document.version,
            "lexStatus": csharp_lex_status_name(report.lex.status),
            "parseStatus": csharp_parse_status_name(report.status),
            "csharpSyntaxValidity": "not_checked",
            "semanticAnalysis": "not_performed",
            "diagnosticCodes": report.lex.diagnostics.iter().chain(&report.diagnostics)
                .map(|diagnostic| diagnostic.code.as_str()).collect::<Vec<_>>(),
            "coverageIssueCodes": report.coverage_issues.iter()
                .map(|issue| issue.code.as_str()).collect::<Vec<_>>()
        })
    }

    fn syntax_navigation(&self, params: &Value) -> Value {
        let Ok(uri) = request_uri(params) else {
            return Value::Null;
        };
        let Some(document) = self.documents.get(uri.as_str()) else {
            return Value::Null;
        };
        if document.language != CSHARP_LANGUAGE_ID {
            return Value::Null;
        }
        let Some(position) = params
            .get("position")
            .cloned()
            .and_then(|value| serde_json::from_value::<Position>(value).ok())
        else {
            return Value::Null;
        };
        let frontend = self
            .csharp_frontend
            .as_ref()
            .expect("C# documents require an enabled frontend");
        let report = frontend.parse(&document.text);
        let byte_offset =
            byte_offset_for_position(&document.text, position, self.position_encoding);
        let Some(target) = frontend.navigate_syntax(&report, byte_offset) else {
            return Value::Null;
        };
        json!({
            "uri": document.uri,
            "documentVersion": document.version,
            "component": target.component,
            "range": range_for_csharp_span(&document.text, target.span, self.position_encoding)
        })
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
        // Completion covers the query file dialect only (see `Workspace::query_completion`);
        // the declaration is workspace-wide because LSP capability negotiation has no
        // per-language granularity, and every other document answers with an empty list.
        // Candidates carry no snippet placeholders and no client-side re-parsing is implied, so
        // items are declared plain text inserted exactly as sent: a client-side application is
        // the projected splice and nothing else. The format/mode pair is 1/1 —
        // PlainText + AsIs; declaring 2/2 would promise snippet parsing and client-side
        // indentation adjustment, either of which could rewrite the projected splice.
        // (LSP 3.17 places both keys under completionItem; the client-side snippetSupport
        // capability is deliberately not echoed here — it is not a server field.)
        "completionProvider": {
            "resolveProvider": false,
            "completionItem": { "insertTextFormat": 1, "insertTextMode": 1 }
        },
        "definitionProvider": true,
        "referencesProvider": true,
        "hoverProvider": true,
        "renameProvider": {"prepareProvider": true},
        "foldingRangeProvider": true,
        "codeActionProvider": {
            "codeActionKinds": ["refactor.rewrite"],
            "resolveProvider": false
        },
        "experimental": {
            "pyglotCsharpStatus": true,
            "pyglotSyntaxNavigation": true
        },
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
                handle_request(&mut workspace, &connection, request)?;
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
    workspace: &mut Workspace,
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
        "textDocument/foldingRange" => {
            let uri = request_uri(&request.params)?;
            Some(workspace.folding_ranges(uri.as_str()))
        }
        "textDocument/definition" => Some(workspace.symbol_definition(&request.params)),
        "textDocument/references" => Some(workspace.symbol_references(&request.params)),
        "textDocument/hover" => Some(workspace.symbol_hover(&request.params)),
        "textDocument/prepareRename" => Some(workspace.rename_symbol(&request.params, None, true)),
        "textDocument/rename" => Some(workspace.rename_symbol(
            &request.params,
            request.params.get("newName").and_then(Value::as_str),
            false,
        )),
        "textDocument/codeAction" => Some(workspace.code_actions(&request.params)),
        // Routed through the file-dialect projection: every refusal is an empty item list, so
        // this arm answers for every document and never fails a completion request.
        "textDocument/completion" => Some(workspace.query_completion(&request.params)),
        "pyglot/csharpStatus" => {
            let uri = request_uri(&request.params)?;
            Some(workspace.csharp_status(uri.as_str()))
        }
        "pyglot/syntaxNavigation" => Some(workspace.syntax_navigation(&request.params)),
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

/// Convert the file-dialect query diagnostics of one document into LSP diagnostics.
///
/// The projected ranges are already file-byte spans of the document: the projection translated
/// them out of the analyzed text (first fragment for a span that crosses a removed comment,
/// left anchor for a zero-width point), so this function only converts bytes into the position
/// encoding the client negotiated. It never re-derives a range, and it never sees the stripped
/// text the strict compiler received — publishing analyzed offsets would point at comment bytes.
///
/// `code` carries the semantic diagnostic kind and `message` the expectation the projection
/// states, so a client groups by kind and a human reads the expectation without a second
/// request. The phase needs no separate field: [`QueryDiagnostic::phase`] is a pure function of
/// the kind, so `code` preserves it and a client can partition syntax from schema. Severity is
/// `ERROR` throughout because every published diagnostic is a rejection of the query the strict
/// compiler would receive; the projection offers no severity gradation to preserve.
///
/// Two contract facts are deliberately not projected. A diagnostic whose primary is absent
/// (whole-query schema validation) is reported as a window message rather than pinned to a
/// guessed position, matching the target-language path. The `related` span is not published as
/// LSP related information: that structure requires a message the projection does not supply,
/// and inventing prose for it would put words in the client that no contract owns.
///
/// Without an associated structural schema, the owner (`QueryEditor` with `None`) suppresses
/// schema-phase diagnostics (`unknown_kind`, `schema_validation`) because they state that a name
/// does not resolve *in a grammar*, and no grammar is associated — the claim is undefined, not
/// false. The consumer publishes every diagnostic the owner produced: there is no filter here.
fn query_lsp_diagnostics(
    analysis: &QueryFileAnalysis<'_>,
    text: &str,
    encoding: PositionEncoding,
    connection: &Connection,
    uri: &Uri,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for diagnostic in &analysis.diagnostics {
        let Some(primary) = diagnostic.primary else {
            let _ = log_message(
                connection,
                format!("{}: {}", uri.as_str(), query_diagnostic_message(diagnostic)),
            );
            continue;
        };
        diagnostics.push(Diagnostic::new(
            range_for_span(text, primary, encoding),
            Some(DiagnosticSeverity::ERROR),
            Some(lsp_types::NumberOrString::String(
                query_diagnostic_code(diagnostic.kind).to_owned(),
            )),
            Some("Pyglot query file".into()),
            query_diagnostic_message(diagnostic),
            None,
            None,
        ));
    }
    diagnostics
}

/// The `code` a client groups by: one stable identifier per projected diagnostic kind, so a new
/// kind in the projection has to be given one here instead of silently publishing nothing.
fn query_diagnostic_code(kind: QueryDiagnosticKind) -> &'static str {
    match kind {
        QueryDiagnosticKind::UnexpectedToken => "unexpected_token",
        QueryDiagnosticKind::MissingPattern => "missing_pattern",
        QueryDiagnosticKind::MissingKind => "missing_kind",
        QueryDiagnosticKind::MissingCaptureName => "missing_capture_name",
        QueryDiagnosticKind::ExpectedChildPattern => "expected_child_pattern",
        QueryDiagnosticKind::UnclosedPattern => "unclosed_pattern",
        QueryDiagnosticKind::QueryTooLarge => "query_too_large",
        QueryDiagnosticKind::NestingLimit => "nesting_limit",
        QueryDiagnosticKind::UnknownKind => "unknown_kind",
        QueryDiagnosticKind::SchemaValidation => "schema_validation",
    }
}

fn query_diagnostic_message(diagnostic: &QueryDiagnostic) -> String {
    match diagnostic.expected {
        Some(expected) => format!(
            "{} (expected {})",
            diagnostic.message(),
            expected_category_phrase(expected)
        ),
        None => diagnostic.message(),
    }
}

/// The expectation stays prose rather than a second code: it names what the language accepts at
/// the primary span, and the projection states one only where exactly one is sound.
fn expected_category_phrase(expected: ExpectedCategory) -> &'static str {
    match expected {
        ExpectedCategory::OpeningDelimiter => "an opening delimiter",
        ExpectedCategory::PatternHead => "a pattern head",
        ExpectedCategory::Component => "a component kind",
        ExpectedCategory::Terminal => "a terminal kind",
        ExpectedCategory::CaptureName => "a capture name",
        ExpectedCategory::ClosingDelimiter => "a closing delimiter",
    }
}

/// Map a file-dialect completion to LSP items whose `textEdit` is the projected replacement
/// range, in file bytes, with the candidate's exact insert spelling as `newText`.
///
/// A client-side application is therefore a plain splice: the projection's contract is that the
/// replacement covers the entire fragment a candidate replaces (letters already typed included),
/// and applying it re-parses nothing. The range is never re-derived here, and the insert spelling
/// is used verbatim rather than the label, because an ambiguous kind name inserts its
/// `component:`/`terminal:` prefix while its label stays the bare name.
fn query_completion_items(
    completion: &QueryFileCompletion,
    text: &str,
    encoding: PositionEncoding,
) -> Vec<CompletionItem> {
    let range = range_for_span(text, completion.replacement, encoding);
    completion
        .completion
        .items
        .iter()
        .enumerate()
        .map(|(rank, item)| CompletionItem {
            label: item.label.clone(),
            kind: Some(match item.kind {
                QueryCompletionKind::CategoryPrefix => CompletionItemKind::FIELD,
                QueryCompletionKind::ComponentKind => CompletionItemKind::CLASS,
                QueryCompletionKind::TerminalKind => CompletionItemKind::CONSTANT,
                QueryCompletionKind::Capture => CompletionItemKind::VARIABLE,
            }),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                range,
                item.insert_text.clone(),
            ))),
            // The projection orders candidates by usefulness and LSP sorts lexically by `sortText`,
            // so the rank goes in as a fixed-width prefix: clients that sort keep the projection's
            // order, and ties break by label.
            sort_text: Some(format!("{rank:03}:{}", item.label)),
            ..Default::default()
        })
        .collect()
}

fn range_for_span(text: &str, span: ByteSpan, encoding: PositionEncoding) -> Range {
    Range::new(
        byte_position(text, span.start, encoding),
        byte_position(text, span.end, encoding),
    )
}

fn is_identifier(value: &str) -> bool {
    let mut characters = value.chars();
    characters
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && characters.all(|character| character == '_' || character.is_ascii_alphanumeric())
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

fn csharp_lsp_diagnostics(
    report: &CSharpParseReport<'_>,
    encoding: PositionEncoding,
) -> Vec<Diagnostic> {
    let mut diagnostics = report
        .lex
        .diagnostics
        .iter()
        .chain(&report.diagnostics)
        .filter_map(|diagnostic| csharp_diagnostic_to_lsp(diagnostic, report.source, encoding))
        .collect::<Vec<_>>();
    diagnostics.extend(
        report
            .coverage_issues
            .iter()
            .filter_map(|issue| csharp_coverage_to_lsp(issue, report.source, encoding)),
    );
    diagnostics
}

fn csharp_severity(severity: CSharpDiagnosticSeverity) -> DiagnosticSeverity {
    match severity {
        CSharpDiagnosticSeverity::Error => DiagnosticSeverity::ERROR,
        CSharpDiagnosticSeverity::Warning => DiagnosticSeverity::WARNING,
        CSharpDiagnosticSeverity::Information => DiagnosticSeverity::INFORMATION,
    }
}

fn csharp_diagnostic_to_lsp(
    diagnostic: &CSharpDiagnostic,
    source: &str,
    encoding: PositionEncoding,
) -> Option<Diagnostic> {
    let span = diagnostic.span?;
    Some(Diagnostic::new(
        range_for_csharp_span(source, span, encoding),
        Some(csharp_severity(diagnostic.severity)),
        Some(lsp_types::NumberOrString::String(
            diagnostic.code.as_str().to_owned(),
        )),
        Some("Pyglot C# subset".into()),
        diagnostic.message.clone(),
        None,
        None,
    ))
}

fn csharp_coverage_to_lsp(
    issue: &CoverageIssue,
    source: &str,
    encoding: PositionEncoding,
) -> Option<Diagnostic> {
    let span = issue.span?;
    let message = match issue.kind {
        CoverageIssueKind::KnownUnsupportedSyntax => {
            "recognized C# syntax is outside the current frontend coverage"
        }
        CoverageIssueKind::SubsetMismatch => {
            "the current C# subset did not accept this input; C# syntax validity was not checked"
        }
    };
    Some(Diagnostic::new(
        range_for_csharp_span(source, span, encoding),
        Some(csharp_severity(issue.severity)),
        Some(lsp_types::NumberOrString::String(
            issue.code.as_str().to_owned(),
        )),
        Some("Pyglot C# coverage".into()),
        message.into(),
        None,
        None,
    ))
}

fn csharp_lex_status_name(status: CSharpLexStatus) -> &'static str {
    match status {
        CSharpLexStatus::Complete => "Complete",
        CSharpLexStatus::Partial => "Partial",
    }
}

fn csharp_parse_status_name(status: CSharpParseStatus) -> &'static str {
    match status {
        CSharpParseStatus::AcceptedSubset => "AcceptedSubset",
        CSharpParseStatus::NotAccepted => "NotAccepted",
        CSharpParseStatus::NotAttempted => "NotAttempted",
    }
}

fn csharp_document_symbols(
    symbols: &[OutlineSymbol],
    source: &str,
    encoding: PositionEncoding,
) -> Value {
    let mut ordered = symbols.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        left.span
            .start
            .cmp(&right.span.start)
            .then_with(|| right.span.end.cmp(&left.span.end))
    });
    let mut roots = Vec::new();
    for symbol in ordered {
        insert_csharp_symbol(&mut roots, symbol);
    }
    Value::Array(
        roots
            .iter()
            .map(|symbol| csharp_symbol_value(symbol, source, encoding))
            .collect(),
    )
}

struct CSharpSymbolTree<'symbols> {
    symbol: &'symbols OutlineSymbol,
    children: Vec<CSharpSymbolTree<'symbols>>,
}

fn insert_csharp_symbol<'symbols>(
    parents: &mut Vec<CSharpSymbolTree<'symbols>>,
    symbol: &'symbols OutlineSymbol,
) {
    if let Some(parent) = parents.iter_mut().find(|parent| {
        parent.symbol.span != symbol.span
            && parent.symbol.span.start <= symbol.span.start
            && symbol.span.end <= parent.symbol.span.end
    }) {
        insert_csharp_symbol(&mut parent.children, symbol);
    } else {
        parents.push(CSharpSymbolTree {
            symbol,
            children: Vec::new(),
        });
    }
}

fn csharp_symbol_value(
    tree: &CSharpSymbolTree<'_>,
    source: &str,
    encoding: PositionEncoding,
) -> Value {
    let symbol = tree.symbol;
    let children = tree
        .children
        .iter()
        .map(|child| csharp_symbol_value(child, source, encoding))
        .collect::<Vec<_>>();
    let mut value = json!({
        "name": symbol.name,
        "kind": csharp_lsp_symbol_kind(symbol.kind),
        "range": range_for_csharp_span(source, symbol.span, encoding),
        "selectionRange": range_for_csharp_span(source, symbol.name_span, encoding)
    });
    if !children.is_empty() {
        value["children"] = Value::Array(children);
    }
    value
}

fn csharp_lsp_symbol_kind(kind: CSharpSymbolKind) -> SymbolKind {
    match kind {
        CSharpSymbolKind::Namespace => SymbolKind::NAMESPACE,
        CSharpSymbolKind::Type => SymbolKind::CLASS,
        CSharpSymbolKind::Method => SymbolKind::METHOD,
        CSharpSymbolKind::Property => SymbolKind::PROPERTY,
        CSharpSymbolKind::Field => SymbolKind::FIELD,
    }
}

fn csharp_semantic_tokens(
    report: &CSharpParseReport<'_>,
    symbols: &[OutlineSymbol],
    source: &str,
    encoding: PositionEncoding,
    token_types: &[String],
    token_modifiers: &[String],
) -> Value {
    let mut encoded_tokens = Vec::<(Position, u32, u32, u32)>::new();
    for token in &report.lex.tokens {
        let Some(lexical_type) = csharp_lexical_token_type(&token.terminal, token.class) else {
            continue;
        };
        let structural = if report.status == CSharpParseStatus::AcceptedSubset {
            symbols.iter().find(|symbol| {
                symbol.name_span.start <= token.span.start && token.span.end <= symbol.name_span.end
            })
        } else {
            None
        };
        let token_type_name = structural
            .map(|symbol| csharp_symbol_token_type(symbol.kind))
            .unwrap_or(lexical_type);
        let Some(token_type) = token_types
            .iter()
            .position(|candidate| candidate == token_type_name)
        else {
            continue;
        };
        let modifier_bits = if structural.is_some() {
            token_modifiers
                .iter()
                .position(|modifier| modifier == "declaration")
                .map(|index| 1u32 << index)
                .unwrap_or(0)
        } else {
            0
        };
        for span in single_line_segments(source, token.span) {
            let start = byte_position(source, span.start, encoding);
            let end = byte_position(source, span.end, encoding);
            if start.line == end.line && end.character > start.character {
                encoded_tokens.push((
                    start,
                    end.character - start.character,
                    token_type as u32,
                    modifier_bits,
                ));
            }
        }
    }
    encoded_tokens.sort_by_key(|(start, _, _, _)| (start.line, start.character));
    let mut data = Vec::with_capacity(encoded_tokens.len() * 5);
    let mut previous_line = 0u32;
    let mut previous_start = 0u32;
    for (index, (start, length, token_type, modifier_bits)) in
        encoded_tokens.into_iter().enumerate()
    {
        let delta_line = if index == 0 {
            start.line
        } else {
            start.line - previous_line
        };
        let delta_start = if index == 0 || delta_line > 0 {
            start.character
        } else {
            start.character - previous_start
        };
        data.extend([delta_line, delta_start, length, token_type, modifier_bits]);
        previous_line = start.line;
        previous_start = start.character;
    }
    json!({ "data": data })
}

fn csharp_symbol_token_type(kind: CSharpSymbolKind) -> &'static str {
    match kind {
        CSharpSymbolKind::Namespace => "namespace",
        CSharpSymbolKind::Type => "type",
        CSharpSymbolKind::Method => "method",
        CSharpSymbolKind::Property => "property",
        CSharpSymbolKind::Field => "variable",
    }
}

fn csharp_lexical_token_type(terminal: &str, class: TokenClass) -> Option<&'static str> {
    match terminal {
        "WHITESPACE" => None,
        "LINE_COMMENT" | "BLOCK_COMMENT" => Some("comment"),
        "STRING_LITERAL"
        | "CHARACTER_LITERAL"
        | "INTERPOLATED_STRING"
        | "RAW_STRING_UNSUPPORTED" => Some("string"),
        "NUMBER" => Some("number"),
        "IDENTIFIER" | "UNSUPPORTED_IDENTIFIER_ESCAPE" => Some("variable"),
        "UNSUPPORTED_RESERVED_KEYWORD" => Some("keyword"),
        "USING" | "NAMESPACE" | "CLASS" | "STRUCT" | "INTERFACE" | "RECORD" | "NEW" | "RETURN"
        | "IF" | "ELSE" | "WHILE" | "TRUE" | "FALSE" | "NULL" | "PUBLIC" | "PRIVATE"
        | "PROTECTED" | "INTERNAL" | "STATIC" | "READONLY" | "SEALED" | "VIRTUAL" | "OVERRIDE"
        | "ABSTRACT" | "PARTIAL" | "ASYNC" | "CONST" | "VOID" | "BOOL" | "BYTE" | "CHAR"
        | "DECIMAL" | "DOUBLE" | "FLOAT" | "INT" | "LONG" | "OBJECT" | "SBYTE" | "SHORT"
        | "STRING" | "UINT" | "ULONG" | "USHORT" | "GET" | "SET" | "INIT" => Some("keyword"),
        "HASH" => Some("macro"),
        _ if class == TokenClass::Significant || class == TokenClass::Unsupported => {
            Some("operator")
        }
        _ => None,
    }
}

fn single_line_segments(source: &str, span: CSharpByteSpan) -> Vec<CSharpByteSpan> {
    let mut segments = Vec::new();
    let mut start = span.start;
    while start < span.end {
        let Some(relative_newline) = source[start..span.end].find('\n') else {
            segments.push(CSharpByteSpan {
                start,
                end: span.end,
            });
            break;
        };
        let newline = start + relative_newline;
        let end = if newline > start && source.as_bytes()[newline - 1] == b'\r' {
            newline - 1
        } else {
            newline
        };
        if start < end {
            segments.push(CSharpByteSpan { start, end });
        }
        start = newline + 1;
    }
    segments
}

fn csharp_folding_ranges(
    ranges: &[csharp_modernize::FoldingRange],
    source: &str,
    encoding: PositionEncoding,
) -> Value {
    Value::Array(
        ranges
            .iter()
            .filter_map(|range| {
                let converted = range_for_csharp_span(source, range.span, encoding);
                (converted.start.line < converted.end.line).then(|| {
                    json!({
                        "startLine": converted.start.line,
                        "endLine": converted.end.line
                    })
                })
            })
            .collect(),
    )
}

fn generic_folding_ranges(
    structure: &[StructureNode],
    source: &str,
    encoding: PositionEncoding,
) -> Value {
    fn append(
        node: &StructureNode,
        source: &str,
        encoding: PositionEncoding,
        output: &mut Vec<Value>,
    ) {
        if let Some(span) = node.span {
            let range = range_for_span(source, span, encoding);
            if range.start.line < range.end.line {
                output.push(json!({ "startLine": range.start.line, "endLine": range.end.line }));
            }
        }
        for child in &node.children {
            append(child, source, encoding, output);
        }
    }
    let mut ranges = Vec::new();
    for node in structure {
        append(node, source, encoding, &mut ranges);
    }
    Value::Array(ranges)
}

fn csharp_code_actions<'source>(
    candidates: Vec<csharp_modernize::TransformationCandidate<'source>>,
    uri: &Uri,
    version: i32,
    source: &str,
    encoding: PositionEncoding,
    language_version: Option<u16>,
    request_range: &Range,
) -> Value {
    // Conservative LangVersion gate: an applicable (executable) transformation
    // is offered only when the configured language version is C# 9 or later.
    // With an unknown version the candidate remains visible as a display-only
    // preview without an editable change. The transformation is syntactic only
    // in every tier: no semantic analysis is performed, so it is never marked
    // preferred regardless of the configured version.
    let executable = target_typed_new_executable(language_version);
    let preview = target_typed_new_preview(language_version);
    if !executable && !preview {
        return json!([]);
    }
    let title = match language_version {
        Some(version) => format!(
            "Convert to target-typed new (syntax-only; configured C# {version}; no semantic verification)"
        ),
        None => "Preview target-typed new (syntax-only; requires C# 9+, project LangVersion unknown; no semantic verification)".to_owned(),
    };
    let actions = candidates
        .into_iter()
        .filter(|candidate| candidate.source() == source)
        .filter_map(|candidate| {
            let finding_range = range_for_csharp_span(source, candidate.finding_span, encoding);
            if !request_intersects_finding(request_range, &finding_range) {
                return None;
            }
            let edit_span = candidate.edit.span();
            let edit_range = range_for_csharp_span(source, edit_span, encoding);
            let captures = candidate
                .captures
                .iter()
                .map(|capture| {
                    json!({
                        "name": capture.name,
                        "range": range_for_csharp_span(source, capture.span, encoding)
                    })
                })
                .collect::<Vec<_>>();
            let mut action = json!({
                "title": title,
                "kind": "refactor.rewrite",
                "isPreferred": false,
                "data": {
                    "rule": candidate.rule,
                    "code": candidate.code,
                    "findingRange": finding_range,
                    "captures": captures,
                    "editRange": edit_range,
                    "evidence": "syntactic_pattern_only",
                    "rationale": candidate.rationale,
                    "documentVersion": version,
                    "semanticAnalysis": "not_performed",
                    "languageVersion": language_version
                }
            });
            // Only an executable candidate carries an applicable edit; the
            // unknown-version preview is display-only so a client cannot apply
            // a transformation it cannot verify.
            if executable {
                action["edit"] = json!({
                    "documentChanges": [{
                        "textDocument": { "uri": uri.as_str(), "version": version },
                        "edits": [{ "range": edit_range, "newText": candidate.edit.replacement }]
                    }]
                });
            }
            Some(action)
        })
        .collect::<Vec<_>>();
    Value::Array(actions)
}

/// An executable target-typed-new candidate requires a configured language
/// version of C# 9 or later; unknown or pre-9 versions never apply edits.
fn target_typed_new_executable(language_version: Option<u16>) -> bool {
    language_version.is_some_and(|version| version >= 9)
}

/// With no configured language version the candidate is offered as a
/// display-only preview, not as an applicable transformation.
fn target_typed_new_preview(language_version: Option<u16>) -> bool {
    language_version.is_none()
}

fn request_intersects_finding(request: &Range, finding: &Range) -> bool {
    let start = position_key(request.start);
    let end = position_key(request.end);
    let finding_start = position_key(finding.start);
    let finding_end = position_key(finding.end);
    if start == end {
        finding_start <= start && start < finding_end
    } else {
        finding_start < end && start < finding_end
    }
}

fn position_key(position: Position) -> (u32, u32) {
    (position.line, position.character)
}

fn range_for_csharp_span(text: &str, span: CSharpByteSpan, encoding: PositionEncoding) -> Range {
    Range::new(
        byte_position(text, span.start, encoding),
        byte_position(text, span.end, encoding),
    )
}

fn byte_offset_for_position(text: &str, position: Position, encoding: PositionEncoding) -> usize {
    let mut line_start = 0usize;
    for _ in 0..position.line {
        let Some(relative_newline) = text[line_start..].find('\n') else {
            return text.len();
        };
        line_start += relative_newline + 1;
    }
    let mut line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |relative| line_start + relative);
    if line_end > line_start && text.as_bytes()[line_end - 1] == b'\r' {
        line_end -= 1;
    }
    let line = &text[line_start..line_end];
    let mut units = 0u32;
    for (offset, character) in line.char_indices() {
        if units == position.character {
            return line_start + offset;
        }
        let next = units + encoding.character_width(character);
        if next > position.character {
            return line_start + offset;
        }
        units = next;
    }
    line_end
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

#[cfg(test)]
mod tests {
    use super::{
        byte_offset_for_position, target_typed_new_executable, target_typed_new_preview,
        PositionEncoding,
    };
    use lsp_types::Position;

    #[test]
    fn target_typed_new_executable_requires_configured_csharp9_or_later() {
        assert!(target_typed_new_executable(Some(9)));
        assert!(target_typed_new_executable(Some(12)));
        assert!(!target_typed_new_executable(Some(8)));
        assert!(!target_typed_new_executable(Some(3))); // stale, pre-feature version
        assert!(!target_typed_new_executable(None)); // unknown version
    }

    #[test]
    fn target_typed_new_preview_is_offered_only_for_an_unknown_version() {
        assert!(target_typed_new_preview(None));
        assert!(!target_typed_new_preview(Some(8)));
        assert!(!target_typed_new_preview(Some(9)));
    }

    #[test]
    fn byte_offsets_clamp_invalid_coordinates_and_treat_lone_cr_as_a_character() {
        // LSP does not treat a lone CR as a line terminator, so the character
        // after it stays on the same line and remains addressable.
        let lone_cr = "ab\rcd";
        assert_eq!(
            byte_offset_for_position(lone_cr, Position::new(0, 0), PositionEncoding::Utf8),
            0
        );
        assert_eq!(
            byte_offset_for_position(lone_cr, Position::new(0, 2), PositionEncoding::Utf8),
            2
        );
        assert_eq!(
            byte_offset_for_position(lone_cr, Position::new(0, 3), PositionEncoding::Utf8),
            3
        );
        assert_eq!(
            byte_offset_for_position(lone_cr, Position::new(5, 0), PositionEncoding::Utf8),
            lone_cr.len()
        );
        assert_eq!(
            byte_offset_for_position(lone_cr, Position::new(0, 99), PositionEncoding::Utf8),
            lone_cr.len()
        );
        // CRLF: the CR belongs to the line terminator and is not addressable.
        let crlf = "ab\r\ncd";
        assert_eq!(
            byte_offset_for_position(crlf, Position::new(0, 2), PositionEncoding::Utf8),
            2
        );
        assert_eq!(
            byte_offset_for_position(crlf, Position::new(0, 9), PositionEncoding::Utf8),
            2
        );
        assert_eq!(
            byte_offset_for_position(crlf, Position::new(1, 0), PositionEncoding::Utf8),
            4
        );
        assert_eq!(
            byte_offset_for_position(crlf, Position::new(1, 1), PositionEncoding::Utf8),
            5
        );
        assert_eq!(
            byte_offset_for_position(crlf, Position::new(2, 0), PositionEncoding::Utf8),
            crlf.len()
        );
        // Unicode width per encoding for the same source offset: the emoji is
        // two UTF-16 units but a single UTF-32 unit.
        let emoji = "a😀b";
        assert_eq!(
            byte_offset_for_position(emoji, Position::new(0, 1), PositionEncoding::Utf16),
            1
        );
        assert_eq!(
            byte_offset_for_position(emoji, Position::new(0, 2), PositionEncoding::Utf16),
            1
        );
        assert_eq!(
            byte_offset_for_position(emoji, Position::new(0, 3), PositionEncoding::Utf16),
            5
        );
        assert_eq!(
            byte_offset_for_position(emoji, Position::new(0, 1), PositionEncoding::Utf32),
            1
        );
        assert_eq!(
            byte_offset_for_position(emoji, Position::new(0, 2), PositionEncoding::Utf32),
            5
        );
        assert_eq!(
            byte_offset_for_position(emoji, Position::new(0, 3), PositionEncoding::Utf32),
            6
        );
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("pyglot-lsp: {error}");
        std::process::exit(1);
    }
}
