using System.Diagnostics;
using System.Text.Json;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace Pyglot.RoslynAdapter;

internal sealed record CoordinateSpan(string Coordinate, long Start, long End);
internal sealed record CompilerDiagnostic(
    string Id,
    string Severity,
    string Message,
    CoordinateSpan GeneratedSyntaxSpan,
    CoordinateSpan? PyglotSourceSpan);
internal sealed record SemanticModelSnapshot(string MainReturnType, string ExpressionType);
internal sealed record CompilerResponse(
    string FrontendParseStatus,
    string Status,
    bool RoslynSyntaxValid,
    bool CompilationSucceeded,
    bool EmitSucceeded,
    SemanticModelSnapshot? SemanticModel,
    int? ExecutionExitCode,
    string? ExecutionStandardOutput,
    string? ExecutionStandardError,
    CompilerDiagnostic[] SyntaxDiagnostics,
    CompilerDiagnostic[] CompilerDiagnostics);

internal static class RoslynCompiler
{
    private const string SourceAnnotationKind = "pyglot-source-span";
    private static readonly JsonSerializerOptions JsonOptions = new() { PropertyNamingPolicy = JsonNamingPolicy.CamelCase };

    public static CompilerResponse CompileAndExecute(ProgramInput input)
    {
        var built = BuildSyntax(input);
        var syntaxTree = CSharpSyntaxTree.Create(
            built.CompilationUnit,
            new CSharpParseOptions(LanguageVersion.CSharp12),
            path: "PyglotGenerated.cs");
        var syntaxRoot = syntaxTree.GetRoot();
        var syntaxDiagnostics = syntaxTree.GetDiagnostics().ToArray();
        if (syntaxDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error))
        {
            return new CompilerResponse(
                "AcceptedSubset",
                "syntax-diagnostics",
                RoslynSyntaxValid: false,
                CompilationSucceeded: false,
                EmitSucceeded: false,
                SemanticModel: null,
                ExecutionExitCode: null,
                ExecutionStandardOutput: null,
                ExecutionStandardError: null,
                syntaxDiagnostics.Select(diagnostic => ToCompilerDiagnostic(diagnostic, syntaxRoot)).ToArray(),
                Array.Empty<CompilerDiagnostic>());
        }

