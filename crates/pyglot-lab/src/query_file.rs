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
//!
//! Span conversion across the two coordinate spaces is intersection-based, never an endpoint
//! mapping ([`QueryFileSource::original_spans`]): each retained run intersected with the
//! requested stripped range translates with its own offset, so a removed comment becomes a gap
//! in the original coordinates instead of being absorbed into a widened span.
//!
//! Conversion is raw-byte. It preserves scalar alignment — a range whose endpoints sit on
//! character boundaries in one space converts to endpoints on character boundaries in the other —
//! and it never creates alignment. The adapter keeps byte-exact copy semantics; validating
//! boundaries before an editor projection is the consumer's job, and a consumer handed coordinates
//! it did not produce — an editor cursor converted from another encoding — refuses them rather
//! than widening them.

use std::ops::Range;

use pyglot::structural::StructuralSchema;

use crate::analysis::ByteSpan;
use crate::query_editor::{
    complete_query, QueryCompletion, QueryCompletionError, QueryDiagnostic, QueryEditorAnalysis,
    QueryToken, QueryTokenKind, MAX_QUERY_BYTES,
};

/// A query file adapted to the exact text the strict compiler must receive.
///
/// [`QueryFileSource::text`] is what consumers pass to `compile_query` and to the query editor:
/// comment bytes removed, everything else preserved byte-for-byte. The rest of the snapshot keeps
/// the original-file facts a consumer still needs for diagnostics and comment styling.
///
/// The fields are private and [`QueryFileSource::from_file_text`] is the only constructor, by
/// decision rather than caution. Every conversion below does unchecked arithmetic on the retained
/// runs — `original.start + (stripped - kept.start)` assumes each run holds the same bytes at
/// those two offsets and that the runs tile the stripped text with no gaps and no overlap, and the
/// boundary checks a consumer performs before showing a span are statements about
/// [`QueryFileSource::source`], which only the constructor guarantees is the string the map was
/// derived from. Public fields would let a consumer assemble a snapshot whose map describes some
/// other text, and that arithmetic then yields a debug-mode subtraction overflow, a wrapped offset
/// or a silently wrong position instead of a refusal. Making the invariant structural — true of
/// every live snapshot, not only of the ones this module built — is what removes the need to
/// validate a caller-supplied map before each unchecked computation.
///
/// The retained runs are not exposed even read-only: a coordinate question is answered by
/// `original_offset`, `stripped_offset`, `original_spans` or `original_anchor`, and
/// handing out the raw pieces would re-export the endpoint arithmetic this type exists to
/// prevent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryFileSource {
    /// Exact original-file text, kept so every exposed coordinate stays checkable: boundary
    /// validation before an editor projection, and the end-of-file anchor, both state facts about
    /// this string and nothing else.
    source: String,
    /// Exact query text after comment stripping; the only input the strict compiler may see.
    text: String,
    /// Comment regions in original-file byte coordinates, from `#` through the terminating line
    /// ending (exclusive) or end-of-file. Sorted and non-overlapping by construction.
    comments: Vec<ByteSpan>,
    /// Piecewise mapping between the two coordinate spaces: each retained run of bytes is one
    /// piece, `(original, stripped)`, sorted and non-overlapping in both spaces. Offsets inside
    /// a comment have no image in the other space.
    retained: Vec<(ByteSpan, ByteSpan)>,
}

impl QueryFileSource {
    /// The exact original-file text this snapshot was adapted from, byte for byte.
    ///
    /// Every original coordinate this type returns is an offset into this string, so this is also
    /// the only string a mapped span may be validated against (`str::is_char_boundary`) or sliced.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Exact query text after comment stripping.
    ///
    /// This is the only input the strict compiler may ever see: comment bytes are removed, every
    /// other byte is preserved, so a length limit or a match result computed here is a statement
    /// about the query the compiler actually receives.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Move the stripped text out of the snapshot, dropping the coordinate map with it.
    ///
    /// A consumer that only compiles or searches — a CLI reading `--query-file` — needs these
    /// bytes and no coordinate at all. Taking them by move avoids copying up to the full query
    /// bound, and leaves no snapshot behind whose offsets could still be handed to an editor
    /// against text that is no longer there to map.
    pub fn into_text(self) -> String {
        self.text
    }

