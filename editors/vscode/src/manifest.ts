import type { DocumentSelector } from "vscode-languageclient";

export interface ManifestSelectors {
  languageIds: string[];
  selectors: DocumentSelector;
}

/** Validate manifest routing fields and produce VS Code file-pattern selectors. */
export function selectorsFromManifest(value: unknown, manifestPath: string): ManifestSelectors {
  const fail = (where: string, detail: string): never => {
    throw new Error(`Invalid Pyglot language manifest ${manifestPath}: ${where} ${detail}`);
  };
  if (!isRecord(value)) fail("root", "must be an object");
  const root = value as Record<string, unknown>;
  if (!Array.isArray(root.languages)) fail("languages", "must be an array");
  const seenIds = new Set<string>();
  const seenExtensions = new Set<string>();
  const languageIds: string[] = [];
  const patterns: string[] = [];
  const addExtensions = (extensions: unknown, where: string): void => {
    if (!Array.isArray(extensions) || extensions.length === 0) fail(where, "must be a non-empty array of simple extensions");
    const extensionList = extensions as unknown[];
    for (let index = 0; index < extensionList.length; index += 1) {
      const extension = extensionList[index];
      if (typeof extension !== "string" || !/^[A-Za-z0-9_-]+$/.test(extension)) {
        fail(`${where}[${index}]`, "must be a simple extension without a leading dot, path, or glob characters");
      }
      const safeExtension = extension as string;
      if (seenExtensions.has(safeExtension)) fail(`${where}[${index}]`, `duplicates extension '${safeExtension}'`);
      seenExtensions.add(safeExtension);
      patterns.push(`**/*.${safeExtension}`);
    }
  };
  const hasCsharpConfig = root.csharp !== undefined && root.csharp !== null;
  (root.languages as unknown[]).forEach((language: unknown, index: number) => {
    const where = `languages[${index}]`;
    if (!isRecord(language)) fail(where, "must be an object");
    const item = language as Record<string, unknown>;
    if (typeof item.id !== "string" || item.id.trim() === "") fail(`${where}.id`, "must be a non-empty string");
    const id = item.id as string;
    if (id === "csharp" && hasCsharpConfig) fail(`${where}.id`, 'language id "csharp" is reserved when csharp configuration is present');
    if (seenIds.has(id)) fail(`${where}.id`, `duplicates language id '${id}'`);
    seenIds.add(id);
    languageIds.push(id);
    addExtensions(item.extensions, `${where}.extensions`);
  });
  if (hasCsharpConfig) {
    if (!isRecord(root.csharp)) fail("csharp", "must be an object when present");
    addExtensions((root.csharp as Record<string, unknown>).extensions, "csharp.extensions");
  }
  return { languageIds, selectors: patterns.map((pattern) => ({ scheme: "file", pattern })) };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
