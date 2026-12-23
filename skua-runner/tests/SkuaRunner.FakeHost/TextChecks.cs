using System.Text.Json.Nodes;

namespace SkuaRunner.FakeHost;

/// <summary>
/// The server's checks on text that can reach the game (CONTROL-PROTOCOL section 6), answered with
/// bad_request the way the app answers them.
/// </summary>
public static class TextChecks
{
    private const string NamePunctuation = " '-_.,:()!?&+*/#[]~";

    /// <summary>Checks the text parameters of one command.</summary>
    public static void Check(string op, JsonObject p)
    {
        foreach ((string name, JsonNode? value) in p)
        {
            switch (name)
            {
                case "map":
                    EachText(op, name, value, text => Require(op, name, text, IsMapText(text, int.MaxValue), "letters, digits, - and _"));
                    break;
                case "cell":
                case "pad":
                    EachText(op, name, value, text => Require(op, name, text, IsMapText(text, 32), "letters, digits, - and _, up to 32 characters"));
                    break;
                case "monster":
                case "item":
                case "items":
                case "name":
                case "keep":
                case "reject":
                    EachText(op, name, value, text => Require(op, name, text, IsNameText(text), "letters, digits, spaces and ' - _ . , : ( ) ! ? & + * / # [ ] ~, up to 100 characters"));
                    break;
                case "packet" when op == "packet.send":
                    EachText(op, name, value, text => Require(op, name, text, !text.Any(char.IsControl), "no NUL, line break or other control character"));
                    break;
            }
        }
    }

    /// <summary>flash.call text arguments may not hold %, &lt;, &gt; or control characters.</summary>
    public static void CheckFlashArgs(JsonArray? args)
    {
        if (args is null)
            return;
        foreach (JsonNode? arg in args)
        {
            if (arg is JsonValue v && v.TryGetValue(out string? text) && text.Any(c => c is '%' or '<' or '>' || char.IsControl(c)))
                throw new FakeHostError("bad_request", "flash.call text arguments may not hold %, <, > or control characters");
        }
    }

    private static bool IsMapText(string text, int max)
        => text.Length > 0 && text.Length <= max && text.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_');

    private static bool IsNameText(string text)
        => text.Length <= 100 && text.All(c => char.IsLetterOrDigit(c) || NamePunctuation.Contains(c));

    private static void EachText(string op, string name, JsonNode? value, Action<string> check)
    {
        if (value is JsonValue v && v.TryGetValue(out string? text))
            check(text);
        else if (value is JsonArray list)
        {
            foreach (JsonNode? item in list)
            {
                if (item is JsonValue iv && iv.TryGetValue(out string? t))
                    check(t);
            }
        }
    }

    private static void Require(string op, string name, string text, bool ok, string allowed)
    {
        if (!ok)
            throw new FakeHostError("bad_request", $"`{name}` may only hold {allowed} (got \"{text}\")");
    }
}