    /// Comment regions in original-file byte coordinates, from `#` through the terminating line
    /// ending (exclusive) or end-of-file. Sorted and non-overlapping by construction.
    pub fn comments(&self) -> &[ByteSpan] {
        &self.comments
    }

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
            source: source.to_owned(),
            text,
            comments,
            retained,
        }
    }

    /// Original-file byte offset of a stripped-text offset, or `None` when the offset is past the
    /// text's end. Stripped end-of-text maps to the end of the last retained byte, which is not
    /// the file's end when the file ends inside a comment. An empty or comment-only file has no
    /// stripped text at all; `original_offset(0)` is `Some(0)` there by convention.
    ///
    /// This is a single-offset lookup. It does not convert spans: mapping both range endpoints and
    /// keeping the interval between them widens the span across any comment that starts or ends
    /// inside the range, so spans must go through [`QueryFileSource::original_spans`] instead.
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
    /// end offset is never an image of any retained run; use [`QueryFileSource::text()`] length
    /// for the stripped end-of-text position.
    pub fn stripped_offset(&self, original: usize) -> Option<usize> {
        self.retained
            .iter()
            .find(|(original_span, _)| {
                original_span.start <= original && original < original_span.end
            })
            .map(|(original_span, kept)| kept.start + (original - original_span.start))
    }

    /// Convert a half-open stripped-text span `[start, end)` into the original-file byte spans
    /// it corresponds to — never into one span.
    ///
    /// Each retained run intersected with the requested range translates with that run's own
    /// offset, so removed comment regions become gaps in original coordinates rather than being
    /// absorbed: the endpoint image `original_offset(start)..original_offset(end)` is correct
    /// only while no comment starts or ends inside the range, and for `(A)# c\n` the stripped
    /// span `[2, 3)` endpoint-maps to `2..6`, swallowing the comment bytes `# c`, while the exact
    /// intersection is `[2, 3)`. The returned spans are sorted and disjoint, and their original
    /// bytes concatenated equal the requested stripped slice exactly.
    ///
    /// The conversion is explicitly raw-byte: it preserves scalar alignment and never creates it.
    /// Every retained run starts at a character boundary in both spaces and holds identical bytes
    /// there, so a range whose own endpoints sit on character boundaries of the stripped text
    /// converts to spans whose endpoints sit on character boundaries of the file. A range that is
    /// not character-aligned converts to a span that is not character-aligned either: for
    /// `"λ# c\n(Ω)"`, `[1, 2)` yields `[1, 2)`, which splits `λ`. Nothing here widens or snaps such
    /// a range, because the adapter's contract is byte-exact copy semantics. A consumer that shows
    /// a span in an editor, or that received coordinates it did not derive from this conversion,
    /// validates the boundaries itself (`str::is_char_boundary`) or refuses; widening is not an
    /// available answer, because the extra bytes are comment text the query never contained.
    ///
    /// A zero-width range converts to an empty list: a point has no bytes to copy, and a point at
    /// a removed comment has no single original position to report — the side read from the content
    /// before it and the side read from the content after it differ by exactly the comment's byte
    /// length. Inventing one image here would hide the only case where the choice matters, so
    /// the pair is reported by [`QueryFileSource::original_anchor`] instead; a point inside a
    /// retained run has one image and can also be read from
    /// [`QueryFileSource::original_offset`] directly. `None` is returned only for
    /// invalid input — `start > end`, or `end` past the stripped text's length. The empty and
    /// comment-only files accept `[0, 0)` by the same convention as
    /// [`QueryFileSource::original_offset`].
    pub fn original_spans(&self, stripped: Range<usize>) -> Option<Vec<ByteSpan>> {
        if stripped.start > stripped.end || stripped.end > self.text.len() {
            return None;
        }
        let converted = self
            .retained
            .iter()
            .filter_map(|(original, kept)| {
                let overlap = stripped.start.max(kept.start)..stripped.end.min(kept.end);
                if overlap.is_empty() {
                    return None;
                }
                let shift = original.start - kept.start;
                Some(ByteSpan {
                    start: overlap.start + shift,
                    end: overlap.end + shift,
                })
            })
            .collect();
        Some(converted)
    }

    /// Original-file position of one zero-width point in stripped coordinates, the companion of
    /// the empty-list answer [`QueryFileSource::original_spans`] gives for `p..p`.
    ///
    /// The pair makes the consumer's affinity explicit instead of inheriting a bias chosen inside
    /// the adapter. Each side is the original position of the point taken from one side of the
    /// stripped text:
    ///
    /// * `left` is where the point falls when read as the position *after* the preceding stripped
    ///   byte — the end of that byte's retained run, or `0` at the start of the text.
    /// * `right` is where the point falls when read as the position *of* the following stripped
    ///   byte — the start of its retained run, or the file's own length at end-of-text.
    ///
    /// The two are equal exactly when both sides are the same retained run, and there the anchor
    /// agrees with [`QueryFileSource::original_offset`]. They differ where a removed comment
    /// occupies the position itself, and only there: the pair's gap is then precisely the byte
    /// length of that comment, `left` is where it starts and `right` where it ends. A comment's
    /// terminating line ending is retained byte for byte (CR, LF, or both bytes of CRLF) as the
    /// start of the following run, so mid-file a comment is ambiguous only at its opening side; a
    /// comment with no preceding retained byte, or no following one, is ambiguous at that missing
    /// side too. Stripped coordinates cannot
    /// denote a position inside a comment, so those are all the ambiguous points, and
    /// `left <= right` holds always. Like span conversion, this is raw-byte: for a point on a
    /// character boundary both positions are character boundaries of
    /// [`QueryFileSource::source()`] (retained runs start and end at comment edges, which fall on
    /// boundaries because `#` is one byte), and an unaligned point yields unaligned positions.
    /// `None` marks a point past the stripped text's end, the same invalid input
    /// `original_offset` refuses.
    pub fn original_anchor(&self, stripped: usize) -> Option<QueryFileAnchor> {
        if stripped > self.text.len() {
            return None;
        }
        // Original position of the byte itself. The retained runs tile the stripped text without
        // gaps and overlaps — `from_file_text` is the only way to build a snapshot, so that is
        // true of every one — which makes the fallback below unreachable for a real snapshot.
        let image_of_byte = |byte: usize| -> usize {
            self.retained
                .iter()
                .find(|(_, kept)| kept.start <= byte && byte < kept.end)
                .map_or(0, |(original, kept)| original.start + (byte - kept.start))
        };
        Some(QueryFileAnchor {
            left: if stripped == 0 {
                0
            } else {
                image_of_byte(stripped - 1) + 1
            },
            right: if stripped == self.text.len() {
                self.source.len()
            } else {
                image_of_byte(stripped)
            },
        })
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

/// Original-file position of a zero-width point, as the pair of offsets a consumer may choose
/// between ([`QueryFileSource::original_anchor`]).
///
/// The two sides agree at every point that falls inside a retained run and differ by exactly one
/// removed comment where the point sits at a comment, which is the only case where placing a
/// zero-width editor range needs an affinity. Carrying the pair rather than one number keeps that
/// choice visible at the type instead of resolving it through an unspecified bias in the adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryFileAnchor {
    /// Original position of the point read from the content before it.
    pub left: usize,
    /// Original position of the point read from the content after it.
    pub right: usize,
}

/// The file-dialect projection of one query file: the ordinary query editor's analysis of the
/// stripped text, plus the same editor facts translated into original-file coordinates.
///
/// Build one per file from original-file bytes with
/// [`QueryEditor::analyze_file`](crate::query_editor::QueryEditor::analyze_file); that is the only
/// entry point, so a file can not be analyzed without its comment regions being adapted out
/// first. Two coordinate spaces live in one value on purpose and are kept distinguishable:
///
/// * [`inline`](Self::inline) is the analysis of [`QueryFileSource::text()`], the stripped bytes.
///   Its tokens, pattern nodes, bracket facts and diagnostics are offsets into that text, and it
///   is the only place stripped coordinates are meaningful. Those bytes are also the only input
///   the strict compiler may ever be handed — the file's own bytes contain comment text that is
///   not query syntax, and this recovered projection is editor data that is never executable.
/// * [`tokens`](Self::tokens) and [`diagnostics`](Self::diagnostics) are the editor's own view of
///   the file: every span is a byte range of [`QueryFileSource::source()`], so an editor showing
///   them needs no further conversion.
/// * `inline`'s `bracket_facts` are deliberately NOT projected here: they stay in analyzed
///   coordinates only, and a consumer that wants bracket matching in file bytes must run the same
///   intersection translation ([`QueryFileSource::original_spans`]) itself rather than show the
///   analyzed offsets as file offsets.
///
/// Translation is intersection-based ([`QueryFileSource::original_spans`]) and therefore never
/// widens: a range whose stripped bytes lie on either side of a removed comment becomes two spans
/// or, when it is zero-width, one anchor position — never one range that swallows the comment.
/// Every mapped span handed out here lies on character boundaries of the source text, because the
/// inline projection only ever produces spans on character boundaries of the stripped text and the
/// conversion preserves that alignment. Coordinates this projection did not derive (an editor
/// cursor converted from another encoding) enter only through
/// [`complete`](Self::complete), where they are validated and refused by type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryFileAnalysis<'schema> {
    snapshot: QueryFileSource,
    schema: Option<&'schema StructuralSchema>,
    inline: QueryEditorAnalysis,
    /// Every token of the file in original-file byte coordinates: the inline projection's tokens
    /// translated run-by-run, and the comment regions inserted as
    /// [`QueryTokenKind::Comment`] at their recorded positions.
    ///
    /// The list is sorted by start, non-overlapping and gap-covering (adjacent tokens share an
    /// endpoint or delimit a run of whitespace), so it partitions the whole file. No byte of a
    /// comment is reported as anything but `Comment`, which is what stops a parenthesis inside a
    /// comment from being highlighted or matched as a delimiter; the translated tokens keep their
    /// exact extents, so a delimiter next to a comment without whitespace stays one byte long
    /// instead of widening across the comment edge.
    pub tokens: Vec<QueryToken>,
    /// The inline projection's diagnostics with `primary` and `related` translated into
    /// original-file byte coordinates; `kind`, `expected`, `spelling` and the derived `message`
    /// and `phase` are unchanged.
    ///
    /// A non-zero-width span becomes its intersection image. A zero-width span becomes
    /// [`QueryFileAnchor::left`] — the position read from the content before it — which is the
    /// same affinity the completion replacement uses and why: the left side is always a retained
    /// position, while the right side of a comment that runs to end-of-file is the file's end
    /// *inside* that comment. A primary is translated exactly where the inline projection had one
    /// (`SchemaValidation` has none, and an absent primary stays absent rather than becoming a
    /// guessed position).
    ///
    /// Most spans are the image of one retained run. The size-limit diagnostic is not: its primary
    /// is every byte past the analyzed bound, and those bytes may include comments. Such a span is
    /// reported as its **first** fragment — the position where the reported problem begins,
    /// truncated at the comment edge — and never as the hull, which would show a diagnostic
    /// covering comment bytes and highlight a range the analyzed text does not contain.
    pub diagnostics: Vec<QueryDiagnostic>,
}

