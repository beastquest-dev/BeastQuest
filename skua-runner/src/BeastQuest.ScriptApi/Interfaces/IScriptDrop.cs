namespace Skua.Core.Interfaces;

/// <summary>Wanted drops are kept as a set of names and ids.</summary>
public interface IScriptDrop
{
    /// <summary>Names waiting in the drop list.</summary>
    IEnumerable<string> CurrentDrops { get; }

    /// <summary>The same drops as items.</summary>
    IEnumerable<ItemBase> CurrentDropInfos { get; }

    /// <summary>Wanted names.</summary>
    IEnumerable<string> ToPickup { get; }

    /// <summary>Wanted ids.</summary>
    IEnumerable<int> ToPickupIDs { get; }

    /// <summary>While the loop runs, decline every drop that is not wanted.</summary>
    bool RejectElse { get; set; }

    /// <summary>Adds names to the wanted set.</summary>
    void Add(params string[] names);

    /// <summary>Adds ids to the wanted set.</summary>
    void Add(params int[] ids);

    /// <summary>Takes names out of the wanted set.</summary>
    void Remove(params string[] names);

    /// <summary>Takes ids out of the wanted set.</summary>
    void Remove(params int[] ids);

    /// <summary>Empties the wanted set.</summary>
    void Clear();

    /// <summary>True when a drop of that name waits in the list.</summary>
    bool Exists(string name)
        => CurrentDrops.Any(drop => drop.Equals(name.Trim(), StringComparison.OrdinalIgnoreCase));

    /// <summary>Same, by item id.</summary>
    bool Exists(int id)
        => CurrentDropInfos.Any(drop => drop.ID == id);

    /// <summary>Takes one waiting drop now.</summary>
    void Pickup(string name);

    /// <summary>Same, by item id.</summary>
    void Pickup(int id);

    /// <summary>Takes all the named drops.</summary>
    void Pickup(params string[] names);

    /// <summary>Takes all drops with these ids.</summary>
    void Pickup(params int[] ids);

    /// <summary>Declines every waiting drop except these.</summary>
    void RejectExcept(params string[] names);

    /// <summary>Same, by item id.</summary>
    void RejectExcept(params int[] ids);

    /// <summary>Starts the pickup loop: about once a second, take what is wanted.</summary>
    void Start();

    /// <summary>Stops the loop and waits for it.</summary>
    void Stop();

    /// <summary>Same without blocking.</summary>
    ValueTask StopAsync();

    /// <summary>Extra pause of the grabber between two rounds, in milliseconds.</summary>
    int Interval { get; set; }

    /// <summary>The grabber is running.</summary>
    bool Enabled { get; }
}
