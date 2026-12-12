import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const directory = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const { selectorsFromManifest } = require(path.join(directory, "out/manifest.js"));
const extensionSource = await readFile(path.join(directory, "src/extension.ts"), "utf8");
assert.match(extensionSource, /documentSelector:\s*manifestSelectors\.selectors/);
assert.doesNotMatch(extensionSource, /documentSelector:[\s\S]*?language:/);
const current = JSON.parse(await readFile(path.resolve(directory, "../../crates/pyglot-lab/languages.json"), "utf8"));
const selectors = (manifest) => selectorsFromManifest(manifest, "fixture.json").selectors;
const patterns = (manifest) => selectors(manifest).map(({ pattern }) => pattern);
assert.deepEqual(patterns(current), ["**/*.json", "**/*.paren", "**/*.pyglot", "**/*.lex", "**/*.pgq", "**/*.cs"]);
assert.ok(selectors(current).every((selector) => selector.scheme === "file" && Object.keys(selector).sort().join(",") === "pattern,scheme"));
const matchesFilePath = (manifest, uriPath) => patterns(manifest).some((pattern) => uriPath.endsWith(pattern.slice("**/*".length)));
assert.equal(matchesFilePath(current, "/tmp/ordinary.json"), true);
assert.equal(matchesFilePath(current, "/tmp/ordinary-csharp.cs"), true);
assert.equal(matchesFilePath(current, "/tmp/structural-search.pgq"), true);
assert.equal(matchesFilePath(current, "/tmp/unlisted.unknown"), false);
assert.equal(matchesFilePath({ languages: [{ id: "custom", extensions: ["toy"] }] }, "/tmp/file.toy"), true);
assert.deepEqual(patterns({ languages: [{ id: "custom-language-association", extensions: ["json"] }] }), ["**/*.json"]);
assert.deepEqual(patterns({ ...current, csharp: null }), patterns({ ...current, csharp: undefined }));
assert.deepEqual(patterns({ languages: [{ id: "made-up-id", extensions: ["toy"] }] }), ["**/*.toy"]);
for (const [manifest, fragment] of [
  [null, "root must be an object"],
  [{}, "languages must be an array"],
  [{ languages: [{}] }, "languages[0].id"],
  [{ languages: [{ id: "x", extensions: ["*.bad"] }] }, "simple extension"],
  [{ languages: [{ id: "x", extensions: ["a/b"] }] }, "simple extension"],
  [{ languages: [{ id: "x", extensions: ["same"] }, { id: "y", extensions: ["same"] }] }, "duplicates extension"],
  [{ languages: [{ id: "x", extensions: ["same"] }], csharp: { extensions: ["same"] } }, "csharp.extensions"],
  [{ languages: [{ id: "csharp", extensions: ["cs"] }], csharp: { extensions: ["cs"] } }, "language id"],
  [{ languages: [{ id: "x", extensions: ["ok"] }], csharp: { extensions: [] } }, "csharp.extensions must be a non-empty array"],
  [{ languages: [{ id: "x", extensions: ["ok"] }, { id: "x", extensions: ["other"] }] }, "duplicates language id"]
]) assert.throws(() => patterns(manifest), new RegExp(fragment.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
console.log("manifest selector validation tests passed");
