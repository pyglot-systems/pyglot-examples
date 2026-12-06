//! Filesystem and text-output adapter for the `pyglot-lab` command-line interface.
//! Recipe matching itself is delegated to the public in-memory facade. Its per-document
//! protocol-2 `Value` is not reconstructed here: the parity test serializes the CLI's
//! nested document and `RecipeRunResult::protocol_value()` and compares those bytes; the
//! outer CLI envelope remains a compatibility wrapper around that unchanged projection.
//!
//! Transform previews use the shared `EditSet` contract: exact duplicates coalesce only
//! when snapshot identity, range, expected bytes, and replacement all match, while their
//! proposal origins remain distinct. Any other replacement overlap, same-point insertion,
//! or insertion touching a replacement rejects the whole batch. Applying a validated set
//! only builds and returns a new preview string; it performs no file I/O, so callers retain
//! the original immutable buffer and decide whether/how to accept a preview.
//!
//! A document's true edit identity is `Arc::ptr_eq` on its immutable text buffer; its
//! caller-supplied name/revision are descriptive labels. Grammar/lexer identity is a
//! separate opaque, cloneable caller token, not inferred from paths or source contents.
//! The CLI assigns each input its path and input-order revision, while editor callers can
//! preserve their own buffer and schema-generation identities.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{
    RecipeDocumentSnapshot, RecipePreparation, RecipeRunError, RecipeRunOptions,
    RecipeSchemaIdentity, RecipeSet, RecipeWithheldReason,
};

/// Execute one explicitly selected recipe against deterministically expanded CLI inputs.
/// This adapter owns path I/O only; recipe validation and document evaluation use
/// `RecipeSet::prepare` and `PreparedRecipeSet::run_snapshot`.
pub fn search_inputs(
    grammar_path: &str,
    lexer_path: &str,
    recipe_path: &str,
    inputs: &[String],
) -> Result<Value, RecipeRunError> {
    let expanded_inputs = expand_search_inputs(inputs)?;
    let recipe = RecipeSet::load(recipe_path)?;
    let grammar_source = read_file(grammar_path, "grammar")?;
    let lexer_source = read_file(lexer_path, "lexer source")?;
    let schema_identity = RecipeSchemaIdentity::new(grammar_path, 0, lexer_path, 0);
    let prepared = match recipe.prepare(
        Some(&grammar_source),
        Some(&lexer_source),
        schema_identity,
        RecipeRunOptions::default(),
    )? {
        RecipePreparation::Ready(prepared) => prepared,
        RecipePreparation::Withheld(RecipeWithheldReason::GrammarSourceMissing) => {
            return Err(RecipeRunError::Internal {
                message: "grammar source unexpectedly became unavailable".to_owned(),
            });
        }
        RecipePreparation::Withheld(RecipeWithheldReason::LexerSourceMissing) => {
            return Err(RecipeRunError::Internal {
                message: "lexer source unexpectedly became unavailable".to_owned(),
            });
        }
    };
    let mut documents = Vec::with_capacity(expanded_inputs.len());
    let mut total_matches = 0usize;

    for (document_revision, path) in expanded_inputs.iter().enumerate() {
        let source = read_input(path)?;
        let snapshot = RecipeDocumentSnapshot::new(path.clone(), document_revision as u64, source);
        let result = prepared.run_snapshot(&snapshot)?;
        total_matches += result.total_matches;
        documents.push(result.protocol_value());
    }

    let metadata = recipe.metadata();
    Ok(json!({
        "protocol": 2,
        "mode": "search_recipe",
        "ok": true,
        "recipe": {
            "id": metadata.id,
            "version": metadata.version,
            "format_version": metadata.format_version,
            "language": metadata.language,
            "path": recipe_path,
        },
        "schema_selection": {
            "grammar": grammar_path,
            "lexer": lexer_path,
            "note": "the CLI-selected grammar and lexer are authoritative; every rule was schema-checked against them",
        },
        "document_count": documents.len(),
        "match_count": total_matches,
        "documents": documents,
    }))
}

