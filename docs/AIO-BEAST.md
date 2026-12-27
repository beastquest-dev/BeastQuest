# AIO Beast

Pick your goals and press Start. AIO Beast reads your character, works out what to do first and plays it. It plays levels, gold, reputations, classes and stories when it knows a way your character can use.

## Choose your goals

1. Log in and open **AIO Beast** from the sidebar.
2. Pick a goal and press **Add goal**. A goal can be a whole one (Max gold, All reputations, All classes, Level 100, All stories) or a single class, reputation, story, level or amount of gold.
3. For classes, press **Choose** to tick the ones you want. AIO Beast shows how far along they are and plans what each one needs first.

Your goals are kept for each character.

## Put them in order

The goal at the top goes first. Use the arrows beside a goal to move it up or down. **Pause** on a goal leaves it out until you press **Resume**, and **Remove** takes it off the list.

**Fastest order** sorts the list by the times measured so far. It can be pressed once some of your goals have a time.

You can't change the list while a run is going. Press Stop first.

**Scan again** reads your character again. The game opens your bank so it can be read. Nothing in it is moved.

## Start and Stop

**Start** plays the plan. The window shows what it is doing, why, the rate, the time left and what comes next.

**Stop** ends the run. If you pause the bot itself, the run waits and goes on when you resume it.

If you are logged out, the run logs in again on the same character and goes on. If it can't, or the server is offline, it stops there and says **Paused**. Press Start to go on.

If another character logs in, the run ends.

## After a stop

The window keeps the reason beside **Last run**. When you press Start again, AIO Beast reads your character and makes a new plan from where you are now, so what you already earned counts.

## What "Skipped for now" means

These are the parts it isn't playing, each with the reason. A few examples: this version can't play it yet, it costs more ACs than your limit, your character isn't strong enough yet, or the game didn't show enough to be sure.

A step that failed during a run is listed there too. It may get one more try after the other steps.

## Keeping your gear enhanced

AIO Beast buys normal enhancements for the weapon, class armor, helm and cape you wear, so you fight faster and die less. It looks at the start of a run and between pieces, never in a fight or in the middle of a script. It goes when your weapon is 4 or more levels behind you (the shops sell each piece every four levels), or another piece 8 or more, and then brings up every piece the shop has something better for. When the shop has nothing for a piece yet, it waits for the level the shop names.

- It pays with gold only, and with at most a quarter of your gold on one trip. While it plays a gold goal it buys nothing.
- It never buys member enhancements for a character without membership, one above your level, or one lower than what you have.
- Awe and Forge enhancements stay as they are.
- It uses the type the game recommends for your class. If the game doesn't name one, it keeps the type already on the item.
- For now it knows the Fighter, Thief, Wizard and Healer shops in `trainers`, below level 50. For another type or a higher level, the log says the gear is not enhanced, and the run goes on.
- When an AI assistant started the plan, it buys nothing unless "Allow risky actions" is on. The log says so once.

The status line and the log say what it buys, for example "Enhancing the sword (level 16, 760 gold)". If the game's answer isn't the one expected, it buys nothing more in that run and says why.

After a clear gain in strength, it tries again what was too strong before.

## Getting and ranking classes

AIO Beast checks your bag and bank first. It can farm drops, turn in a class quest, buy a class and merge the listed ingredients. It uses the class table for prices and the app's lists for shop numbers, maps and drops. If a shop can't be identified or a required drop has no known source, it skips that way. If one way fails it can try another open way, then give the goal a second chance later.

- **Gold** purchases happen automatically and go in the spend log. AIO Beast can collect missing gold first. A higher price or a change from gold to ACs stops the purchase. The shop and exact listing are checked again just before buying. A changed or ambiguous listing cancels the purchase.
- **AC limit** starts at zero. Set a limit and tick the individual purchase in Options. The line names the item, shop, price and any ingredients. Approvals are saved for this character and can be unticked. A changed purchase needs its own tick. Each Start has one limit across all its class steps. Starting a purchase chain reserves its full listed AC cost, even if it fails or the reply is lost.
- **Using up gear or classes** needs a tick on the exact merge or quest line in Options, even at an AC limit of zero. Read the items and quantities it uses up. Plain materials alone need no tick. AIO Beast skips unapproved ways, checks again for equipped items and writes what it will use up in the script log before the action.
- **Join the Legion** is a separate choice. It applies to quests and ingredients that can only be obtained by joining. A way that needs it stays off until you tick it by name. That tick alone never approves an AC purchase.
- **Allow class steps to move items to and from the bank** starts off. With it on, AIO Beast can take a needed class or ingredient out. If the bag needs room it can put spare unequipped items in the bank, leaving classes and needed items alone. Bank moves are listed in the log and stay in effect. If both are full the run stops. It never throws anything away.
- **Rank classes to 10** wears the class and hunts at a suitable level farm, using measured XP rates when available. When the attempt ends, even after Stop or an error, it puts your class and gear back on. If you are dead, busy or logged out, the outfit can stay pending in this tab until the same character is alive, loaded and idle. A new run or a different outfit cancels the pending change. The script log tells you what happened. Closing the tab ends the wait.

An assistant needs **Allow risky actions** for a class purchase or bank move. It cannot change your purchase or ingredient approvals, bank setting or permanent choices.

## What it never does

AIO Beast never sells, trades or deletes items. A class chain gets shop or bank access only for its listed actions. Other chains and your library's story scripts get neither. No run gets raw packet access. Start from the window for stories that need a library script. The script can restart after a disconnect and the next scan checks the game's own story record.

## Where times are kept

AIO Beast measures how fast each farm goes for your character. A farm needs two minutes of play before it has a time. Newer play counts for more, so the times follow your character as it gets stronger. A time that hasn't been measured is shown as not known.

Goals and times stay on your computer, in one file each per character:

| System | Folder |
|---|---|
| Mac | `~/Library/Application Support/BeastQuest/aio` |
| Linux | `~/.local/share/BeastQuest/aio` |

Quit BeastQuest and delete a character's `times-` file to start measuring again.
