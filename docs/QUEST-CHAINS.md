# Quest chains

A quest chain is a short list of quest steps that BeastQuest turns into an ordinary bot script.
It is a JSON file with the extension `.bqchain`. One line is one quest step: the quest ID, the
map, the cell and pad, the monsters, the item and how many. You can write one by hand, make one in
**Scripts > New quest chain**, or answer a few questions in **Scripts > Templates**. Saved chains
go into the `My scripts` folder of the library (`~/Documents/BeastQuest/Scripts/My scripts/`).

## What running a chain does

1. **Story lines** run once, top to bottom. Before travelling for a quest, BeastQuest asks the
   game whether you already turned that quest in. If you did, the quest's lines are skipped
   without travelling. If the game cannot say, the quest is done again (redoing is safer than
   skipping).
2. **Farm lines** (optional) then repeat for the number of passes you set. `0` passes repeats
   until you stop it.
3. Each step has a named phase and a time limit: travelling 60 s, accepting the quest 15 s,
   hunting 120 s with no progress (a kill or a new item resets the clock), turning in 15 s,
   respawning 45 s. When a limit runs out the chain stops and says what it was trying and the
   likely cause, for example: *Turning in quest 1 (story line 1) did not finish within 15
   seconds. Likely cause: an item the quest needs is missing, or the quest is not in progress.*
4. Progress shows next to the **Run Bot** pill, in the Bot window and in the Scripts window, and
   control clients get it as the `bot.progress` event and in `state` (`bot.progress`).

A chain compiles onto the same steps a `.gbot` uses, so the Scripts window shows its plain-words
preview and risk flags when you open it, just like a `.gbot`. A chain can never open a shop, buy, sell, move bank items or send a raw game message:
none of its fields can say so.

## Running and trading (every script)

A script starts as soon as you press Run, and it can buy, sell, trade and bank. Nothing is asked
first. One check still stands behind every way a script starts: the Bot window's Start, hotkeys,
the top bar, the Scripts window, `bot.start` and `scripts.run` from a control client, a quest
chain, and every script a running script starts with `LoadBot`.

- **Look first if you like.** A script's preview lists its steps and risks, and each shop, item
  and bank move, with the shop ID. Open it from Farm at any time.
- **One run, one permission.** The right to trade belongs to the run. It ends when you press Stop,
  when the run ends and when another character logs in.
- **The bytes that were read.** A run uses the exact files read at its start. A `LoadBot` file that
  changed after that is refused.
- **Always refused.** Shop 399 and the other blocked shops, a chain of scripts nested deeper than
  the check goes (8 deep), and scripts nested more than 16 deep while running.
- **AI Control.** An agent needs "Allow risky actions" to start a script that trades.
- **Steps the engine cannot run** are named in the preview, by type and step
  number, and each skip is written to the script log as it happens.

Steps built by hand in the Bot window (after clearing every step) are the owner's own and run
without this check.

## The file

```text
{
  "format": "beastquest-chain",   required, always this
  "version": 1,                   required
  "name": "...",                  shown in Scripts and in progress
  "description": "...",           optional
  "steps": [ line, ... ],         story lines (may be empty when there is a farm section)
  "farm": { "steps": [ line, ... ], "passes": N },   optional; 0 passes = until stopped
  "drops": { "keep": [...], "reject": [...], "reject_others": false }   optional drop filter
}
```

Each line:

| field | meaning | default |
|---|---|---|
| `quest` | Quest ID. Leave it out for a plain hunt with no quest. | none |
| `map` | Map name, no spaces. A room number after a dash is allowed (`battleon-1234`). | required |
| `cell`, `pad` | Where to stand after joining. | `Enter`, `Spawn` |
| `monsters` | Monsters to hunt. With an item, any of them may drop it. | none |
| `item` | Item to collect. Without one, a quest line hunts until the quest is ready to turn in. | none |
| `count` | How many of the item. | `1` |
| `temp` | The item is a quest (temporary) item. | `false` |
| `reward` | Reward item ID to pick when the quest offers a choice. | none |
| `note` | Free text for you; ignored when running. | none |

Rules the checker enforces, in plain words when broken:

- Lines next to each other with the same quest are one quest: it is accepted on the first of
  them and turned in after the last.
- A quest line that hunts with no item must be the last line of its quest (it runs until the
  quest is ready).
- A line with an item names at least one monster. One item per line.
- A line with no quest needs a monster to hunt.
- At most 200 lines; counts and passes up to 100000.
- Items named on lines are always kept by the chain's drop filter. A drop filter that would throw
  away every drop is refused.

