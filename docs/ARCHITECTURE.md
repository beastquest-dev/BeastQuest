# Grimlite Ri — Architecture & Code Map

## Workspace Layout

| Path | Crate | Role |
|---|---|---|
| `ruffle/` | *(submodule)* | `Froztt13/ruffle-aqw` (branch `aqw`): synced directly from `ruffle-rs/ruffle` + AQW performance/compatibility patches (`wgpu-core`, `wgpu-hal`, `gc-arena`, `lyon_path`, `lyon_algorithms`, `egui-wgpu`, `vello_cpu`), disk-backed Vulkan `PipelineCache`, and `ruffle_render_software` (`vello_cpu` + cross-frame `StripCache` + dirty-rect partial redraw). See `docs/RUFFLE_SYNC.md`. |
| `host/` | `grimlite_host` | AS3 host sources (`host/as3/grimlite/host/Main.as`, `host/as3/grimoire/...`) and SWF compiler via Ruffle's `asc.jar` → outputs `bot/assets/grimlite.swf`. |
| `bot/` | `grimlite_bot` | Core bot engine with no Ruffle or UI dependencies (unit-testable with a fake `FlashHost`). |
| `frontend/` | `grimlite_frontend` | Shared Ruffle ↔ `grimlite_bot` bridge (`CaptureNavigator`, `GrimliteExternalInterface`, `RuffleFlashHost`, `shared_http_cache`, frame-interpolation `Pacing`, and optional `wgpu` helpers `GpuBlit`, `GpuTextureTarget`, `TabPlayerGuard`). No `egui`, `winit`, or `rfd` dependencies. |
| `egui_ui/` | `grimlite_egui` | Cross-platform `egui` overlay and tool windows (`BotManagerWindow`, `MaidWindow`, `GameOptionsWindow`, `ToolsWindows`, mobile rail/layout, theme, command editor). |
| `app/` | `grimlite-ri` | Desktop binary (`winit` + `wgpu` Metal/DX12/Vulkan/OpenGL, selectable & automatic `ruffle_render_software` `vello_cpu` 2D CPU renderer, native `rfd` file dialogs) with multi-tab support. |
| `headless/` | `grimlite-headless` | Headless multi-account desktop client (`eframe` + Ruffle `NullRenderer`, 0% GPU, 2 FPS in-game). |
| `android/` | `grimlite_android` | Android runtime (`cdylib` via `android-activity` `GameActivity` + `wgpu` Vulkan/GLES or `vello_cpu` CPU 2D + retained `egui` cache + native AAudio + steady `<= 60 Hz` frame pacing + memory-pressure management). |

## Key File Map

- **Core Bot Facade & Embedded Host SWF**: `bot/src/lib.rs` (`Bot`, `HOST_SWF`) and `bot/src/log.rs` (`LogBuffer`)
- **Bot Engine (`bot/src/engine/`)**:
  - `bot/src/engine/gbot.rs` — `.gbot` config/command definitions and JSON serialization (`BotConfig`, `BotCommand`, `StatementKind`, `from_gbot_json`, `to_gbot_json`)
  - `bot/src/engine/runner.rs` — `BotRunner` execution loop and variable/math resolver
  - `bot/src/engine/auto_attack.rs` — `AutoAttack` standalone combat/skill loop
  - `bot/src/engine/maid/` — Maid Remake support/follower engine (`config.rs`, `runner.rs`, `mod.rs`)
  - `bot/src/engine/options.rs` — `BotOptions`, `OptionsStore`, and `app_data_dir()`
