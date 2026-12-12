//! The one explicit adapter between query-file bytes and the exact query text consumers compile.
//!
//! The query language has two source modes, and the mode is chosen by the caller — never inferred
//! from bytes or from a file extension:
//!
//! * Inline mode (`--query EXPR`, recipe-embedded queries, raw-syntax editor buffers) keeps exact
//!   bytes: `#` is an ordinary name character and the strict compiler sees every byte verbatim.
//! * File mode (`--query-file`, and any file-based recipe or editor source) goes through this
//!   adapter: `#` line comments are stripped to their terminating line ending, and the strict
//!   compiler receives the stripped text.
//!
//! The strip is lossy on purpose — a comment is not query syntax — so the adapter keeps the
//! coordinates a consumer still needs: comment spans in original-file bytes, and a piecewise
//! mapping between stripped-text offsets and original-file offsets. Coordinates stay real UTF-8
//! byte spans. A length-preserving mask was rejected: the 16 KiB query limit must apply to the
//! stripped text the compiler actually receives, so a mask would either lie about lengths or move
//! the limit; the piecewise map keeps every retained byte's true offset in both spaces.
//!
//! Line endings survive byte-for-byte: CR, LF and CRLF each terminate a comment and are retained.
//! Multi-byte spellings keep their exact bytes, and a comment at end-of-file without a line
//! ending is stripped with an end-of-file comment span.
//!
//! The file dialect is deliberately not inline-equivalent: `(#) ` and `(X) @#` are valid inline
//! (where `#` is an ordinary name character) but not file-equivalent (where `#` introduces a
//! comment). Both divergences are pinned by tests. The raw-syntax analyzer keeps `#` as an
//! ordinary name character even in the file-dialect consumer path; comments are adapted out of
//! the source here, and [`QueryFileSource::comment_tokens`] bridges the recorded spans into the
//! editor token model instead of teaching the raw lexer about comments.

use crate::analysis::ByteSpan;
use crate::query_editor::{QueryToken, QueryTokenKind};

/// A query file adapted to the exact text the strict compiler must receive.
///
/// `text` is what consumers pass to `compile_query` and the query editor: comment bytes removed,
/// everything else preserved byte-for-byte. The remaining fields keep the original-file facts a
/// consumer still needs for diagnostics and comment styling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryFileSource {
    /// Exact query text after comment stripping; the only input the strict compiler may see.
    pub text: String,
    /// Comment regions in original-file byte coordinates, from `#` through the terminating line
    /// ending (exclusive) or end-of-file. Sorted and non-overlapping by construction.
    pub comments: Vec<ByteSpan>,
    /// Piecewise mapping between the two coordinate spaces: each retained run of bytes is one
    /// piece, `(original, stripped)`, sorted and non-overlapping in both spaces. Offsets inside
    /// a comment have no image in the other space.
    pub retained: Vec<(ByteSpan, ByteSpan)>,
}

impl QueryFileSource {
    /// Adapt one query-file snapshot: strip `#` comments to their line endings and record the
    /// original-file coordinates of the removed regions. The mode is explicit — callers choose
    /// this adapter for file sources; nothing here inspects a query to decide where it came from.
    pub fn from_file_text(source: &str) -> Self {
        let mut text = String::with_capacity(source.len());
        let mut comments: Vec<ByteSpan> = Vec::new();
        let mut retained: Vec<(ByteSpan, ByteSpan)> = Vec::new();
        let mut in_comment = false;
        let mut comment_start = 0usize;
        // A retained run is a maximal stretch of bytes copied verbatim. Its original start and
        // its stripped start are recorded together so an interrupting comment can close the
        // piece without a second pass over the source.
        let mut run_original_start: Option<usize> = None;
        let mut run_stripped_start = 0usize;

        for (offset, character) in source.char_indices() {
            if in_comment {
                if matches!(character, '\r' | '\n') {
                    // The line ending closes the comment and is itself retained.
                    comments.push(ByteSpan {
                        start: comment_start,
                        end: offset,
                    });
                    in_comment = false;
                } else {
                    continue;
                }
            }
            if character == '#' {
                in_comment = true;
                comment_start = offset;
                if let Some(start) = run_original_start.take() {
                    retained.push((
                        ByteSpan { start, end: offset },
                        ByteSpan {
                            start: run_stripped_start,
                            end: text.len(),
                        },
                    ));
                }
                continue;
            }
            if run_original_start.is_none() {
                run_original_start = Some(offset);
                run_stripped_start = text.len();
            }
            text.push(character);
        }
        if in_comment {
            // End-of-file closes a comment without a line ending; the span ends at the file's end.
            comments.push(ByteSpan {
                start: comment_start,
                end: source.len(),
            });
        }
        if let Some(start) = run_original_start {
            retained.push((
                ByteSpan {
                    start,
                    end: source.len(),
                },
                ByteSpan {
                    start: run_stripped_start,
                    end: text.len(),
                },
            ));
        }
        Self {
            text,
            comments,
            retained,
        }
    }

