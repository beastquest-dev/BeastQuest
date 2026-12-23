# Grimlite-Ri Lua Plugin Development Guide

Grimlite-Ri supports cross-platform **Lua 5.4** plugins (addons). A single `.lua` file runs identically on **macOS, Windows, Linux, and Android** without compiling or external dependencies.

Each loaded plugin executes on its own dedicated background worker thread, so `sleep()`, Flash calls, and packet hooks never block the game or UI.

---

## Quick Start

1. Create a `.lua` file anywhere on your computer (e.g., `my_addon.lua`):

```lua
plugin = {
    name = "Hello Grimlite",
    author = "YourName",
    version = "1.0.0",
    description = "Minimal example plugin",
    tick_ms = 500,
}

local counter = 0

function ui()
    return {
        { type = "card", title = "My Plugin", items = {
            { type = "label", text = "Clicks: " .. tostring(counter), strong = true },
            { type = "button", label = "Say Hello", primary = true, on_click = "on_hello", width = 100 },
        }},
    }
end

function on_hello()
    counter = counter + 1
    log("Hello from " .. player.username() .. " (click #" .. counter .. ")")
end
```

2. In Grimlite-Ri, open **Plugins → Plugin Manager...**
3. Click **Browse & Load...** and select `my_addon.lua`.
   - Grimlite-Ri validates the script, copies it into `<app_data_dir>/plugins/`, loads it immediately, and opens its UI window.
4. Click **Reload** after editing the installed `.lua` file to hot-reload without restarting.
5. Click **Unload** to stop the plugin and remove it from `<app_data_dir>/plugins/`.

---

## Plugin Metadata

Declare a global `plugin` table at the top of your `.lua` file:

```lua
plugin = {
    name = "My Plugin",          -- Display name in Plugin Manager & window title
    author = "YourName",         -- Author name
    version = "1.0.0",           -- Version string
    description = "What it does",-- Short description shown in Plugin Manager
    tick_ms = 500,               -- Interval for on_tick() in ms (clamped 100..10000)
}
```

---

## Lifecycle Callbacks

All callbacks are optional — define only what your plugin needs:

| Function | When it runs |
| :--- | :--- |
| `on_load()` | Once immediately after the plugin is loaded. The file's own top-level code runs before it and has 5 seconds to finish. |
| `on_unload()` | Once right before the plugin worker thread shuts down. It has 2 seconds, and game functions no longer act by then: save data and log, nothing more. |
| `on_tick()` | Periodically every `plugin.tick_ms` milliseconds while loaded. |
| `on_packet(direction, raw)` | On every AQW packet (`direction` is `"in"` for server → client or `"out"` for client → server; `raw` is the packet string as the game sent it, except that the login message's password field and the text value of any field named like a credential or the email, such as `strToken` or `strEmail`, read `[redacted]`, and the server's answer to a login (`loginResponse`, `logoutWarning`) keeps only its name and its yes or no). |
| `ui()` | Called on load, after every UI callback, and after `on_tick()` to build the plugin's egui window. |

---

## When a Plugin Ends

A plugin ends when you unload it, when you take back its approval, or when AI Control loaded it and that switch goes off. Code that is still running stops at once, wherever it is, including a file that has not finished loading. Auto attack that the plugin turned on is turned off again. Auto attack you turned on yourself is left alone.

## Limits

| What | Limit |
| :--- | :--- |
| Plugin file | Lua source text, up to 16 MiB. Compiled Lua and links to other files are refused. |
| Memory | 64 MiB per plugin |
| Saved data | 4 MiB per plugin |
| Log | 100 lines a second, 500 characters a line |
| Window | 16 levels deep, 5,000 entries, 1 MiB of text |
| Widget values | 2,000 values, 64 KB each, 1 MiB together |

Window tables are read as plain data. Fields a metatable would supply are not seen.

---

## Declarative UI Reference

Return an array of node tables from `function ui()`. Widgets automatically inherit Grimlite-Ri's flat dark crimson theme.

