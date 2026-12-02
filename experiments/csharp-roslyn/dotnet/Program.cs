using System.Text.Json;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Pyglot.RoslynAdapter;

internal static class Program
{
    private static readonly string MainInput = """
        {"schemaVersion":1,"frontendParseStatus":"AcceptedSubset","sourceCoordinate":"utf8-byte","class":{"name":"Program","nameSourceSpan":{"coordinate":"utf8-byte","start":6,"end":13},"sourceSpan":{"coordinate":"utf8-byte","start":0,"end":84}},"method":{"name":"Main","returnType":"int","modifiers":["public","static"],"sourceSpan":{"coordinate":"utf8-byte","start":30,"end":82},"returnTypeSpan":{"coordinate":"utf8-byte","start":34,"end":37},"returnStatementSpan":{"coordinate":"utf8-byte","start":59,"end":76}},"expression":{"kind":"add","left":{"kind":"integer","value":2,"sourceSpan":{"coordinate":"utf8-byte","start":66,"end":67}},"right":{"kind":"multiply","left":{"kind":"integer","value":3,"sourceSpan":{"coordinate":"utf8-byte","start":70,"end":71}},"right":{"kind":"integer","value":4,"sourceSpan":{"coordinate":"utf8-byte","start":74,"end":75}},"sourceSpan":{"coordinate":"utf8-byte","start":70,"end":75}},"sourceSpan":{"coordinate":"utf8-byte","start":66,"end":75}}}
        """;

    private static readonly string SemanticErrorInput = """
        {"schemaVersion":1,"frontendParseStatus":"AcceptedSubset","sourceCoordinate":"utf8-byte","class":{"name":"Program","nameSourceSpan":{"coordinate":"utf8-byte","start":6,"end":13},"sourceSpan":{"coordinate":"utf8-byte","start":0,"end":80}},"method":{"name":"Main","returnType":"int","modifiers":["public","static"],"sourceSpan":{"coordinate":"utf8-byte","start":30,"end":75},"returnTypeSpan":{"coordinate":"utf8-byte","start":34,"end":37},"returnStatementSpan":{"coordinate":"utf8-byte","start":43,"end":58}},"expression":{"kind":"boolean","value":true,"sourceSpan":{"coordinate":"utf8-byte","start":50,"end":54}}}
        """;

    public static int Main(string[] args)
    {
        if (args.Length == 1 && args[0] == "--self-test")
        {
            return RunSelfTests();
        }
        if (args.Length != 0)
        {
            Console.Error.WriteLine("Usage: csharp-roslyn-adapter [--self-test] < adapter-input.json");
            return 2;
        }

        try
        {
            var input = AdapterProtocol.Parse(Console.In.ReadToEnd());
            var response = RoslynCompiler.CompileAndExecute(input);
            Console.WriteLine(RoslynCompiler.ToJson(response));
            return 0;
        }
        catch (Exception error) when (error is JsonException or InvalidDataException or InvalidOperationException)
        {
            Console.Error.WriteLine($"Roslyn adapter rejected input: {error.Message}");
            return 2;
        }
    }

