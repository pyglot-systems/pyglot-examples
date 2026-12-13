# Pyglot editor workbench

This experiment exposes one shared analysis engine through two Neovim backends:

- **LSP**: a persistent Rust `pyglot-lsp` process attached with Neovim's built-in client. It publishes syntax diagnostics and standard `textDocument/semanticTokens/full` and `textDocument/documentSymbol` results. Those two are definition-driven; `.pgq` structural-query buffers have no description to drive them and are instead analyzed by the lab's file-dialect query projection, which publishes diagnostics and answers `textDocument/completion`.
- **Native**: an optional `nvim-oxi` Rust shared library called synchronously from a thin Lua buffer/presentation wrapper.

Both backends use `pyglot-lab::analysis::DefinitionCache` and authored `.pyglot` grammar plus `.lex` source to generate scanners and ELR parsers. The catalog at `crates/pyglot-lab/languages.json` includes JSON, balanced parentheses, the two meta-languages that parse Pyglot's own grammar/lexer descriptions, a C# frontend entry (`.cs` buffers; see the C# section below), and a `pyglot-query` entry: `.pgq` buffers get the `pyglot-query` filetype and are analyzed through `pyglot_lab::query_file`, the file-dialect projection that strips `#` line comments only on the way to the strict compiler, so published diagnostic ranges and completion edits address the file the editor holds rather than the comment-free text the compiler receives. That entry carries no authored description and no `schema_target`, so no structural schema is associated with query buffers: schema-phase diagnostics are withheld instead of answered against an invented schema, kind completion offers only the schema-independent `component:` and `terminal:` prefixes, and the definition-driven surfaces stay empty. A manifest entry can associate its query buffers with another declared language's compiled schema through the optional `schema_target` field; the server follows the reference through the same `DefinitionCache`, an unknown target id stops startup with a manifest error naming both sides, and a declared target without a compiled schema — a description-less entry such as the C# frontend, or a currently-invalid definition — resolves to no association rather than a fabricated one. The catalog deliberately sets no target: query files here are written against several languages' kinds, so no single catalog language is the right schema for every `.pgq` buffer. Language ids and target-file extensions are unique. The workbench opens the grammar, lexer, and example input in synchronized buffers and shows token spans plus component-collapsed structure.

## Implementation boundary and authored descriptions

Rust owns reusable scanning, parsing, source spans, parser-context observations, diagnostics, and lexical/structural style selection. The Lua modules handle Neovim setup, filetype registration, buffers/windows, diagnostics, and extmarks; they do not recognize either source language. There are no handwritten Vimscript syntax definitions. The examples intentionally use Pyglot itself to recognize `.pyglot` and `.lex`: their meta-grammar and meta-lexer are ordinary catalog entries, compiled through `DefinitionCache`, and the same reports drive LSP semantic tokens and native extmarks. A virtual final newline is supplied only by the Rust description-analysis adapter when required by the line-oriented meta-grammar; its token is removed and spans are clipped to the original UTF-8 bytes.

The native workbench memoizes its two description reports by exact source text and meta-language definition revision, so input-only edits do not rescan unchanged grammar and lexer buffers while edits to a meta-language definition refresh dependent workbenches. The manifest's `highlights` objects are presentation mappings, not grammar annotations or parser-generation inputs:

```json
"highlights": {
  "default_type": "variable",
  "terminal_types": { "STRING": "string" },
  "terminal_groups": { "COLON": "Delimiter" },
  "structural_rules": [
    {
      "terminal": "STRING",
      "component_path_suffix": ["Member"],
      "token_type": "property",
      "group": "@lsp.type.property",
      "modifier": "declaration"
    }
  ]
}
```

`terminal_types` supplies default semantic-token roles; `terminal_groups` supplies native extmark groups. `structural_rules` are evaluated in array order, and the first rule whose terminal and component-path suffix match overrides the role. Its `token_type` and optional `modifier` feed LSP semantic tokens; its optional `group` chooses the native extmark group. JSON's `STRING` therefore remains lexically a string except when parser ancestry identifies a `Member` key, where the mapping selects the `property` role. The current component-collapsed observer exposes neither grammar-occurrence identity nor a source-facing tree schema. This bounded suffix selector is not a general structural query language; richer queries or source annotations remain open until a stable source-facing tree/schema and multiple concrete consumers justify them. Existing grammar/lexer diagnostics and compiler validation remain authoritative; meta-language reports provide editor structure and highlighting rather than replacing those checks.

This repository convention is Rust-first for substantive/shared language logic and Lua-first for Neovim-specific integration. Other implementation languages remain appropriate when an example is specifically demonstrating that ecosystem.

## Built-in LSP backend

From the examples workspace root:

```sh
cargo build --locked -p pyglot-lab --features lsp --bin pyglot-lsp
nvim -u NONE -i NONE
```

Then in Neovim:

