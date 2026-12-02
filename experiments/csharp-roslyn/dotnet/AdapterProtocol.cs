using System.Text.Json;

namespace Pyglot.RoslynAdapter;

internal sealed record SourceSpan(long Start, long End)
{
    public bool Contains(SourceSpan other) => Start <= other.Start && other.End <= End;
}

internal sealed record ProgramInput(
    string ClassName,
    SourceSpan ClassNameSpan,
    SourceSpan ClassSpan,
    string MethodName,
    string ReturnType,
    string[] MethodModifiers,
    SourceSpan MethodSpan,
    SourceSpan ReturnTypeSpan,
    SourceSpan ReturnStatementSpan,
    ExpressionInput Expression);

internal abstract record ExpressionInput(SourceSpan SourceSpan);
internal sealed record IntegerInput(int Value, SourceSpan Span) : ExpressionInput(Span);
internal sealed record BooleanInput(bool Value, SourceSpan Span) : ExpressionInput(Span);
internal sealed record AddInput(ExpressionInput Left, ExpressionInput Right, SourceSpan Span) : ExpressionInput(Span);
internal sealed record MultiplyInput(ExpressionInput Left, ExpressionInput Right, SourceSpan Span) : ExpressionInput(Span);

internal static class AdapterProtocol
{
    private const int SchemaVersion = 1;
    private const int MaximumExpressionDepth = 64;

    public static ProgramInput Parse(string json)
    {
        using var document = JsonDocument.Parse(json);
        var root = document.RootElement;
        RequireObjectProperties(root, "schemaVersion", "frontendParseStatus", "sourceCoordinate", "class", "method", "expression");
        if (root.GetProperty("schemaVersion").GetInt32() != SchemaVersion)
        {
            throw new InvalidDataException($"Unsupported adapter schema version; expected {SchemaVersion}.");
        }
        if (GetRequiredString(root, "frontendParseStatus") != "AcceptedSubset")
        {
            throw new InvalidDataException("The input must be an accepted Pyglot frontend projection.");
        }
        if (GetRequiredString(root, "sourceCoordinate") != "utf8-byte")
        {
            throw new InvalidDataException("Source spans must use utf8-byte coordinates.");
        }

        var classNode = root.GetProperty("class");
        RequireObjectProperties(classNode, "name", "nameSourceSpan", "sourceSpan");
        var className = GetRequiredString(classNode, "name");
        if (className != "Program")
        {
            throw new InvalidDataException("The adapter currently requires class Program.");
        }
        var classNameSpan = ParseSpan(classNode.GetProperty("nameSourceSpan"));
        var classSpan = ParseSpan(classNode.GetProperty("sourceSpan"));
        RequireContains(classSpan, classNameSpan, "class name");

        var methodNode = root.GetProperty("method");
        RequireObjectProperties(
            methodNode,
            "name",
            "returnType",
            "modifiers",
            "sourceSpan",
            "returnTypeSpan",
            "returnStatementSpan");
        var methodName = GetRequiredString(methodNode, "name");
        if (methodName != "Main")
        {
            throw new InvalidDataException("The adapter currently requires method Main.");
        }
        var returnType = GetRequiredString(methodNode, "returnType");
        if (returnType != "int")
        {
            throw new InvalidDataException("The adapter currently requires an int return type.");
        }
        var modifiersElement = methodNode.GetProperty("modifiers");
        if (modifiersElement.ValueKind != JsonValueKind.Array)
        {
            throw new InvalidDataException("Method modifiers must be an array.");
        }
        var modifiers = modifiersElement.EnumerateArray().Select(value => value.GetString() ?? "").ToArray();
        if (!modifiers.OrderBy(value => value, StringComparer.Ordinal)
                .SequenceEqual(new[] { "public", "static" }.OrderBy(value => value, StringComparer.Ordinal), StringComparer.Ordinal)
            || modifiers.Length != 2)
        {
            throw new InvalidDataException("Main must have exactly public and static modifiers.");
        }

        var methodSpan = ParseSpan(methodNode.GetProperty("sourceSpan"));
        var returnTypeSpan = ParseSpan(methodNode.GetProperty("returnTypeSpan"));
        var returnStatementSpan = ParseSpan(methodNode.GetProperty("returnStatementSpan"));
        RequireContains(classSpan, methodSpan, "Main method");
        RequireContains(methodSpan, returnTypeSpan, "return type");
        RequireContains(methodSpan, returnStatementSpan, "return statement");
        var expression = ParseExpression(root.GetProperty("expression"), depth: 0);
        RequireContains(returnStatementSpan, expression.SourceSpan, "return expression");

        return new ProgramInput(
            className,
            classNameSpan,
            classSpan,
            methodName,
            returnType,
            modifiers,
            methodSpan,
            returnTypeSpan,
            returnStatementSpan,
            expression);
    }