### Reading & Writing Widget Values
Use the global `ui_state` table inside any callback:
- `ui_state.get(id)` → returns `string`, `boolean`, `number`, or `nil`
- `ui_state.set(id, value)` → programmatically updates a widget's value

### Supported Widget Types

#### `card`
Framed section container with a crimson title accent bar.
```lua
{ type = "card", title = "Section Title", items = { ... } }
```

#### `row`
Horizontal layout group.
```lua
{ type = "row", items = { ... } }
```

#### `label`
Text display.
```lua
{ type = "label", text = "Hello", muted = false, strong = false, color = { 74, 222, 128 } }
```

#### `input`
Single-line text field.
```lua
{ type = "input", id = "map", hint = "ultraspeaker-9099", default = "ultraspeaker-9099", width = 180 }
```

#### `checkbox`
Crimson flat checkbox. Optional `on_change(value, id)` callback.
```lua
{ type = "checkbox", id = "auto_taunt", label = "Auto Taunt", default = true, on_change = "on_taunt_changed" }
```

#### `toggle`
Animated ON/OFF status-dot toggle button. Optional `on_change(value, id)` callback.
```lua
{ type = "toggle", id = "enabled", label_off = "Start", label_on = "Running", on_change = "on_toggle", full_width = true }
```

#### `segmented`
Multi-option segmented pill switch. Supports either `options = { "A", "B", ... }` (string value) or `left` / `right` (boolean value). Optional `width` and `on_change(value, id)` callback.
```lua
{ type = "segmented", id = "mode", options = { "All", "Odd", "Even" }, default = "All", on_change = "on_mode_changed" }
```

#### `button`
Action button (`primary = true` for crimson, `danger = true` for destructive, or neutral default).
```lua
{ type = "button", label = "Join", primary = true, danger = false, on_click = "on_join", width = 72 }
```

#### `slider`
Numeric slider. Optional `on_change(value, id)` callback.
```lua
{ type = "slider", id = "delay", label = "Delay (ms)", min = 100, max = 2000, default = 500, on_change = "on_delay" }
```

#### `separator`
Horizontal divider line.
```lua
{ type = "separator" }
```

#### `list`
Scrollable framed list container (`theme::list_box`) with optional `id`, `height`, and `on_reorder(from_index, to_index)` callback (1-based indices for drag-to-reorder).
```lua
{ type = "list", id = "items_list", height = 96, on_reorder = "on_reorder_items", items = { ... } }
```

---

## Lua API Reference

### Globals
- `log(message: string)` — Appends `[Plugin:<id>] <message>` to Grimlite-Ri Debug Logs.
- `sleep(ms: number)` — Interruptible sleep (exits within 50ms when the plugin is unloaded).
- `ui_state.get(id: string)` — Reads a UI widget value.
- `ui_state.set(id: string, value)` — Updates a UI widget value.

### `storage` (Persistent Key-Value Store)
Persists plugin data to `<app_data_dir>/plugins/data/<plugin_id>.json` across app restarts on all platforms (macOS, Windows, Linux, Android). Supports strings, numbers, booleans, arrays, and nested tables.
- `storage.get(key: string) -> any | nil` — Reads a persisted value for `key`.
- `storage.set(key: string, value: any)` — Persists `value` under `key` (passing `nil` removes `key`).
- `storage.remove(key: string)` — Removes `key` and saves.
- `storage.clear()` — Clears all persisted data for this plugin.

One plugin can keep up to 4 MiB. A write that would pass that is an error, and what was saved before stays.

### `player`
- **State**:
  - `player.is_logged_in() -> bool`
  - `player.username() -> string`
  - `player.map() -> string`
  - `player.cell() -> string`
  - `player.pad() -> string`
  - `player.room_id() -> int`
  - `player.hp() -> int`, `player.max_hp() -> int`
  - `player.mp() -> int`, `player.max_mp() -> int`
  - `player.level() -> int`
  - `player.class_name() -> string`
  - `player.has_target() -> bool`
  - `player.position() -> (x: int, y: int)`