```vim
:lua dofile(vim.fn.getcwd() .. '/editors/neovim/pyglot-lsp.lua').open_workbench('json')
```

Choose `parentheses` instead of `json` to open the second authored language. The workbench is optional; ordinary files can use the LSP adapter without creating panes. For plugin managers, add `editors/neovim` as the plugin/runtime root and configure once:

```lua
require('pyglot-lsp').setup({
  definition_root = '/path/to/pyglot-examples', -- languages.json and authored definitions
  -- server = '/path/to/pyglot-examples/target/debug/pyglot-lsp', -- optional override
})
```

`definition_root` is separate from the edited file's directory: it supplies the manifest and grammar/lexer definitions and is used as the server workspace root. Filetypes/extensions from the manifest plus `.pyglot` and `.lex` are registered, and matching `FileType` buffers attach automatically. Multiple buffers share a server for the same definition root; Neovim detaches wiped buffers and a reopened buffer attaches again. To use definitions from another project, call `setup` with that project's root. Setup only changes the current Neovim runtime state; it does not edit personal configuration. If the executable is absent, the adapter reports its path and the build command rather than silently failing.

## C# through ordinary buffers

C# is an ordinary-buffer language: it is not a synchronized workbench language. The manifest's `csharp` object registers the `cs` filetype and example, and `.cs` buffers attach to the same persistent `pyglot-lsp` process automatically.

From the examples workspace root:

```sh
cargo build --locked -p pyglot-lab --features lsp --bin pyglot-lsp
nvim -u NONE -i NONE
```

Then in Neovim, once and only once:

```vim
:lua dofile(vim.fn.getcwd() .. '/editors/neovim/pyglot-lsp.lua').setup({})
```

Open any `.cs` file (for example `crates/csharp-modernize/fixtures/sample.cs`) and the buffer attaches; Pyglot-generated lexical highlighting appears even when the C# subset parser rejects the input, and document symbols, folding ranges, and syntax-only navigation appear only for strictly accepted source. A `textDocument/codeAction` request over the whole document returns the current modernization candidate as a standard `refactor.rewrite` action with a versioned `documentChanges` edit. Apply it only after you choose it:

```vim
:lua vim.lsp.buf.code_action()
```

The action is not applied until you select it from the list, and it is applied only to the exact document version it was computed for; stale or edited documents are rejected. The `:PyglotCSharpStatus` command reports the shared frontend's parse status for the current buffer.

Statuses stay distinct and are reported as-is: `AcceptedSubset` means the current C# subset grammar accepted the complete input; it is not a C# syntax-validity claim. `NotAccepted` means only that the current subset did not accept the input. Modernization candidates are syntax-pattern evidence: matching a type spelling never establishes semantic type identity or proves equivalence. Target-typed `new` requires C#9 and later; the C#12 grammar baseline is not proof of a project's configured `LangVersion`. When the manifest's `csharp.language_version` is below 9 (for example `8`), modernization actions are suppressed for that document. The executable candidate is offered only when the configured version is 9 or later; with an unknown version the candidate is labeled `LangVersion unknown` and appears as a display-only preview with no editable change, so a client cannot apply a transformation it cannot verify. The transformation is syntactic-only: no semantic analysis is performed, so it is never marked preferred.

## Native `nvim-oxi` backend

Build the optional shared library and place it on Lua's native module path (Linux example):

```sh
cargo build --locked -p pyglot-lab --features native-nvim --lib
mkdir -p target/pyglot-native/lua
cp target/debug/libpyglot_lab.so target/pyglot-native/lua/pyglot_lab.so
nvim -u NONE -i NONE
```

Then in Neovim:

```vim
:lua package.cpath = vim.fn.getcwd() .. '/target/pyglot-native/lua/?.so;' .. package.cpath
:lua dofile(vim.fn.getcwd() .. '/editors/neovim/pyglot-native.lua').open_workbench('json')
```

The native module uses `nvim-oxi =0.6.0` with its `neovim-0-11` API feature and was built/loaded against Neovim 0.12.6. Shared-library naming and Lua module search paths are platform-specific; the commands above are for Linux. If `pyglot_lab` cannot be loaded, the adapter raises an error naming the required Cargo feature and `package.cpath` setup; the built-in LSP backend does not require this native module.

## Validation

