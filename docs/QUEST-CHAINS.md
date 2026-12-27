# Quest chains

A quest chain is a short list of quest, hunt, shop and bank steps that BeastQuest turns into an ordinary bot script.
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
preview and risk flags when you open it, just like a `.gbot`. A chain can buy, merge, move items
to and from the bank and wear an item, but only through the action lines described below. It can
never sell, trade, delete or send a raw game message: none of its fields can say so.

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
  "version": 1,                   required; 2 when a line has an action or a rank, 3 when a line has a click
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
| `map` | Map name, no spaces. A room number after a dash is allowed (`battleon-1234`). | required (optional on an action line) |
| `cell`, `pad` | Where to stand after joining. | `Enter`, `Spawn` |
| `monsters` | Monsters to hunt. With an item, any of them may drop it. | none |
| `item` | Item to collect. Without one, a quest line hunts until the quest is ready to turn in. | none |
| `count` | How many of the item. | `1` |
| `temp` | The item is a quest (temporary) item. | `false` |
| `click` | Map item to click for the item, by its ID on that map (see below). No monsters on such a line. | none |
| `reward` | Reward item ID to pick when the quest offers a choice. | none |
| `action` | Buy, merge, bank or wear (see below). Such a line has no quest, monsters or item. | none |
| `rank` | Farm hunt line with no quest or item: hunt again until the worn class is this rank. | none |
| `note` | Free text for you; ignored when running. | none |

Rules the checker enforces, in plain words when broken:

- Lines next to each other with the same quest are one quest: it is accepted on the first of
  them and turned in after the last.
- A quest line that hunts with no item must be the last line of its quest (it runs until the
  quest is ready).
- A line with an item names at least one monster, or a `click`. One item per line.
- A line with no quest needs a monster to hunt.
- At most 200 lines; counts and passes up to 100000.
- Items named on lines are always kept by the chain's drop filter. A drop filter that would throw
  away every drop is refused.

## Shop, bank and class lines

Chains with an `action` or a `rank` say `"version": 2`. Version 1 files run as before, and an
older BeastQuest refuses a file with a newer version than it knows and says which it reads.

```text
{ "map": "battleon", "action": { "kind": "buy", "shop": 41, "item": "Health Potion", "count": 5, "price": 100 } }
{ "map": "museum", "action": { "kind": "merge", "shop": 1234, "item": "New Blade",
    "eats": [ { "item": "Blade Shard", "count": 10 } ] } }
{ "action": { "kind": "bank_out", "item": "Old Class" } }
{ "action": { "kind": "wear", "item": "Old Class" } }
{ "action": { "kind": "bank_in", "item": "Blade Shard" } }
{ "map": "battleon", "monsters": ["Wolf"], "rank": 10 }
```

| action | fields |
|---|---|
| `buy` | `shop`, `item`, `count` (how many you should own, bag and bank together, 1), `ac`, `price` |
| `merge` | the same, plus `eats`: every item one merge uses up, with its count |
| `bank_in`, `bank_out` | `item`, `count` (leave out for all) |
| `wear` | `item` (a class or other item already in the bag) |

- **Listed before the run.** The preview names every purchase, merge and bank move with the item,
  count, shop and price. A price you left out shows as "price not known". A move in the
  farm section is marked "each pass", or "up to N times" when the farm has a pass count.
- **Gold and ACs.** `price` is for one purchase. A line that costs ACs must say `"ac": true`. A run
  with such a line is refused before it starts unless it comes with an AC allowance that covers
  it. ACs are also counted while the run goes: a purchase that would pass the allowance is not
  sent, and a purchase the game never answers still counts. The allowance defaults to 0. Only AIO Beast can supply one for a specific class purchase the player approved within their AC limit. Reloading or replaying the chain carries no allowance.
- **A higher price stops the run.** If the shop asks more than the `price` on the line, nothing
  is bought. A shop that asks for ACs where the line says gold is refused too.
- **Exact listing.** The item and shop item IDs must be available. If names repeat, exactly one listing must match the line's price and currency. The shop, IDs, price, currency, run, account and permission are checked again before sending. An equipped merge ingredient stops the purchase.
- **Safe to run twice.** Owned already (in the bag or the bank) is not bought again, and a move
  that already happened is not repeated.
- **Bag and bank must be read.** When the game has not sent the bag or the bank list, buy, merge
  and bank lines stop. Nothing is bought or moved.
- **Plain stops.** Full bag or bank, not enough gold, missing level or membership, a shop without
  the item and a shop that does not open each stop the run with their own reason. A purchase
  counts only when the item is really in the bag afterward.
- **Rights.** The run needs shop, trade or bank rights as its lines require, or it is refused
  before the first step. AIO Beast's own class chains use Shop for their listed purchases and Bank for their listed moves, with Trade and raw packets withheld. The engine checks the character and exact steps again at start.
- **Spend log.** Each purchase is recorded with the run that made it.
- These lines cannot be saved as a `.gbot` file.

## Map item lines

Some quests want an item you pick up by clicking something on the map. A line with a `click` does
that. Chains with one say `"version": 3`.

```json
{
  "format": "beastquest-chain",
  "version": 3,
  "name": "Example map item",
  "steps": [
    { "quest": 4003, "map": "swamp", "cell": "r2", "pad": "Left", "click": 1234,
      "item": "Lost Lantern", "count": 3, "temp": true }
  ]
}
```

- **What it needs.** The map, the cell and pad to stand at, the click's ID, the item it gives and
  how many (1 to 100). Say `"temp": true` for a quest item.
- **Looks first.** The item is looked for before every click, so nothing is clicked when you already
  have enough.
- **Stands on a real pad.** If the room doesn't have the pad you wrote, you're moved to one it has.
- **Same click, same pace.** It is the map item step `.gbot` scripts use, at the same pace. After a
  click it waits a few seconds more for the item, so a slow server doesn't use up the extra tries.
- **A few extra tries.** The line clicks at most 4 times more than the count.
- **Stops when it doesn't work.** If the item still isn't in your bag or quest items after that, the
  run stops and names the item and the map.
- **IDs are not guessed.** The IDs above are made up. When you don't know a click's ID, leave the
  line out and pick the item up yourself.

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

The answers come from the quest, item, monster, drop and shop lists inside the app, made from the
AQW Wiki (CC BY-SA 3.0). If you put lists of your own in `~/Documents/BeastQuest/Data/`, all five
files, those are used instead. Nothing is asked of the game server.