    /// Original-file byte offset of a stripped-text offset, or `None` when the offset is past the
    /// text's end. Stripped end-of-text maps to the end of the last retained byte, which is not
    /// the file's end when the file ends inside a comment. An empty or comment-only file has no
    /// stripped text at all; `original_offset(0)` is `Some(0)` there by convention.
    pub fn original_offset(&self, stripped: usize) -> Option<usize> {
        if stripped > self.text.len() {
            return None;
        }
        if self.text.is_empty() {
            return Some(0);
        }
        if stripped == self.text.len() {
            // End-of-text is the end of the last retained piece's ORIGINAL span. Destructuring
            // the pair the other way would return the stripped end instead — which equals
            // `text.len()` and silently maps end-of-text to identity whenever a comment sits
            // before the last retained run.
            return self.retained.last().map(|(original, _)| original.end);
        }
        self.retained
            .iter()
            .find(|(_, kept)| kept.start <= stripped && stripped < kept.end)
            .map(|(original, kept)| original.start + (stripped - kept.start))
    }

    /// Stripped-text byte offset of an original-file offset, or `None` when the offset lies
    /// inside a comment or past the last retained byte. Containment is half-open, so the file's
    /// end offset is never an image of any retained run; use [`QueryFileSource::text`] length for
    /// the stripped end-of-text position.
    pub fn stripped_offset(&self, original: usize) -> Option<usize> {
        self.retained
            .iter()
            .find(|(original_span, _)| {
                original_span.start <= original && original < original_span.end
            })
            .map(|(original_span, kept)| kept.start + (original - original_span.start))
    }

