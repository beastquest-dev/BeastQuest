using System.Globalization;
using System.Text;

namespace SkuaRunner.Index;

/// <summary>
/// The reference tables the item index names things with: quests.csv (a quest's rewards),
/// items.csv (an item id's name) and shops.csv (the items seen in a shop). The same files BeastQuest reads from
/// its Data folder. Every table is optional; a missing one only means fewer names.
/// </summary>
internal sealed class RefTables
{
    public const string QuestsFile = "quests.csv";
    public const string ItemsFile = "items.csv";
    public const string ShopsFile = "shops.csv";
    private const long MaxBytes = 32 * 1024 * 1024;

    private readonly Dictionary<long, string[]> _quests = new();
    private readonly Dictionary<long, string> _items = new();
    private readonly Dictionary<long, string[]> _shops = new();

    public bool HasQuests { get; private set; }
    public bool HasItems { get; private set; }
    public bool HasShops { get; private set; }

    public static RefTables Empty { get; } = new();

    /// <summary>Reads the tables in <paramref name="dir"/>; null or a missing file leaves that table empty.</summary>
    public static RefTables Load(string? dir)
    {
        RefTables t = new();
        if (dir is null)
            return t;
        if (Read(Path.Combine(dir, QuestsFile)) is { } quests)
        {
            t.HasQuests = true;
            foreach (Dictionary<string, string> row in quests)
            {
                if (Id(row, "quest_id") is long id)
                    t._quests[id] = Names(row.GetValueOrDefault("rewards"));
            }
        }
        if (Read(Path.Combine(dir, ItemsFile)) is { } items)
        {
            t.HasItems = true;
            foreach (Dictionary<string, string> row in items)
            {
                if (Id(row, "item_id") is long id && row.GetValueOrDefault("name") is { Length: > 0 } name)
                    t._items.TryAdd(id, name.Trim());
            }
        }
        if (Read(Path.Combine(dir, ShopsFile)) is { } shops)
        {
            t.HasShops = true;
            foreach (Dictionary<string, string> row in shops)
            {
                if (Id(row, "shop_id") is long id)
                {
                    t._shops[id] = ShopNames(row.GetValueOrDefault("items_seen"));
                }
            }
        }
        return t;
    }

    public string? ItemName(long id) => _items.GetValueOrDefault(id);

    public IReadOnlyList<string> QuestRewards(long id) => _quests.GetValueOrDefault(id) ?? Array.Empty<string>();

    public IReadOnlyList<string> ShopItems(long id) => _shops.GetValueOrDefault(id) ?? Array.Empty<string>();

    /// <summary>For tests: a table built in memory.</summary>
    internal static RefTables FromRows(
        IEnumerable<(long Id, string Rewards)> quests,
        IEnumerable<(long Id, string Name)> items,
        IEnumerable<(long Id, string ItemsSeen)> shops)
    {
        RefTables t = new() { HasQuests = true, HasItems = true, HasShops = true };
        foreach ((long id, string rewards) in quests)
            t._quests[id] = Names(rewards);
        foreach ((long id, string name) in items)
            t._items[id] = name;
        foreach ((long id, string seen) in shops)
            t._shops[id] = ShopNames(seen);
        return t;
    }

    private static long? Id(Dictionary<string, string> row, string column)
        => long.TryParse(row.GetValueOrDefault(column), NumberStyles.Integer, CultureInfo.InvariantCulture, out long id) ? id : null;

    /// <summary>A shop's ";" separated items; "#1234" stands for an item the table could not name and is left out.</summary>
    private static string[] ShopNames(string? seen)
        => (seen ?? string.Empty).Split(';', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries)
            .Where(x => !x.StartsWith('#'))
            .ToArray();

    /// <summary>"Name x3; Other x1" into the names alone.</summary>
    internal static string[] Names(string? list)
    {
        if (string.IsNullOrWhiteSpace(list))
            return Array.Empty<string>();
        List<string> names = new();
        foreach (string part in list.Split(';', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries))
        {
            int x = part.LastIndexOf(" x", StringComparison.Ordinal);
            bool counted = x > 0 && x + 2 < part.Length && part[(x + 2)..].All(char.IsAsciiDigit);
            string name = (counted ? part[..x] : part).Trim();
            if (name.Length > 0)
                names.Add(name);
        }
        return names.ToArray();
    }

    /// <summary>The rows of a CSV file as column-to-value maps, or null when the file is missing or too large.</summary>
    private static List<Dictionary<string, string>>? Read(string path)
    {
        FileInfo info = new(path);
        if (!info.Exists || info.Length > MaxBytes)
            return null;
        List<List<string>> rows = ParseCsv(File.ReadAllText(path, Encoding.UTF8));
        if (rows.Count == 0)
            return null;
        string[] header = rows[0].Select(h => h.Trim().TrimStart('\uFEFF')).ToArray();
        List<Dictionary<string, string>> result = new(rows.Count - 1);
        foreach (List<string> row in rows.Skip(1))
        {
            Dictionary<string, string> map = new(StringComparer.Ordinal);
            for (int i = 0; i < header.Length && i < row.Count; i++)
                map[header[i]] = row[i];
            result.Add(map);
        }
        return result;
    }

    /// <summary>A small CSV reader: commas, double-quoted fields with "" escapes, LF or CRLF line ends.</summary>
    internal static List<List<string>> ParseCsv(string text)
    {
        List<List<string>> rows = new();
        List<string> row = new();
        StringBuilder field = new();
        bool quoted = false;
        for (int i = 0; i < text.Length; i++)
        {
            char c = text[i];
            if (quoted)
            {
                if (c == '"' && i + 1 < text.Length && text[i + 1] == '"')
                {
                    field.Append('"');
                    i++;
                }
                else if (c == '"')
                {
                    quoted = false;
                }
                else
                {
                    field.Append(c);
                }
                continue;
            }
            switch (c)
            {
                case '"' when field.Length == 0:
                    quoted = true;
                    break;
                case ',':
                    row.Add(field.ToString());
                    field.Clear();
                    break;
                case '\r' when i + 1 < text.Length && text[i + 1] == '\n':
                    break;
                case '\n':
                    row.Add(field.ToString());
                    field.Clear();
                    rows.Add(row);
                    row = new List<string>();
                    break;
                default:
                    field.Append(c);
                    break;
            }
        }
        if (field.Length > 0 || row.Count > 0)
        {
            row.Add(field.ToString());
            rows.Add(row);
        }
        return rows;
    }
}
