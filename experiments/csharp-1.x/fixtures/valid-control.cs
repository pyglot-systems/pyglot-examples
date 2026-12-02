class Counter
{
    int Count(int limit)
    {
        int i = 0;
        while (i < limit)
        {
            if (i < 0)
            {
                break;
            }
            else
            {
                i += 1;
                continue;
            }
        }
        if (i == limit)
        {
            return i;
        }
        else
        {
            return 0;
        }
    }
}
