using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Newtonsoft.Json.Linq;

namespace SkuaRunner.Runtime;

internal enum RuleKind { Health, Mana, PartyHealth, Aura, AuraGroup, Wait }

/// <summary>One aura condition: the aura's rule value at least (or at most) <paramref name="Value"/>.</summary>
internal sealed record AuraCheck(bool Target, bool Greater, string Name, float Value);

/// <summary>One rule of a step. <c>Percent</c>, <c>Greater</c> and <c>Value</c> are for the number rules (Value is ms for a wait).</summary>
internal sealed record SkillRule(RuleKind Kind, bool Greater = false, int Value = 0, bool Percent = true, bool AnyAura = false, IReadOnlyList<AuraCheck>? Auras = null);

/// <summary>One step: the skill, its rules, whether any one rule is enough, and "skip if not available".</summary>
internal sealed record SkillStep(int Skill, bool Any, bool Skip, IReadOnlyList<SkillRule> Rules);

/// <summary>
/// Skill rule text (<c>1 | 2 H&lt;50% | 3 A&gt;"Focus" 2 TARGET | 4 WW500 | 5S</c>), read the same way as BeastQuest's own
/// bot/src/engine/skill_rules/parse.rs; the tests use its golden rows.
/// </summary>
internal static class SkillRuleText
{
    private const int MaxSlot = 5;
    private const int MaxSteps = 64;

    /// <summary>The steps of a rotation. A piece without a leading skill number from 0 to 5 is left out.</summary>
    public static List<SkillStep> Parse(string text)
    {
        List<SkillStep> steps = new();
        foreach (string piece in text.ToLowerInvariant().Split('|'))
        {
            string t = piece.Trim();
            if (t.Length == 0 || !char.IsAsciiDigit(t[0]) || t[0] - '0' > MaxSlot || steps.Count >= MaxSteps)
                continue;
            string rules = t[1..];
            steps.Add(new SkillStep(t[0] - '0', OrWords(rules).Count > 0, rules.EndsWith('s'), new Scanner(rules).Read()));
        }
        return steps;
    }

    private static HashSet<int> OrWords(string s)
    {
        HashSet<int> words = new();
        bool quoted = false;
        for (int i = 0; i < s.Length; i++)
        {
            if (s[i] == '\\' && quoted) { i++; continue; }
            if (s[i] == '"') quoted = !quoted;
            if (!quoted && (i == 0 || char.IsWhiteSpace(s[i - 1])) &&
                s.AsSpan(i).StartsWith("or") && (i + 2 == s.Length || char.IsWhiteSpace(s[i + 2])))
                words.Add(i);
        }
        return words;
    }

    /// <summary>
    /// One step's rules, left to right; the first match wins in the order ma, ph, h, m, a, w, and anything else
    /// is dropped. Every ma check joins one group placed after the other rules, joined by the last &amp; or :.
    /// </summary>
    private sealed class Scanner
    {
        private readonly string _s;
        private readonly HashSet<int> _ors;
        private readonly List<SkillRule> _rules = new();
        private readonly List<AuraCheck> _group = new();
        private bool _anyAura;
        private int _pos;

        public Scanner(string rules)
        {
            _s = rules;
            _ors = OrWords(rules);
        }

        private char At(int i) => i < _s.Length ? _s[i] : '\0';

        public List<SkillRule> Read()
        {
            while (_pos < _s.Length)
            {
                char c = _s[_pos];
                if (_ors.Contains(_pos))
                    _pos += 2;
                else if (c == 'm' && At(_pos + 1) == 'a')
                    MultiAura();
                else if (c == 'p' && At(_pos + 1) == 'h')
                    Number(RuleKind.PartyHealth, 2);
                else if (c == 'h')
                    Number(RuleKind.Health, 1);
                else if (c == 'm')
                    Number(RuleKind.Mana, 1);
                else if (c == 'a')
                    SingleAura();
                else if (c == 'w')
                    Wait();
                else
                    _pos++;
            }
            if (_group.Count > 0)
                _rules.Add(new SkillRule(RuleKind.AuraGroup, AnyAura: _anyAura, Auras: _group));
            return _rules;
        }

        private bool Greater()
        {
            char c = At(_pos);
            if (c is '>' or '<')
                _pos++;
            return c == '>';
        }

        private void Spaces()
        {
            while (At(_pos) == ' ')
                _pos++;
        }

