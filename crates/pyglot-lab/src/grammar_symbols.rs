//! Source-backed symbol identities for paired Pyglot grammar and lexer descriptions.
//!
//! The index is derived from the generated meta-language parser's observed token roles and exact
//! UTF-8 spans. It never parses description syntax a second time: lexical evidence without a
//! recovered owner role is deliberately not promoted to a symbol, and cross-document resolution is
//! withheld until both current descriptions are accepted by their generated meta parsers. Each
//! index also owns the exact grammar/lexer source pair it inspected; callers must verify that pair
//! before serving links or diagnostics.

use std::collections::HashMap;

use crate::analysis::{ByteSpan, InspectionReport, TokenView};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DescriptionDocument {
    Grammar,
    Lexer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Component,
    Terminal,
    LexerRule,
    UnknownReference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OccurrenceRole {
    Declaration,
    Reference,
    AxiomReference,
    EmittedTerminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Resolved,
    Undefined,
    Ambiguous,
    Recovered,
    Declaration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolOccurrence {
    pub document: DescriptionDocument,
    pub name: String,
    pub kind: SymbolKind,
    pub role: OccurrenceRole,
    pub span: ByteSpan,
    pub resolution: Resolution,
    /// Index into `declarations`; absent unless the current accepted owner pair proves one identity.
    pub symbol: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolDiagnostic {
    pub document: DescriptionDocument,
    pub category: &'static str,
    pub message: String,
    pub span: ByteSpan,
}

#[derive(Clone, Debug, Default)]
pub struct GrammarSymbolIndex {
    grammar_snapshot: String,
    lexer_snapshot: String,
    pub occurrences: Vec<SymbolOccurrence>,
    /// Occurrence indices for uniquely declared identities, in source order.
    pub declarations: Vec<usize>,
    pub diagnostics: Vec<SymbolDiagnostic>,
    pub grammar_complete: bool,
    pub lexer_complete: bool,
}

impl GrammarSymbolIndex {
    /// Whether both source documents still exactly match the inputs used to build this index.
    pub fn matches_snapshot(&self, grammar_source: &str, lexer_source: &str) -> bool {
        self.grammar_snapshot == grammar_source && self.lexer_snapshot == lexer_source
    }

    /// Build a symbol snapshot from current generated-meta-parser observations.
    ///
    /// Every retained occurrence must have a valid scanner span whose exact source slice equals
    /// its lexeme. Full name resolution and diagnostics require accepted grammar and lexer sources;
    /// on incomplete input only parser-recovered declaration/reference roles are exposed, with no
    /// cross-occurrence identity claims.
    pub fn build(
        grammar_source: &str,
        grammar: &InspectionReport,
        lexer_source: &str,
        lexer: &InspectionReport,
    ) -> Self {
        let mut index = Self {
            grammar_snapshot: grammar_source.to_owned(),
            lexer_snapshot: lexer_source.to_owned(),
            grammar_complete: grammar.accepted,
            lexer_complete: lexer.accepted,
            ..Self::default()
        };
        let mut pending_headers = HashMap::<usize, String>::new();
        for token in &grammar.lexical_tokens {
            if token.terminal == "IDENT"
                && role(token, "DeclarationKind")
                && valid_token(grammar_source, token)
            {
                if let Some(span) = token.span {
                    pending_headers
                        .insert(line_at(grammar_source, span.start), token.lexeme.clone());
                }
            }
        }
        for token in &grammar.lexical_tokens {
            if token.terminal != "IDENT" || !valid_token(grammar_source, token) {
                continue;
            }
            let Some(span) = token.span else { continue };
            let declaration_role = if role(token, "DeclarationName") {
                pending_headers
                    .get(&line_at(grammar_source, span.start))
                    .map(String::as_str)
            } else {
                None
            };
            let (kind, role) = match declaration_role {
                Some("terminal") => (SymbolKind::Terminal, OccurrenceRole::Declaration),
                Some("axiom") => (SymbolKind::Component, OccurrenceRole::AxiomReference),
                _ if role(token, "RuleDefinition") => {
                    (SymbolKind::Component, OccurrenceRole::Declaration)
                }
                _ if role(token, "Atom") => {
                    (SymbolKind::UnknownReference, OccurrenceRole::Reference)
                }
                _ => continue,
            };
            index.occurrences.push(SymbolOccurrence {
                document: DescriptionDocument::Grammar,
                name: token.lexeme.clone(),
                kind,
                role,
                span,
                resolution: if !index.grammar_complete || !index.lexer_complete {
                    Resolution::Recovered
                } else if role == OccurrenceRole::Declaration {
                    Resolution::Declaration
                } else {
                    Resolution::Undefined
                },
                symbol: None,
            });
        }
        for token in &lexer.lexical_tokens {
            if token.terminal != "IDENT" || !valid_token(lexer_source, token) {
                continue;
            }
            let Some(span) = token.span else { continue };
            let (kind, role) = if role(token, "Rule") {
                (SymbolKind::LexerRule, OccurrenceRole::Declaration)
            } else if role(token, "Target") && token.lexeme != "skip" {
                (SymbolKind::Terminal, OccurrenceRole::EmittedTerminal)
            } else {
                continue;
            };
            index.occurrences.push(SymbolOccurrence {
                document: DescriptionDocument::Lexer,
                name: token.lexeme.clone(),
                kind,
                role,
                span,
                resolution: if !index.grammar_complete || !index.lexer_complete {
                    Resolution::Recovered
                } else if role == OccurrenceRole::Declaration {
                    Resolution::Declaration
                } else {
                    Resolution::Undefined
                },
                symbol: None,
            });
        }
        index
            .occurrences
            .sort_by_key(|item| (item.document as u8, item.span.start));
        if index.grammar_complete && index.lexer_complete {
            index.resolve();
        }
        index
    }

    fn resolve(&mut self) {
        let mut by_kind_name = HashMap::<(SymbolKind, String), Vec<usize>>::new();
        for (index, occurrence) in self.occurrences.iter().enumerate() {
            if occurrence.role == OccurrenceRole::Declaration {
                by_kind_name
                    .entry((occurrence.kind, occurrence.name.clone()))
                    .or_default()
                    .push(index);
            }
        }
        for indices in by_kind_name.values().filter(|indices| indices.len() > 1) {
            for index in indices {
                self.occurrences[*index].resolution = Resolution::Ambiguous;
            }
        }
        let mut duplicate_occurrences = by_kind_name
            .iter()
            .flat_map(|((kind, name), indices)| {
                indices
                    .iter()
                    .skip(1)
                    .map(move |index| (*index, *kind, name.clone()))
            })
            .collect::<Vec<_>>();
        duplicate_occurrences.sort_by_key(|(index, _, _)| *index);
        for (occurrence_index, kind, name) in duplicate_occurrences {
            let duplicate = &mut self.occurrences[occurrence_index];
            duplicate.resolution = Resolution::Ambiguous;
            self.diagnostics.push(SymbolDiagnostic {
                document: duplicate.document,
                category: "symbol_duplicate",
                message: format!("duplicate {:?} declaration '{name}'", kind),
                span: duplicate.span,
            });
        }
        let mut unique_declarations = by_kind_name
            .values()
            .filter(|indices| indices.len() == 1)
            .map(|indices| indices[0])
            .collect::<Vec<_>>();
        unique_declarations.sort_unstable();
        let declaration_lists = by_kind_name;
        for declaration_index in unique_declarations {
            let symbol_id = self.declarations.len();
            self.declarations.push(declaration_index);
            self.occurrences[declaration_index].symbol = Some(symbol_id);
        }
        for occurrence_index in 0..self.occurrences.len() {
            let occurrence = self.occurrences[occurrence_index].clone();
            if occurrence.role == OccurrenceRole::Declaration {
                continue;
            }
            let candidate_kinds: &[SymbolKind] = match occurrence.role {
                OccurrenceRole::AxiomReference => &[SymbolKind::Component],
                OccurrenceRole::EmittedTerminal => &[SymbolKind::Terminal],
                OccurrenceRole::Reference => &[SymbolKind::Component, SymbolKind::Terminal],
                OccurrenceRole::Declaration => &[],
            };
            let candidates = candidate_kinds
                .iter()
                .filter_map(|kind| declaration_lists.get(&(*kind, occurrence.name.clone())))
                .flatten()
                .copied()
                .collect::<Vec<_>>();
            match candidates.as_slice() {
                [declaration_index] => {
                    self.occurrences[occurrence_index].kind =
                        self.occurrences[*declaration_index].kind;
                    self.occurrences[occurrence_index].symbol =
                        self.occurrences[*declaration_index].symbol;
                    self.occurrences[occurrence_index].resolution = Resolution::Resolved;
                }
                [] => {
                    self.occurrences[occurrence_index].resolution = Resolution::Undefined;
                    self.diagnostics.push(SymbolDiagnostic {
                        document: occurrence.document,
                        category: "symbol_undefined",
                        message: format!(
                            "undefined {} reference '{}'",
                            match occurrence.role {
                                OccurrenceRole::AxiomReference => "grammar component",
                                OccurrenceRole::EmittedTerminal => "emitted terminal",
                                OccurrenceRole::Reference => "grammar symbol",
                                OccurrenceRole::Declaration => "symbol",
                            },
                            occurrence.name
                        ),
                        span: occurrence.span,
                    });
                }
                _ => {
                    self.occurrences[occurrence_index].resolution = Resolution::Ambiguous;
                    self.diagnostics.push(SymbolDiagnostic {
                        document: occurrence.document,
                        category: "symbol_ambiguous",
                        message: format!(
                            "ambiguous reference '{}' names multiple symbol kinds",
                            occurrence.name
                        ),
                        span: occurrence.span,
                    });
                }
            }
        }
    }

    pub fn occurrence_at(
        &self,
        document: DescriptionDocument,
        byte: usize,
    ) -> Option<&SymbolOccurrence> {
        self.occurrences.iter().find(|occurrence| {
            occurrence.document == document
                && occurrence.span.start <= byte
                && byte < occurrence.span.end
        })
    }

    pub fn related_occurrences(&self, symbol: usize) -> impl Iterator<Item = &SymbolOccurrence> {
        self.occurrences
            .iter()
            .filter(move |occurrence| occurrence.symbol == Some(symbol))
    }
}

fn role(token: &TokenView, expected: &str) -> bool {
    token
        .component_path
        .last()
        .is_some_and(|part| part == expected)
}

fn valid_token(source: &str, token: &TokenView) -> bool {
    token.span.is_some_and(|span| {
        span.start <= span.end && source.get(span.start..span.end) == Some(token.lexeme.as_str())
    })
}

fn line_at(source: &str, byte: usize) -> usize {
    let prefix = &source.as_bytes()[..byte.min(source.len())];
    prefix
        .iter()
        .enumerate()
        .filter(|(index, value)| {
            **value == b'\n' || (**value == b'\r' && prefix.get(index + 1) != Some(&b'\n'))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::DefinitionCache;

    const GRAMMAR_META: &str = include_str!("../grammars/pyglot-grammar.pyglot");
    const GRAMMAR_META_LEXER: &str = include_str!("../grammars/pyglot-grammar.lex");
    const LEXER_META: &str = include_str!("../grammars/pyglot-lexer.pyglot");
    const LEXER_META_LEXER: &str = include_str!("../grammars/pyglot-lexer.lex");

    fn index(grammar_source: &str, lexer_source: &str) -> GrammarSymbolIndex {
        let mut cache = DefinitionCache::default();
        assert!(
            cache
                .configure("grammar-meta", GRAMMAR_META, GRAMMAR_META_LEXER)
                .ready
        );
        assert!(
            cache
                .configure("lexer-meta", LEXER_META, LEXER_META_LEXER)
                .ready
        );
        let grammar = cache.inspect_description("grammar-meta", grammar_source);
        let lexer = cache.inspect_description("lexer-meta", lexer_source);
        assert!(grammar.accepted, "{grammar:?}");
        assert!(lexer.accepted, "{lexer:?}");
        GrammarSymbolIndex::build(grammar_source, &grammar, lexer_source, &lexer)
    }

    #[test]
    fn emitted_terminal_and_lexer_rule_are_distinct_identities() {
        let grammar_source = "axiom Expr\nterminal WORD\nExpr = WORD\n";
        let lexer_source = "WordRule = /[a-z]+/ -> WORD\n";
        let index = index(grammar_source, lexer_source);
        assert!(index.matches_snapshot(grammar_source, lexer_source));
        assert!(!index.matches_snapshot(grammar_source, "edited lexer snapshot"));
        let rule = index
            .occurrences
            .iter()
            .find(|item| {
                item.document == DescriptionDocument::Lexer
                    && item.name == "WordRule"
                    && item.role == OccurrenceRole::Declaration
            })
            .unwrap();
        let emitted = index
            .occurrences
            .iter()
            .find(|item| {
                item.document == DescriptionDocument::Lexer
                    && item.name == "WORD"
                    && item.role == OccurrenceRole::EmittedTerminal
            })
            .unwrap();
        let terminal = index
            .occurrences
            .iter()
            .find(|item| {
                item.document == DescriptionDocument::Grammar
                    && item.name == "WORD"
                    && item.role == OccurrenceRole::Declaration
            })
            .unwrap();
        assert_eq!(rule.kind, SymbolKind::LexerRule);
        assert_ne!(rule.symbol, emitted.symbol);
        assert_eq!(emitted.symbol, terminal.symbol);
        assert_eq!(emitted.resolution, Resolution::Resolved);
        let grammar_use = index
            .occurrences
            .iter()
            .find(|item| {
                item.document == DescriptionDocument::Grammar
                    && item.name == "WORD"
                    && item.role == OccurrenceRole::Reference
            })
            .unwrap();
        assert_eq!(grammar_use.symbol, terminal.symbol);
    }

    #[test]
    fn reports_undefined_ambiguous_and_duplicate_evidence_at_occurrence_spans() {
        let grammar_source = "axiom Missing\nterminal Same\nSame = Same | Missing\nterminal Same\n";
        let lexer_source = "Rule = \"x\" -> Same\n";
        let index = index(grammar_source, lexer_source);
        assert!(index
            .diagnostics
            .iter()
            .any(|issue| issue.category == "symbol_duplicate"));
        assert!(index
            .diagnostics
            .iter()
            .any(|issue| issue.category == "symbol_undefined"));
        assert!(index
            .diagnostics
            .iter()
            .any(|issue| issue.category == "symbol_ambiguous"));
        assert!(index.diagnostics.iter().all(|issue| {
            issue.span.start <= issue.span.end
                && match issue.document {
                    DescriptionDocument::Grammar => grammar_source
                        .get(issue.span.start..issue.span.end)
                        .is_some(),
                    DescriptionDocument::Lexer => {
                        lexer_source.get(issue.span.start..issue.span.end).is_some()
                    }
                }
        }));
    }

    #[test]
    fn incomplete_meta_parse_keeps_recovered_occurrences_unresolved() {
        let grammar_source = "axiom Root\nRoot = Missing |";
        let lexer_source = "Rule = /x/ -> TOKEN\n";
        let mut cache = DefinitionCache::default();
        assert!(
            cache
                .configure("grammar-meta", GRAMMAR_META, GRAMMAR_META_LEXER)
                .ready
        );
        assert!(
            cache
                .configure("lexer-meta", LEXER_META, LEXER_META_LEXER)
                .ready
        );
        let grammar = cache.inspect_description("grammar-meta", grammar_source);
        let lexer = cache.inspect_description("lexer-meta", lexer_source);
        assert!(!grammar.accepted);
        let index = GrammarSymbolIndex::build(grammar_source, &grammar, lexer_source, &lexer);
        assert!(index.diagnostics.is_empty());
        assert!(index
            .occurrences
            .iter()
            .all(|item| item.resolution == Resolution::Recovered && item.symbol.is_none()));
    }
}