/// File-dialect completion: the inline completion result, plus its replacement range in
/// original-file coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryFileCompletion {
    /// The inline projection's answer, in stripped-text coordinates. Kept because its `context`,
    /// `items` and `replacement` are the facts the completion is about; nothing in it may be shown
    /// as a file position without going through [`Self::replacement`].
    pub completion: QueryCompletion,
    /// `completion.replacement` translated into original-file bytes, ready to splice into the file
    /// text.
    ///
    /// A non-zero-width replacement lies inside one retained run and converts to exactly that
    /// run's image: every completion range the inline projection produces is a fragment of a
    /// lexical name or marker, and a removed comment always leaves its terminating line ending in
    /// the text, so no name fragment can straddle a comment. A zero-width replacement is placed at
    /// [`QueryFileAnchor::left`] — the anchor side read from the content before the point. That
    /// affinity is a semantic requirement, not a style choice: the left side is the end of retained
    /// query text, so a spliced candidate stays query text, whereas the right side of a comment that
    /// runs to end-of-file is the end of the file *inside* that comment, and a candidate spliced
    /// there is stripped away again the moment the file is re-read. `completion.replacement` is
    /// `start == cursor` exactly when this is zero-width.
    pub replacement: ByteSpan,
}

/// Refusal at the file-completion boundary, with the two genuinely different reasons kept apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryFileCompletionError {
    /// The cursor is invalid against the analyzed text in the inline projection's own terms: past
    /// its end, not on a character boundary of it, or past the analyzed byte bound. The editor
    /// shows no candidates; nothing about the file's coordinates is wrong.
    Cursor(QueryCompletionError),
    /// The cursor is not a usable position in the file, or the replacement the projection produced
    /// could not be expressed as one file range. This is an adapter bug at the call site — a
    /// position converted from the wrong encoding, or a position inside a comment — not a property
    /// of the query, and the caller must fix the coordinate rather than retry elsewhere.
    Projection(QueryFileProjectionError),
}

impl QueryFileCompletionError {
    /// Human-readable text derived from the typed reason, for adapters that surface refusals
    /// without matching on every variant.
    pub fn message(&self) -> String {
        match self {
            Self::Cursor(error) => match error {
                QueryCompletionError::CursorOutOfBounds => {
                    "cursor is past the end of the analyzed query".to_owned()
                }
                QueryCompletionError::CursorNotCharBoundary => {
                    "cursor is not on a character boundary of the analyzed query".to_owned()
                }
                QueryCompletionError::CursorBeyondAnalyzedLimit => {
                    format!("cursor is past the {MAX_QUERY_BYTES}-byte analyzed bound of the query")
                }
            },
            Self::Projection(error) => error.message().to_owned(),
        }
    }
}

/// A file coordinate that failed the projection's coordinate contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryFileProjectionError {
    /// The offset is past [`QueryFileSource::source()`]'s length. There is no position after the
    /// last character's end, so this is an off-by-one in whatever converted the editor's position,
    /// named apart from [`Self::OriginalNotCharBoundary`] because the two come from different bugs
    /// and the caller's fix is different.
    OriginalPastEnd,
    /// The offset is not a character boundary of [`QueryFileSource::source()`]. A position that
    /// arrives from another encoding — a UTF-16 column converted back to bytes, a cursor computed
    /// against a normalized copy of the text — can land between two bytes of one scalar, and no
    /// range with such an endpoint can be sliced or shown in the file at all.
    OriginalNotCharBoundary,
    /// The cursor is inside `comment`, a region the file dialect removed before analysis, so no
    /// analyzed position denotes that location at all.
    ///
    /// `anchor` is the pair [`QueryFileSource::original_anchor`] reports for the point at that
    /// comment, and its two edges denote different things: `left` is the end of the retained query
    /// text *before* the comment — the insertion-safe side, where placed text stays query text —
    /// and `right` is the start of the retained text *after* it, which for a comment running to
    /// end-of-file is the file's end *inside* that comment.
    ///
    /// The anchor is advisory context that lets a caller decide to complete at a boundary as its
    /// own visible action; it is deliberately not an implicit completion site. Relocating a caret
    /// and then completing where it was moved to is unsafe for the same reason that creating
    /// character alignment out of an untrusted offset would be: the answer describes a location the
    /// user did not point at, and an accepted edit then rewrites text nobody selected. The exact
    /// destructive case is in [`QueryFileAnalysis::complete`].
    OriginalInsideComment {
        /// The comment region containing the cursor, in original-file bytes.
        comment: ByteSpan,
        /// The two sides of that comment, as [`QueryFileSource::original_anchor`] reports them.
        anchor: QueryFileAnchor,
    },
    /// A coordinate the projection was asked to translate lies outside the analyzed text. Every
    /// caller of this module passes coordinates that came out of the inline projection itself, so
    /// reaching this variant means the projection reported a position its own analyzed text does not
    /// contain — a bug to fix at its source, never a condition to paper over by clamping.
    StrippedRangeOutsideAnalyzedText,
    /// The replacement the projection produced would have to span a removed comment to be shown as
    /// one file range. Unreachable while every completion replacement stays a lexical fragment of
    /// retained text — which it does, because a stripped comment always leaves its terminating line
    /// ending between the two runs — and enforced rather than assumed: the alternative on a future
    /// change is a splice that rewrites comment bytes as query text.
    ReplacementCrossesComment,
}

impl QueryFileProjectionError {
    /// Human-readable text for the refusal, naming the coordinate space the caller must fix.
    pub const fn message(&self) -> &'static str {
        match self {
            Self::OriginalPastEnd => "cursor is past the end of the query file",
            Self::OriginalNotCharBoundary => {
                "cursor is not on a character boundary of the query file"
            }
            Self::OriginalInsideComment { .. } => "cursor is inside a comment of the query file",
            Self::StrippedRangeOutsideAnalyzedText => {
                "analyzed coordinate is outside the analyzed query text"
            }
            Self::ReplacementCrossesComment => {
                "completion replacement crosses a comment in the query file"
            }
        }
    }
}

impl<'schema> QueryFileAnalysis<'schema> {
    /// Assemble the projection from one adapted snapshot, the schema its editor was bound to and
    /// the inline analysis of the snapshot's stripped text.
    pub(crate) fn from_parts(
        snapshot: QueryFileSource,
        schema: Option<&'schema StructuralSchema>,
        inline: QueryEditorAnalysis,
    ) -> Self {
        let tokens = merge_tokens(&snapshot, &inline);
        let diagnostics = map_diagnostics(&snapshot, &inline);
        Self {
            snapshot,
            schema,
            inline,
            tokens,
            diagnostics,
        }
    }

    /// The adapted snapshot: [`QueryFileSource::text()`] is exactly what the compiler and the
    /// inline analysis saw, [`QueryFileSource::source()`] is the text every coordinate here points
    /// into, and the mapping methods on it translate any further coordinate the caller holds.
    pub fn snapshot(&self) -> &QueryFileSource {
        &self.snapshot
    }

