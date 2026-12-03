import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";
import { LanguageClient, LanguageClientOptions, ServerOptions } from "vscode-languageclient/node";
import { selectorsFromManifest } from "./manifest";

const DEFAULT_MANIFEST = "crates/pyglot-lab/languages.json";
const SERVER_BUILD_HINT = "cargo build --locked -p pyglot-lab --features lsp --bin pyglot-lsp";

let client: LanguageClient | undefined;

/**
 * Start the existing Rust LSP for the example workspace. The extension only
 * binds VS Code documents to LSP; scanning, parsing, diagnostics and semantic
 * token classification remain owned by pyglot-lsp.
 */
export async function activate(context: vscode.ExtensionContext): Promise<void> {
  const settings = vscode.workspace.getConfiguration("pyglot.server");
  const workspaceRoot = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  const configuredRoot = settings.get<string>("definitionRoot", "").trim();
  if (!workspaceRoot && !configuredRoot) {
    // Language activation can happen for ordinary JSON/C# files outside this
    // project; without a source-definition root there is no server to start.
    return;
  }

  const rootBase = workspaceRoot ?? process.cwd();
  const definitionRoot = path.resolve(rootBase, configuredRoot || rootBase);
  const manifestSetting = settings.get<string>("manifest", DEFAULT_MANIFEST).trim() || DEFAULT_MANIFEST;
  const manifest = path.isAbsolute(manifestSetting)
    ? manifestSetting
    : path.resolve(definitionRoot, manifestSetting);
  const configuredServer = settings.get<string>("path", "").trim();
  const executableName = process.platform === "win32" ? "pyglot-lsp.exe" : "pyglot-lsp";
  const serverPath = configuredServer
    ? path.resolve(definitionRoot, configuredServer)
    : path.join(definitionRoot, "target", "debug", executableName);

  if (!fs.existsSync(manifest)) {
    const explicitlyConfigured = Boolean(configuredRoot || configuredServer || manifestSetting !== DEFAULT_MANIFEST);
    if (!explicitlyConfigured) return;
    await vscode.window.showErrorMessage(`Pyglot language manifest not found: ${manifest}`);
    return;
  }
  if (!fs.existsSync(serverPath)) {
    await vscode.window.showErrorMessage(
      `Pyglot LSP executable not found: ${serverPath}. Build it with: ${SERVER_BUILD_HINT}`
    );
    return;
  }

  let manifestSelectors;
  try {
    manifestSelectors = selectorsFromManifest(JSON.parse(fs.readFileSync(manifest, "utf8")) as unknown, manifest);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    await vscode.window.showErrorMessage(detail.startsWith("Invalid Pyglot") ? detail : `Cannot read Pyglot language manifest ${manifest}: ${detail}`);
    return;
  }

  const serverOptions: ServerOptions = {
    run: {
      command: serverPath,
      args: ["--root", definitionRoot, "--manifest", manifest],
      options: { cwd: definitionRoot }
    },
    debug: {
      command: serverPath,
      args: ["--root", definitionRoot, "--manifest", manifest],
      options: { cwd: definitionRoot }
    }
  };
  const clientOptions: LanguageClientOptions = {
    // Dynamic selectors mirror the server's URI-extension routing; they are
    // independent of VS Code's languageId and static language contributions.
    documentSelector: [
      { scheme: "file", language: "json" },
      { scheme: "file", language: "parentheses" },
      { scheme: "file", language: "pyglot-grammar" },
      { scheme: "file", language: "pyglot-lexer" },
      ...manifestSelectors.selectors
    ],
    outputChannelName: "Pyglot Language Server"
  };

  client = new LanguageClient("pyglot-lsp", "Pyglot Language Server", serverOptions, clientOptions);
  context.subscriptions.push(client);
  await client.start();
}

export async function deactivate(): Promise<void> {
  const runningClient = client;
  client = undefined;
  await runningClient?.stop();
}
