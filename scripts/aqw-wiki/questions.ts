#!/usr/bin/env bun
// Asks the encyclopedia questions whose answers were checked by hand against the wiki page's own
// text (not against our reader) on 20261224. Run: bun scripts/aqw-wiki/questions.ts [--all]
// Facts from the AQW Wiki (aqwwiki.wikidot.com), CC BY-SA 3.0.

type Question = {
  ask: string;            // what a player would ask
  run: string[];          // the aqw command that should answer it
  want: (string | RegExp)[]; // all of these must be in the answer
  never?: (string | RegExp)[];
  page: string;           // where the answer was checked
  hard?: "shared name" | "versions" | "gone or seasonal" | "spelling" | "unknown";
};

export const QUESTIONS: Question[] = [
  // Quests
  { ask: "What does quest 3956 need, and who drops it?", run: ["quest", "3956"], want: ["Quick as silver", "Quicker Silver: Arctic Eel", "once a day", "100 gold"], page: "syrrus-quests" },
  { ask: "Which monster drops the Geodes for Material Horc in a Material World?", run: ["quest", "Material Horc in a Material World"], want: ["10x Geode: Crystal-Rock", "10x Tusks: Rhison", "members only", "1202"], page: "sput-s-quests" },
  { ask: "How many Shadow Canvas does Shadow Embargo need?", run: ["quest", "shadow embargo"], want: ["5x Shadow Canvas: Shadow Creeper", "5000 Yokai rep", "once a day"], page: "daily-quest-board-s-quests" },
  { ask: "Who drops Large Strength Drain?", run: ["quest", "2030"], want: ["10x Large Strength Drain", "Doomwood Ectomancer", "Doomwood Soldier", "Final Strength Drain"], page: "knave1-s-quests" },
  { ask: "What does A Tainted Deal pay?", run: ["quest", "A Tainted Deal"], want: ["50x Tainted Gem", "500 Dreadrock rep", "900 gold", /5x Dark Crystal Shard|Dark Crystal Shard x5/], page: "enn-tropy-s-quests" },
  { ask: "What comes before quest 2103?", run: ["quest", "2103"], want: ["Almighty Aluminum Enchantment", "First do: Mine Crafting"], never: ["RARE"], page: "artix-s-quests" },
  { ask: "And before quest 2109?", run: ["quest", "2109"], want: ["Pious Platinum Enchantment", "First do: Mine Crafting"], never: ["RARE"], page: "artix-s-quests" },
  { ask: "Who gives Find the Runes!?", run: ["quest", "2937"], want: ["Find the Runes!", "Valencia", "First do: Find the Blade!"], never: ["members only"], page: "valencia-s-quests" },
  { ask: "What does the old Secret Map quest need?", run: ["quest", "Secret Map"], want: ["Shiny Key: Zardman Grunt", "RARE"], page: "zhoom-s-quests", hard: "gone or seasonal" },
  { ask: "Which quest asks for a Secret Map?", run: ["quest", "Beta Berserker: Secret Map Quest"], want: ["1x Secret Map: Boss Zardman"], page: "zhoom-s-quests", hard: "shared name" },
  { ask: "Can I still do quest 3050?", run: ["quest", "3050"], want: ["Help Professor Warlic", "First do: Welcome to Dragonrune Hall"], never: ["RARE", "Status:"], page: "warlic-s-quests", hard: "gone or seasonal" },
  { ask: "Can I do quest 3048 all year?", run: ["quest", "3048"], want: ["Help Professor Mueran", "Dragonrune Hall"], never: ["RARE", "time of year"], page: "mueran-s-quests", hard: "gone or seasonal" },
  { ask: "When can I do Exhibit on Ice?", run: ["quest", "9505"], want: ["Exhibit on Ice", "only at its time of year", "Glace"], page: "mueran-s-quests", hard: "gone or seasonal" },
  { ask: "Can I still do quest 3298?", run: ["quest", "3298"], want: ["Elements of Research"], never: ["RARE", "members only"], page: "warlic-s-quests", hard: "gone or seasonal" },
  { ask: "Is quest 3299 open to everyone?", run: ["quest", "3299"], want: ["Elemental Mastery: Study Session", "members only", "once a day"], never: ["RARE"], page: "warlic-s-quests", hard: "gone or seasonal" },
  { ask: "Is Destroy the Good always there?", run: ["quest", "destroy the good"], want: ["only at its time of year", "Dage"], page: "dage-the-evil-s-quests", hard: "gone or seasonal" },
  { ask: "There are two quests called A Dire Situation: does it say so?", run: ["quest", "a dire situation"], want: ["Shared name", "constantin-s-quests", "516"], page: "constantin-s-quests", hard: "shared name" },
  // Monsters
  { ask: "How much HP does a Stone Golem have?", run: ["Stone Golem"], want: ["2 versions", "level 12, 2,200 HP", "level 17, 4,580 HP"], page: "stone-golem", hard: "versions" },
  { ask: "Which Stone Golem is in Cornelis?", run: ["stone golem"], want: [/level 12, 2,200 HP, 2 stars, in .*cornelis/i], page: "stone-golem", hard: "versions" },
  { ask: "How strong is the toughest Tunneling Zombie?", run: ["tunneling zombie"], want: ["3 versions", "level 11, 1,040 HP", "level 22, 3,050 HP", "level 44, 7,160 HP"], page: "tunneling-zombie", hard: "versions" },
  { ask: "How much HP does Lionfang have?", run: ["Chaos Lord Lionfang"], want: ["level 46, 60,000 HP", "level 50, 84,920 HP"], page: "chaos-lord-lionfang-monster", hard: "versions" },
  { ask: "Which Sneak drops the Grappling Hook?", run: ["drops", "sneak"], want: ["Grappling Hook [Fear of Snakes?]", "level 15, 2,790 HP", "level 38, 3,700 HP"], page: "sneak-monster", hard: "versions" },
  { ask: "How many Frogzards are there?", run: ["frogzard"], want: ["6 versions", "Tower Key [Key to the Tower]"], page: "frogzard", hard: "versions" },
  { ask: "Which quests is Greenguard Dragon for?", run: ["drops", "greenguard dragon"], want: ["Black Knight Chest Piece [Hardly Suiting Armor]", "Dragon's Horn [Dragon Might]"], page: "greenguard-dragon" },
  { ask: "What does Legion Maw drop?", run: ["drops", "legion maws"], want: ["Jagged Canines [Jagged Canines]", "Mega Legion Medal", "2,920 HP"], page: "legion-maw", hard: "spelling" },
  { ask: "Is Cupid's Arrow there all year?", run: ["drops", "undead cherub"], want: [/Cupid's Arrow \[Spooky Cupid\] \(seasonal\)/, "1,350 HP"], page: "undead-cherub", hard: "gone or seasonal" },
  // Places
  { ask: "What is the Eternal Chaos room?", run: ["Eternal Chaos"], want: ["/join eternalchaos", "up to 7 players", "Chaos Time Fairy x2", "Eternal Chaos Merge"], page: "eternal-chaos" },
  { ask: "How do I join Shifting Pyramid B?", run: ["shifting pyramid b"], want: ["/join whitehole2", "up to 6 players", "Dimensional Crystal (Level 25) x19"], page: "shifting-pyramid-b" },
  { ask: "How many fit into Lich War?", run: ["lich war"], want: ["/join lichwar", "up to 20 players", "Grimskull's Quests"], page: "lich-war" },
  { ask: "What is in /join heromart?", run: ["heromart"], want: ["/join heromart", "up to 6 players", "Stryche"], page: "heromart" },
  { ask: "How do I get to Death of Games?", run: ["where", "death of games"], want: ["/join deathofgames"], page: "death-of-games-location", hard: "shared name" },
  // Shops
  { ask: "What does the Battleon Destroyer Helm cost?", run: ["how", "Battleon Destroyer Helm"], want: ["Destiny Merge", "100x Chaos War Medal, 10,000 Gold"], page: "destiny-merge" },
  { ask: "And the Evacuation Protocol Suit?", run: ["how", "evacuation protocol suit"], want: ["4x Gold Voucher 25k", "12x Undine Visitor Badge", "100x Sundered Tentacle"], page: "twilight-zone-merge" },
  { ask: "What is Tiger's Idol FX Rune's price?", run: ["how", "tigers idol fx rune"], want: ["17x Treasure Potion"], page: "doom-merge-2", hard: "spelling" },
  // Things it must not pretend to know
  { ask: "What if the thing doesn't exist?", run: ["zzqqxx"], want: ["Nothing here is called"], page: "", hard: "unknown" },
  { ask: "Where does quest 2103's Aluminum come from?", run: ["quest", "2103"], want: ["Aluminum: the wiki doesn't say where"], page: "artix-s-quests", hard: "unknown" },

  // Items and classes
  { ask: "How do I get the Void Highlord class?", run: ["how", "void highlord"], want: ["15x Roentgenium of Nulgath", "Void Crystal A", "Void Crystal B", "/join tercessuinotlim"], page: "void-highlord-class", hard: "shared name" },
  { ask: "Which rank does Void Highlord need for Highlord's Gaze?", run: ["void highlord (class)"], want: ["Tank Melee", "Highlord's Gaze (rank 2)", "Unshackle (rank 3)"], page: "void-highlord-class" },
  { ask: "Can I still get the Giftbox class?", run: ["giftbox (class)"], want: ["RARE", "no longer available", "Simple Strike (rank 1)"], page: "giftbox-class", hard: "gone or seasonal" },
  { ask: "Which Prismatic ClawSuit can still come back?", run: ["prismatic clawsuit"], want: [/Seasonal Version\): (?!.*RARE)/, /2013 Version\).*RARE/, /2012 Version\).*RARE/, "0 AC"], page: "prismatic-clawsuit", hard: "versions" },
  { ask: "Who drops Dark Energy?", run: ["how", "dark energy (misc)"], want: ["Shadow Creeper", "/join bludrut2"], page: "dark-energy-misc", hard: "shared name" },
  { ask: "Which quest gives the most Brightoak reputation, and who gives it?", run: ["brightoak faction"], want: ["Fungi for a Fun Guy: +3,000", "Aven Greywhorl", "Ravinos Brightglade"], page: "brightoak-faction" },
  { ask: "When is Frostval?", run: ["frostval"], want: ["When: December", "Christmas"], page: "frostval" },
  { ask: "When is Mogloween?", run: ["mogloween"], want: ["When: October", "Halloween"], page: "mogloween" },
  { ask: "How many players fit in Tunnel of Love?", run: ["tunnel of love"], want: ["/join tunneloflove", "up to 7 players"], page: "tunnel-of-love" },
  { ask: "What does WoD stand for?", run: ["WoD"], want: ["Wheel of Destiny", "Wheel of Doom"], page: "abbreviations-acronyms", hard: "shared name" },
  { ask: "What does AA stand for?", run: ["AA"], want: ["Abyssal Angel"], page: "abbreviations-acronyms" },
  { ask: "What does Milt mean?", run: ["Milt"], want: ["Nulgath (NPC)", "Nulgath (Monster)", "Nulgath (Shop)"], page: "nulgath", hard: "shared name" },
  { ask: "Where is the Defend Castle mini-game?", run: ["defend castle"], want: ["Swordhaven Armory", "Archers"], page: "defend-castle" },
  { ask: "How do I reach Shifting Pyramid B?", run: ["shifting pyramid b"], want: ["/join whitehole2", "up to 6 players"], page: "shifting-pyramid-b", hard: "versions" },
  { ask: "How many players fit in HeroMart?", run: ["heromart"], want: ["/join heromart", "up to 6 players"], page: "heromart", hard: "shared name" },
  { ask: "What does Master Of Memes cost?", run: ["how", "Master Of Memes"], want: ["Meme Shop", "800 AC"], page: "meme-shop" },
  { ask: "Where is Sneak, the one with the grappling hook?", run: ["drops", "sneak"], want: ["Grappling Hook", "Fear of Snakes?", "2,790", "3,700"], page: "sneak-monster", hard: "versions" },
  { ask: "Where is Legion Maw?", run: ["where", "legion maw"], want: ["/join splatterwarshrade"], page: "legion-maw" },
  { ask: "Which quest places Tesseract Gem, and on what?", run: ["quest", "2640"], want: ["Tesseract Gem", "Gargoyle", "/join cornelis"], page: "aria-s-quests" },
  { ask: "How strong are the two Stone Golems?", run: ["stone golem"], want: ["2,200", "4,580", "Hard Core Metals"], page: "stone-golem", hard: "versions" },
  { ask: "How strong is the Undead Cherub, and when does it drop Cupid's Arrow?", run: ["drops", "undead cherub"], want: ["1,350", "Cupid's Arrow", "Spooky Cupid"], page: "undead-cherub", hard: "gone or seasonal" },
  { ask: "How do I get Dragon's Horn?", run: ["how", "dragons horn"], want: ["Greenguard Dragon", "13,790", "Dragon Might"], page: "greenguard-dragon", hard: "spelling" },
  { ask: "Is Fungi for a Fun Guy open to everyone?", run: ["quest", "fungi for a fun guy"], want: ["members only", "once a day", "/join brightoak"], page: "aven-greywhorl-s-quests" },
  { ask: "What is Legion Revenant, given only LR?", run: ["LR"], want: ["Legion Revenant (Class)", "Legion Revenant (NPC)"], page: "abbreviations-acronyms", hard: "shared name" },
];