    /// Comment tokens in original-file coordinates for the file-dialect token view. The
    /// raw-syntax analyzer never emits `Comment` tokens; file consumers derive them from the
    /// recorded comment spans so comment regions can be styled without parentheses inside
    /// comments being mistaken for delimiters.
    pub fn comment_tokens(&self) -> Vec<QueryToken> {
        self.comments
            .iter()
            .map(|span| QueryToken {
                kind: QueryTokenKind::Comment,
                span: *span,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pyglot::structural::compile_query;

    fn span(start: usize, end: usize) -> ByteSpan {
        ByteSpan { start, end }
    }

    #[test]
    fn line_endings_survive_byte_for_byte_and_comments_record_original_coordinates() {
        let crlf = "\r\n";
        let source =
            format!("# heading{crlf}(component:Member # inline{crlf} (terminal:STRING) @key)");
        let adapted = QueryFileSource::from_file_text(&source);
        // The heading comment and its CRLF survive as a bare retained line ending; the inline
        // comment is stripped to its CRLF. No comment byte remains in the compiled text.
        assert!(adapted.text.starts_with(crlf));
        assert!(adapted.text.contains(" (terminal:STRING) @key)"));
        assert!(!adapted.text.contains('#'));
        // "# heading" is bytes 0..9, closed by the CR at 9; the inline comment runs from the '#'
        // at 29 to the CR at 37 (exclusive).
        assert_eq!(adapted.comments, vec![span(0, 9), span(29, 37)]);
        // Every retained byte round-trips through the piecewise map.
        for (original, _kept) in &adapted.retained {
            for offset in original.start..original.end {
                let stripped = adapted.stripped_offset(offset).expect("retained byte maps");
                assert_eq!(
                    adapted.original_offset(stripped),
                    Some(offset),
                    "offset {offset} round-trips"
                );
            }
        }
        // Comment bytes have no image in the stripped space.
        for comment in &adapted.comments {
            for offset in comment.start..comment.end {
                assert_eq!(
                    adapted.stripped_offset(offset),
                    None,
                    "comment byte {offset}"
                );
            }
        }
    }

    #[test]
    fn multibyte_and_eof_comment_keep_real_byte_coordinates() {
        // "λ" is two UTF-8 bytes; the comment span and the mapped offsets are byte-exact. The
        // terminating LF is itself retained, so it becomes the first stripped byte.
        let adapted = QueryFileSource::from_file_text("# λ\n(Ω)");
        assert_eq!(adapted.text, "\n(Ω)");
        assert_eq!(adapted.comments, vec![span(0, 4)]);
        // The retained run starts at the LF (original byte 4) and maps to stripped byte 0.
        assert_eq!(adapted.original_offset(0), Some(4));
        assert_eq!(adapted.original_offset(1), Some(5));
        assert_eq!(adapted.stripped_offset(4), Some(0));
        assert_eq!(adapted.stripped_offset(5), Some(1));
        // Bytes inside the comment have no image in the stripped space.
        assert_eq!(adapted.stripped_offset(2), None);

        // A comment at end-of-file without a line ending is stripped with an end-of-file span.
        let adapted = QueryFileSource::from_file_text("(A) # trailing");
        assert_eq!(adapted.text, "(A) ");
        assert_eq!(adapted.comments, vec![span(4, 14)]);
        // Stripped end-of-text maps to the end of the last retained byte, not the file's end.
        // (Here the last retained run's original end coincides with the stripped length; the
        // next test discriminates the case where they differ.)
        assert_eq!(adapted.original_offset(4), Some(4));
        assert_eq!(adapted.original_offset(5), None);
    }

    #[test]
    fn end_of_text_maps_to_the_last_retained_original_byte_not_the_stripped_length() {
        // A mid-file comment leaves the last retained run's original end beyond the stripped
        // text's length, so end-of-text must resolve through the ORIGINAL span of the last
        // retained piece. Resolving it through the stripped span instead would return the
        // stripped length — identity — and silently misplace every offset past the comment.
        let adapted = QueryFileSource::from_file_text("(A) # mid\n(B)");
        assert_eq!(adapted.text, "(A) \n(B)");
        assert_eq!(adapted.comments, vec![span(4, 9)]);
        // The retained runs are original (0,4) and (9,13): stripped byte 4 jumps over the
        // comment to original byte 9 …
        assert_eq!(adapted.original_offset(4), Some(9));
        // … and stripped end-of-text (8) is the end of the last retained byte: original 13.
        assert_eq!(adapted.original_offset(8), Some(13));
        assert_eq!(adapted.original_offset(9), None);
        // The file's end offset is never an image: containment is half-open.
        assert_eq!(adapted.stripped_offset(13), None);
        // Every retained byte still round-trips through the piecewise map.
        for (original, _kept) in &adapted.retained {
            for offset in original.start..original.end {
                let stripped = adapted.stripped_offset(offset).expect("retained byte maps");
                assert_eq!(adapted.original_offset(stripped), Some(offset));
            }
        }

        // Multibyte text before a mid-file comment: "λ" occupies bytes 0..2 and is retained, so
        // the stripped end-of-text (7) maps to original byte 10, not 7.
        let adapted = QueryFileSource::from_file_text("λ# c\n(Ω)");
        assert_eq!(adapted.text, "λ\n(Ω)");
        assert_eq!(adapted.comments, vec![span(2, 5)]);
        assert_eq!(adapted.original_offset(7), Some(10));
    }

    #[test]
    fn crlf_comment_termination_and_consecutive_comments_are_distinct() {
        // A CR before any `#` is ordinary text; each comment is closed by, and leaves behind, its
        // terminating CR (here CRLF, so both CR and LF survive).
        let adapted = QueryFileSource::from_file_text("(A)\r# x\r\n# y\r\n(B)");
        assert_eq!(adapted.text, "(A)\r\r\n\r\n(B)");
        // Each comment runs from its '#' to the terminating CR, exclusive.
        assert_eq!(adapted.comments, vec![span(4, 7), span(9, 12)]);
        // A `#` inside a comment does not start a nested comment: one span covers the line.
        let adapted = QueryFileSource::from_file_text("(A) # x # y\n");
        assert_eq!(adapted.text, "(A) \n");
        assert_eq!(adapted.comments, vec![span(4, 11)]);
    }

    #[test]
    fn size_limit_applies_to_stripped_text_not_original_bytes() {
        // Over 16 KiB of comment bytes followed by a small query: the limit the strict compiler
        // enforces is checked against the stripped text, so this file is executable.
        let padding = "#".repeat(17_000);
        let source = format!("{padding}\n(A)");
        assert!(source.len() > 16_384);
        let adapted = QueryFileSource::from_file_text(&source);
        assert!(adapted.text.len() <= 16_384);
        assert!(compile_query(&adapted.text).is_ok());
    }

    #[test]
    fn file_dialect_is_not_inline_equivalent() {
        // `#` is an ordinary name character inline, so both queries are valid there …
        assert!(compile_query("(#)").is_ok());
        assert!(compile_query("(X) @#").is_ok());
        // … but in the file dialect `#` introduces a comment, so neither survives adaptation.
        // The divergences are intentional and pinned here so neither dialect silently absorbs
        // the other's behavior.
        for inline in ["(#)", "(X) @#"] {
            let adapted = QueryFileSource::from_file_text(inline);
            assert!(
                compile_query(&adapted.text).is_err(),
                "{inline:?} must not be file-equivalent"
            );
        }
    }

    #[test]
    fn comment_tokens_bring_original_coordinate_spans_into_the_editor_model() {
        let adapted = QueryFileSource::from_file_text("(A) # c\n(B)");
        let tokens = adapted.comment_tokens();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].kind, QueryTokenKind::Comment);
        // "# c" is bytes 4..7, closed by the LF at 7 (exclusive).
        assert_eq!(tokens[0].span, span(4, 7));
    }

    #[test]
    fn empty_and_comment_only_sources_adapt_to_empty_text() {
        let adapted = QueryFileSource::from_file_text("");
        assert_eq!(adapted.text, "");
        assert!(adapted.comments.is_empty());
        assert!(adapted.retained.is_empty());
        assert_eq!(adapted.original_offset(0), Some(0));

        let adapted = QueryFileSource::from_file_text("# only a comment");
        assert_eq!(adapted.text, "");
        assert_eq!(adapted.comments, vec![span(0, 16)]);
        assert!(adapted.retained.is_empty());
        assert_eq!(adapted.original_offset(0), Some(0));
    }
}
