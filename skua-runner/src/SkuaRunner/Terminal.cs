using System.Globalization;
using System.Text;

namespace SkuaRunner;

internal static class Terminal
{
    internal static string Line(string text)
    {
        StringBuilder? result = null;
        int start = 0;
        for (int i = 0; i < text.Length; i++)
        {
            char c = text[i];
            if (!char.IsControl(c) && char.GetUnicodeCategory(c) is not
                (UnicodeCategory.Format or UnicodeCategory.LineSeparator or UnicodeCategory.ParagraphSeparator)) continue;
            (result ??= new()).Append(text, start, i - start).Append($"\\u{(int)c:x4}");
            start = i + 1;
        }
        return result?.Append(text, start, text.Length - start).ToString() ?? text;
    }

    public static void Print(string text) => Console.WriteLine(Line(text));
    public static void Error(string text) => Console.Error.WriteLine(Line(text));

    public static void Diagnostics(IEnumerable<string> messages, Action<string>? emit = null)
    {
        emit ??= Console.Error.WriteLine;
        int remaining = 64 * 1024, count = 0, omitted = 0;
        foreach (string message in messages)
        {
            if (++count > 50 || message.Length > remaining) { omitted++; continue; }
            string line = Line(message);
            int size = Encoding.UTF8.GetByteCount(line) + 1;
            if (size > remaining) { omitted++; continue; }
            remaining -= size;
            emit(line);
        }
        if (omitted != 0) emit($"... {omitted} diagnostics omitted");
    }
}
