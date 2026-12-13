//! Source-backed symbol identities for paired Pyglot grammar and lexer descriptions.
//!
//! The index is derived from the generated meta-language parser's observed token roles and exact
//! UTF-8 spans. It never parses description syntax a second time: lexical evidence without a
//! recovered owner role is deliberately not promoted to a symbol, and cross-document resolution is
//! withheld until both current descriptions are accepted by their generated meta parsers. Each
//! index also owns the exact grammar/lexer source pair it inspected; callers must verify that pair
//! before serving links or diagnostics.
//!
//! # Header line model
//!
//! Pairing a `DeclarationKind` keyword with its `DeclarationName` is a same-line join keyed by
//! [`TextSourceMap`], core's protocol line model: LF, a lone CR, and a coalesced CRLF, and no
//! other Unicode newline. That is exactly the boundary class the meta-grammars' own `NEWLINE`
//! terminal emits (`grammars/pyglot-grammar.lex`), so a line key can never disagree with the
//! structure the scan produced: `HeaderDeclaration = DeclarationKind DeclarationName` admits no
//! token between the pair, so an accepted header is always two adjacent tokens on one
//! `NEWLINE`-delimited line. Core's eight-form [`pyglot::logical_lines`] set is deliberately not
//! used here; it is the newline class of core's own generated grammar-source front end, a
//! different scanner than these meta-lexers. The five separators it adds beyond that class
//! (VT, FF, NEL, LS, PS) belong to no line class of this crate's meta-lexers: a document carrying
//! one between declarations halts its scan before a second header is observed, and those
//! characters survive only as literal or escaped content inside string and comment lexemes, where
//! they split no line. Keying the join by them would therefore count boundaries the producing
//! lexer does not recognize. Widening the meta-grammars' `NEWLINE` class later requires moving
//! this key with them; the module tests pin the accepted dialects, the rejected separators, and
//! that exotic bytes inside comment or string lexemes cannot shift a symbol identity.

use std::collections::HashMap;