- **Command Executors (`bot/src/commands/`, modularized after `Grimoire/Botting/Commands/`)**:
  - `bot/src/commands/mod.rs` — `CommandContext`, `execute_command` dispatcher, shared helpers
  - `bot/src/commands/combat.rs` — `Kill`, `KillFor`, `ShortHunt`, `QuestHunt`, `Attack`, `UseSkill`, `Rest`, `CancelTarget`, `SmartCombatState`
  - `bot/src/commands/map.rs` — `Join`, `MoveToCell`, `Walk`, `SetSpawn`, `Yulgar`, `ensure_in_map_and_cell`, `normalize_join_map`
  - `bot/src/commands/item.rs` — `GetDrop`, `LoadShop`, `Buy`, `Sell`, `Equip`, `BankTransfer`, `MapItem`, `Whitelist`
  - `bot/src/commands/quest.rs` — `AcceptQuest`, `CompleteQuest`
  - `bot/src/commands/misc.rs` — `Delay`, `Label`, `GotoLabel`, `Index`, `Packet`, `Int`, `SetVar`, `Log`, `Provoke`, `SetFPS`, `Stop`, `Restart`, `Blank`
  - `bot/src/commands/statements.rs` — `evaluate` (conditional `StatementKind` evaluators)
- **Game Interface & State (`bot/src/game/`)**:
  - `bot/src/game/host.rs` — `FlashHost` trait, `FlashArg`, `BotError`
  - `bot/src/game/flash.rs` — Typed `Flash` helper wrapper around `FlashHost`
  - `bot/src/game/state.rs` — `GameState`, `PlayerSnapshot`, `StatePacketInterceptor`
  - `bot/src/game/grabber.rs` — Shop/quest/inventory/map grabber helpers
- **Networking, Packet Interception & Boss/Maid Handlers (`bot/src/network/`)**:
  - `bot/src/network/capture.rs` — `CaptureProxy`, `Interceptor`, `MessageInfo`, `PacketSink`
  - `bot/src/network/tamper.rs` — `TamperEngine`
  - `bot/src/network/spammer.rs` — `PacketSpammer`
  - `bot/src/network/handlers/` — `AntiCounterHandler`, `AntiModHandler`, `SpecialHandlerManager` (boss mechanics: `astral_empyrean`, `colossal_vordred`, `dark_carnax`, `gramiel`, `queen_iona`, `ultra_dage`, `ultra_speaker`), and `maid/` (`MaidPacketRouter` for party, cell jumping, copy walk, join map, anims, warning messages)