    /// The analysis of the stripped text, in stripped coordinates.
    ///
    /// Its `strict_syntax_valid`, `schema_valid` and `tolerant_complete` bits are the file's
    /// verdicts — the dialect is decided by the caller, and the bytes analyzed are the file's
    /// bytes minus comments — but its spans are not file spans: use [`diagnostics`](Self::diagnostics)
    /// for those.
    pub fn inline(&self) -> &QueryEditorAnalysis {
        &self.inline
    }

    /// Complete the query fragment at a cursor given in **original-file** byte coordinates.
    ///
    /// The cursor is untrusted: it arrives from an editor whose position was computed in some other
    /// encoding, and this is the one place file coordinates enter the projection, so it is validated
    /// here instead of assumed. Validation is exactly these three checks, in this order, and none of
    /// them widens, snaps, clamps or relocates:
    ///
    /// * the cursor must be at most [`QueryFileSource::source()`]'s length, or it refuses with
    ///   [`QueryFileProjectionError::OriginalPastEnd`];
    /// * it must be a character boundary of that text, or it refuses with
    ///   [`QueryFileProjectionError::OriginalNotCharBoundary`];
    /// * it must have a position in the analyzed text, or it refuses with
    ///   [`QueryFileProjectionError::OriginalInsideComment`], which publishes the comment and its
    ///   anchor. A cursor is at the character it is before, so a cursor on a comment's first byte is
    ///   inside that comment; end-of-text is a position too and completes normally unless the file
    ///   ends inside a comment.
    ///
    /// A valid cursor is translated to stripped coordinates, completed against the file's stripped
    /// text with the schema this projection was built from, and the answer comes back with
    /// [`QueryFileCompletion::replacement`] in file coordinates. Because a cursor inside a comment
    /// is refused, the only way a completion can be reported *at* a comment is a cursor on retained
    /// text whose stripped position falls at a comment boundary; the replacement of such a
    /// zero-width answer sits at the anchor's left side, which is the retained side (see
    /// [`QueryFileCompletion::replacement`]). A cursor past the analyzed text or past the byte bound
    /// is a [`QueryFileCompletionError::Cursor`] refusal — a property of where the user is, not of
    /// the coordinates.
    ///
    /// # Why a comment cursor is refused instead of clamped to its anchor
    ///
    /// Completing at the nearest boundary looks like the friendlier simplification, and it is
    /// destructive. In `(Me#c\n` the comment is `[3, 5)`, the analyzed text is `(Me\n`, and a caret
    /// on the comment's first byte is file position `3`. Clamped to the anchor's left side that is
    /// analyzed position `3`, which the inline projection reads as the end of the name `Me`: it
    /// answers with context `KindName`, analyzed replacement `[1, 3)` and the candidates `Member`
    /// and `Members`. Splicing a chosen candidate replaces the `Me` before the comment with `Member`
    /// — an accepted edit that rewrites text the user never pointed at, while their caret was inside
    /// the comment. Refusal is what keeps the guarantee that every range this method returns denotes
    /// the location the cursor was at; a caller that wants boundary completion can decide that
    /// itself from the published anchor.
    pub fn complete(&self, cursor: usize) -> Result<QueryFileCompletion, QueryFileCompletionError> {
        if cursor > self.snapshot.source().len() {
            return Err(QueryFileCompletionError::Projection(
                QueryFileProjectionError::OriginalPastEnd,
            ));
        }
        if !self.snapshot.source().is_char_boundary(cursor) {
            return Err(QueryFileCompletionError::Projection(
                QueryFileProjectionError::OriginalNotCharBoundary,
            ));
        }
        let stripped = match stripped_cursor(&self.snapshot, cursor) {
            Some(stripped) => stripped,
            None => {
                let comment = *comment_at(&self.snapshot, cursor)
                    .expect("a valid position with no retained run lies inside a recorded comment");
                return Err(QueryFileCompletionError::Projection(
                    QueryFileProjectionError::OriginalInsideComment {
                        comment,
                        anchor: QueryFileAnchor {
                            left: comment.start,
                            right: comment.end,
                        },
                    },
                ));
            }
        };
        let completion = complete_query(self.snapshot.text(), stripped, self.schema)
            .map_err(QueryFileCompletionError::Cursor)?;
        let replacement = if completion.replacement.start == completion.replacement.end {
            projection_point(&self.snapshot, completion.replacement.start)
        } else {
            projection_span(
                &self.snapshot,
                completion.replacement.start..completion.replacement.end,
            )
        }
        .map_err(QueryFileCompletionError::Projection)?;
        Ok(QueryFileCompletion {
            completion,
            replacement,
        })
    }
}

/// Where a caret position in the file lands: its analyzed position, or the comment it is inside.
///
/// [`QueryFileSource::stripped_offset`] is byte-based — it needs the byte *at* the offset to be
/// retained — which is also the caret convention used here: a caret sits at the character it is
/// before, so a caret on a comment's first byte is inside the comment and has no analyzed position
/// (`stripped_offset` already refuses it, consistently with the boundary ambiguity
/// [`QueryFileSource::original_anchor`] reports as a pair). End-of-text is the one position with no
/// byte at it: it is the position after the last character, retained unless a comment runs to the
/// end of the file, in which case the file's last bytes are comment text and a caret there is
/// inside that comment.
fn stripped_cursor(snapshot: &QueryFileSource, cursor: usize) -> Option<usize> {
    if cursor == snapshot.source().len() {
        return snapshot
            .comments()
            .last()
            .is_none_or(|comment| comment.end < cursor)
            .then(|| snapshot.text().len());
    }
    snapshot.stripped_offset(cursor)
}

/// The comment region a caret position with no analyzed position falls inside, which is what the
/// refusal publishes. The end-of-text case needs its own arm because that position has no byte at
/// it to look up: a file whose last comment runs to the end ends inside that comment.
fn comment_at(snapshot: &QueryFileSource, cursor: usize) -> Option<&ByteSpan> {
    snapshot
        .comments()
        .iter()
        .find(|comment| comment.start <= cursor && cursor < comment.end)
        .or_else(|| {
            (cursor == snapshot.source().len())
                .then(|| snapshot.comments().last())
                .flatten()
                .filter(|comment| comment.end == cursor)
        })
}

/// Intersection conversion of a stripped range plus the boundary check the adapter deliberately
/// leaves to the consumer: a span an editor will slice or show must lie on character boundaries of
/// the file, and a range this conversion could not represent is reported as an invalid coordinate
/// rather than widened to the hull that would swallow comment bytes.
fn checked_spans(
    snapshot: &QueryFileSource,
    stripped: Range<usize>,
) -> Result<Vec<ByteSpan>, QueryFileProjectionError> {
    let spans = snapshot
        .original_spans(stripped)
        .ok_or(QueryFileProjectionError::StrippedRangeOutsideAnalyzedText)?;
    let source = snapshot.source();
    for span in &spans {
        if !source.is_char_boundary(span.start) || !source.is_char_boundary(span.end) {
            return Err(QueryFileProjectionError::OriginalNotCharBoundary);
        }
    }
    Ok(spans)
}

/// The one file range of a non-zero-width stripped range.
///
/// Ranges the projection maps are always the image of a single retained run: a stripped lexical
/// fragment cannot straddle a removed comment, because the comment's terminating line ending is
/// retained between the two runs and is whitespace to the inline lexer (a comment at end-of-file
/// leaves no following run at all). Anything else is refused rather than reported as a widened
/// range; see [`QueryFileProjectionError::ReplacementCrossesComment`].
fn projection_span(
    snapshot: &QueryFileSource,
    stripped: Range<usize>,
) -> Result<ByteSpan, QueryFileProjectionError> {
    let mut spans = checked_spans(snapshot, stripped)?;
    let span = spans
        .pop()
        .filter(|_| spans.is_empty())
        .ok_or(QueryFileProjectionError::ReplacementCrossesComment)?;
    Ok(span)
}