    private static int RunSelfTests()
    {
        try
        {
            var success = RoslynCompiler.CompileAndExecute(AdapterProtocol.Parse(MainInput));
            Require(success.Status == "emitted", "valid Main compiles and emits");
            Require(success.RoslynSyntaxValid, "valid Main has no Roslyn syntax diagnostics");
            Require(success.EmitSucceeded, "valid Main emits an executable");
            Require(success.ExecutionExitCode == 14, "generated executable exits with 14");

            var semanticError = RoslynCompiler.CompileAndExecute(AdapterProtocol.Parse(SemanticErrorInput));
            Require(semanticError.Status == "compilation-diagnostics", "type error reaches compiler diagnostics");
            Require(semanticError.RoslynSyntaxValid, "semantic-error input is syntactically valid");
            Require(!semanticError.EmitSucceeded, "semantic errors do not emit or execute");
            var conversionDiagnostic = semanticError.CompilerDiagnostics.SingleOrDefault(diagnostic => diagnostic.Id == "CS0029")
                ?? throw new InvalidOperationException("bool-to-int return did not produce CS0029.");
            Require(conversionDiagnostic.PyglotSourceSpan is { Coordinate: "utf8-byte", Start: 50, End: 54 },
                "compiler diagnostic maps back to its Pyglot byte span");
            Require(conversionDiagnostic.GeneratedSyntaxSpan.Coordinate == "utf16-generated-syntax",
                "Roslyn generated-tree diagnostics retain their own UTF-16 coordinate domain");

            var unsupported = MainInput.Replace("\"kind\":\"integer\"", "\"kind\":\"identifier\"", StringComparison.Ordinal);
            RequireThrows<InvalidDataException>(() => AdapterProtocol.Parse(unsupported),
                "unknown expression kinds fail closed");
            RequireThrows<InvalidDataException>(() => AdapterProtocol.Parse(MainInput.Replace(
                "\"sourceCoordinate\":\"utf8-byte\"", "\"sourceCoordinate\":\"utf16\"", StringComparison.Ordinal)),
                "wrong source-coordinate systems fail closed");

            // Observed Roslyn 4.8.0 behavior: a typed tree with an invalid shape
            // (missing close-brace token, whether default-empty or MissingToken)
            // produces no tree-level syntax diagnostic; CSharpSyntaxTree does not
            // re-validate grammar shape. The hard fail-closed boundary for such
            // shapes is therefore the compilation stage, which reports an error
            // (CS5001: no suitable Main) before any emit.
            var malformedSyntax = SyntaxFactory.CompilationUnit().WithMembers(
                SyntaxFactory.SingletonList<Microsoft.CodeAnalysis.CSharp.Syntax.MemberDeclarationSyntax>(
                    SyntaxFactory.ClassDeclaration("MissingBrace")
                        .WithOpenBraceToken(SyntaxFactory.Token(SyntaxKind.OpenBraceToken))
                        .WithCloseBraceToken(default)));
            var malformedTree = CSharpSyntaxTree.Create(malformedSyntax, new CSharpParseOptions(LanguageVersion.CSharp12));
            Require(!malformedTree.GetDiagnostics().Any(diagnostic => diagnostic.Severity == Microsoft.CodeAnalysis.DiagnosticSeverity.Error),
                "Roslyn typed trees do not re-validate grammar shape at the tree level (observed 4.8.0)");
            var malformedCompilation = CSharpCompilation.Create(
                "PyglotProbe",
                new[] { malformedTree },
                (AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES") as string)!
                    .Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries)
                    .Distinct(StringComparer.OrdinalIgnoreCase)
                    .Select(path => Microsoft.CodeAnalysis.MetadataReference.CreateFromFile(path))
                    .ToArray(),
                new CSharpCompilationOptions(Microsoft.CodeAnalysis.OutputKind.ConsoleApplication));
            Require(malformedCompilation.GetDiagnostics().Any(diagnostic => diagnostic.Severity == Microsoft.CodeAnalysis.DiagnosticSeverity.Error),
                "compilation reports a structurally invalid generated tree before emit (fail closed)");

            Console.WriteLine("self-test: PASS (emit/execute exit 14; CS0029 with source mapping; protocol fail-closed; compilation-stage fail-closed for invalid typed shapes)");
            return 0;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"self-test: FAIL: {error.Message}");
            return 1;
        }
    }

    private static void Require(bool condition, string description)
    {
        if (!condition)
        {
            throw new InvalidOperationException($"Assertion failed: {description}");
        }
    }

    private static void RequireThrows<TException>(Action action, string description) where TException : Exception
    {
        try
        {
            action();
        }
        catch (TException)
        {
            return;
        }
        throw new InvalidOperationException($"Assertion failed: {description}");
    }
}