```sh
CARGO_TARGET_DIR=target/pyglot-nvim-build cargo build --locked -p pyglot-lab --features lsp --bin pyglot-lsp
CARGO_TARGET_DIR=target/pyglot-nvim-build cargo test --locked -p pyglot-lab --features lsp --test lsp_protocol -- --nocapture
mkdir -p target/pyglot-nvim-state target/pyglot-nvim-runtime
chmod 700 target/pyglot-nvim-runtime
export XDG_STATE_HOME="$PWD/target/pyglot-nvim-state"
export XDG_RUNTIME_DIR="$PWD/target/pyglot-nvim-runtime"
export PYGLOT_LSP_BIN="$PWD/target/pyglot-nvim-build/debug/pyglot-lsp"
nvim --headless -u NONE -i NONE -l tests/neovim-lsp.lua
nvim --headless -u NONE -i NONE -l tests/neovim-lsp-ordinary.lua
nvim --headless -u NONE -i NONE -l tests/neovim-lsp-race.lua
CARGO_TARGET_DIR=target/pyglot-nvim-build cargo build --locked -p pyglot-lab --features native-nvim --lib
mkdir -p target/pyglot-native-test/lua
cp target/pyglot-nvim-build/debug/libpyglot_lab.so target/pyglot-native-test/lua/pyglot_lab.so
XDG_STATE_HOME="$PWD/target/pyglot-nvim-state" XDG_RUNTIME_DIR="$PWD/target/pyglot-nvim-runtime" nvim --headless -u NONE -i NONE -l tests/neovim-native.lua
```

The native headless smoke test checks generated meta-language highlights on `.pyglot`/`.lex`, JSON property extmarks, UTF-8 byte and EOF mapping, partial input, lexical-only highlighting during invalid grammar edits, stale-plan rejection, exact-source restoration, the parentheses workbench, and a two-workbench regression in which editing a meta-language definition invalidates and restores a peer workbench's cached description report. It prints a bounded warm-update latency sample. The LSP protocol test checks generated semantic tokens on the grammar, lexer, and arbitrary `.pyglot`/`.lex` targets, plus JSON structural roles, UTF-16/CRLF positions, merged compiler/meta diagnostics with repair-and-clear, dependent-document reanalysis, partial tokens versus withheld partial symbols, stale versions, a second language, and shutdown; `-- --nocapture` prints one-shot CLI and persistent-process timing samples. `tests/neovim-lsp-race.lua` exercises stale asynchronous panel results with a stub client. `tests/neovim-lsp.lua` verifies Neovim's semantic-token extmarks on input and both authored-description buffers. The smoke commands export `XDG_STATE_HOME` and `XDG_RUNTIME_DIR` in the parent shell before each Neovim process starts; setting them from Lua is too late for Neovim's startup logger. The LSP smokes assert that Neovim resolved the isolated state path and that no checkout-root `nvim.log` was created. `PYGLOT_LSP_BIN` may point at a separate build output. Validation for this change used Neovim 0.12.6, cargo 1.99.0-nightly, and the locked public Pyglot dependency: the Rust LSP protocol test, workbench LSP smoke, ordinary-buffer LSP smoke, and LSP race smoke passed. The native missing-module path was also checked with an unconfigured clean Neovim; the native positive smoke was not rerun for this change. Timings are local smoke measurements without thresholds: the LSP protocol sample excludes Neovim UI rendering, so neither it nor the native headless sample establishes a general performance claim.

## Scope and limits

- Input parsing is full-buffer. This is not an incremental Tree-sitter parser and does not reuse an old syntax tree between edits.
- Generated plans are reused across inputs and exact definition restoration. An invalid current definition is never parsed using the last-good plan.
- Parser events provide consumed terminals and bottom-up component reductions, not grammar-occurrence identities. The displayed structure is therefore explicitly component-collapsed, not a concrete syntax tree or exact grammar-node correspondence. Native views retain partial reductions on failure; LSP document symbols are withheld for rejected input, while semantic tokens may still show consumed terminals.
- Some grammar-generation and scanner-build conflicts have no upstream source range. Those remain unlocated diagnostics; the adapters do not fabricate editor spans.
- The LSP backend has a process boundary and interoperable standard requests, at the cost of JSON-RPC/full-text synchronization. The native backend avoids that transport layer but shares Neovim's process and has a tighter ABI/platform boundary. Both currently use the same analysis/cache semantics.
- `.pgq` analysis is the file-dialect projection, not a grammar: it re-analyzes the whole buffer on each open/change, with no incremental query reparse and no analysis cache. The shipped `pyglot-query` entry sets no `schema_target`, so schema-phase diagnostics are withheld and kind completion offers only `component:`/`terminal:`; a configured `schema_target` makes the referenced language's compiled schema validate `.pgq` buffers and its description edits refresh them, while per-buffer role-aware schema selection is not implemented. A refused completion — cursor inside a comment, cursor past the 16384-byte analyzed bound, an oversized query — answers an empty item list rather than an error or a nearby position, `related` diagnostic spans are not published, and editing an authored description does not refresh unassociated `.pgq` buffers because they hold no description dependency (only an explicit `schema_target` creates one).

## Inspector presentation boundaries

Compact and detailed inspector presentations may share the same analysis
results without introducing another analysis engine. Presentation changes
must not change analysis semantics.

Document symbols are not structural-query captures. A capture presentation
requires actual capture identities and their source ranges, with source
excerpts resolved against the corresponding analysed document revision and
negotiated position encoding. Do not infer named captures from outline
symbols or display current buffer text as evidence of stale analysis.