        private int? Digits()
        {
            int start = _pos;
            while (char.IsAsciiDigit(At(_pos)))
                _pos++;
            return int.TryParse(_s.AsSpan(start, _pos - start), NumberStyles.None, CultureInfo.InvariantCulture, out int n) ? n : null;
        }

        private void Number(RuleKind kind, int keyLength)
        {
            _pos += keyLength;
            bool greater = Greater();
            int start = _pos;
            int? value = Digits();
            if (_pos == start)
                return;
            bool percent = At(_pos) != '#';
            if (At(_pos) is '#' or '%')
                _pos++;
            if (value is int v)
                _rules.Add(new SkillRule(kind, greater, v, percent));
        }

        private void Wait()
        {
            _pos++;
            if (At(_pos) == 'w')
                _pos++;
            if (Digits() is int ms)
                _rules.Add(new SkillRule(RuleKind.Wait, Value: ms));
        }

        private string QuotedName()
        {
            int start = ++_pos;
            while (_pos < _s.Length && _s[_pos] != '"')
                _pos += _s[_pos] == '\\' && At(_pos + 1) == '"' ? 2 : 1;
            _pos = Math.Min(_pos, _s.Length);
            string name = _s[start.._pos].Replace("\\\"", "\"").Trim();
            if (_pos < _s.Length)
                _pos++;
            return name;
        }

        /// <summary>The value after an aura name: digits and dots read as a decimal, 0 when absent or unreadable.</summary>
        private float AuraValue()
        {
            Spaces();
            int start = _pos;
            while (char.IsAsciiDigit(At(_pos)) || At(_pos) == '.')
                _pos++;
            return float.TryParse(_s.AsSpan(start, _pos - start), NumberStyles.AllowDecimalPoint, CultureInfo.InvariantCulture, out float v)
                   && float.IsFinite(v) ? v : 0;
        }

        /// <summary>The letters after an aura value are its target word whatever they say, so a rule written there is lost.</summary>
        private bool TargetWord()
        {
            Spaces();
            int start = _pos;
            while (char.IsLetter(At(_pos)))
                _pos++;
            return _s[start.._pos].Contains("target", StringComparison.Ordinal);
        }

        private void MultiAura()
        {
            _pos += 2;
            bool greater = Greater();
            string name = At(_pos) == '"' ? QuotedName() : string.Empty;
            float value = AuraValue();
            bool target = TargetWord();
            Spaces();
            if (At(_pos) is '&' or ':')
                _anyAura = _s[_pos++] == ':';
            if (name.Length > 0)
                _group.Add(new AuraCheck(target, greater, name, value));
        }

        private void SingleAura()
        {
            _pos++;
            bool greater = Greater();
            string name;
            if (At(_pos) == '"')
            {
                name = QuotedName();
            }
            else
            {
                int start = _pos;
                while (_pos < _s.Length && _s[_pos] is not (' ' or '.') && !char.IsNumber(_s[_pos]))
                    _pos++;
                name = _s[start.._pos];
            }
            float value = AuraValue();
            bool target = TargetWord();
            if (name.Length > 0)
                _rules.Add(new SkillRule(RuleKind.Aura, Auras: new[] { new AuraCheck(target, greater, name, value) }));
        }
    }

    public static string FromJson(JArray? skills)
    {
        List<string> steps = new();
        foreach (var step in skills?.OfType<JObject>() ?? [])
        {
            if (Number(step["skillId"]) is not double id || id < 0 || id > MaxSlot) continue;
            string entry = id.ToString(CultureInfo.InvariantCulture);
            if (step["rules"] is JArray { Count: > 0 } rules)
                entry += " " + RulesText(rules, Flag(step["isMultiAura"], false),
                    Text(step["multiAuraOperator"]) == "OR", Text(step["ruleOperator"]) == "OR");
            if (Flag(step["skipOnMatch"], false)) entry += "S";
            steps.Add(entry);
        }
        return string.Join(" | ", steps);
    }