    private static ExpressionInput ParseExpression(JsonElement element, int depth)
    {
        if (depth > MaximumExpressionDepth)
        {
            throw new InvalidDataException("Expression nesting exceeds the adapter limit.");
        }
        if (element.ValueKind != JsonValueKind.Object)
        {
            throw new InvalidDataException("Expression nodes must be JSON objects.");
        }
        var kind = GetRequiredString(element, "kind");
        switch (kind)
        {
            case "integer":
                RequireObjectProperties(element, "kind", "value", "sourceSpan");
                return new IntegerInput(element.GetProperty("value").GetInt32(), ParseSpan(element.GetProperty("sourceSpan")));
            case "boolean":
                RequireObjectProperties(element, "kind", "value", "sourceSpan");
                return new BooleanInput(element.GetProperty("value").GetBoolean(), ParseSpan(element.GetProperty("sourceSpan")));
            case "add":
                RequireObjectProperties(element, "kind", "left", "right", "sourceSpan");
                return ParseBinary(element, depth, isAdd: true);
            case "multiply":
                RequireObjectProperties(element, "kind", "left", "right", "sourceSpan");
                return ParseBinary(element, depth, isAdd: false);
            default:
                throw new InvalidDataException($"Unsupported expression kind {kind:?}.");
        }
    }

    private static ExpressionInput ParseBinary(JsonElement element, int depth, bool isAdd)
    {
        var span = ParseSpan(element.GetProperty("sourceSpan"));
        var left = ParseExpression(element.GetProperty("left"), depth + 1);
        var right = ParseExpression(element.GetProperty("right"), depth + 1);
        RequireContains(span, left.SourceSpan, "left operand");
        RequireContains(span, right.SourceSpan, "right operand");
        return isAdd ? new AddInput(left, right, span) : new MultiplyInput(left, right, span);
    }

    private static SourceSpan ParseSpan(JsonElement element)
    {
        RequireObjectProperties(element, "coordinate", "start", "end");
        if (GetRequiredString(element, "coordinate") != "utf8-byte")
        {
            throw new InvalidDataException("Every source span must use utf8-byte coordinates.");
        }
        var start = element.GetProperty("start").GetInt64();
        var end = element.GetProperty("end").GetInt64();
        if (start < 0 || end < start)
        {
            throw new InvalidDataException("Source spans must be nonnegative and half-open.");
        }
        return new SourceSpan(start, end);
    }

    private static string GetRequiredString(JsonElement element, string propertyName)
    {
        var value = element.GetProperty(propertyName);
        return value.ValueKind == JsonValueKind.String
            ? value.GetString()!
            : throw new InvalidDataException($"{propertyName} must be a string.");
    }

    private static void RequireContains(SourceSpan parent, SourceSpan child, string description)
    {
        if (!parent.Contains(child))
        {
            throw new InvalidDataException($"{description} span is outside its parent source span.");
        }
    }

    private static void RequireObjectProperties(JsonElement element, params string[] expected)
    {
        if (element.ValueKind != JsonValueKind.Object)
        {
            throw new InvalidDataException("Expected a JSON object.");
        }
        var expectedSet = expected.ToHashSet(StringComparer.Ordinal);
        var observed = new HashSet<string>(StringComparer.Ordinal);
        foreach (var property in element.EnumerateObject())
        {
            if (!observed.Add(property.Name))
            {
                throw new InvalidDataException($"Duplicate JSON property {property.Name:?}.");
            }
            if (!expectedSet.Contains(property.Name))
            {
                throw new InvalidDataException($"Unexpected JSON property {property.Name:?}.");
            }
        }
        if (!observed.SetEquals(expectedSet))
        {
            throw new InvalidDataException("JSON object is missing required properties.");
        }
    }
}
