# Bot Maker

Open **Farm > Bot Maker**. Choose a tile, then a suggestion, or type a goal.
The reader uses local game facts. If several names fit, choose one before
anything is added. Use **Add a goal** for the next goal.

| Try | What to expect |
| --- | --- |
| Farm 10 blood gems then turn in the quest | Choose the item or the similarly named quest. The item route repeats Kiss the Void and checks the bag between turns. |
| Story to Killer Queen | Do Staying Alive and then Killer Queen. A standalone story uses the chain's completed-quest checks. |
| Level 40 | Fight at an AIO spot suited to the current level. |
| Defeat Escherion | Join the boss map and fight once. |
| Evil rank 10 | Repeat an available reputation quest until rank 10. |
| Class rank 5 | Train the class you wear. |
| Merge Assault Pack | Gather Mirror Realm Tokens, then review the shop and gold price. |
| Bad Reputation | Do the daily quest once. |
| Daily Mine Crafting | Choose the reward first, since the quest gives one of several. Typing the reward (Aluminum) works too. It belongs to the Blinding Light of Destiny story, so the bot stops at once and says so while the quests before it are not done. |

## Review and run

Drag a goal by the handle beside its number or use the arrow buttons.
Drag a flow box or a sentence row to move a step. Select either to open
the editor directly under the row. Keep
the parts of a quest together, with its target on the first line. A merge
uses its listed parts. Read the list before allowing purchases.

**More options** holds the room, rest threshold, skills, boosts, drop
choices, equipment, local stop time and reconnect choice. A room of zero
uses public rooms. Enter equipment as a comma-separated list of items in
your bag. Leave the time empty for no clock limit. A time that already
passed means tomorrow. The class picker prefers a matching combat setup,
then higher rank, but passes over a class far behind your best one in rank
or enhancement. It keeps the current class when points cannot be verified.

**Check** reviews the route and compiles the chain without playing. Editing
the plan invalidates the check. **Test one round** plays the first hunt or
quest without repeating it, buying anything or using boosts. It can still
turn in a quest and use its requirements. **Start** runs the checked plan.
Farm shows elapsed time, counts and the current and next steps. Each
step counts equally toward the percentage. A known count can show partial
progress on the current step. This percentage does not estimate time.
An unknown count appears as a question mark. Stop and Show the full log
remain available as you scroll. The run report uses the engine's record.
Run again opens a fresh review for a shared bot.

The bank rule checks the bag when building the plan. It can list one
unequipped AC-tagged piece of spare gear for banking. A full bag during
play can still stop a hunt. If a single goal has another verified route,
the Maker can try it once after a stall. Stop time and retry are monitored
by Farm, including while its window is closed. Starting the file directly
from another tool does not install that monitor.

## Save, open and share

**Save** writes a .bqchain under **My scripts**, in the folder for the
first goal. A changed plan gets a new filename. **Share** can copy a code
or save a file. Short BQ- codes describe a goal and the receiving computer
chooses a route for its character. BQ1- codes carry the edited chain.
The code box shows up to three lines. **Copy code** copies the full text.
A code can also be pasted into the goal box.
Always read the resulting steps and prices before choosing **Allow once**.
Opening a shared plan does not start it.

Use **Open a file** to drop a file or paste its path. Simple .gbot hunts
and quest sequences open as steps. Bots inside My scripts offer
**Just run it** and **Edit as steps**. Files from elsewhere require a
one-run review. The preview lists settings left out of the converted bot.
Only use it if the changes suit you. An unsupported command stops conversion
and the Maker offers a local alternative. **Templates** opens the earlier
guided questions. **Advanced > Old Bot Manager** opens the step editor.
Community entries open the existing library preview and options.

## Implementation and limits

The reader, planner and import checks live in `bot/src/maker`. Farm's
screen and run monitor live in `egui_ui/src/tools/scripts/farm/maker.rs`.
The existing version 3 chain parser accepts optional `settings` and
`until` fields. Older readers that reject unknown fields cannot open
chains containing them. Level, gold, reputation and quest reward targets
compile to existing conditional steps and labels. Class rank uses the
existing rank action. Purchases go through the normal shop and spend
checks. Maker grants no AC allowance.

A compact goal code is limited to 360 bytes. Compressed codes accept up to
4,096 bytes and expand to at most 65,536 bytes. Shared files use the same
expanded limit. The ordinary chain limits still apply. The Maker rejects
unbounded farm passes, prices it cannot confirm and AC purchases. A code
does not authenticate its author.

Offline coverage varies. The planner can follow a chain of named
prerequisites, but cannot infer missing map clicks, verify every unlock,
confirm seasonal dates or plan every multi-stage recipe. A daily runs once
per start. Check availability in the game before relying on a route.

Game facts from the AQW Wiki (aqwwiki.wikidot.com), CC BY-SA 3.0.
