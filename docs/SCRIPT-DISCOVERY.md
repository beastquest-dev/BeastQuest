# Finding a script in BeastQuest

**Bot** gives you two starting points. Choose **Find a script** to browse the library. Choose **Build a bot** to start a quest chain, or pick another template for rewards or monster drops. You can edit the steps before saving. For an existing bot file, use **Advanced editor → Files & Help**.

In **Monster drops**, choose the button beside the map field to use your current map. Monsters in your room appear first, followed by others listed in the reference data. Select one to see known drops. You can also enter an item by name. If you move, the form keeps your choices.

## Try a nearby story

1. Open **Scripts** with the character you want to use. Choose **Storylines**, then **Full sagas** for a complete arc or **Individual chapters** for a smaller section.

2. Look at **Near you**. A monster name means the script mentions that encounter on this map. **This room** matches the character's cell. **This map** is a broader match. A story that visits your map on the way somewhere else ranks below those. Use the nearby count to see more matches.

3. Pick a result. Check **Reward**, **Requires** and **Travel**. Open **Route and quest details** for known quests and possible stops. A script can take you away from your current room. Its exact route can depend on your progress.

4. Select **Run** when ready. The script starts at once, and it can buy, sell, trade and bank. To see its risks and steps first, open its preview. During a run, **Stop** stays at the top of Scripts and Bot. For Skua, expand **Skua activity** in Scripts for recent messages. You can also choose **Stop Skua** in the top bar.

For example, near a Glacier Mole on Alpine, **Alpine Story** can appear as a direct match. Moving to another map updates the nearby suggestions while you keep your goal, search, selection and place in the list. You can browse while signed out or waiting for a map.

In a short window, use the **Goal** menu to switch goals and the nearby count to see local suggestions. **Back to results** returns to the list after a preview.

## Choose a version

| Control | What it does |
| --- | --- |
| **Compare versions** | Shows matching editions, including their source, credited creator, format, file and travel clues. Pick a filename to preview that edition. |
| **Collections** | Groups results by source. Choose a collection or a creator credited in the library. Some entries only list a source. |
| **Prefer collection** or **Prefer creator** | Favors these editions on comparable matches. Other things being equal, BeastQuest prefers Skua C#. Preferences never start a script. |
| **Filters** | Shows favorites and the original library categories. **Clear** removes search and filters while keeping the main goal. |
| **Tools** | Opens templates, a new quest chain, drop filters, library reload or updates. |

The same script can appear under several goals. They all open the same file and show the same active run. A version hidden by a filter comes back when you clear it.

## How reliable are the suggestions?

BeastQuest reads library metadata and script text locally, including map references in shared Skua code. Browsing never starts a script. Unknown routes and unlisted requirements stay visible as such. A matching title or a successful compile cannot guarantee that your character meets every prerequisite.

Files with missing support, invalid quest chains and known compile failures stay available to inspect. The full list also includes shared C# files used by other scripts. These have no standalone starting point. Lua plugins use **Load** and their own approval screen.

### Optional check for a local Skua build

A developer with a local helper can record the results of its compile-only sweep. Use the same helper for both commands. Replace the three path variables with the helper DLL, library folder and collection folder. The collection contains `CoreBots.cs`.

```sh
CHECK_DIR="$(mktemp -d)"
dotnet "$HELPER" --sweep "$COLLECTION" --json "$CHECK_DIR/sweep.json"
cargo run -p grimlite_bot --example record_skua_issues -- "$LIBRARY" "$HELPER" "$CHECK_DIR/sweep.json"
```

Choose **Tools → Reload library** after the check. The local cache stores only fingerprints of failed source sets, scoped to the helper and its contracts. Changing the script, an included file or the helper invalidates its warning. No script is run or edited by this check.
