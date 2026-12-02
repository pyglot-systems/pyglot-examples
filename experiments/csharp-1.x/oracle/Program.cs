using System.Globalization;
using System.Text;
using System.Text.Json;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Text;

if (args.Length is < 1 or > 2)
{
    Console.Error.WriteLine("usage: CSharp1Oracle <source.cs> [LanguageVersion]");
    return 2;
}

var languageVersion = LanguageVersion.CSharp1;
if (args.Length == 2 &&
    (!Enum.TryParse(args[1], ignoreCase: true, out languageVersion) ||
     !Enum.IsDefined(typeof(LanguageVersion), languageVersion)))
{
    Console.Error.WriteLine($"unknown language version: {args[1]}");
    return 2;
}

CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
CultureInfo.CurrentUICulture = CultureInfo.InvariantCulture;

var path = Path.GetFullPath(args[0]);
var source = File.ReadAllText(path, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false, throwOnInvalidBytes: true));
var options = new CSharpParseOptions(
    languageVersion: languageVersion,
    documentationMode: DocumentationMode.Parse,
    kind: SourceCodeKind.Regular);
var tree = CSharpSyntaxTree.ParseText(SourceText.From(source, Encoding.UTF8), options, path);
var parseDiagnostics = tree.GetDiagnostics()
    .OrderBy(diagnostic => diagnostic.Location.SourceSpan.Start)
    .ThenBy(diagnostic => diagnostic.Id)
    .ToArray();

// ParseTree diagnostics can include malformed syntax or language-version gates.
// A compilation adds binding/compiler diagnostics; keep the two API channels distinct.
var trustedAssemblies = (string?)AppContext.GetData("TRUSTED_PLATFORM_ASSEMBLIES");
if (trustedAssemblies is null)
{
    throw new InvalidOperationException("runtime did not provide trusted platform assemblies");
}
var references = trustedAssemblies
    .Split(Path.PathSeparator)
    .Select(referencePath => MetadataReference.CreateFromFile(referencePath))
    .ToArray();
var compilation = CSharpCompilation.Create(
    "CSharp1Oracle",
    new[] { tree },
    references,
    new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
var compilationDiagnostics = compilation.GetDiagnostics()
    .OrderBy(diagnostic => diagnostic.Location.SourceSpan.Start)
    .ThenBy(diagnostic => diagnostic.Id)
    .ToArray();
var parseKeys = parseDiagnostics
    .Select(diagnostic => $"{diagnostic.Id}|{diagnostic.Severity}|{diagnostic.Location.SourceSpan.Start}|{diagnostic.Location.SourceSpan.End}")
    .ToHashSet(StringComparer.Ordinal);
var compilerOnlyDiagnostics = compilationDiagnostics
    .Where(diagnostic => !parseKeys.Contains($"{diagnostic.Id}|{diagnostic.Severity}|{diagnostic.Location.SourceSpan.Start}|{diagnostic.Location.SourceSpan.End}"))
    .ToArray();

// The pinned 2.3.0 Roslyn package uses CS8022 for the tested language-version gates.
// Keep classification ID-based; raw API results preserve any unrecognized diagnostics.
static bool IsLanguageVersionDiagnostic(Diagnostic diagnostic) => diagnostic.Id == "CS8022";

static object AsRecord(Diagnostic diagnostic) => new
{
    id = diagnostic.Id,
    severity = diagnostic.Severity.ToString(),
    message = diagnostic.GetMessage(),
    utf16Start = diagnostic.Location.IsInSource ? diagnostic.Location.SourceSpan.Start : (int?)null,
    utf16End = diagnostic.Location.IsInSource ? diagnostic.Location.SourceSpan.End : (int?)null
};

var syntaxDiagnostics = parseDiagnostics.Where(diagnostic => !IsLanguageVersionDiagnostic(diagnostic)).ToArray();
var languageVersionDiagnostics = parseDiagnostics
    .Concat(compilerOnlyDiagnostics)
    .Where(IsLanguageVersionDiagnostic)
    .GroupBy(diagnostic => $"{diagnostic.Id}|{diagnostic.Severity}|{diagnostic.Location.SourceSpan.Start}|{diagnostic.Location.SourceSpan.End}")
    .Select(group => group.First())
    .ToArray();
var otherCompilerDiagnostics = compilerOnlyDiagnostics
    .Where(diagnostic => !IsLanguageVersionDiagnostic(diagnostic))
    .ToArray();

Console.WriteLine(JsonSerializer.Serialize(new
{
    oracle = "Microsoft.CodeAnalysis.CSharp",
    packageVersion = "2.3.0",
    parserAssemblyVersion = typeof(CSharpSyntaxTree).Assembly.GetName().Version?.ToString(),
    languageVersion = options.LanguageVersion.ToString(),
    languageVersionEnumValues = Enum.GetNames<LanguageVersion>(),
    sourceKind = options.Kind.ToString(),
    hasSyntaxErrors = syntaxDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error),
    hasLanguageVersionErrors = languageVersionDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error),
    hasOtherCompilerErrors = otherCompilerDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error),
    parseTreeDiagnostics = parseDiagnostics.Select(AsRecord),
    rawCompilationDiagnostics = compilationDiagnostics.Select(AsRecord),
    syntaxDiagnostics = syntaxDiagnostics.Select(AsRecord),
    languageVersionDiagnostics = languageVersionDiagnostics.Select(AsRecord),
    compilerDiagnostics = otherCompilerDiagnostics.Select(AsRecord)
}));
return syntaxDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error)
    || languageVersionDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error)
    || otherCompilerDiagnostics.Any(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error)
    ? 1
    : 0;
