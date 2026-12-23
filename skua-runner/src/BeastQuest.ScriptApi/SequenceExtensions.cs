namespace Skua.Core.Utils;

/// <summary>Helpers scripts call on sequences.</summary>
public static class SequenceExtensions
{
    public static string Join(this IEnumerable<string> values, string separator) => string.Join(separator, values);

    public static string Join(this IEnumerable<string> values, char separator) => string.Join(separator, values);

    /// <summary>True when any value fits. Older scripts write Contains(x => ...) for it.</summary>
    public static bool Contains<T>(this IEnumerable<T> values, Func<T, bool> fits) => values.Any(fits);

    public static void ForEach<T>(this IEnumerable<T> values, Action<T> action)
    {
        foreach (T value in values)
            action(value);
    }
}
