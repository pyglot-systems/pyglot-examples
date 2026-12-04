# Pyglot VS Code client

This folder is a real VS Code extension built on `vscode-languageclient`. It starts the existing Rust `pyglot-lsp` process and forwards editor documents over standard LSP; it does not parse Pyglot grammars or target-language source in TypeScript. The same Rust server and manifest are also used by the [Neovim client](../neovim/README.md).

## Run the extension with F5

Prerequisites: Rust/Cargo, Node.js/npm, and VS Code with the Extension Development Host support.

1. From this folder, install the JavaScript dependencies once:

   ```sh
   npm install
   ```

2. Open `editors/vscode` itself as the VS Code workspace (for example, run `code editors/vscode` from the repository root).
3. Press **F5** and select **Run Pyglot VS Code Extension** if prompted. The checked-in prelaunch task builds `pyglot-lsp` from the repository root and compiles the extension. The Extension Development Host opens the repository root as its workspace.
4. In that host, open `crates/pyglot-lab/fixtures/editor-example.json`, an invalid JSON file, or a `.paren`, `.pyglot`, `.lex`, or `.cs` file. The Rust server publishes diagnostics and full semantic tokens; use the Outline and folding UI on accepted inputs.

If the Extension Development Host is already open and you change extension settings, reload that window so the language client restarts. By default, the first workspace folder is both the document workspace and the source of `crates/pyglot-lab/languages.json`. To use definitions from another examples checkout, set the following in the Extension Development Host's workspace settings:

```json
{
  "pyglot.server.definitionRoot": "/path/to/pyglot-examples",
  "pyglot.server.path": "/path/to/pyglot-examples/target/debug/pyglot-lsp",
  "pyglot.server.manifest": "crates/pyglot-lab/languages.json"
}
```

`server.path` may be left empty to use `<definitionRoot>/target/debug/pyglot-lsp`. `server.manifest` is resolved relative to the definition root unless given as an absolute path. At startup, the client validates the selected manifest and derives `file` pattern selectors from each `languages[].extensions` and optional `csharp.extensions` entry. A new manifest extension is therefore routed without a Rust change; the LSP chooses roles from the document URI's file extension, not `languageId`, so a generic or unknown VS Code language ID is sufficient. Malformed selector-routing fields, unsafe extensions, reserved/duplicate IDs, or extension conflicts stop startup with a manifest-path diagnostic rather than registering partial selectors. This TypeScript check is limited to selector-routing fields; the Rust server remains authoritative for full manifest schema and semantic validation (including C# language-version settings).

VS Code must also activate the extension before it can read a workspace-specific manifest. `onStartupFinished` covers that case, while the existing static language activations remain useful. Dynamic selectors do not dynamically contribute language IDs, native language configurations, or grammar support. `files.associations` is an optional way to choose editor presentation for an extension, not an LSP routing prerequisite. The `.cs` selector likewise follows file extension; this client does not replace VS Code's C# implementation.

There is one language-client process and one definition root per window. The first workspace folder is the default definition root and document workspace; explicitly setting `pyglot.server.definitionRoot` to an external checkout is supported. A multi-root workspace does not select a separate manifest per folder. Changing the manifest or server settings requires reloading the window; restart the window after manifest edits so selectors and server arguments are rebuilt.

## What the server actually provides

The table reflects the capabilities advertised by `pyglot-lsp` and the behavior of its request handlers. A provider may return no result when the current source is rejected or has no corresponding structure.

| LSP service | VS Code behavior | Scope and limits |
| --- | --- | --- |
| Full text synchronization | Changes are sent to the server as complete document snapshots. | The server advertises `change: 1` (full sync); it is not an incremental parser. |
| Push diagnostics | Problems appear in the Problems panel and editor. | Generated scanner/parser diagnostics cover manifest languages; the opened grammar and lexer definitions are also checked, and the optional C# frontend reports its subset diagnostics. No LSP pull-diagnostics provider is advertised. |
| `textDocument/semanticTokens/full` | Theme-driven token coloring from the server's legend. | Full results only; no delta provider. Generic-language lexical tokens remain available on rejected source where token spans exist. C# tokens come from the Rust C# frontend. |
| `textDocument/documentSymbol` | Outline and breadcrumb structure where VS Code requests it. | Generated-language structure is withheld for rejected input; C# symbols are syntax-outline data from the configured subset, not compiler symbol resolution. |
| `textDocument/foldingRange` | Standard editor folding ranges. | Derived from accepted generated-language structure or the C# subset; not an independent indentation heuristic. |
| `textDocument/codeAction` (`refactor.rewrite`) | Quick Fix / Refactor actions when returned by the server. | C# modernization candidates only, with configured language-version gating. They are syntax-pattern candidates, not compiler-backed semantic proofs, and are not applied automatically. |
| `pyglot/csharpStatus`, `pyglot/syntaxNavigation` | No VS Code command is contributed for these methods. | Experimental server requests are not presented by this thin client. |

The server does **not** advertise hover, completion, definition/references, rename, workspace symbols, inlay hints, or semantic-token delta. This extension adds no fallback parser or language-specific analysis for those missing services.

## Native bracket behavior

The extension contributes VS Code language configurations for `.paren`, `.pyglot`, and `.lex`, including their declared bracket pairs and standard auto-closing/surrounding behavior. Bracket pair colorization and bracket matching are VS Code editor features, not LSP diagnostics or custom decorations; check the editor's `editor.bracketPairColorization.enabled` setting. JSON and C# continue to use their existing VS Code language support.

There is no TextMate grammar in this extension. The Rust semantic tokens provide language token coloring, but they do not supply a TextMate tokenizer for VS Code's bracket subsystem. On the custom languages, bracket-looking characters inside strings, comments, or lexer regular expressions may therefore be treated like ordinary bracket characters. The extension does not claim context-aware bracket coloring in those regions.

## Stdio smoke test

The smoke script launches the Rust server over stdio (by default through `cargo run`), sends `initialize` and `textDocument/didOpen`, checks the real capability response and a real generated JSON diagnostic, then requests and validates semantic-token data:

```sh
npm run smoke
```

To use a separately built server executable:

```sh
PYGLOT_LSP_BIN=target/debug/pyglot-lsp npm run smoke
```

The smoke uses an intentionally invalid JSON document to demonstrate push diagnostics; it does not modify repository fixtures.

## Build a VSIX

After `npm install`, package the extension locally with:

```sh
bash scripts/package.sh
```

The packaging script temporarily includes the canonical repository license texts and NOTICE in the VSIX. The `vscode:prepublish` hook compiles the client. `.vscodeignore` keeps the production `vscode-languageclient` dependency closure and excludes development-only packages; update that allowlist if the runtime dependency tree changes. This creates a local VSIX only and does not publish it.

## Shared server with Neovim

Both editor integrations consume the same Rust process, `crates/pyglot-lab/src/bin/lsp.rs`, and `crates/pyglot-lab/languages.json`. They therefore share parser generation, analysis, diagnostic mapping, semantic-token roles, and the LSP's advertised standard providers. No VS Code or Neovim language parser is duplicated. See the [Neovim setup and native/LSP boundaries](../neovim/README.md) for its built-in LSP and optional native backends.