        var references = GetPlatformReferences();
        var compilation = CSharpCompilation.Create(
            assemblyName: "PyglotGeneratedMain",
            syntaxTrees: new[] { syntaxTree },
            references: references,
            options: new CSharpCompilationOptions(
                OutputKind.ConsoleApplication,
                optimizationLevel: OptimizationLevel.Release,
                deterministic: true));
        var semanticModel = compilation.GetSemanticModel(syntaxTree);
        var method = FindAnnotatedNode<MethodDeclarationSyntax>(syntaxRoot, "method", built.MethodSpan);
        var returnExpression = FindAnnotatedNode<ExpressionSyntax>(syntaxRoot, "expression", built.ReturnExpressionSpan);
        var methodSymbol = semanticModel.GetDeclaredSymbol(method)
            ?? throw new InvalidOperationException("Roslyn did not bind the generated Main declaration.");
        var expressionType = semanticModel.GetTypeInfo(returnExpression).Type?.ToDisplayString()
            ?? "<no-type>";
        var semanticSnapshot = new SemanticModelSnapshot(
            methodSymbol.ReturnType.ToDisplayString(),
            expressionType);
        var compilerDiagnostics = compilation.GetDiagnostics().ToArray();
        if (compilerDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error))
        {
            return new CompilerResponse(
                "AcceptedSubset",
                "compilation-diagnostics",
                RoslynSyntaxValid: true,
                CompilationSucceeded: false,
                EmitSucceeded: false,
                semanticSnapshot,
                ExecutionExitCode: null,
                ExecutionStandardOutput: null,
                ExecutionStandardError: null,
                Array.Empty<CompilerDiagnostic>(),
                compilerDiagnostics.Select(diagnostic => ToCompilerDiagnostic(diagnostic, syntaxRoot)).ToArray());
        }

        using var peStream = new MemoryStream();
        var emitResult = compilation.Emit(peStream);
        if (!emitResult.Success)
        {
            return new CompilerResponse(
                "AcceptedSubset",
                "emit-diagnostics",
                RoslynSyntaxValid: true,
                CompilationSucceeded: true,
                EmitSucceeded: false,
                semanticSnapshot,
                ExecutionExitCode: null,
                ExecutionStandardOutput: null,
                ExecutionStandardError: null,
                Array.Empty<CompilerDiagnostic>(),
                emitResult.Diagnostics.Select(diagnostic => ToCompilerDiagnostic(diagnostic, syntaxRoot)).ToArray());
        }

        var execution = ExecuteEmittedAssembly(peStream.ToArray());
        return new CompilerResponse(
            "AcceptedSubset",
            "emitted",
            RoslynSyntaxValid: true,
            CompilationSucceeded: true,
            EmitSucceeded: true,
            semanticSnapshot,
            execution.ExitCode,
            execution.StandardOutput,
            execution.StandardError,
            Array.Empty<CompilerDiagnostic>(),
            Array.Empty<CompilerDiagnostic>());
    }

    public static string ToJson(CompilerResponse response) => JsonSerializer.Serialize(response, JsonOptions);

    private static BuiltSyntax BuildSyntax(ProgramInput input)
    {
        var returnExpression = BuildExpression(input.Expression);
        var returnStatement = Annotate(
            SyntaxFactory.ReturnStatement(returnExpression),
            "return-statement",
            input.ReturnStatementSpan);
        var returnType = Annotate(
            SyntaxFactory.PredefinedType(SyntaxFactory.Token(SyntaxKind.IntKeyword)),
            "return-type",
            input.ReturnTypeSpan);
        var methodModifiers = SyntaxFactory.TokenList(input.MethodModifiers.Select(modifier => modifier switch
        {
            "public" => SyntaxFactory.Token(SyntaxKind.PublicKeyword),
            "static" => SyntaxFactory.Token(SyntaxKind.StaticKeyword),
            _ => throw new InvalidDataException($"Unsupported method modifier {modifier:?}."),
        }));
        var method = SyntaxFactory.MethodDeclaration(returnType, input.MethodName)
            .WithModifiers(methodModifiers)
            .WithParameterList(SyntaxFactory.ParameterList())
            .WithBody(SyntaxFactory.Block(returnStatement));
        method = Annotate(method, "method", input.MethodSpan);

        var classDeclaration = SyntaxFactory.ClassDeclaration(input.ClassName)
            .WithMembers(SyntaxFactory.SingletonList<MemberDeclarationSyntax>(method));
        classDeclaration = Annotate(classDeclaration, "class", input.ClassSpan);
        var compilationUnit = SyntaxFactory.CompilationUnit()
            .WithMembers(SyntaxFactory.SingletonList<MemberDeclarationSyntax>(classDeclaration));
        return new BuiltSyntax(compilationUnit, input.MethodSpan, input.Expression.SourceSpan);
    }

    private static ExpressionSyntax BuildExpression(ExpressionInput expression)
    {
        ExpressionSyntax node = expression switch
        {
            IntegerInput integer => SyntaxFactory.LiteralExpression(
                SyntaxKind.NumericLiteralExpression,
                SyntaxFactory.Literal(integer.Value)),
            BooleanInput boolean => SyntaxFactory.LiteralExpression(
                boolean.Value ? SyntaxKind.TrueLiteralExpression : SyntaxKind.FalseLiteralExpression),
            AddInput add => SyntaxFactory.BinaryExpression(
                SyntaxKind.AddExpression,
                BuildExpression(add.Left),
                SyntaxFactory.Token(SyntaxKind.PlusToken),
                BuildExpression(add.Right)),
            MultiplyInput multiply => SyntaxFactory.BinaryExpression(
                SyntaxKind.MultiplyExpression,
                BuildExpression(multiply.Left),
                SyntaxFactory.Token(SyntaxKind.AsteriskToken),
                BuildExpression(multiply.Right)),
            _ => throw new InvalidDataException($"Unsupported typed expression {expression.GetType().Name}."),
        };
        return Annotate(node, "expression", expression.SourceSpan);
    }

    private static T Annotate<T>(T node, string role, SourceSpan span) where T : SyntaxNode =>
        (T)node.WithAdditionalAnnotations(new SyntaxAnnotation(
            SourceAnnotationKind,
            $"{role}|{span.Start}|{span.End}"));

    private static IReadOnlyList<MetadataReference> GetPlatformReferences()
    {
        var paths = (AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES") as string)
            ?.Split(Path.PathSeparator, StringSplitOptions.RemoveEmptyEntries)
            ?? throw new InvalidOperationException("The runtime did not expose trusted platform assemblies.");
        return paths
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .Select(path => MetadataReference.CreateFromFile(path))
            .ToArray();
    }

    private static T FindAnnotatedNode<T>(SyntaxNode root, string role, SourceSpan span) where T : SyntaxNode
    {
        var expectedData = $"{role}|{span.Start}|{span.End}";
        return root.DescendantNodesAndSelf()
            .OfType<T>()
            .Single(node => node.GetAnnotations(SourceAnnotationKind)
                .Any(annotation => annotation.Data == expectedData));
    }

    private static CompilerDiagnostic ToCompilerDiagnostic(Diagnostic diagnostic, SyntaxNode root)
    {
        var generatedSpan = diagnostic.Location.IsInSource
            ? diagnostic.Location.SourceSpan
            : default;
        return new CompilerDiagnostic(
            diagnostic.Id,
            diagnostic.Severity.ToString(),
            diagnostic.GetMessage(System.Globalization.CultureInfo.InvariantCulture),
            new CoordinateSpan("utf16-generated-syntax", generatedSpan.Start, generatedSpan.End),
            FindPyglotOrigin(root, generatedSpan));
    }

    private static CoordinateSpan? FindPyglotOrigin(SyntaxNode root, Microsoft.CodeAnalysis.Text.TextSpan diagnosticSpan)
    {
        var candidates = root.DescendantNodesAndSelf()
            .SelectMany(node => node.GetAnnotations(SourceAnnotationKind)
                .Select(annotation => (Node: node, Data: annotation.Data)))
            .Where(candidate => candidate.Data is not null &&
                (candidate.Node.Span.IntersectsWith(diagnosticSpan) ||
                 (diagnosticSpan.Length == 0 && candidate.Node.Span.Contains(diagnosticSpan.Start))))
            .OrderBy(candidate => candidate.Node.Span.Length);
        foreach (var candidate in candidates)
        {
            var parts = candidate.Data!.Split('|');
            if (parts.Length == 3 &&
                long.TryParse(parts[1], out var start) &&
                long.TryParse(parts[2], out var end))
            {
                return new CoordinateSpan("utf8-byte", start, end);
            }
        }
        return null;
    }

    private static ExecutionResult ExecuteEmittedAssembly(byte[] assemblyBytes)
    {
        var directory = Path.Combine(Path.GetTempPath(), $"pyglot-roslyn-{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        try
        {
            var assemblyPath = Path.Combine(directory, "GeneratedMain.dll");
            File.WriteAllBytes(assemblyPath, assemblyBytes);
            File.WriteAllText(
                Path.Combine(directory, "GeneratedMain.runtimeconfig.json"),
                "{\"runtimeOptions\":{\"tfm\":\"net9.0\",\"framework\":{\"name\":\"Microsoft.NETCore.App\",\"version\":\"9.0.0\"}}}");
            var startInfo = new ProcessStartInfo("dotnet")
            {
                UseShellExecute = false,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                CreateNoWindow = true,
                WorkingDirectory = directory,
            };
            startInfo.ArgumentList.Add(assemblyPath);
            using var process = Process.Start(startInfo)
                ?? throw new InvalidOperationException("Could not start the generated .NET executable.");
            var standardOutput = process.StandardOutput.ReadToEnd();
            var standardError = process.StandardError.ReadToEnd();
            process.WaitForExit();
            return new ExecutionResult(process.ExitCode, standardOutput, standardError);
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }
    }

    private sealed record BuiltSyntax(
        CompilationUnitSyntax CompilationUnit,
        SourceSpan MethodSpan,
        SourceSpan ReturnExpressionSpan);

    private sealed record ExecutionResult(int ExitCode, string StandardOutput, string StandardError);
}
