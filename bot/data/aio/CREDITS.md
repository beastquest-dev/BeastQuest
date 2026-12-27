# Credits

The facts in `classes.json`, `reputations.json`, `reputation-farms.json`, `stories.json`, `story-drops.json`, `story-quests.json` and `story-reasons.json` come from the [AQW Wiki](http://aqwwiki.wikidot.com/) and its contributors. Every record carries the page address it came from and the date it was read.

Licence: [Creative Commons Attribution-ShareAlike 3.0](https://creativecommons.org/licenses/by-sa/3.0/). These seven JSON files are shared under the same licence.

What was changed:

- Only facts were taken (names, requirements, prices, flags), as short values. No descriptions were copied.
- The values were reorganised into our own JSON records.
- A value the page does not state is `null`.
- `csvMember` is not from the wiki. It comes from our `quests.csv` and says so in its `source` field.
- In `reputation-farms.json`, quest numbers, levels, ranks, map names and part of the monsters come from our own lists. A fact neither source gives is named under `missing`.
- In `story-drops.json`, which story quests ask for an item, and part of the map and monster names, come from our own lists. Only drops those lists lack are in it, and drops whose item name belongs to several items, each with the quests it is for. A monster no source puts on one place is left out.
- In `story-quests.json`, the quest numbers and part of the map and monster names come from our own lists. Only story quests those lists have no items for are in it.
- In `story-reasons.json`, the quest numbers and item names come from our own lists, and the sentences are ours. From the wiki come only which steps are a talk or a click, and on which map.
- In `stories.json`, story names, seasons and notes on closed stories come from the wiki page named in each record. The slot numbers come from our own quest data.

## Quest and item lists

[lists.gz](../lists.gz) holds the quest, item, monster, drop and shop lists the app uses when the owner has none. Which things a quest asks for and gives, what a monster drops and where it stands, and what a shop sells are adapted from the [AQW Wiki](https://aqwwiki.wikidot.com/) and its contributors, shared under [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/).

The game's own numbers (quest, item and shop IDs, story steps, reputation numbers, marks, amounts and stack sizes) and the game's spelling of names are not on the wiki. They come from the quest data that the Skua project records from the game, and from scripts players share. So do the needs of a quest the wiki does not have, or where the two disagree. No descriptions, scripts or script names are in it. `scripts/aqw-wiki/lists.ts` makes the file.

## Offline lookup

The adjacent [wiki.gzpack](../wiki.gzpack) contains structured facts adapted from the [AQW Wiki](https://aqwwiki.wikidot.com/) and its contributors, shared under [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/). The export selects names, locations, marks, numbers and relationships, groups them by subject and adds a search index. Each result links to its source page. Verified game IDs come from BeastQuest's reference lists.
