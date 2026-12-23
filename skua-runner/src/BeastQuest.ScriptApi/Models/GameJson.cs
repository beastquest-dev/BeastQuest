using System.Globalization;
using Newtonsoft.Json.Linq;

namespace Skua.Core.Models;

/// <summary>
/// Reads the game's loosely typed values: a number or a flag may arrive as a number, a text, a boolean or null.
/// Anything unreadable becomes the type's empty value, so one odd field never loses the whole object.
/// </summary>
internal sealed class LooseValue : JsonConverter
{
    public override bool CanConvert(Type type) => type == typeof(int) || type == typeof(long) || type == typeof(float) || type == typeof(bool);

    public override object ReadJson(JsonReader reader, Type type, object? existing, JsonSerializer serializer)
    {
        double number = Number(JToken.Load(reader));
        if (type == typeof(bool))
            return number != 0;
        if (type == typeof(float))
            return (float)number;
        if (type == typeof(long))
            return (long)Math.Clamp(number, long.MinValue, long.MaxValue);
        return (int)Math.Clamp(number, int.MinValue, int.MaxValue);
    }

    private static double Number(JToken token)
    {
        if (token is not JValue { Value: { } value })
            return 0;
        if (value is bool flag || bool.TryParse(value.ToString(), out flag))
            return flag ? 1 : 0;
        string text = Convert.ToString(value, CultureInfo.InvariantCulture) ?? string.Empty;
        return double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out double number) && !double.IsNaN(number) ? number : 0;
    }

    public override void WriteJson(JsonWriter writer, object? value, JsonSerializer serializer) => writer.WriteValue(value);
}

/// <summary>
/// Reads items however the game groups them: an array, an object keyed by item id, or an object of such groups.
/// Writes a plain array.
/// </summary>
internal sealed class ItemGroups : JsonConverter<List<ItemBase>>
{
    public override List<ItemBase> ReadJson(JsonReader reader, Type type, List<ItemBase>? existing, bool hasExisting, JsonSerializer serializer)
    {
        List<ItemBase> items = new();
        Collect(JToken.Load(reader), items, serializer);
        return items;
    }

    private static void Collect(JToken token, List<ItemBase> items, JsonSerializer serializer)
    {
        if (token is JObject one && one.ContainsKey("ItemID"))
        {
            if (one.ToObject<ItemBase>(serializer) is { } item)
                items.Add(item);
            return;
        }
        foreach (JToken child in token is JObject group ? group.PropertyValues() : token.Children())
            Collect(child, items, serializer);
    }

    public override bool CanWrite => false;

    public override void WriteJson(JsonWriter writer, List<ItemBase>? value, JsonSerializer serializer) => throw new NotSupportedException();
}
