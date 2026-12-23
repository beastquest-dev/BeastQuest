namespace Skua.Core.Models.Monsters
{
    /// <summary>A monster of the map.</summary>
    [JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
    public class Monster
    {
        /// <summary>The kind of monster.</summary>
        [JsonProperty("MonID"), JsonConverter(typeof(LooseValue))]
        public int ID { get; set; }

        /// <summary>This one monster in this map.</summary>
        [JsonProperty("MonMapID"), JsonConverter(typeof(LooseValue))]
        public int MapID { get; set; }

        [JsonProperty("strMonName")]
        public string Name { get; set; } = string.Empty;

        [JsonProperty("strMonFileName")]
        public string FileName { get; set; } = string.Empty;

        [JsonProperty("sRace")]
        public string Race { get; set; } = string.Empty;

        /// <summary>The cell it stands in.</summary>
        [JsonProperty("strFrame")]
        public string Cell { get; set; } = string.Empty;

        [JsonProperty("intHP"), JsonConverter(typeof(LooseValue))]
        public int HP { get; set; }

        [JsonProperty("intHPMax"), JsonConverter(typeof(LooseValue))]
        public int MaxHP { get; set; }

        /// <summary>0 dead, 1 idle, 2 in combat.</summary>
        [JsonProperty("intState"), JsonConverter(typeof(LooseValue))]
        public int State { get; set; }

        public bool Alive => HP > 0 && State > 0;

        public override string ToString() => $"{Name} [{ID}] #{MapID} in {Cell}";
    }
}

namespace Skua.Core.Models.Players
{
    /// <summary>A player of the room.</summary>
    [JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
    public class PlayerInfo
    {
        [JsonProperty("strFrame")]
        public string Cell { get; set; } = string.Empty;

        [JsonProperty("strPad")]
        public string Pad { get; set; } = string.Empty;

        [JsonProperty("intHP"), JsonConverter(typeof(LooseValue))]
        public int HP { get; set; }
    }

    /// <summary>Combat stats of the player.</summary>
    [JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
    public class PlayerStats
    {
        /// <summary>A fraction: 0.5 is 50 percent.</summary>
        [JsonProperty("$tha"), JsonConverter(typeof(LooseValue))]
        public float Haste { get; set; }

        [JsonProperty("$tcr"), JsonConverter(typeof(LooseValue))]
        public float CriticalChance { get; set; }

        [JsonProperty("$scm"), JsonConverter(typeof(LooseValue))]
        public float CriticalMultiplier { get; set; }

        [JsonProperty("$tdo"), JsonConverter(typeof(LooseValue))]
        public float EvasionChance { get; set; }

        [JsonProperty("$STR"), JsonConverter(typeof(LooseValue))]
        public int Strength { get; set; }

        [JsonProperty("$INT"), JsonConverter(typeof(LooseValue))]
        public int Intellect { get; set; }

        [JsonProperty("$END"), JsonConverter(typeof(LooseValue))]
        public int Endurance { get; set; }

        [JsonProperty("$DEX"), JsonConverter(typeof(LooseValue))]
        public int Dexterity { get; set; }

        [JsonProperty("$WIS"), JsonConverter(typeof(LooseValue))]
        public int Wisdom { get; set; }

        [JsonProperty("$LCK"), JsonConverter(typeof(LooseValue))]
        public int Luck { get; set; }

        [JsonProperty("$ap"), JsonConverter(typeof(LooseValue))]
        public int AttackPower { get; set; }

        [JsonProperty("$sp"), JsonConverter(typeof(LooseValue))]
        public int SpellPower { get; set; }
    }
}

namespace Skua.Core.Models.Auras
{
    /// <summary>A buff or debuff.</summary>
    [JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
    public class Aura
    {
        [JsonProperty("nam")]
        public string Name { get; set; } = string.Empty;

        /// <summary>Stack count or strength; 1 when the game sends none.</summary>
        [JsonProperty("val"), JsonConverter(typeof(LooseValue))]
        public float Value { get; set; } = 1;

        /// <summary>Whole seconds.</summary>
        [JsonProperty("dur"), JsonConverter(typeof(LooseValue))]
        public int Duration { get; set; }

        /// <summary>When it was applied, in milliseconds.</summary>
        [JsonProperty("ts"), JsonConverter(typeof(LooseValue))]
        public long UnixTimeStamp { get; set; }

        /// <summary>Seconds left, as older scripts ask for it.</summary>
        public int SecondsRemaining() => RemainingTime;

        /// <summary>Seconds left, 0 once it expired.</summary>
        public int RemainingTime
        {
            get
            {
                if (UnixTimeStamp <= 0)
                    return Duration;
                long passed = (DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() - UnixTimeStamp) / 1000;
                return (int)Math.Clamp(Duration - passed, 0, Math.Max(0, Duration));
            }
        }
    }
}

namespace Skua.Core.Models.Factions
{
    /// <summary>Reputation with one faction.</summary>
    [JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
    public class Faction
    {
        [JsonProperty("sName")]
        public string Name { get; set; } = string.Empty;

        /// <summary>1 to 10.</summary>
        [JsonProperty("iRank"), JsonConverter(typeof(LooseValue))]
        public int Rank { get; set; }

        /// <summary>Points earned inside the current rank.</summary>
        [JsonProperty("iSpillRep"), JsonConverter(typeof(LooseValue))]
        public int Rep { get; set; }

        [JsonProperty("iRepToRank"), JsonConverter(typeof(LooseValue))]
        private int RankSize { get; set; }

        /// <summary>Points still missing to the next rank, 0 at the top rank.</summary>
        public int RemainingRep => Math.Max(0, RankSize - Rep);
    }
}

namespace Skua.Core.Models.Servers
{
    /// <summary>A game server. Two are equal when the name is.</summary>
    [JsonObject(MemberSerialization.OptIn, ItemNullValueHandling = NullValueHandling.Ignore)]
    public class Server : IEquatable<Server>
    {
        [JsonProperty("sIP")]
        public string IP { get; set; } = string.Empty;

        [JsonProperty("iMax"), JsonConverter(typeof(LooseValue))]
        public int MaxPlayers { get; set; }

        [JsonProperty("sName")]
        public string Name { get; set; } = string.Empty;

        [JsonProperty("bOnline"), JsonConverter(typeof(LooseValue))]
        public bool Online { get; set; }

        [JsonProperty("iCount"), JsonConverter(typeof(LooseValue))]
        public int PlayerCount { get; set; }

        [JsonProperty("iPort"), JsonConverter(typeof(LooseValue))]
        public int Port { get; set; }

        /// <summary>Only members can join.</summary>
        [JsonProperty("bUpg"), JsonConverter(typeof(LooseValue))]
        public bool Upgrade { get; set; }

        public bool Equals(Server? other) => other?.Name == Name;
        public override bool Equals(object? obj) => Equals(obj as Server);
        public override int GetHashCode() => Name.GetHashCode();
        public override string ToString() => Name;
    }
}

namespace Skua.Core.Models.Skills
{
    /// <summary>How a rotation treats a skill on cooldown.</summary>
    public enum SkillUseMode
    {
        /// <summary>Skip it.</summary>
        UseIfAvailable,
        /// <summary>Wait for it.</summary>
        WaitForCooldown,
    }

    /// <summary>Which saved rotation of a class to use. The names are the keys of AdvancedSkills.json.</summary>
    public enum ClassUseMode
    {
        Base,
        Atk,
        Def,
        Dodge,
        Farm,
        Solo,
        Supp,
        Ultra,
    }
}
