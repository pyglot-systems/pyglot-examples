using System;

namespace Demo;

public sealed class Program
{
    public Widget Create(string name)
    {
        var x = 42;
        Widget item = new Widget();
        Widget configured = new Widget(1);
        if (name != null)
        {
            item.Name = name;
        }
        else
        {
            return configured;
        }
        return item;
    }

    public int Twice(int value)
    {
        int result = value * 2;
        if (result > 0)
        {
            return result;
        }
        else
        {
            return 0;
        }
    }

    public int Add(int a, int b)
    {
        return a + b * 2;
    }
}

public sealed class Widget
{
    public string Name { get; set; }
    public int P { get; set; }
    private int count;
}

public interface IWidget
{
    string Name { get; set; }
    void Reset();
}

public struct Point
{
    public int X;
    public int Y;
}

public record Pair
{
    public int Left { get; init; }
    public int Right { get; init; }
}
