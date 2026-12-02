class Literals
{
    string Text()
    {
        return @"λ ""quoted""";
    }
    char Letter()
    {
        return '\u03BB';
    }
    char Ascii = 'a';
    double Ratio = 3.14e-2;
    float Unit = 1f;
    double Two = 2D;
    decimal Price = 3M;
    ulong Hex = 0x10UL;
}
