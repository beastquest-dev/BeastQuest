## How a script is put together

- The first class in the file is the script. It is created with its parameterless constructor, then `public void ScriptMain(IScriptInterface bot)` runs on its own thread. When that method returns, the script is over.
- `//cs_include Scripts/Path/File.cs` lines before the first `using` add other script files to the same compilation, each file once. Nearly every script includes `CoreBots.cs`.
- Nullable reference checks are off. All files see the namespaces listed under `global` in [Usage.cs](Usage.cs) without a `using` line, `System.Windows.Forms`, `Newtonsoft.Json.Linq` and `CommunityToolkit.Mvvm.DependencyInjection` included. Newtonsoft.Json and CommunityToolkit.Mvvm are public packages and are used as they are.
- The client reads these public fields of the script object by name: `OptionsStorage` (string, the file name for saved options), `Options` (`List<IOption>`), `MultiOptions` (`string[]`, names of further `List<IOption>` fields, each one a category) and `DontPreconfigure` (bool, true means do not show the options window before the first run).
- `Ioc.Default.GetRequiredService<T>()` has to answer for the five service interfaces in this spec.

## Rotation text

`Skills.StartAdvanced` and `LoadAdvanced` take text such as `3 | 1 H>50% | 4M<30S | 2 A>"Focus" 2 TARGET`. This reading comes from our own runner, which is tuned to the community rotations:

- Steps are split by `|` and repeat in order. A step starts with the skill number, 0 to 5. Upper and lower case are the same.
- `H`, `M`, `PH` test health, mana and the health of players in the cell: `>` or `<`, then a number, then `%` (also when left out) or `#` for points.
- `A>"Name" 2 TARGET` tests an aura's stacks on the target, or on the player without `TARGET`. `MA` checks form a group joined by `&` (all) or `:` (any).
- `W500` or `WW500` waits that many milliseconds. `OR` between rules means one is enough. A final `S` skips the step at once when its rules do not hold.

The saved rotations of `StartAdvanced(className, ...)` are in `Skills/AdvancedSkills.json` of the script library: class name, then mode (`Base`, `Farm`, `Solo`, `Atk`, `Def`, `Dodge`, `Supp`), then `skillUseMode`, `skillTimeout` and `skills` (`skillId`, `rules`, `skipOnMatch`). `ClassUseMode` therefore needs all seven names, though scripts write only three.

## Packets

- `ExtensionPacketReceived` hands over a Newtonsoft `JObject` as `dynamic`: `{"type": "onExtensionResponse", "params": {"type": "json" or "str", "dataObj": ...}}`. For `json`, `dataObj` is an object with `cmd`. For `str` it is an array whose first element is the command.
- `FlashCall` gets the same packets as `name == "pext"` with the JSON text in `args[0]`.
- Outgoing packets look like `%xt%zm%command%roomId%arg1%arg2%`.

## What the counts cannot see

Members reached through `dynamic` or reflection are not counted. Two are known: `Quest._reqCache` (see `Quest`) and `ItemBase.CategoryString`, which three helper files also read by name.
