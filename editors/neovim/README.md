# Neovim JSON validation with generated Pyglot plans

This prototype validates the current whole JSON buffer with `pyglot-lab parse`. It reads the authored [JSON grammar](../../crates/pyglot-lab/grammars/json.pyglot) and [JSON lexer](../../crates/pyglot-lab/grammars/json.lex), builds a generated scanner plan and a generated ELR(1) parser plan, and sends the buffer as target input on stdin. The editor path does not call `pyglot::json::parse` or use the handwritten JSON lexer. It checks syntax acceptance only; it does not construct JSON values, provide partial trees, or claim incremental parsing or Tree-sitter compatibility.

From the examples workspace root, build the generic lab executable:

```sh
cargo build --locked -p pyglot-lab
```

Add this to your Neovim configuration (adjust paths if launched elsewhere):

```lua
local root = vim.fn.getcwd()
vim.g.pyglot_lab_command = root .. "/target/debug/pyglot-lab"
vim.g.pyglot_json_grammar = root .. "/crates/pyglot-lab/grammars/json.pyglot"
vim.g.pyglot_json_lexer = root .. "/crates/pyglot-lab/grammars/json.lex"
dofile(root .. "/editors/neovim/pyglot-json.lua")
```

Open a JSON buffer. The plugin performs a full-buffer generated parse on attach and after edits (debounced); `:PyglotJsonCheck` requests an immediate check. Diagnostics are cleared while an edit is pending, and asynchronous responses are applied only if the buffer still exists and its changedtick is unchanged. The generic lab's JSON output uses protocol version 1 and reports failure kind, message, and optional half-open UTF-8 byte span. The adapter maps those byte spans to zero-based Neovim rows and byte columns, including EOF after a final newline.

The executable differential corpus in `tests/cli.rs` runs the authored generated frontend against `pyglot::json::parse` for shared valid and invalid JSON samples. The latter remains an independent handwritten reference; it is not the editor's recognizer, and the differential asserts syntax acceptance/rejection rather than matching semantic values or error taxonomy.

A headless smoke test exercises UTF-8 byte diagnostics, incomplete input, valid edits, and stale-result suppression:

```sh
cargo build --locked -p pyglot-lab
nvim --headless -u NONE -l tests/neovim-json.lua
```