export async function ask(q: Question): Promise<{ missing: string[]; ms: number; text: string }> {
  const start = performance.now();
  const run = Bun.spawn(["bun", `${import.meta.dir}/aqw.ts`, ...q.run], { stdout: "pipe", stderr: "pipe" });
  const text = (await new Response(run.stdout).text()) + (await new Response(run.stderr).text());
  await run.exited;
  const has = (w: string | RegExp) => (typeof w === "string" ? text.toLowerCase().includes(w.toLowerCase()) : w.test(text));
  return { text, ms: performance.now() - start, missing: [...q.want.filter((w) => !has(w)).map(String), ...(q.never ?? []).filter(has).map((w) => `should not say ${w}`)] };
}

if (import.meta.main) {
  const times: number[] = [];
  let right = 0;
  for (const q of QUESTIONS) {
    const { missing, ms } = await ask(q);
    times.push(ms);
    if (!missing.length) right++;
    if (missing.length || process.argv.includes("--all")) console.log(`${missing.length ? "WRONG" : "ok   "} ${q.ask}\n      aqw ${q.run.join(" ")}${missing.length ? `\n      missing: ${missing.join(" | ")}` : ""}`);
  }
  times.sort((a, b) => a - b);
  console.log(`${right} of ${QUESTIONS.length} right (${QUESTIONS.filter((q) => q.hard).length} hard ones). Middle ${times[times.length >> 1].toFixed(0)} ms, slowest ${times[times.length - 1].toFixed(0)} ms.`);
  process.exit(right === QUESTIONS.length ? 0 : 1);
}
