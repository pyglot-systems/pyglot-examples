import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { spawn } from "node:child_process";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const extensionDirectory = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repositoryRoot = path.resolve(extensionDirectory, "../..");
const manifest = JSON.parse(await readFile(path.join(repositoryRoot, "crates/pyglot-lab/languages.json"), "utf8"));
manifest.languages[0].id = "made-up-language-id";
manifest.languages[0].extensions = ["toy"];
const temporaryDirectory = await mkdtemp(path.join(os.tmpdir(), "pyglot-custom-manifest-"));
const manifestPath = path.join(temporaryDirectory, "languages.json");
try {
  await writeFile(manifestPath, JSON.stringify(manifest));
  const child = spawn(process.execPath, [path.join(extensionDirectory, "scripts/smoke.mjs")], {
    cwd: repositoryRoot,
    stdio: "inherit",
    env: {
      ...process.env,
      PYGLOT_SMOKE_MANIFEST: manifestPath,
      PYGLOT_SMOKE_EXTENSION: "toy",
      PYGLOT_SMOKE_LANGUAGE_ID: "plaintext"
    }
  });
  const result = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code, signal) => resolve({ code, signal }));
  });
  assert.equal(result.code, 0, `custom-manifest smoke exited with ${JSON.stringify(result)}`);
  console.log("custom manifest .toy / plaintext languageId stdio smoke passed");
} finally {
  await rm(temporaryDirectory, { recursive: true, force: true });
}
