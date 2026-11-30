//! Optional in-process Neovim extension exposing the shared analysis cache to Lua.
//!
//! Calls run synchronously in Neovim's process and share its failure domain; the Lua workbench
//! owns editor buffers, diagnostics, and presentation while this module only returns JSON reports.

use std::cell::RefCell;
use std::rc::Rc;

use nvim_oxi::{Dictionary, Function, Object};
use serde::Serialize;

use crate::analysis::{DefinitionCache, InspectionReport};
use crate::highlighting::{apply_highlights, HighlightConfiguration, HighlightToken};

#[derive(Serialize)]
struct NativeInspection {
    #[serde(flatten)]
    report: InspectionReport,
    highlighted_tokens: Vec<HighlightToken>,
}

#[nvim_oxi::plugin]
fn pyglot_lab() -> nvim_oxi::Result<Dictionary> {
    let cache = Rc::new(RefCell::new(DefinitionCache::default()));

    let configure_cache = Rc::clone(&cache);
    let configure = Function::from_fn(
        move |(language, grammar, lexer): (String, String, String)| {
            let report = configure_cache
                .borrow_mut()
                .configure(&language, &grammar, &lexer);
            encode(&report)
        },
    );

    let inspect_cache = Rc::clone(&cache);
    let inspect = Function::from_fn(
        move |(language, source, highlight_json): (String, String, String)| {
            let report = inspect_cache.borrow_mut().inspect(&language, &source);
            let configuration =
                serde_json::from_str::<HighlightConfiguration>(&highlight_json).unwrap_or_default();
            let highlighted_tokens = apply_highlights(&report.lexical_tokens, &configuration);
            encode(&NativeInspection {
                report,
                highlighted_tokens,
            })
        },
    );

    let inspect_description_cache = Rc::clone(&cache);
    let inspect_description = Function::from_fn(
        move |(language, source, highlight_json): (String, String, String)| {
            let report = inspect_description_cache
                .borrow_mut()
                .inspect_description(&language, &source);
            let configuration =
                serde_json::from_str::<HighlightConfiguration>(&highlight_json).unwrap_or_default();
            let highlighted_tokens = apply_highlights(&report.lexical_tokens, &configuration);
            encode(&NativeInspection {
                report,
                highlighted_tokens,
            })
        },
    );

    let status_cache = Rc::clone(&cache);
    let status = Function::from_fn(move |language: String| {
        let report = status_cache.borrow().status(&language);
        encode(&report)
    });

    Ok(Dictionary::from_iter([
        ("configure", Object::from(configure)),
        ("inspect", Object::from(inspect)),
        ("inspect_description", Object::from(inspect_description)),
        ("status", Object::from(status)),
    ]))
}

fn encode(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|error| {
        serde_json::json!({ "serialization_error": error.to_string() }).to_string()
    })
}