use pyglot::source_map::{PositionEncoding, TextSourceMap};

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
        let mut pending_headers = HashMap::<u32, String>::new();
        // The header association is a same-line join, so its line keys come from the line model
        // the scanned document itself obeys; see the module's "Header line model" section. One
        // map per snapshot also keeps per-token lookup a line-start binary search instead of a
        // per-token prefix rescan. A mapping failure is structurally unreachable for tokens
        // `valid_token` already proved in-bounds on character boundaries, and it is handled in
        // the conservative direction: an unmapped header or name simply carries no association.
        let grammar_lines = TextSourceMap::new(grammar_source);
        for token in &grammar.lexical_tokens {
            if token.terminal == "IDENT"
                && role(token, "DeclarationKind")
                && valid_token(grammar_source, token)
            {
                if let Some(span) = token.span {
                    if let Ok(position) =
                        grammar_lines.byte_offset_to_position(span.start, PositionEncoding::Utf8)
                    {
                        pending_headers.insert(position.line, token.lexeme.clone());
                    }
                }
            }
        }
        for token in &grammar.lexical_tokens {
            if token.terminal != "IDENT" || !valid_token(grammar_source, token) {
                continue;
            }
            let Some(span) = token.span else { continue };
            let declaration_role = if role(token, "DeclarationName") {
                grammar_lines
                    .byte_offset_to_position(span.start, PositionEncoding::Utf8)
                    .ok()
                    .and_then(|position| pending_headers.get(&position.line))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::DefinitionCache;
    use pyglot::source_map::{PositionEncoding, TextSourceMap};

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

    /// Classification identity projection: what the header-line association decides, minus
    /// byte offsets (which legitimately differ between line-ending dialects).
    fn identities(index: &GrammarSymbolIndex) -> Vec<(u8, String, String, String, String)> {
        index
            .occurrences
            .iter()
            .map(|item| {
                (
                    item.document as u8,
                    item.name.clone(),
                    format!("{:?}", item.kind),
                    format!("{:?}", item.role),
                    format!("{:?}", item.resolution),
                )
            })
            .collect()
    }

    /// Inspect one grammar/lexer pair without asserting acceptance, for terminator fixtures
    /// whose grammar side is intentionally not accepted.
    fn inspect_pair(grammar_source: &str, lexer_source: &str) -> (GrammarSymbolIndex, bool) {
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
        let accepted = grammar.accepted;
        let index = GrammarSymbolIndex::build(grammar_source, &grammar, lexer_source, &lexer);
        (index, accepted)
    }

    #[test]
    fn header_line_keys_follow_the_newline_class_of_the_meta_lexers() {
        let lexer_source = "Rule = \"x\" -> T\n";
        // LF, lone CR and CRLF are the meta-lexers' NEWLINE class, so all three
        // dialects keep each `DeclarationKind DeclarationName` pair on one line
        // and the header join classifies identically.
        for dialect in ["\n", "\r", "\r\n"] {
            let grammar_source = format!("axiom S{dialect}terminal T{dialect}S = T");
            let (index, accepted) = inspect_pair(&grammar_source, lexer_source);
            assert!(accepted, "dialect {dialect:?} must be accepted");
            let axiom = index
                .occurrences
                .iter()
                .find(|item| item.document == DescriptionDocument::Grammar && item.name == "S")
                .expect("axiom header name is an occurrence");
            assert_eq!(axiom.kind, SymbolKind::Component);
            assert_eq!(axiom.role, OccurrenceRole::AxiomReference);
            let terminal = index
                .occurrences
                .iter()
                .find(|item| {
                    item.document == DescriptionDocument::Grammar
                        && item.name == "T"
                        && item.role == OccurrenceRole::Declaration
                })
                .expect("terminal header name is an occurrence");
            assert_eq!(terminal.kind, SymbolKind::Terminal);
        }
        // VT, FF, NEL, LS and PS match no meta-lexical rule: the scan halts at
        // the first one, so the second header never produces a DeclarationKind
        // and the old single-line-key collision (one key holding both headers,
        // letting `terminal` overwrite `axiom`) is unreachable in this scanner.
        for separator in ["\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}"] {
            let grammar_source = format!("axiom S{separator}terminal T{separator}S = T");
            let (index, accepted) = inspect_pair(&grammar_source, lexer_source);
            assert!(!accepted, "separator {separator:?} must be rejected");
            assert!(index
                .occurrences
                .iter()
                .all(|item| item.document == DescriptionDocument::Lexer));
            assert!(!index
                .occurrences
                .iter()
                .any(|item| item.name == "S" && item.kind == SymbolKind::Terminal));
        }
    }

    #[test]
    fn line_ending_dialects_classify_identically() {
        let lexer_source = "Rule = \"x\" -> T\n";
        let lf = "axiom S\nterminal T\nS = T";
        let crlf = "axiom S\r\nterminal T\r\nS = T";
        let cr = "axiom S\rterminal T\rS = T";
        let (lf_index, _) = inspect_pair(lf, lexer_source);
        let (crlf_index, _) = inspect_pair(crlf, lexer_source);
        let (cr_index, _) = inspect_pair(cr, lexer_source);
        let lf_identities = identities(&lf_index);
        assert_eq!(lf_identities, identities(&crlf_index));
        assert_eq!(lf_identities, identities(&cr_index));
        // Non-vacuity: the pinned baseline classification is the shipped one.
        assert!(lf_identities.contains(&(
            0,
            "S".to_owned(),
            "Component".to_owned(),
            "AxiomReference".to_owned(),
            "Resolved".to_owned()
        )));
        assert!(lf_identities.contains(&(
            0,
            "T".to_owned(),
            "Terminal".to_owned(),
            "Declaration".to_owned(),
            "Declaration".to_owned()
        )));
    }

    #[test]
    fn embedded_unicode_newlines_inside_lexemes_do_not_shift_symbol_identity() {
        // VT, NEL and LS are lexically legal inside string and comment lexemes.
        // They shift no line key while the paired header tokens stay adjacent,
        // so classification must equal the plain-LF rendering of the same
        // declarations: this is the regression pin that shipped LF-only symbol
        // outputs cannot move if the join's line model is ever revisited.
        let lexer_source = "Rule = \"x\" -> T\n";
        let lf = "terminal T\nFoo = \"abc\"\nterminal Same\nSame = T";
        for exotic in [
            "terminal T\nFoo = \"a\u{000B}b\"\nterminal Same\nSame = T",
            "terminal T\nFoo = \"a\u{2028}b\"\nterminal Same\nSame = T",
            "terminal T # note\u{0085}folded\nFoo = \"abc\"\nterminal Same\nSame = T",
        ] {
            let (lf_index, lf_accepted) = inspect_pair(lf, lexer_source);
            let (exotic_index, exotic_accepted) = inspect_pair(exotic, lexer_source);
            assert!(lf_accepted && exotic_accepted);
            let lf_identities = identities(&lf_index);
            assert!(!lf_identities.is_empty());
            assert_eq!(
                lf_identities,
                identities(&exotic_index),
                "exotic {exotic:?}"
            );
        }
    }

    #[test]
    fn contextual_declaration_words_are_not_declaration_kinds() {
        // `terminal` used as a plain reference keeps reference identity even
        // though the same spelling owns the header join one line earlier.
        let grammar_source = "terminal Foo\nBar = terminal\n";
        let lexer_source = "Rule = \"x\" -> Foo\n";
        let index = index(grammar_source, lexer_source);
        let reference = index
            .occurrences
            .iter()
            .find(|item| {
                item.document == DescriptionDocument::Grammar
                    && item.name == "terminal"
                    && item.role == OccurrenceRole::Reference
            })
            .expect("the contextual use stays a reference");
        assert_eq!(reference.kind, SymbolKind::UnknownReference);
        assert_eq!(reference.resolution, Resolution::Undefined);
    }

    #[test]
    fn header_join_counts_only_newline_class_terminators() {
        // Direct pin of the consumed line model: LF, lone CR and CRLF advance
        // the header-join line key; VT, FF, NEL, LS and PS never do.
        //
        // This map replaced a local counter that counted LF and lone CR in the
        // byte prefix. The two agree at every character boundary except an
        // offset sitting exactly on the LF of a CRLF, where the prefix lost the
        // CRLF lookahead and the trailing CR counted as lone (old = new + 1).
        // No token span can start on that LF — the lexer consumes CRLF as one
        // NEWLINE token beginning at the CR — so the swap is a classification
        // identity, and this pin owns the counting rule going forward.
        let source = "a\nb\rc\r\nd\u{0085}\u{2028}e\u{000B}\u{000C}f";
        let lines = TextSourceMap::new(source);
        let line_of = |byte: usize| {
            lines
                .byte_offset_to_position(byte, PositionEncoding::Utf8)
                .expect("char boundary within source")
                .line
        };
        assert_eq!(line_of(0), 0); // before the first LF
        assert_eq!(line_of(2), 1); // after the LF
        assert_eq!(line_of(4), 2); // after the lone CR
        assert_eq!(line_of(7), 3); // after the coalesced CRLF
        assert_eq!(line_of(13), 3); // NEL and LS precede this offset, add no line
        assert_eq!(line_of(16), 3); // VT and FF precede this offset, add no line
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