/// The file position of a zero-width stripped point: the anchor's left side, the position read from
/// the content before it.
///
/// Left is the only side that is a retained position at every point. The right side is the start of
/// the following run, except at end-of-text after a comment that runs to the file's end, where it
/// *is* the file's end and therefore inside that comment: text placed there is comment text, and a
/// completion candidate spliced at it disappears when the file is read again.
fn projection_point(
    snapshot: &QueryFileSource,
    stripped: usize,
) -> Result<ByteSpan, QueryFileProjectionError> {
    let anchor = snapshot
        .original_anchor(stripped)
        .ok_or(QueryFileProjectionError::StrippedRangeOutsideAnalyzedText)?;
    let source = snapshot.source();
    for offset in [anchor.left, anchor.right] {
        if !source.is_char_boundary(offset) {
            return Err(QueryFileProjectionError::OriginalNotCharBoundary);
        }
    }
    Ok(ByteSpan {
        start: anchor.left,
        end: anchor.left,
    })
}

/// Translate the inline diagnostics into original-file coordinates: one mapped span per span the
/// inline projection reported, `None` primaries left absent.
///
/// An inline span is a lexeme or token boundary of the analyzed text, so it is character-aligned
/// there, and intersection conversion inherits that alignment in the file: alignment is preserved
/// here, never created. That is what makes this mapping total over the inline projection's output —
/// a diagnostic is never dropped or relocated because its bytes happened to straddle a comment (see
/// the [`QueryFileAnalysis::diagnostics`] contract for the first-fragment rule). A span with no
/// image would mean the inline projection reported a position its own text does not contain or split
/// a character: a bug in that projection rather than a condition of this one, so it surfaces as a
/// panic instead of silently losing the diagnostic a caller should have seen.
fn map_diagnostics(
    snapshot: &QueryFileSource,
    inline: &QueryEditorAnalysis,
) -> Vec<QueryDiagnostic> {
    let map = |span: ByteSpan| -> ByteSpan {
        if span.start == span.end {
            return projection_point(snapshot, span.start)
                .expect("a stripped point always has an original anchor");
        }
        let mut spans = checked_spans(snapshot, span.start..span.end)
            .expect("inline diagnostic span must map to original-file coordinates");
        // Taking the first fragment is deliberate, not a fallback: a span covering more than one
        // retained run is one whose reported bytes genuinely continue past a removed comment (the
        // size-limit diagnostic is the case that made this reachable), and the alternatives —
        // widening to the hull or dropping the diagnostic — either claim comment bytes as part of
        // the problem or lose the location entirely.
        spans.remove(0)
    };
    inline
        .diagnostics
        .iter()
        .map(|diagnostic| QueryDiagnostic {
            primary: diagnostic.primary.map(&map),
            related: diagnostic.related.map(&map),
            ..diagnostic.clone()
        })
        .collect()
}