- **Proxy gate (`bot/src/privacy/`)**: with a proxy set or required, every game connection goes through a loopback relay that only forwards to that proxy, and only after a check passes
  - `bot/src/privacy/check.rs`: probes (IPv4 and IPv6 through the proxy, this Mac's own address directly, never a game host) and `decide`, which passes only when every family the proxy carries leaves from outside this Mac's live address block and any recorded home block; anything it can't confirm blocks
  - `bot/src/privacy/gate.rs`: when checks run: at launch, before a new connection more than `FRESH_FOR` (15 s) after the last pass, on a network change, when the proxy's address changes, and on the timer (15 to 120 s). Worst case after a route starts leaking: 15 s for new connections; the interval plus 24 s for connections already open
  - `bot/src/privacy/relay.rs`: the relay (hold, open, closed); `settings.rs`: privacy.json and home-ip.txt
  - While a proxy is in use nothing opens in the system browser (`app/src/util.rs` `open_url`; egui link requests are held in `app/src/gui/controller.rs` and `headless/src/main.rs`), and the OpenH264 download is skipped
  - Library updates (`bot/src/script_library/update.rs`) take their route from `privacy::checked_route`: the relay once a check passed, never the saved proxy itself. Lua plugins run in `plugins::plugin_lua` (no `io`, no `package`, no `os.execute`), so they can't start a program around the proxy. The C# script runner has no network of its own (macOS sandbox plus `NetworkGuard`). `bot/src/privacy/gate_tests.rs` scans the sources for any of these to change
- **Lua 5.4 Plugin Runtime (`bot/src/plugins/`)**:
  - `bot/src/plugins/mod.rs` & `bot/src/plugins/api.rs` — Cross-platform `mlua` (Lua 5.4) plugin manager with per-plugin worker threads and declarative `egui` UI nodes (see `docs/PLUGINS.md`)
- **Ruffle Bridge (`frontend/src/`)**:
  - `frontend/src/ruffle_host.rs` — `RuffleFlashHost`, `FlashCallRequest`, `answer_flash_call`
  - `frontend/src/capture.rs` — `CaptureNavigator` and `RuffleSocketSink` (socket capture & direct packet injection)
  - `frontend/src/external.rs` — `GrimliteExternalInterface`
  - `frontend/src/gpu.rs` — `TabPlayerGuard`, `GpuBlit`, `GpuTextureTarget`
  - `frontend/src/pacing.rs` — Adaptive frame-interpolation `Pacing` and mobile `<= 60 Hz` integer-divisor cadence cap (`target_mobile_millihertz`)
- **Host SWF AS3 Sources (`host/as3/`)**:
  - `host/as3/grimlite/host/Main.as` — Host SWF entrypoint and `ExternalInterface` bridge
  - `host/as3/grimoire/` — `Caller.as`, `Externalizer.as`, `Root.as`, and `game/` (`AutoRelogin.as`, `Bank.as`, `Inventory.as`, `Player.as`, `Quests.as`, `Settings.as`, `Shops.as`, `TempInventory.as`, `World.as`)
- **UI Windows (`egui_ui/src/`)**:
  - `egui_ui/src/lib.rs` — `GrimliteUi` root overlay, `MobilePerfState` (`MobileGraphicsApi`, `MobileRenderPreset`, `MobileVectorQuality`), and tab bar actions
  - `egui_ui/src/bot_managers/` — Bot manager tabs (`bots.rs`, `combat.rs`, `explorer.rs`, `info.rs`, `item.rs`, `map.rs`, `misc.rs`, `misc2.rs`, `options.rs`, `quest.rs`, `skills.rs`)
  - `egui_ui/src/maid/mod.rs` — `MaidWindow`
  - `egui_ui/src/tools/` — `ToolsWindows` (`accounts.rs`, `cosmetics.rs`, `hotkeys.rs`, `loaders.rs`, `packets.rs`, `plugins.rs`, `travels.rs`)
  - `egui_ui/src/game_options.rs`, `egui_ui/src/command_editor.rs`, `egui_ui/src/mobile.rs`, `egui_ui/src/theme.rs`
- **Android Runtime (`android/`)**:
  - `android/src/lib.rs` — `GameActivity` engine loop, Vulkan-first `Auto` backend + crash sentinel (`vk_trial.flag`), retained `egui` primitive/GPU-buffer cache (`EguiCacheState`), `AndroidSoftwareTarget` (`vello_cpu` 24 MB `StripCache` + dirty-rect partial redraw), and multi-tab lifecycle
  - `android/src/audio.rs` — `AndroidAudioBackend`: native AAudio (API 26+) stereo output (`AudioPerformanceMode::None`) with automatic headset/Bluetooth disconnect recovery and background silent-mode pausing
  - `android/app/src/main/java/com/grimlite/ri/MainActivity.kt` & `RestartActivity.kt` — `GameActivity` subclass, `STREAM_MUSIC` volume binding, SAF pickers, native IME bar, foreground service, APK updater, and clean `:restart` process trampoline for Graphics API switches

## Critical Threading Rules

1. **Ruffle `Player` runs only on its engine/main thread**: All `FlashHost::call` invocations from bot or plugin worker threads are marshaled onto the player's engine loop (`RuffleEvent::GrimliteFlashCall` on desktop `app/`, or `EngineMsg` on `headless/` and `android/`) and executed via `answer_flash_call` (`frontend/src/ruffle_host.rs`).
2. **The engine/UI thread must never call Flash synchronously**: `RuffleFlashHost::call` explicitly rejects calls originating from `engine_thread` to prevent deadlocks. UI actions (Fast Travel, Loaders, etc.) must always be dispatched asynchronously via `Bot::spawn_flash_action(...)`.
3. **Inbound `ExternalInterface` callbacks (`Bot::on_flash_call`) must be non-blocking**: They must not acquire blocking locks or call back into Flash synchronously during execution.
