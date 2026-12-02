interface IRunner
{
    void Run(int steps);
}
struct Pair
{
    int X;
    int Y;
}
enum Direction
{
    North,
    South = 2
}
class Storage
{
    int[] Values;
    int[,] Matrix;
}