    private static string RulesText(JArray rules, bool multi, bool multiOr, bool any)
    {
        List<string> checks = new(), group = new();
        foreach (var rule in rules.OfType<JObject>())
        {
            string type = Text(rule["type"]);
            string value = Decimal(rule["value"]);
            char sign = Sign(rule);
            switch (type)
            {
                case "Wait":
                    checks.Add("WW" + Decimal(rule["timeout"]));
                    break;
                case "Health":
                case "Mana":
                case "PartyHealth":
                    string key = type == "PartyHealth" ? "PH" : type[..1];
                    checks.Add($"{key}{sign}{value}" + (Flag(rule["isPercentage"], true) ? "%" : "#"));
                    break;
                case "Aura":
                case "MultiAura" when multi:
                    string name = Text(rule["auraName"]).Replace("\"", "\\\"");
                    string aura = $"A{sign}\"{name}\" {value}";
                    if (Text(rule["auraTarget"]) == "target") aura += " TARGET";
                    if (type == "MultiAura") group.Add("M" + aura);
                    else checks.Add(aura);
                    break;
            }
        }
        if (group.Count > 0) checks.Add(string.Join(multiOr ? ": " : "& ", group));
        return string.Join(any ? " OR " : " ", checks);
    }

    private static char Sign(JObject rule) => Text(rule["comparison"]) == "greater" ? '>' : '<';
    private static string Text(JToken? t) => t is JValue { Type: JTokenType.String } v ? (string)v! : string.Empty;
    private static bool Flag(JToken? t, bool def) => t is JValue { Type: JTokenType.Boolean } v ? (bool)v : def;
    private static double? Number(JToken? t) => t is JValue { Type: JTokenType.Integer or JTokenType.Float } v ? (double)v : null;
    private static string Decimal(JToken? t) => Number(t) is double d ? ((float)d).ToString(CultureInfo.InvariantCulture) : string.Empty;
}

/// <summary>What the rules read, from one <c>getCombatState</c> call: health, mana, auras and, when asked for, the players in the cell.</summary>
internal sealed class CombatState
{
    private readonly JsonObject _o;

    private CombatState(JsonObject o) => _o = o;

    /// <summary>The state from the game call's JSON text; null when the game gave nothing readable.</summary>
    public static CombatState? Parse(string? json)
    {
        if (string.IsNullOrWhiteSpace(json))
            return null;
        try
        {
            return JsonNode.Parse(json) is JsonObject o ? new CombatState(o) : null;
        }
        catch (JsonException)
        {
            return null;
        }
    }

    public static CombatState? Read(GameHost host, bool withParty) => Parse(host.Flash("getCombatState", withParty));

    public bool Alive => Number(_o, "hp") > 0;
    public bool HasTarget => GameHost.Bool(_o, "hasTarget");

    private static double Number(JsonNode? node, string key)
        => node?[key] is JsonValue v && v.TryGetValue(out double d) && double.IsFinite(d) ? d : 0;

    /// <summary>
    /// The number an aura rule compares: the larger of the HUD stack count and the summed values of the
    /// aura's entries, worked out by BeastQuest. 0 when the aura is absent or there is no target.
    /// </summary>
    public float AuraRule(bool target, string name)
    {
        if ((target && !HasTarget) || _o[target ? "targetAuras" : "selfAuras"] is not JsonObject auras)
            return 0;
        return (float)Number(auras[name.ToLowerInvariant()] as JsonObject, "rule");
    }

    private bool Holds(AuraCheck c)
    {
        float v = AuraRule(c.Target, c.Name);
        return c.Greater ? v >= c.Value : v <= c.Value;
    }

    /// <summary>A health or mana rule. Percent compares the whole part; with no maximum it does not hold.</summary>
    private static bool Holds(SkillRule r, double value, double max)
    {
        if (r.Percent)
        {
            if (max <= 0)
                return false;
            value = Math.Truncate(value / max * 100.0);
        }
        return r.Greater ? value >= r.Value : value <= r.Value;
    }

    public bool Holds(SkillRule r) => r.Kind switch
    {
        RuleKind.Health => Alive && Holds(r, Number(_o, "hp"), Number(_o, "maxHp")),
        RuleKind.Mana => Holds(r, Number(_o, "mp"), Number(_o, "maxMp")),
        RuleKind.PartyHealth => (_o["party"] as JsonArray)?.Any(m => Number(m, "hp") > 0 && Holds(r, Number(m, "hp"), Number(m, "maxHp"))) == true,
        RuleKind.Aura => Holds(r.Auras![0]),
        RuleKind.AuraGroup => r.AnyAura ? r.Auras!.Any(Holds) : r.Auras!.All(Holds),
        _ => true,
    };
}
