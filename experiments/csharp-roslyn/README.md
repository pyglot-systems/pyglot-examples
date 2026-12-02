# Roslyn compile/emit/execute adapter

A fail-closed .NET consumer for the shared C# frontend. The Rust
[`csharp-roslyn-bridge`](bridge/) projects an `AcceptedSubset` frontend report
into a strict JSON protocol (exact property sets, unknown kinds fail closed,
depth and span-containment limits), and the version-pinned .NET 9 console
(`Microsoft.CodeAnalysis.CSharp` 4.8.0, locked package graph) builds the typed
C# tree via `SyntaxFactory` from that projection — without re-parsing the
source — then runs the Roslyn pipeline stages with distinct statuses:

- `syntax-diagnostics` — tree-level Roslyn syntax diagnostics;
- `compilation-diagnostics` — compiler diagnostics, e.g. `CS0029`, mapped back
  to the Pyglot UTF-8-byte source span while generated-tree diagnostics keep a
  `utf16-generated-syntax` coordinate domain;
- `emit-diagnostics` — emission errors;
- `emitted` — actual execution of the emitted assembly (exit code, stdout,
  stderr).

The experiment is a bounded demo, not a C# implementation: the projection
accepts exactly one class / one method / one return with integer/bool literals
and `+`/`*` expressions. Unsupported-but-parseable forms fail closed before any
Roslyn input is emitted. Observed pinned-4.8.0 behavior: `CSharpSyntaxTree`
does not re-validate typed-tree shape at the tree level, so a structurally
invalid generated tree is caught at the compilation stage (an error, e.g.
`CS5001`, before any emit).

## Self-test

```sh
cd experiments/csharp-roslyn/dotnet
dotnet restore --locked-mode
dotnet run --no-restore -- --self-test
```

The self-test asserts the observed behavior: a valid arithmetic `Main`
(`2 + 3 * 4`) compiles, emits, and executes with exit code 14; a bool-to-int
return reaches compilation diagnostics with the `CS0029` diagnostic mapped back
to the source byte span (50..54); unknown expression kinds and wrong
source-coordinate systems fail closed in the protocol; a structurally invalid
typed tree produces no tree-level diagnostic and fails at the compilation stage
before emit.

## End to end

```sh
cd experiments/csharp-roslyn/bridge
cargo run --locked -- ../fixtures/main-return.cs
# ... prints the strict projection JSON; pipe it into the adapter:
cargo run --locked -- ../fixtures/main-return.cs | \
  (cd ../dotnet && dotnet run --no-restore --)
```

`semantic-error.cs` reaches `compilation-diagnostics` with the `CS0029` source
mapping; `unsupported-expression.cs` fails closed in the bridge before any
generation.

## Restore note

`packages.lock.json` pins the graph and `RestoreLockedMode` is enabled in the
project. On a machine whose global NuGet cache directories are read-only, a
plain `dotnet restore` fails with ordinary `Read-only file system` errors; pin
the caches to the experiment with `DOTNET_CLI_HOME`, `NUGET_PACKAGES`, and
`NUGET_HTTP_CACHE_PATH` (the `.dotnet-home`, `.nuget`, and `bin`/`obj`
directories are git-ignored local state, not deliverables). A fresh cache
requires NuGet package access.