- **Movement & Map**:
  - `player.join_map(map: string, cell?: string, pad?: string)`
  - `player.jump(cell: string, pad?: string)`
  - `player.walk_to(x: int, y: int)`
  - `player.set_spawn_point()`
- **Combat & Auras**:
  - `player.attack(target?: string)` (default `"*"`)
  - `player.set_auto_attack(enabled: bool)`
  - `player.is_auto_attack() -> bool`
  - `player.use_skill(index: string)` (`"1"`..`"5"`)
  - `player.force_use_skill(index: string)`
  - `player.skill_available(index: string) -> int` (`0` = ready, `> 0` = cooldown ms)
  - `player.get_aura(is_self: bool, aura_name: string) -> int` (stack count / value, `0` if absent)
- **Inventory & Quests**:
  - `player.has_item(name: string, qty?: int) -> bool`
  - `player.is_equipped(name: string) -> bool`
  - `player.equip_item(name: string)`
  - `player.equip_potion(name: string)`
  - `player.accept_quest(id: int)`
  - `player.complete_quest(id: int)`

### `options`
- `options.set_infinite_range(enabled: bool)`
- `options.set_lag_killer(enabled: bool)`
- `options.set_hide_players(enabled: bool)`
- `options.set_disable_animations(enabled: bool)`
- `options.set_provoke_monsters(enabled: bool)`
- `options.set_enemy_magnet(enabled: bool)`
- `options.set_skip_cutscenes(enabled: bool)`
- `options.set_walk_speed(speed: int)` (`4..40`)
- `options.set_fps(fps: int)` (`10..60`)
- `options.set_low_resource(enabled: bool)`

### `packet`
- `packet.send_server(raw: string)` — Sends a raw/XT packet to the AQW server.
- `packet.send_client(raw: string)` — Injects a JSON/XT packet into the Flash client.

### `flash` (game functions by name)
- `flash.call(method: string, ...args) -> string` calls one game function from the control server's allowlist (`docs/CONTROL-PROTOCOL.md` section 7: the reads, the actions, and the shop, trade and bank functions) and returns its text.
- `flash.get_object(path: string) -> string` reads a game object as JSON. Like a control client, a plugin reads only paths under `world.` plus the few listed `ui.` and `uoPref.` paths.

Both go through the same checks as the control server (`bot/src/control/flash_allow.rs`). A function that is not on the allowlist (the login functions, `setGameObject`, `callGameFunction` and every other name), a path holding `%`, `<`, `>` or a control character, and any path with a part containing `pass`, `pword`, `token`, `login` or `mcLogin`, or a part `focus` (the focused text field), in any case, are refused: the call never reaches the game and returns `""`, one value, as a call that has nothing to say does, so `tonumber(flash.get_object(path))` gives `nil` and `table.insert(t, flash.call(...))` keeps working. The reason goes to the Debug log: each different refusal writes one line naming the plugin and the function or path, never an argument's value, once per plugin load. The account email reads as `""`, and a parent object comes back with its email and password fields emptied.

---

## Example Plugins

See the ready-to-use examples in [`plugins/examples/`](../plugins/examples/):
- [`silencer.lua`](../plugins/examples/silencer.lua) — Full Ultra Speaker preparation & auto-taunt combat loop.
- [`packet_watcher.lua`](../plugins/examples/packet_watcher.lua): live filtered packet watcher using `on_packet(dir, raw)`. It skips the login message and the server's answer to it, which carry the account name and sign-in token.
- [`welcomer.lua`](../plugins/examples/welcomer.lua): listens for incoming `initUserData` packets and drafts a welcome for each arriving player in its window and the Debug Logs. It never sends chat; no example plugin talks or emotes where other players see it (checked by `example_plugins_never_speak_in_public_or_log_a_login`, see `docs/BUNDLED-BOTS.md`).