/// Render the established recipe text report; protocol consumers should use JSON.
pub fn text_report(report: &Value) -> String {
    let mut output = format!(
        "recipe {} v{}: {} match(es) across {} input(s)\n",
        report["recipe"]["id"].as_str().unwrap_or("?"),
        report["recipe"]["version"].as_u64().unwrap_or(0),
        report["match_count"].as_u64().unwrap_or(0),
        report["document_count"].as_u64().unwrap_or(0),
    );
    for document in report["documents"].as_array().into_iter().flatten() {
        let source = document["source"].as_str().unwrap_or("<input>");
        for rule in document["rules"].as_array().into_iter().flatten() {
            let rule_id = rule["rule_id"].as_str().unwrap_or("?");
            for matched in rule["matches"].as_array().into_iter().flatten() {
                let root = &matched["root"];
                let span = match (root["span"]["start"].as_u64(), root["span"]["end"].as_u64()) {
                    (Some(start), Some(end)) => format!("{start}..{end}"),
                    _ => "span unavailable".to_owned(),
                };
                output.push_str(&format!(
                    "{}:{} {} {}\n",
                    display_line_safe_text(source),
                    span,
                    rule_id,
                    root["kind"].as_str().unwrap_or("?"),
                ));
                for capture in matched["captures"].as_array().into_iter().flatten() {
                    let node = &capture["node"];
                    output.push_str(&format!(
                        "  @{} {} = {}\n",
                        capture["name"].as_str().unwrap_or("?"),
                        capture_span_text(node),
                        display_line_safe_text(node["text"].as_str().unwrap_or("")),
                    ));
                }
                if let Some(status) = matched["transformation"]["status"].as_str() {
                    output.push_str(&format!("  transformation: {status}\n"));
                }
            }
        }
        let batch = &document["transformation_batch"];
        if let Some(status) = batch["status"].as_str() {
            output.push_str(&format!("  edit batch: {status}\n"));
            if let Some(preview) = batch["preview"].as_str() {
                output.push_str(&format!("  preview: {}\n", display_line_safe_text(preview)));
            }
        }
    }
    output
}

fn read_file(path: &str, role: &str) -> Result<String, RecipeRunError> {
    fs::read_to_string(path).map_err(|error| RecipeRunError::Io {
        message: format!("could not read {role} {path:?}: {error}"),
    })
}

fn read_input(path: &str) -> Result<String, RecipeRunError> {
    if path == "-" {
        let mut input = String::new();
        io::stdin()
            .read_to_string(&mut input)
            .map_err(|error| RecipeRunError::Io {
                message: format!("could not read target input from stdin: {error}"),
            })?;
        Ok(input)
    } else {
        read_file(path, "target input")
    }
}

fn path_to_input(path: PathBuf) -> Result<String, RecipeRunError> {
    path.into_os_string()
        .into_string()
        .map_err(|_| RecipeRunError::Io {
            message: "search input path contains non-UTF-8 text and cannot be reported safely"
                .to_owned(),
        })
}

/// Preserve explicit argument order while sorting each directory's complete path set.
fn expand_search_inputs(inputs: &[String]) -> Result<Vec<String>, RecipeRunError> {
    let mut expanded = Vec::new();
    for input in inputs {
        if input == "-" {
            expanded.push(input.clone());
            continue;
        }
        let path = Path::new(input);
        let metadata = fs::metadata(path).map_err(|error| RecipeRunError::Io {
            message: format!("could not inspect search input {input:?}: {error}"),
        })?;
        if metadata.is_file() {
            expanded.push(input.clone());
        } else if metadata.is_dir() {
            let mut files = Vec::new();
            collect_directory_files(path, &mut files)?;
            files.sort_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
            expanded.extend(
                files
                    .into_iter()
                    .map(path_to_input)
                    .collect::<Result<Vec<_>, _>>()?,
            );
        } else {
            return Err(RecipeRunError::Io {
                message: format!(
                    "search input {input:?} is neither a regular file nor a directory"
                ),
            });
        }
    }
    Ok(expanded)
}

/// Walk ordinary files/directories only so symlinks cannot escape or recurse.
fn collect_directory_files(
    directory: &Path,
    output: &mut Vec<PathBuf>,
) -> Result<(), RecipeRunError> {
    let entries = fs::read_dir(directory).map_err(|error| RecipeRunError::Io {
        message: format!("could not read input directory {directory:?}: {error}"),
    })?;
    let mut entries = entries
        .map(|entry| {
            entry.map_err(|error| RecipeRunError::Io {
                message: format!("could not read an entry in {directory:?}: {error}"),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let entry_type = entry.file_type().map_err(|error| RecipeRunError::Io {
            message: format!("could not inspect search entry {:?}: {error}", entry.path()),
        })?;
        if entry_type.is_dir() {
            collect_directory_files(&entry.path(), output)?;
        } else if entry_type.is_file() {
            output.push(entry.path());
        }
    }
    Ok(())
}

fn display_line_safe_text(source_text: &str) -> String {
    let needs_escaping = source_text
        .chars()
        .any(|character| character.escape_debug().count() != 1 && !matches!(character, '"' | '\\'));
    if !needs_escaping {
        return source_text.to_owned();
    }

    let mut output = String::with_capacity(source_text.len() + 2);
    output.push('"');
    for character in source_text.chars() {
        output.extend(character.escape_debug());
    }
    output.push('"');
    output
}

fn capture_span_text(node: &Value) -> String {
    match (node["span"]["start"].as_u64(), node["span"]["end"].as_u64()) {
        (Some(start), Some(end)) => format!("bytes {start}..{end}"),
        _ => "span unavailable".to_owned(),
    }
}