## Worked example 1: a short story with a farm afterward

```json
{
  "format": "beastquest-chain",
  "version": 1,
  "name": "Swamp errands",
  "description": "Three quests in order, then the last one five more times.",
  "steps": [
    { "quest": 4001, "map": "swamp", "monsters": ["Frogzard"], "item": "Frogzard Tongue", "count": 5, "temp": true },
    { "quest": 4001, "map": "swamp", "monsters": ["Bog Lurker"], "item": "Murky Water", "count": 2, "temp": true },
    { "quest": 4002, "map": "swamp", "cell": "r3", "pad": "Left", "monsters": ["Swamp Witch"] },
    { "quest": 4003, "map": "battleon", "note": "Talk quest: accept and turn in." }
  ],
  "farm": {
    "steps": [
      { "quest": 4003, "map": "battleon", "reward": 50123 }
    ],
    "passes": 5
  }
}
```

What happens:

1. Quest 4001: if it was turned in before, both of its lines are skipped. Otherwise BeastQuest
   joins `swamp`, accepts 4001, hunts Frogzard until it holds 5 Frogzard Tongue, hunts Bog Lurker
   for 2 Murky Water, and turns 4001 in.
2. Quest 4002: joins `swamp` at cell `r3`, pad `Left`, accepts it and hunts Swamp Witch until the
   quest is ready, then turns it in.
3. Quest 4003: joins `battleon`, accepts and turns it in.
4. Farm: five passes of quest 4003, picking reward item 50123 each time, then the chain logs that
   it finished and stops.

The quest IDs, maps and items here are examples; use the Quest Loader (Tools > Shop & Quest
Loader) or the Templates window to find the real ones.

## Worked example 2: monster drops with a drop filter, until stopped

```json
{
  "format": "beastquest-chain",
  "version": 1,
  "name": "Shard farm",
  "farm": {
    "steps": [
      { "map": "shadowfall", "monsters": ["Shadow Warrior", "Shadow Guard"], "item": "Shadow Shard", "count": 500 },
      { "map": "shadowfall", "monsters": ["Shadow Warrior"], "item": "Dark Ember", "count": 100 }
    ],
    "passes": 0
  },
  "drops": {
    "keep": ["*Gem*", "#12345"],
    "reject": ["[Pet]"],
    "reject_others": true
  }
}
```

What happens: there are no story lines and no quests. Each pass hunts until you hold 500 Shadow
Shard, then 100 Dark Ember; with `passes` set to `0` it keeps going until you stop it. While it
runs, its drop filter is in force: Shadow Shard and Dark Ember (named on lines), anything with
"Gem" in the name and item 12345 are taken; pets and everything else are turned down. Drop
actions go one at a time with a short gap and back off when the server says to slow down. When
the chain stops, your own drop filter (Tools > Drop filter) is back in force.

## Drop filter rules

`keep` and `reject` take one rule each:

- `Dragon Scale`: that item name (case ignored)
- `*Gem*`, `Shadow *`: `*` matches any run of characters
- `#12345`: that item ID
- `[Item]`, `[Pet]`, `[Armor]`: that category
- `[AC]`: any AC item

Keep wins over reject. `reject_others` turns down everything no keep rule matches, and needs at
least one keep rule.

## Control clients

`scripts.search {"format": "chain"}` lists chains, `scripts.preview` shows the compiled steps
and flags, and `scripts.run` runs one. `bot.load` takes a
`.bqchain` path. See `docs/CONTROL-PROTOCOL.md`.

## Templates

**Scripts > Templates** makes a chain from a few questions and opens it in the editor, where you
check it and save it into `My scripts`:

- **Quest chain**: pick quests in order; each quest's required items are placed on the map and
  monsters community scripts farm them from. Anything the data cannot place is listed for you to
  fill in. Optionally repeat one of the quests afterward.
- **Pick quest rewards**: one repeatable quest, the reward to pick, how many turn-ins.
- **Monster drops**: a map, its monsters, the drops you want and how many.
- **Merge shop planner** (read only): lists what a merge shop needs and where each part drops,
  read from the community merge script in your library and the reference data. It never buys and
  makes no script.

The answers come from reference data in `~/Documents/BeastQuest/Data/` (quests, items, monsters
by map, drops seen in community scripts, shops seen in them). Copy or refresh it with
`bun scripts/import-reference-data.ts` from the project folder; nothing is asked of the game
server.
