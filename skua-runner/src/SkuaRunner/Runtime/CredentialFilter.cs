using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace SkuaRunner.Runtime;

/// <summary>
/// The runner's own copy of the credential rule (no control read returns the account email or password):
/// every value a game call returns to a script passes through <see cref="ScrubGameValue"/>, which empties
/// any field whose key looks secret and replaces email addresses, at any depth. It follows BeastQuest's
/// <c>scrub_game_value</c> (bot/src/control/redact.rs), which is the control that holds: a script runs in
/// this process and can write to the control connection itself, past anything here, and BeastQuest
/// scrubs what it answers on that connection too. This copy keeps a host that forgot a field (or a fake
/// host in the tests) from handing a credential to a script through the runner's own API.
/// </summary>
internal static class CredentialFilter
{
    private const string Mark = "[redacted]";

    /// <summary>A key holding any of these (any case) is a secret: strToken, sessionKey, strPass, strEmail and so on.</summary>
    private static readonly string[] SecretParts =
        { "pass", "pword", "token", "secret", "session", "email", "cookie", "credential", "apikey" };

    /// <summary>Text holding none of these (any case) has nothing to scrub, so it is not parsed.</summary>
    private static readonly string[] Triggers =
        { "pass", "pword", "token", "secret", "session", "email", "cookie", "credential", "apikey", "auth", "@" };

    /// <summary>A secret key: one of <see cref="SecretParts"/>, or "auth" (authKey, oauth) but not "author".</summary>
    internal static bool IsSecretKey(string key)
    {
        string lower = key.ToLowerInvariant();
        return SecretParts.Any(p => lower.Contains(p, StringComparison.Ordinal))
               || lower.Replace("author", "", StringComparison.Ordinal).Contains("auth", StringComparison.Ordinal);
    }

    /// <summary>
    /// A game value with secret fields emptied and email addresses replaced: JSON objects and arrays at any
    /// depth, otherwise (a bare string or number) email addresses and a <c>&lt;pword&gt;</c> element.
    /// </summary>
    public static string ScrubGameValue(string text)
    {
        if (!Triggers.Any(t => text.Contains(t, StringComparison.OrdinalIgnoreCase)))
            return text;
        JsonNode? node;
        try
        {
            node = JsonNode.Parse(text);
        }
        catch (JsonException)
        {
            node = null;
        }
        if (node is JsonObject or JsonArray)
        {
            Walk(node);
            return node.ToJsonString();
        }
        return RedactEmailAddresses(RedactPwordElement(text));
    }

    private static void Walk(JsonNode? node)
    {
        switch (node)
        {
            case JsonObject obj:
                foreach (string key in obj.Select(kv => kv.Key).ToList())
                {
                    if (IsSecretKey(key))
                        obj[key] = string.Empty;
                    else if (EmailText(obj[key]) is string s)
                        obj[key] = RedactEmailAddresses(s);
                    else
                        Walk(obj[key]);
                }
                break;
            case JsonArray array:
                for (int i = 0; i < array.Count; i++)
                {
                    if (EmailText(array[i]) is string s)
                        array[i] = RedactEmailAddresses(s);
                    else
                        Walk(array[i]);
                }
                break;
        }
    }

    /// <summary>The text of a string value that holds an @, else null.</summary>
    private static string? EmailText(JsonNode? node)
        => node is JsonValue v && v.TryGetValue(out string? s) && s.Contains('@') ? s : null;

    private static bool IsEmailLocal(char c) => char.IsAsciiLetterOrDigit(c) || c is '.' or '_' or '+' or '-';

    private static bool IsEmailDomain(char c) => char.IsAsciiLetterOrDigit(c) || c is '.' or '-';

    /// <summary><c>name@host.tld</c> anywhere in text becomes <c>[redacted]</c>.</summary>
    internal static string RedactEmailAddresses(string text)
    {
        if (!text.Contains('@'))
            return text;
        StringBuilder sb = new(text.Length);
        int copied = 0;
        for (int at = text.IndexOf('@'); at >= 0; at = at + 1 < text.Length ? text.IndexOf('@', at + 1) : -1)
        {
            if (at < copied)
                continue;
            int start = at;
            while (start > copied && IsEmailLocal(text[start - 1]))
                start--;
            int end = at + 1;
            while (end < text.Length && IsEmailDomain(text[end]))
                end++;
            string domain = text[(at + 1)..end].TrimEnd('.', '-');
            end = at + 1 + domain.Length;
            int dot = domain.LastIndexOf('.');
            bool tldOk = dot > 0 && domain.Length - dot - 1 >= 2 && domain[(dot + 1)..].All(char.IsAsciiLetter);
            if (start == at || !tldOk)
                continue;
            sb.Append(text, copied, start - copied).Append(Mark);
            copied = end;
        }
        sb.Append(text, copied, text.Length - copied);
        return sb.ToString();
    }

    /// <summary><c>&lt;pword&gt;...&lt;/pword&gt;</c> (the game's login field) with its body replaced.</summary>
    private static string RedactPwordElement(string text)
    {
        const string open = "<pword>";
        const string close = "</pword>";
        StringBuilder sb = new(text.Length);
        int i = 0;
        while (true)
        {
            int o = text.IndexOf(open, i, StringComparison.OrdinalIgnoreCase);
            if (o < 0)
                break;
            int bodyStart = o + open.Length;
            sb.Append(text, i, bodyStart - i).Append(Mark);
            int c = text.IndexOf(close, bodyStart, StringComparison.OrdinalIgnoreCase);
            if (c < 0)
                return sb.ToString();
            i = c;
        }
        return sb.Append(text, i, text.Length - i).ToString();
    }
}
