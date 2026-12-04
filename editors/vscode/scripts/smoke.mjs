import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const extensionDirectory = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const workspaceRoot = path.resolve(extensionDirectory, "../..");
const configuredBinary = process.env.PYGLOT_LSP_BIN;
const manifestPath = process.env.PYGLOT_SMOKE_MANIFEST ?? "crates/pyglot-lab/languages.json";
const documentExtension = process.env.PYGLOT_SMOKE_EXTENSION ?? "json";
const languageId = process.env.PYGLOT_SMOKE_LANGUAGE_ID ?? "json";
const command = configuredBinary ? path.resolve(workspaceRoot, configuredBinary) : "cargo";
const args = configuredBinary
  ? ["--root", workspaceRoot, "--manifest", manifestPath]
  : [
      "run",
      "--quiet",
      "--locked",
      "-p",
      "pyglot-lab",
      "--features",
      "lsp",
      "--bin",
      "pyglot-lsp",
      "--",
      "--root",
      workspaceRoot,
      "--manifest",
      manifestPath
    ];

class LspFrames {
  constructor(stream) {
    this.stream = stream;
    this.buffer = Buffer.alloc(0);
    this.messages = [];
    this.waiters = [];
    this.failure = undefined;
    stream.on("data", (chunk) => this.receive(chunk));
    stream.on("error", (error) => this.fail(error));
    stream.on("end", () => this.fail(new Error("LSP stdout closed before the expected message")));
  }

  receive(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    while (true) {
      const separator = this.buffer.indexOf("\r\n\r\n");
      if (separator < 0) return;
      const header = this.buffer.subarray(0, separator).toString("ascii");
      const lengthHeader = header.split("\r\n").find((line) => /^content-length:/i.test(line));
      if (!lengthHeader) return this.fail(new Error(`Missing Content-Length in LSP frame: ${header}`));
      const byteLength = Number(lengthHeader.split(":", 2)[1].trim());
      const frameStart = separator + 4;
      const frameEnd = frameStart + byteLength;
      if (!Number.isSafeInteger(byteLength) || byteLength < 0) {
        return this.fail(new Error(`Invalid LSP Content-Length: ${lengthHeader}`));
      }
      if (this.buffer.length < frameEnd) return;
      let message;
      try {
        message = JSON.parse(this.buffer.subarray(frameStart, frameEnd).toString("utf8"));
      } catch (error) {
        return this.fail(error);
      }
      this.buffer = this.buffer.subarray(frameEnd);
      this.deliver(message);
    }
  }

  deliver(message) {
    const index = this.waiters.findIndex((waiter) => waiter.predicate(message));
    if (index >= 0) {
      const [waiter] = this.waiters.splice(index, 1);
      clearTimeout(waiter.timer);
      waiter.resolve(message);
    } else {
      this.messages.push(message);
    }
  }

  fail(error) {
    if (this.failure) return;
    this.failure = error;
    for (const waiter of this.waiters.splice(0)) {
      clearTimeout(waiter.timer);
      waiter.reject(error);
    }
  }

  waitFor(predicate, timeoutMs = 20_000) {
    const queued = this.messages.findIndex(predicate);
    if (queued >= 0) return Promise.resolve(this.messages.splice(queued, 1)[0]);
    if (this.failure) return Promise.reject(this.failure);
    return new Promise((resolve, reject) => {
      const waiter = {
        predicate,
        resolve,
        reject,
        timer: setTimeout(() => {
          const index = this.waiters.indexOf(waiter);
          if (index >= 0) this.waiters.splice(index, 1);
          reject(new Error("Timed out waiting for an LSP message"));
        }, timeoutMs)
      };
      this.waiters.push(waiter);
    });
  }
}

function send(child, message) {
  const body = Buffer.from(JSON.stringify(message), "utf8");
  child.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
  child.stdin.write(body);
}

const child = spawn(command, args, {
  cwd: workspaceRoot,
  stdio: ["pipe", "pipe", "inherit"]
});
const frames = new LspFrames(child.stdout);
const exited = new Promise((resolve, reject) => {
  child.once("error", reject);
  child.once("exit", (code, signal) => resolve({ code, signal }));
});

try {
  const documentUri = pathToFileURL(`/tmp/pyglot-vscode-smoke.${documentExtension}`).toString();
  send(child, {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: {
      processId: null,
      rootUri: pathToFileURL(workspaceRoot).toString(),
      capabilities: {
        general: { positionEncodings: ["utf-16"] },
        textDocument: { semanticTokens: { requests: { full: true } } }
      }
    }
  });
  const initialize = await frames.waitFor((message) => message.id === 1, 120_000);
  assert.equal(initialize.error, undefined, JSON.stringify(initialize.error));
  assert.equal(initialize.result.serverInfo.name, "pyglot-lsp");
  const capabilities = initialize.result.capabilities;
  assert.equal(capabilities.positionEncoding, "utf-16");
  assert.deepEqual(capabilities.textDocumentSync, { openClose: true, change: 1 });
  assert.equal(capabilities.documentSymbolProvider, true);
  assert.equal(capabilities.foldingRangeProvider, true);
  assert.equal(capabilities.semanticTokensProvider.full, true);
  assert.ok(capabilities.codeActionProvider.codeActionKinds.includes("refactor.rewrite"));

  send(child, { jsonrpc: "2.0", method: "initialized", params: {} });
  send(child, {
    jsonrpc: "2.0",
    method: "textDocument/didOpen",
    params: {
      textDocument: {
        uri: documentUri,
        languageId,
        version: 1,
        text: '{"x": }'
      }
    }
  });
  const published = await frames.waitFor(
    (message) => message.method === "textDocument/publishDiagnostics" && message.params.uri === documentUri
  );
  const diagnostic = published.params.diagnostics.find(
    (item) => item.source === "Pyglot generated analysis" && item.code === "unexpected_token"
  );
  assert.ok(diagnostic, JSON.stringify(published.params.diagnostics));

  send(child, {
    jsonrpc: "2.0",
    id: 2,
    method: "textDocument/semanticTokens/full",
    params: { textDocument: { uri: documentUri } }
  });
  const tokens = await frames.waitFor((message) => message.id === 2);
  assert.equal(tokens.error, undefined, JSON.stringify(tokens.error));
  assert.ok(Array.isArray(tokens.result.data));
  assert.ok(tokens.result.data.length >= 5 && tokens.result.data.length % 5 === 0);

  send(child, { jsonrpc: "2.0", id: 3, method: "shutdown", params: null });
  await frames.waitFor((message) => message.id === 3);
  send(child, { jsonrpc: "2.0", method: "exit", params: null });
  child.stdin.end();
  const result = await exited;
  assert.equal(result.code, 0, `pyglot-lsp exited with ${JSON.stringify(result)}`);
  console.log(
    `pyglot-lsp stdio smoke passed: negotiated ${capabilities.positionEncoding}, ` +
      `advertised full semantic tokens/document symbols/folding and refactor.rewrite, ` +
      `published ${published.params.diagnostics.length} real JSON diagnostic(s), ` +
      `returned ${tokens.result.data.length / 5} semantic token(s).`
  );
} catch (error) {
  child.kill();
  throw error;
}