/// Merge the inline projection's tokens with the recorded comment regions into one token list in
/// original-file coordinates, sorted by start and non-overlapping.
fn merge_tokens(snapshot: &QueryFileSource, inline: &QueryEditorAnalysis) -> Vec<QueryToken> {
    // Inline tokens translate ahead of the merge so the ordering argument is purely about original
    // offsets. A token's bytes are contiguous retained bytes, so each maps to exactly one original
    // span; `flat_map` keeps the loop correct if a future token class ever did straddle a comment,
    // splitting it into same-kind pieces rather than widening one span across comment bytes or
    // dropping the token.
    let translated: Vec<QueryToken> = inline
        .tokens
        .iter()
        .flat_map(|token| {
            snapshot
                .original_spans(token.span.start..token.span.end)
                .unwrap_or_default()
                .into_iter()
                .map(move |span| QueryToken {
                    kind: token.kind,
                    span,
                })
        })
        .collect();

    let mut merged: Vec<QueryToken> =
        Vec::with_capacity(translated.len() + snapshot.comments().len());
    let mut translated = translated.into_iter().peekable();

    for comment in snapshot.comments() {
        // Emit every translated token that ends at or before this comment's start: those come
        // first, in stream order. What is left must begin after the comment, because a mapped span
        // never contains a comment byte, so the comment can be emitted here without any
        // reordering and without a hold-back buffer.
        while let Some(token) = translated.peek() {
            if token.span.end > comment.start {
                break;
            }
            merged.push(*token);
            translated.next();
        }
        merged.push(QueryToken {
            kind: QueryTokenKind::Comment,
            span: *comment,
        });
    }
    merged.extend(translated);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_editor::{analyze_query_syntax, QueryEditor};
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

    /// The recorded Python oracle (`experiments/factored-relation-reference/span_reference.py`
    /// in the internal research repository) is adapted here, not copied case-for-case: the
    /// random stream is a plain LCG rather than Python's Mersenne Twister, so the cases differ
    /// while the invariants, alphabet and length ranges match.
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % bound
        }
    }

    fn anchor(left: usize, right: usize) -> QueryFileAnchor {
        QueryFileAnchor { left, right }
    }

    fn reconstructed(source: &str, spans: &[ByteSpan]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for s in spans {
            bytes.extend_from_slice(&source.as_bytes()[s.start..s.end]);
        }
        bytes
    }

    #[test]
    fn span_conversion_across_a_removed_run_is_not_an_endpoint_mapping() {
        let adapted = QueryFileSource::from_file_text("(A)# c\n");
        assert_eq!(adapted.text, "(A)\n");
        // The discriminator: original offsets 2 and 3 anchor on either side of the removed
        // run `# c` (comment [3, 6)), so the endpoint image of any range crossing the
        // boundary widens across comment bytes, while intersection conversion keeps the gap.
        assert_eq!(adapted.original_offset(2), Some(2));
        assert_eq!(adapted.original_offset(3), Some(6));
        assert_eq!(
            adapted.original_spans(2..3).unwrap(),
            vec![span(2, 3)],
            "the span ending at the comment start must not widen to 2..6"
        );
        assert_eq!(
            adapted.original_spans(2..4).unwrap(),
            vec![span(2, 3), span(6, 7)],
            "a range continuing past the comment converts to spans on both retained runs"
        );
        assert_eq!(
            &reconstructed("(A)# c\n", &adapted.original_spans(2..4).unwrap()),
            b")\n"
        );
    }

    #[test]
    // The reversed range below is the tested input, and the lint level has to be declared here
    // rather than at the assertion: attributes on a statement do not reach tokens inside the
    // expansion of a macro from another crate, which is where `assert_eq!` evaluates its operands.
    #[allow(clippy::reversed_empty_ranges)]
    fn span_conversion_boundaries_and_empty_ranges_follow_the_half_open_contract() {
        let adapted = QueryFileSource::from_file_text("(A)# c\n");
        // Zero-width ranges convert to no spans: anchor bias is consumer policy.
        assert_eq!(adapted.original_spans(3..3).unwrap(), vec![]);
        assert_eq!(adapted.original_spans(0..0).unwrap(), vec![]);
        assert_eq!(adapted.original_spans(4..4).unwrap(), vec![]);
        // The full stripped text is exactly the retained originals.
        assert_eq!(
            adapted.original_spans(0..adapted.text.len()).unwrap(),
            vec![span(0, 3), span(6, 7)]
        );
        // Invalid input is refused, not clamped.
        assert_eq!(adapted.original_spans(3..2), None);
        assert_eq!(adapted.original_spans(0..5), None);
        // Empty and comment-only files accept the zero-width convention only.
        let empty = QueryFileSource::from_file_text("");
        assert_eq!(empty.original_spans(0..0).unwrap(), vec![]);
        assert_eq!(empty.original_spans(0..1), None);
        let comment_only = QueryFileSource::from_file_text("# only a comment");
        assert_eq!(comment_only.original_spans(0..0).unwrap(), vec![]);
        assert_eq!(comment_only.original_spans(0..1), None);
    }

    #[test]
    fn crlf_and_multibyte_sources_keep_span_conversion_on_byte_boundaries() {
        let source = "(A)# c\r\n(B)";
        let adapted = QueryFileSource::from_file_text(source);
        assert_eq!(adapted.text, "(A)\r\n(B)");
        // The CRLF terminates the comment and is retained as the first byte after the gap.
        assert_eq!(
            adapted.original_spans(2..5).unwrap(),
            vec![span(2, 3), span(6, 8)]
        );
        assert_eq!(
            &reconstructed(source, &adapted.original_spans(2..5).unwrap()),
            b")\r\n"
        );

        let source = "λ# c\n(Ω)";
        let adapted = QueryFileSource::from_file_text(source);
        assert_eq!(adapted.text, "λ\n(Ω)");
        // λ is two bytes: retained are λ at 0..2 and the retained LF plus "(Ω)" at 5..10.
        // Character alignment of the result is the next test's subject.
        let spans = adapted.original_spans(0..adapted.text.len()).unwrap();
        assert_eq!(spans, vec![span(0, 2), span(5, 10)]);
        let bytes = reconstructed(source, &spans);
        assert_eq!(bytes, adapted.text.as_bytes());
    }

    #[test]
    fn span_conversion_preserves_character_alignment_and_never_creates_it() {
        let source = "λ# c\n(Ω)";
        let adapted = QueryFileSource::from_file_text(source);
        // Character-aligned stripped offsets: λ (0,2), the retained LF (2,3), '(' (3,4),
        // Ω (4,6), ')' (6,7). Every one of these ranges crosses, or sits inside, the gap left
        // by the removed comment.
        for range in [0..2usize, 2..3, 3..6, 6..7, 2..4, 0..7] {
            for converted in adapted.original_spans(range.clone()).unwrap() {
                assert!(
                    source.is_char_boundary(converted.start)
                        && source.is_char_boundary(converted.end),
                    "aligned range {range:?} converted to {converted:?}, which splits a scalar"
                );
                // Slicing is the executable form of the same check: it panics on a split scalar.
                let _ = &source[converted.start..converted.end];
            }
        }

        // The map does not create alignment it was not handed: byte 1 of the stripped text is
        // inside λ, and the byte-exact answer splits λ in the file too. Nothing widens or snaps
        // it, because the adapter's contract is copied bytes; a consumer that shows the span in
        // an editor validates the boundaries or refuses.
        let split = adapted.original_spans(1..2).unwrap();
        assert_eq!(split, vec![span(1, 2)]);
        assert!(!source.is_char_boundary(split[0].start));
        assert!(source.is_char_boundary(split[0].end));
    }

    #[test]
    fn zero_width_anchor_names_the_comment_side_it_chooses() {
        // "(A)# c\n": the comment is [3, 6) and the retained runs are (0, 3) and (6, 7).
        let adapted = QueryFileSource::from_file_text("(A)# c\n");
        assert_eq!(adapted.original_anchor(0), Some(anchor(0, 0)));
        assert_eq!(adapted.original_anchor(2), Some(anchor(2, 2)));
        // The point between ')' and the retained LF is the comment itself: left is where the
        // comment starts, right is where it ends, and the gap is precisely its bytes.
        assert_eq!(adapted.original_anchor(3), Some(anchor(3, 6)));
        assert_eq!(&adapted.source()[3..6], "# c");
        // End-of-text after a retained byte agrees on both sides, with `original_offset` too.
        assert_eq!(adapted.original_anchor(4), Some(anchor(7, 7)));
        assert_eq!(adapted.original_offset(4), Some(7));

        // A comment with no following content is the ambiguous point at end-of-text instead, and
        // `original_offset` — a single right-anchored number — silently picks the one side.
        let trailing = QueryFileSource::from_file_text("(A) # mid");
        assert_eq!(trailing.text, "(A) ");
        assert_eq!(trailing.original_anchor(4), Some(anchor(4, 9)));
        assert_eq!(trailing.original_offset(4), Some(4));

        // A comment with no preceding content is ambiguous at the start of the text.
        let leading = QueryFileSource::from_file_text("# λ\n(Ω)");
        assert_eq!(leading.text, "\n(Ω)");
        assert_eq!(leading.original_anchor(0), Some(anchor(0, 4)));
        assert_eq!(leading.original_anchor(1), Some(anchor(5, 5)));

        // CRLF: both line-ending bytes are retained as the start of the following run, so the
        // ambiguity is only at the comment's opening side and the gap is still exactly `# c`.
        let crlf = QueryFileSource::from_file_text("(A)# c\r\n(B)");
        assert_eq!(crlf.text, "(A)\r\n(B)");
        assert_eq!(crlf.original_anchor(3), Some(anchor(3, 6)));
        assert_eq!(crlf.original_anchor(4), Some(anchor(7, 7)));
        assert_eq!(crlf.original_offset(4), Some(7));

        // Nothing retained: the file itself bounds the only point it has.
        let only = QueryFileSource::from_file_text("# nothing");
        assert_eq!(only.original_anchor(0), Some(anchor(0, 9)));
        assert_eq!(
            QueryFileSource::from_file_text("").original_anchor(0),
            Some(anchor(0, 0))
        );
        // A point past the stripped text is refused, not clamped.
        assert_eq!(adapted.original_anchor(5), None);
    }

    #[test]
    fn randomized_span_conversion_reconstructs_copied_bytes() {
        // Same alphabet and length range as the Python oracle: multi-byte scalars, both line
        // endings, comment openers and closers, so gaps, merges and boundaries all occur.
        let alphabet = ['a', '😀', 'λ', '#', '\r', '\n', ')'];
        let mut rng = Lcg(43);
        let mut widened_across_comments = 0;
        let mut aligned_ranges = 0;
        let mut anchors_at_comments = 0;
        for _ in 0..2000 {
            let len = 1 + rng.below(79);
            let source: String = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            let adapted = QueryFileSource::from_file_text(&source);
            let a = rng.below(adapted.text.len() + 1);
            let b = a + rng.below(adapted.text.len() + 1 - a);
            let spans = adapted.original_spans(a..b).unwrap();

            // Sorted and disjoint by construction; asserted so a refactor cannot silently
            // drop the ordering the consumer contract documents.
            assert!(spans.windows(2).all(|w| w[0].end <= w[1].start));
            // Copied-byte reconstruction: the original span bytes concatenated equal the
            // requested stripped slice exactly — this fails the moment a gap is swallowed.
            assert_eq!(
                reconstructed(&source, &spans),
                adapted.text.as_bytes()[a..b],
                "source {source:?} range {a}..{b}"
            );
            // Alignment is inherited, never invented: a range that respects the stripped text's
            // character boundaries converts to spans that respect the file's.
            if adapted.text.is_char_boundary(a) && adapted.text.is_char_boundary(b) {
                for converted in &spans {
                    assert!(
                        source.is_char_boundary(converted.start)
                            && source.is_char_boundary(converted.end),
                        "aligned range {a}..{b} produced {converted:?} in {source:?}"
                    );
                }
                aligned_ranges += 1;
            }
            // The zero-width anchor pair either agrees, and then it is `original_offset`, or it
            // bounds exactly the removed comment the point sits at — never a partial comment,
            // never a span of retained text.
            let point = rng.below(adapted.text.len() + 1);
            let anchor = adapted
                .original_anchor(point)
                .expect("a point inside the text");
            assert!(anchor.left <= anchor.right && anchor.right <= source.len());
            if adapted.text.is_char_boundary(point) {
                for offset in [anchor.left, anchor.right] {
                    assert!(
                        source.is_char_boundary(offset),
                        "aligned point {point} anchored at {offset} of {source:?}"
                    );
                }
                if anchor.left < anchor.right {
                    assert!(
                        adapted.comments().iter().any(|comment| {
                            comment.start == anchor.left && comment.end == anchor.right
                        }),
                        "anchor {anchor:?} at point {point} bounds no comment of {adapted:?}"
                    );
                    anchors_at_comments += 1;
                } else if point < adapted.text.len() {
                    assert_eq!(
                        Some(anchor.left),
                        adapted.original_offset(point),
                        "agreeing anchor at point {point} disagrees with `original_offset`"
                    );
                }
            }
            // The endpoint mapping is only valid when the range crosses no removed run;
            // the corpus must actually contain such ranges, or this differential would not
            // exercise the contract at all.
            if let (Some(start), Some(end)) =
                (adapted.original_offset(a), adapted.original_offset(b))
            {
                if spans.len() > 1
                    || spans
                        .first()
                        .is_some_and(|s| s.end - s.start != end - start)
                {
                    widened_across_comments += 1;
                }
            }
        }
        assert!(
            widened_across_comments > 0,
            "the random corpus never crossed a removed run; the discriminator is vacuous"
        );
        assert!(
            aligned_ranges > 0 && anchors_at_comments > 0,
            "the random corpus produced no aligned range ({aligned_ranges}) and no anchor at a \
             comment ({anchors_at_comments}); neither new invariant was exercised"
        );
    }
    /// The schema is identical for every random case, so it is built once per test process: a
    /// differential runs thousands of completions and schema construction would dominate them.
    fn json_schema() -> &'static StructuralSchema {
        static SCHEMA: std::sync::OnceLock<StructuralSchema> = std::sync::OnceLock::new();
        SCHEMA.get_or_init(|| {
            let mut cache = crate::analysis::DefinitionCache::default();
            assert!(
                cache
                    .configure(
                        "json",
                        include_str!("../grammars/json.pyglot"),
                        include_str!("../grammars/json.lex")
                    )
                    .ready
            );
            cache
                .structural_schema("json")
                .expect("the json example grammar carries a valid current schema")
                .clone()
        })
    }

    /// Which file-mode behaviours a corpus actually reached. Each claim the differential makes is
    /// backed by one of these, because a corpus that never produces a case proves nothing about it.
    #[derive(Debug, Default)]
    struct Counters {
        comments: usize,
        eof_comments: usize,
        dialect_divergences: usize,
        tokens_split_by_comments: usize,
        shifted_spans: usize,
        zero_width_anchors: usize,
        comment_cursors: usize,
        mid_scalar_cursors: usize,
        past_end_cursors: usize,
        completed_cursors: usize,
    }

    /// Checks one mapped span against the claims the projection makes about it, without reusing the
    /// mapping's own bookkeeping: it is a character-aligned region of the file, it contains no
    /// comment byte, and it is the first fragment of the analyzed span's retained-run image — which
    /// is the span itself whenever the analyzed range crosses no removed run.
    fn check_mapped_span(
        source: &str,
        snapshot: &QueryFileSource,
        mapped: ByteSpan,
        origin: ByteSpan,
        context: &str,
        counters: &mut Counters,
    ) {
        assert!(
            source.is_char_boundary(mapped.start) && source.is_char_boundary(mapped.end),
            "{context}: mapped {mapped:?} splits a scalar of {source:?}"
        );
        if origin.start == origin.end {
            let point = snapshot
                .original_anchor(origin.start)
                .expect("an analyzed point has an anchor");
            assert_eq!(
                (mapped.start, mapped.end),
                (point.left, point.left),
                "{context}: a zero-width span must land on the anchor's left side, not {mapped:?}"
            );
            counters.zero_width_anchors += 1;
        } else {
            let image = snapshot
                .original_spans(origin.start..origin.end)
                .expect("an analyzed range is inside the analyzed text");
            assert!(
                image.contains(&mapped),
                "{context}: mapped {mapped:?} is not a fragment of the image {image:?}"
            );
            assert_eq!(
                mapped, image[0],
                "{context}: a multi-fragment image must report its first fragment"
            );
            if mapped.start < mapped.end {
                assert!(
                    snapshot.comments().iter().all(|comment| {
                        comment.end <= mapped.start || mapped.end <= comment.start
                    }),
                    "{context}: mapped {mapped:?} covers comment bytes of {source:?}"
                );
            }
        }
        if mapped.start != origin.start {
            counters.shifted_spans += 1;
        }
    }

    /// The full file-mode contract for one source: the analyzed view is the stripped analysis, the
    /// merged tokens tile the file, diagnostics and completions are reported in file bytes, and
    /// every cursor position is either answered or refused for a reason that is true at the offset
    /// the caller supplied.
    fn check_file_mode(source: &str, editor: &QueryEditor<'_>, counters: &mut Counters) {
        let file = editor.analyze_file(source);
        let snapshot = file.snapshot();
        let inline = editor.analyze(snapshot.text());
        assert_eq!(
            file.inline().tokens,
            inline.tokens,
            "the file analysis is not the analysis of its own stripped text: {source:?}"
        );
        assert_eq!(
            file.inline().diagnostics,
            inline.diagnostics,
            "the file analysis is not the analysis of its own stripped text: {source:?}"
        );

        let mut expected_start = 0;
        for token in &file.tokens {
            assert_eq!(
                token.span.start, expected_start,
                "gap before {token:?} in {source:?}"
            );
            assert!(
                token.span.end > token.span.start,
                "zero-width token {token:?} in {source:?}"
            );
            assert!(
                source.is_char_boundary(token.span.start)
                    && source.is_char_boundary(token.span.end),
                "token {token:?} is not aligned in {source:?}"
            );
            expected_start = token.span.end;
        }
        assert_eq!(
            expected_start,
            source.len(),
            "tokens stop short of the end of {source:?}"
        );

        let bytes_of = |tokens: &[QueryToken]| -> Vec<u8> {
            tokens
                .iter()
                .flat_map(|token| {
                    source.as_bytes()[token.span.start..token.span.end]
                        .iter()
                        .copied()
                })
                .collect()
        };
        let (comments, content): (Vec<QueryToken>, Vec<QueryToken>) = file
            .tokens
            .iter()
            .cloned()
            .partition(|token| token.kind == QueryTokenKind::Comment);
        let expected_comment_bytes: Vec<u8> = snapshot
            .comments()
            .iter()
            .flat_map(|comment| {
                source.as_bytes()[comment.start..comment.end]
                    .iter()
                    .copied()
            })
            .collect();
        assert_eq!(
            bytes_of(&comments),
            expected_comment_bytes,
            "comment tokens are not the comment bytes of {source:?}"
        );
        assert_eq!(
            bytes_of(&content),
            snapshot.text().as_bytes(),
            "non-comment tokens are not the analyzed bytes of {source:?}"
        );
        for comment in snapshot.comments() {
            counters.comments += 1;
            if comment.end == source.len() {
                counters.eof_comments += 1;
            }
            assert!(
                comments.iter().any(|token| token.span == *comment),
                "the comment {comment:?} of {source:?} is missing from the token stream"
            );
        }
        let split = content
            .len()
            .checked_sub(inline.tokens.len())
            .expect("every analyzed token contributes at least one file token");
        counters.tokens_split_by_comments += split;

        for (mapped, origin) in file.diagnostics.iter().zip(&inline.diagnostics) {
            assert_eq!(mapped.kind, origin.kind);
            assert_eq!(mapped.expected, origin.expected);
            assert_eq!(mapped.spelling, origin.spelling);
            assert_eq!(mapped.phase(), origin.phase());
            assert_eq!(mapped.primary.is_some(), origin.primary.is_some());
            assert_eq!(mapped.related.is_some(), origin.related.is_some());
            if let (Some(mapped), Some(origin)) = (mapped.primary, origin.primary) {
                check_mapped_span(source, snapshot, mapped, origin, "primary", counters);
            }
            if let (Some(mapped), Some(origin)) = (mapped.related, origin.related) {
                check_mapped_span(source, snapshot, mapped, origin, "related", counters);
            }
        }
        assert_eq!(file.diagnostics.len(), inline.diagnostics.len());

        // The file and inline dialects must differ exactly where the file dialect removes bytes, and
        // the compiler must agree with the file mode about the bytes it is actually handed.
        if file.inline().strict_syntax_valid != analyze_query_syntax(source).strict_syntax_valid {
            counters.dialect_divergences += 1;
        }
        if inline.strict_syntax_valid {
            assert!(
                compile_query(snapshot.text()).is_ok(),
                "the tolerant projection called {source:?} strict while the compiler rejects it"
            );
        }

        // Every position of the file is tried, including one past the end. A cursor that answers
        // must answer about its own bytes; a cursor that is refused must be refused with the
        // comment or coordinate reason that is true at that offset.
        for cursor in 0..=source.len() + 1 {
            match file.complete(cursor) {
                Ok(completion) => {
                    let replacement = completion.replacement;
                    let analyzed = completion.completion.replacement;
                    assert!(cursor <= source.len() && source.is_char_boundary(cursor));
                    assert!(snapshot
                        .comments()
                        .iter()
                        .all(|comment| !(comment.start <= cursor && cursor < comment.end)));
                    assert!(
                        source.is_char_boundary(replacement.start)
                            && source.is_char_boundary(replacement.end),
                        "completion at {cursor} replaces {replacement:?}, splitting a scalar of {source:?}"
                    );
                    assert_eq!(
                        &source.as_bytes()[replacement.start..replacement.end],
                        &snapshot.text().as_bytes()[analyzed.start..analyzed.end],
                        "completion at {cursor} replaces different bytes than the analyzed fragment"
                    );
                    counters.completed_cursors += 1;
                }
                Err(QueryFileCompletionError::Projection(
                    QueryFileProjectionError::OriginalInsideComment { comment, anchor },
                )) => {
                    assert!(
                        snapshot.comments().contains(&comment),
                        "refusal names {comment:?}, which is not a comment of {source:?}"
                    );
                    assert!(
                        (comment.start <= cursor && cursor < comment.end)
                            || (cursor == source.len() && cursor == comment.end),
                        "refusal for cursor {cursor} names the comment {comment:?} of {source:?}"
                    );
                    assert_eq!((anchor.left, anchor.right), (comment.start, comment.end));
                    counters.comment_cursors += 1;
                }
                Err(QueryFileCompletionError::Projection(
                    QueryFileProjectionError::OriginalNotCharBoundary,
                )) => {
                    assert!(cursor < source.len() && !source.is_char_boundary(cursor));
                    counters.mid_scalar_cursors += 1;
                }
                Err(QueryFileCompletionError::Projection(
                    QueryFileProjectionError::OriginalPastEnd,
                )) => {
                    assert!(cursor > source.len(), "past-end refusal at cursor {cursor}");
                    counters.past_end_cursors += 1;
                }
                Err(other) => {
                    panic!("unexpected completion outcome for cursor {cursor}: {other:?}")
                }
            }
        }
    }

    #[test]
    fn randomized_projection_reconstructs_stripped_bytes_and_refuses_unusable_cursors() {
        // Same adversarial alphabet as the span-corpus test: comment openers, both line endings, a
        // two-byte and a four-byte scalar and a delimiter, so removed runs, splits, mid-scalar
        // cursors and split tokens all occur within a few dozen bytes.
        let alphabet = ['a', '\u{1F600}', '\u{03BB}', '#', '\r', '\n', ')'];
        let editor = QueryEditor::new(Some(json_schema()));
        let mut rng = Lcg(43);
        let mut counters = Counters::default();
        for _ in 0..300 {
            let len = 1 + rng.below(79);
            let source: String = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            check_file_mode(&source, &editor, &mut counters);
        }
        assert!(
            counters.comments > 0 && counters.eof_comments > 0,
            "no comments generated: {counters:?}"
        );
        assert!(
            counters.tokens_split_by_comments > 0,
            "no analyzed token was split by a comment: {counters:?}"
        );
        assert!(
            counters.zero_width_anchors > 0,
            "no zero-width diagnostic was mapped: {counters:?}"
        );
        assert!(
            counters.shifted_spans > 0,
            "no mapped span was shifted by a comment: {counters:?}"
        );
        assert!(
            counters.comment_cursors > 0,
            "no cursor landed inside a comment: {counters:?}"
        );
        assert!(
            counters.mid_scalar_cursors > 0,
            "no cursor landed inside a scalar: {counters:?}"
        );
        assert!(
            counters.past_end_cursors > 0,
            "no cursor was past the file's end: {counters:?}"
        );
        assert!(
            counters.completed_cursors > 0,
            "no cursor completed at all: {counters:?}"
        );
    }

    #[test]
    fn randomized_file_queries_keep_tokens_diagnostics_and_completion_in_file_bytes() {
        // A query-shaped corpus built from whole atoms rather than characters, because a uniformly
        // random character string is rejected by both modes and the two dialects then agree for the
        // uninteresting reason that neither can read the bytes. Valid fragments mixed with comment
        // atoms give the realistic file-mode shape - a query with comments in it - where `#` is an
        // ordinary name character inline and a comment opener in a file, so the modes can reach
        // different verdicts on the same bytes.
        let atoms = [
            "(component:Member)",
            "(A)",
            "(Terminal)",
            "(",
            ")",
            ":",
            " ",
            "\n",
            "#",
            "# c",
            "# c\n",
            "Member",
            "@",
            "\r",
            "\u{03BB}",
        ];
        let editor = QueryEditor::new(Some(json_schema()));
        let mut rng = Lcg(917);
        let mut counters = Counters::default();
        for _ in 0..300 {
            let parts = 1 + rng.below(5);
            let source: String = (0..parts).map(|_| atoms[rng.below(atoms.len())]).collect();
            check_file_mode(&source, &editor, &mut counters);
        }
        assert!(counters.comments > 0, "no comments generated: {counters:?}");
        assert!(
            counters.dialect_divergences > 0,
            "the two dialects never disagreed: {counters:?}"
        );
        assert!(
            counters.completed_cursors > 0,
            "no cursor completed at all: {counters:?}"
        );
        assert!(
            counters.comment_cursors > 0,
            "no cursor landed inside a comment: {counters:?}"
        );
    }
}
