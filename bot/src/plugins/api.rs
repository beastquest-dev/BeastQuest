//! Lua API bindings exposed to every BeastQuest plugin (`player`, `options`, `packet`, `flash`, `ui_state`, `storage`, `log`, `sleep`).
//!
//! A plugin reaches game functions and game objects only through the control server's
//! allowlist (`control::flash_allow`): every game call in this file, from `flash.call`,
//! `flash.get_object` or a typed `player` function, goes through `PluginDoor`, which checks
//! the name and path when the call is made (a test below reads this file to hold that nothing
//! takes the bot's own `Flash` around it).

use crate::engine::options::OptionField;
use crate::Bot;
use crate::control::flash_allow::{self, Refusal};
use crate::flash::Flash;
use crate::host::{BotError, FlashArg, FlashHost};
use crate::plugins::gate::{Load, PluginGate, STOPPED};
use crate::plugins::limits::{self, LineLimit, Store};
use crate::plugins::{PluginSharedState, UiValue};
use mlua::{Lua, MultiValue, Result as LuaResult, Table, Value};
use parking_lot::{Mutex, RwLock};
use serde_json::Value as JsonValue;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Registers all BeastQuest global APIs on a plugin's Lua VM.
pub(super) fn register_api(
    lua: &Lua,
    bot: Arc<Bot>,
    plugin_name: String,
    gate: Arc<PluginGate>,
    ui_state: Arc<RwLock<PluginSharedState>>,
    storage_path: Option<PathBuf>,
) -> LuaResult<()> {
    let g = lua.globals();

    // ---- log(msg) ----
    {
        let bot = bot.clone();
        let pname = plugin_name.clone();
        let lines = Mutex::new(LineLimit::new());
        g.set(
            "log",
            gate.own(lua, move |_, msg: mlua::String| {
                if let Some(line) = lines.lock().line(&msg.as_bytes(), Instant::now()) {
                    bot.logs.push_debug(format!("[Plugin:{pname}] {line}"));
                }
                Ok(())
            })?,
        )?;
    }

    // ---- sleep(ms) (interruptible on unload) ----
    {
        let gate_in = gate.clone();
        g.set(
            "sleep",
            gate.own(lua, move |_, ms: u64| {
                gate_in.tell(Load::Acting);
                let total = Duration::from_millis(ms);
                let step = Duration::from_millis(50);
                let mut elapsed = Duration::ZERO;
                while elapsed < total {
                    if gate_in.must_stop() {
                        break;
                    }
                    let d = (total - elapsed).min(step);
                    thread::sleep(d);
                    elapsed += d;
                }
                Ok(())
            })?,
        )?;
    }

    // ---- ui table: ui.get(id), ui.set(id, val) ----
    {
        let ui_tbl = lua.create_table()?;
        {
            let st = ui_state.clone();
            ui_tbl.set(
                "get",
                gate.own(lua, move |lua, id: String| {
                    let guard = st.read();
                    match guard.values.get(&id) {
                        Some(UiValue::Text(s)) => Ok(Value::String(lua.create_string(s)?)),
                        Some(UiValue::Bool(b)) => Ok(Value::Boolean(*b)),
                        Some(UiValue::Number(n)) => Ok(Value::Number(*n)),
                        None => Ok(Value::Nil),
                    }
                })?,
            )?;
        }
        {
            let st = ui_state;
            ui_tbl.set(
                "set",
                gate.own(lua, move |_, (id, val): (String, Value)| {
                    let parsed = match val {
                        Value::Boolean(b) => Some(UiValue::Bool(b)),
                        Value::Integer(n) => Some(UiValue::Number(n as f64)),
                        Value::Number(n) => Some(UiValue::Number(n)),
                        Value::String(s) => Some(UiValue::Text(s.to_str()?.to_string())),
                        _ => None,
                    };
                    if let Some(v) = parsed {
                        st.write().put_value(id, v).map_err(mlua::Error::RuntimeError)?;
                    }
                    Ok(())
                })?,
            )?;
        }
        g.set("ui_state", ui_tbl)?;
    }

    // ---- storage table: persistent key-value JSON store across app restarts ----
    {
        let store = Store::open(storage_path).map_err(mlua::Error::RuntimeError)?;
        let store = Arc::new(Mutex::new(store));
        let storage_tbl = lua.create_table()?;
        {
            let store = store.clone();
            storage_tbl.set(
                "get",
                gate.own(lua, move |lua, key: String| match store.lock().get(&key) {
                    Some(val) => json_to_lua(lua, val),
                    None => Ok(Value::Nil),
                })?,
            )?;
        }
        {
            let store = store.clone();
            storage_tbl.set(
                "set",
                gate.own(lua, move |_, (key, val): (String, Value)| {
                    if matches!(val, Value::Nil) {
                        store.lock().remove(&key);
                    } else if let Some(val) = limits::to_json(val)? {
                        store.lock().set(key, val).map_err(mlua::Error::RuntimeError)?;
                    }
                    Ok(())
                })?,
            )?;
        }
        {
            let store = store.clone();
            storage_tbl.set(
                "remove",
                gate.own(lua, move |_, key: String| {
                    store.lock().remove(&key);
                    Ok(())
                })?,
            )?;
        }
        storage_tbl.set(
            "clear",
            gate.own(lua, move |_, ()| {
                store.lock().clear();
                Ok(())
            })?,
        )?;
        g.set("storage", storage_tbl)?;
    }

    // Every game call below, typed or by name, goes through this door (see `PluginDoor`).
    let door = Arc::new(PluginDoor {
        bot: bot.clone(),
        plugin: plugin_name,
        gate: gate.clone(),
        refusals: RefusalLog::default(),
    });

    // ---- player table ----
    let player = lua.create_table()?;
    {
        let b = bot.clone();
        player.set(
            "is_logged_in",
            gate.look(lua, move |_, ()| Ok(b.is_logged_in()))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "username",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().username))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "map",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().map))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "cell",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().cell))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "pad",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().pad))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "hp",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().hp))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "max_hp",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().max_hp))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "mp",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().mp))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "max_mp",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().max_mp))?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "level",
            gate.look(lua, move |_, ()| Ok(b.player_snapshot().level))?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "class_name",
            gate.game(lua, move |_, ()| {
                let name = d
                    .game()
                    .and_then(|f| {
                        f.call_str(
                            "getGameObject",
                            &[FlashArg::from("world.myAvatar.objData.strClassName")],
                        )
                        .ok()
                    })
                    .map(|s| s.trim().trim_matches('"').to_string())
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null"))
                    .unwrap_or_default();
                Ok(name)
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "has_target",
            gate.game(lua, move |_, ()| {
                Ok(d.game()
                    .and_then(|f| f.call_bool("hasTarget", &[]).ok())
                    .unwrap_or(false))
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "position",
            gate.game(lua, move |_, ()| {
                let pos = d
                    .game()
                    .and_then(|f| f.call_json::<[i32; 2]>("getPosition", &[]).ok())
                    .unwrap_or([0, 0]);
                Ok((pos[0], pos[1]))
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "join_map",
            gate.game(lua,
                move |_, (map, cell, pad): (String, Option<String>, Option<String>)| {
                    if let Some(f) = d.game() {
                        let c = cell.unwrap_or_else(|| "Enter".to_string());
                        let p = pad.unwrap_or_else(|| "Spawn".to_string());
                        let _ = f.call_bool(
                            "joinMap",
                            &[
                                FlashArg::from(map.as_str()),
                                FlashArg::from(c.as_str()),
                                FlashArg::from(p.as_str()),
                            ],
                        );
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "jump",
            gate.game(lua, move |_, (cell, pad): (String, Option<String>)| {
                let p = pad.unwrap_or_else(|| "Spawn".to_string());
                b.smart_jump_to_cell(&cell, &p);
                Ok(())
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "walk_to",
            gate.game(lua, move |_, (x, y): (i32, i32)| {
                if let Some(f) = d.game() {
                    let _ = f.call_bool("walkTo", &[FlashArg::from(x), FlashArg::from(y)]);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "set_spawn_point",
            gate.game(lua, move |_, ()| {
                if let Some(f) = d.game() {
                    let _ = f.call_bool("setSpawnPoint", &[]);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "attack",
            gate.game(lua, move |_, target: Option<String>| {
                if let Some(f) = d.game() {
                    let t = target.unwrap_or_else(|| "*".to_string());
                    let _ = f.call_bool("attackMonster", &[FlashArg::from(t.as_str())]);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot.clone();
        let mine = gate.clone();
        player.set(
            "set_auto_attack",
            gate.game(lua, move |_, enabled: bool| {
                mine.set_auto_attack(&b, enabled);
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot.clone();
        player.set(
            "is_auto_attack",
            gate.look(lua, move |_, ()| Ok(b.auto_attack.is_running()))?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "use_skill",
            gate.game(lua, move |_, idx: String| {
                if let Some(f) = d.game() {
                    let _ = f.call_bool("useSkill", &[FlashArg::from(idx.as_str())]);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot.clone();
        let d = door.clone();
        player.set(
            "force_use_skill",
            gate.game(lua, move |_, idx: String| {
                let pause_guard = b.auto_attack.pause_guard();
                if pause_guard.is_some() {
                    std::thread::sleep(std::time::Duration::from_millis(700));
                }
                if let Some(f) = d.game() {
                    let _ = f.call_bool("forceUseSkill", &[FlashArg::from(idx.as_str())]);
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    let _ = f.call_bool("forceUseSkill", &[FlashArg::from(idx.as_str())]);
                    if pause_guard.is_some() {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
                Ok(())
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "skill_available",
            gate.game(lua, move |_, idx: String| {
                let cd = d
                    .game()
                    .and_then(|f| {
                        f.call_int("skillAvailable", &[FlashArg::from(idx.as_str())])
                            .ok()
                    })
                    .unwrap_or(1) as i32;
                Ok(cd)
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "get_aura",
            gate.game(lua, move |_, (is_self, aura_name): (bool, String)| {
                let val = d
                    .game()
                    .and_then(|f| {
                        f.call_int(
                            "getAurasValue",
                            &[FlashArg::Bool(is_self), FlashArg::from(aura_name.as_str())],
                        )
                        .ok()
                    })
                    .unwrap_or(0) as i32;
                Ok(val)
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "has_item",
            gate.game(lua, move |_, (name, qty): (String, Option<i32>)| {
                let q = qty.unwrap_or(1);
                Ok(d.game()
                    .and_then(|f| {
                        f.call_bool(
                            "hasItem",
                            &[FlashArg::from(name.as_str()), FlashArg::from(q)],
                        )
                        .ok()
                    })
                    .unwrap_or(false))
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "is_equipped",
            gate.game(lua, move |_, name: String| {
                Ok(d.game()
                    .and_then(|f| {
                        f.call_bool("isEquipped", &[FlashArg::from(name.as_str())])
                            .ok()
                    })
                    .unwrap_or(false))
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "equip_item",
            gate.game(lua, move |_, name: String| {
                if let Some(f) = d.game() {
                    let _ = f.call_bool("equipItem", &[FlashArg::from(name.as_str())]);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let d = door.clone();
        player.set(
            "equip_potion",
            gate.game(lua, move |_, name: String| {
                if let Some(f) = d.game() {
                    crate::commands::item::equip_potion_by_name(&f, &name);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot.clone();
        let d = door.clone();
        let a = gate.flag();
        player.set(
            "accept_quest",
            gate.game(lua, move |_, id: i32| {
                if let Some(f) = d.game() {
                    crate::commands::quest::accept_quest_direct(&b, &f, &a, id);
                }
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot.clone();
        let d = door.clone();
        let a = gate.flag();
        player.set(
            "complete_quest",
            gate.game(lua,
                move |_, (id, item_id, qty): (i32, Option<i32>, Option<i32>)| {
                    if let Some(f) = d.game() {
                        crate::commands::quest::complete_quest_direct(
                            &b,
                            &f,
                            &a,
                            id,
                            item_id.unwrap_or(-1),
                            qty.unwrap_or(1),
                            false,
                            0,
                        );
                    }
                    Ok(())
                },
            )?,
        )?;
    }
    g.set("player", player)?;

    // ---- options table ----
    let options = lua.create_table()?;
    register_option_setter(lua, &gate, &options, &bot, "set_infinite_range", &[OptionField::InfiniteRange], |o, v| {
        o.infinite_range = v
    })?;
    register_option_setter(lua, &gate, &options, &bot, "set_lag_killer", &[OptionField::LagKiller], |o, v| {
        o.lag_killer = v
    })?;
    register_option_setter(lua, &gate, &options, &bot, "set_hide_players", &[OptionField::HidePlayers], |o, v| {
        o.hide_players = v
    })?;
    register_option_setter(lua, &gate, &options, &bot, "set_disable_animations", &[OptionField::DisableAnimations], |o, v| {
        o.disable_animations = v
    })?;
    register_option_setter(lua, &gate, &options, &bot, "set_provoke_monsters", &[OptionField::ProvokeMonsters], |o, v| {
        o.provoke_monsters = v
    })?;
    register_option_setter(lua, &gate, &options, &bot, "set_enemy_magnet", &[OptionField::EnemyMagnet], |o, v| {
        o.enemy_magnet = v
    })?;
    register_option_setter(lua, &gate, &options, &bot, "set_skip_cutscenes", &[OptionField::SkipCutscenes], |o, v| {
        o.skip_cutscenes = v
    })?;
    {
        let b = bot.clone();
        let g = gate.clone();
        options.set(
            "set_walk_speed",
            gate.game(lua, move |_, speed: i32| {
                const WALK: &[OptionField] = &[OptionField::WalkSpeed, OptionField::WalkSpeedEnabled];
                g.set_options(&b, WALK, |o| {
                    o.walk_speed = speed.clamp(4, 40);
                    o.walk_speed_enabled = o.walk_speed != 8;
                });
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot.clone();
        let g = gate.clone();
        options.set(
            "set_fps",
            gate.game(lua, move |_, fps: i32| {
                g.set_options(&b, &[OptionField::Fps], |o| o.fps = fps.clamp(10, 60));
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot.clone();
        let g = gate.clone();
        options.set(
            "set_low_resource",
            gate.game(lua, move |_, enabled: bool| {
                g.set_low_resource(&b, enabled);
                Ok(())
            })?,
        )?;
    }
    g.set("options", options)?;

    // ---- packet table ----
    let packet = lua.create_table()?;
    {
        let b = bot.clone();
        packet.set(
            "send_server",
            gate.game(lua, move |_, raw: String| {
                let _ = b.capture.send_to_server(&raw);
                Ok(())
            })?,
        )?;
    }
    {
        let b = bot;
        packet.set(
            "send_client",
            gate.game(lua, move |_, raw: String| {
                let _ = b.capture.send_to_client(&raw);
                Ok(())
            })?,
        )?;
    }
    g.set("packet", packet)?;

    // ---- flash table: game calls through the control server's allowlist ----
    // Both return one value, the call's text; a refused call returns "" (the answer of a call
    // with nothing to say) and leaves its reason in the Debug log.
    let flash_tbl = lua.create_table()?;
    {
        let d = door.clone();
        flash_tbl.set(
            "call",
            gate.game(lua, move |_, (method, args): (String, MultiValue)| {
                let mut fargs = Vec::with_capacity(args.len());
                for v in args {
                    match v {
                        Value::Boolean(bv) => fargs.push(FlashArg::Bool(bv)),
                        // Leave the quantity intact for the trade guard. The
                        // legacy i32 casts would wrap or truncate before validation.
                        Value::Integer(iv) if method == "sellItemQty" => fargs.push(FlashArg::Number(iv as f64)),
                        Value::Number(nv) if method == "sellItemQty" => fargs.push(FlashArg::Number(nv)),
                        Value::Integer(iv) => fargs.push(FlashArg::from(iv as i32)),
                        Value::Number(nv) => fargs.push(FlashArg::from(nv as i32)),
                        Value::String(sv) => fargs.push(FlashArg::from(sv.to_str()?.to_string())),
                        _ => fargs.push(FlashArg::from("")),
                    }
                }
                Ok(d.call(&method, &fargs).unwrap_or_default())
            })?,
        )?;
    }
    {
        let d = door;
        flash_tbl.set(
            "get_object",
            gate.game(lua, move |_, path: String| {
                Ok(d.call("getGameObject", &[FlashArg::String(path)]).unwrap_or_default())
            })?,
        )?;
    }
    g.set("flash", flash_tbl)?;

    Ok(())
}

/// The longest plugin name, call name or path a refusal line repeats.
const REFUSAL_TEXT_MAX: usize = 80;
/// Different refusals logged per plugin load; past this one line says the rest are not.
const REFUSALS_LOGGED_MAX: usize = 32;

/// The refusals a plugin's VM already wrote to the Debug log: each different refused call is
/// one line, once per load, so a plugin asking every tick cannot push the rest of the log out.
#[derive(Default)]
struct RefusalLog {
    seen: Mutex<Vec<String>>,
}

impl RefusalLog {
    /// Writes the one line for this refusal unless the same one was written already. The line
    /// names the plugin, the call and, for a read, the path; never an argument's value, and
    /// never the value the game holds (the call never reached the game).
    fn note(&self, bot: &Bot, plugin: &str, name: &str, args: &[FlashArg], why: Refusal) {
        let what = match flash_allow::read_path(name, args) {
            Some(path) => format!("game read `{}`", one_line(path)),
            None => format!("game call `{}`", one_line(name)),
        };
        let mut seen = self.seen.lock();
        if seen.contains(&what) {
            return;
        }
        let plugin = one_line(plugin);
        if seen.len() == REFUSALS_LOGGED_MAX {
            seen.push(what);
            bot.logs
                .push_debug(format!("[Plugin:{plugin}] refused more game calls; further refusals are not logged"));
            return;
        }
        if seen.len() > REFUSALS_LOGGED_MAX {
            return;
        }
        bot.logs.push_debug(format!("[Plugin:{plugin}] refused {what}: {}", why.reason()));
        seen.push(what);
    }
}

/// Plugin text for a log line: one line, at most [`REFUSAL_TEXT_MAX`] characters.
fn one_line(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(REFUSAL_TEXT_MAX)
        .collect();
    if text.chars().count() > REFUSAL_TEXT_MAX {
        out.push_str("...");
    }
    out
}

/// The one way this file reaches the game on a plugin's behalf. Every call, from `flash.call`,
/// `flash.get_object` or a typed `player` function (and the app commands those run with the
/// door's `Flash`), passes the control server's allowlist (`control::flash_allow`) when it is
/// made, whatever built its name or path. A test below holds that nothing else in this file
/// takes the bot's own `Flash`.
struct PluginDoor {
    bot: Arc<Bot>,
    plugin: String,
    gate: Arc<PluginGate>,
    refusals: RefusalLog,
}

impl PluginDoor {
    /// One game call. A refused call never reaches the game: it fails, and the Debug log gets
    /// one line (`flash.call` and `flash.get_object` then answer one "", never a second value,
    /// which `tonumber`, `table.insert` and other calls that count their arguments would
    /// misread). The account email reads as "" and a parent object comes back with its email
    /// and password fields emptied, as for every control client.
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        // Asked here too: a call can wait or retry after the check at its start.
        if !self.gate.is_open() {
            return Err(BotError::FlashCall(one_line(name), STOPPED.to_string()));
        }
        if let Some(why) = flash_allow::plugin_refusal(name, args) {
            self.refusals.note(&self.bot, &self.plugin, name, args, why);
            return Err(BotError::FlashCall(one_line(name), why.reason().to_string()));
        }
        if flash_allow::is_email_read(name, args) {
            return Ok(String::new());
        }
        let flash = self.bot.flash().ok_or(BotError::NoHost)?;
        crate::control::guard::note_option_call(&self.bot.options, name, args);
        flash_allow::call_scrubbed(&flash, name, args)
    }

    /// The game for the typed `player` functions while one is loaded: a `Flash` whose every
    /// call, by any of its methods, is [`Self::call`].
    fn game(self: &Arc<Self>) -> Option<Flash> {
        self.bot.flash()?;
        Some(Flash::new(Arc::new(DoorHost(self.clone()))))
    }
}

/// [`PluginDoor`] as a game host, so the typed helpers of `Flash` go through it.
struct DoorHost(Arc<PluginDoor>);

impl FlashHost for DoorHost {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        self.0.call(name, args)
    }
}

fn register_option_setter(
    lua: &Lua,
    gate: &Arc<PluginGate>,
    table: &Table,
    bot: &Arc<Bot>,
    name: &str,
    fields: &'static [OptionField],
    updater: impl Fn(&mut crate::options::BotOptions, bool) + Send + Sync + 'static,
) -> LuaResult<()> {
    let b = bot.clone();
    let g = gate.clone();
    table.set(
        name,
        gate.game(lua, move |_, enabled: bool| {
            g.set_options(&b, fields, |o| updater(o, enabled));
            Ok(())
        })?,
    )
}

fn json_to_lua(lua: &Lua, val: &JsonValue) -> LuaResult<Value> {
    match val {
        JsonValue::Null => Ok(Value::Nil),
        JsonValue::Bool(b) => Ok(Value::Boolean(*b)),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(Value::Integer(i))
            } else {
                Ok(Value::Number(n.as_f64().unwrap_or(0.0)))
            }
        }
        JsonValue::String(s) => Ok(Value::String(lua.create_string(s)?)),
        JsonValue::Array(arr) => {
            let tbl = lua.create_table_with_capacity(arr.len(), 0)?;
            for (i, item) in arr.iter().enumerate() {
                tbl.set(i + 1, json_to_lua(lua, item)?)?;
            }
            Ok(Value::Table(tbl))
        }
        JsonValue::Object(map) => {
            let tbl = lua.create_table_with_capacity(0, map.len())?;
            for (k, v) in map {
                tbl.set(k.as_str(), json_to_lua(lua, v)?)?;
            }
            Ok(Value::Table(tbl))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_cannot_start_programs_or_load_modules() {
        let lua = crate::plugins::plugin_lua().expect("plugin lua");
        // Clocks and dates stay (the examples use them).
        lua.load("assert(type(os.time()) == 'number'); assert(type(os.date('%H')) == 'string')")
            .exec()
            .expect("os.time and os.date");
        for gone in ["io", "package", "require", "os.execute", "os.exit", "os.getenv", "os.remove", "os.rename", "os.tmpname"] {
            let found: Value = lua.load(format!("return {gone}")).eval().expect(gone);
            assert!(found.is_nil(), "{gone} is reachable from a plugin");
        }
        assert!(lua.load("io.popen('true')").exec().is_err());
    }

    /// A made-up password the game would hand back if a read ever reached it.
    const SECRET: &str = "pw-HUNTER-2";

    /// A game that holds a secret behind every path, and records every call that reaches it.
    #[derive(Default)]
    struct SecretGame {
        calls: Mutex<Vec<(String, String)>>,
    }

    impl crate::host::FlashHost for SecretGame {
        fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, crate::host::BotError> {
            self.calls.lock().push((name.to_string(), format!("{args:?}")));
            let path = match args.first() {
                Some(FlashArg::String(p)) => p.as_str(),
                _ => "",
            };
            Ok(match name {
                "isLoggedIn" | "login" | "relogin" => "true".to_string(),
                "getGameObject" if path.ends_with("intGold") => "1234".to_string(),
                "getGameObject" if path == "world.myAvatar.objData" => format!(
                    r#"{{"strUsername":"Hero","strEmail":"someone@example.com","strPassword":"{SECRET}"}}"#
                ),
                "getGameObject" => format!("\"{SECRET}\""),
                _ => String::new(),
            })
        }
    }

    impl SecretGame {
        fn saw(&self, name: &str, args_hold: &str) -> bool {
            self.calls.lock().iter().any(|(n, a)| n == name && a.contains(args_hold))
        }
    }

    /// A plugin VM named `narrow-test` on a tab whose game is `game`.
    fn plugin_on(game: &Arc<SecretGame>) -> (Arc<Bot>, Lua) {
        let bot = Bot::new();
        bot.set_host(game.clone());
        let lua = crate::plugins::plugin_lua().expect("plugin lua");
        let gate = PluginGate::for_test();
        let state = Arc::new(RwLock::new(PluginSharedState::default()));
        register_api(&lua, bot.clone(), "narrow-test".into(), gate, state, None).expect("register lua api");
        (bot, lua)
    }

    #[test]
    fn plugin_exact_sale_does_not_wrap_or_truncate_quantities() {
        let game = Arc::new(SecretGame::default());
        let (_bot, lua) = plugin_on(&game);
        lua.load(r#"
            for _, qty in ipairs({0, -1, 1.5, 4294967297, "2", true}) do
                flash.call("sellItemQty", "Gem", qty)
            end
            flash.call("sellItemQty", "Gem")
            flash.call("sellItemQty", "Gem", 2)
        "#).exec().unwrap();
        assert_eq!(game.calls.lock().len(), 1);
        assert!(game.saw("sellItemQty", "Number(2.0)"));
    }

    #[test]
    fn plugins_read_no_login_form_or_credential_and_call_no_login_function() {
        let game = Arc::new(SecretGame::default());
        let (bot, lua) = plugin_on(&game);
        for probe in [
            r#"flash.get_object("mcLogin.pi.text")"#,
            r#"flash.call("getGameObject", "mcLogin.pi.text")"#,
            r#"flash.get_object("mcLogin.ni.text")"#,
            r#"flash.get_object("Game.loginInfo.strPassword")"#,
            r#"flash.call("getGameObject", "Game.loginInfo.strPassword")"#,
            r#"flash.get_object("world.loginInfo.strPassword")"#,
            r#"flash.get_object("world.rootClass.mcLogin.pi.text")"#,
            r#"flash.get_object("world.rootClass.MCLOGIN.pi.text")"#,
            r#"flash.get_object("world.myAvatar.token")"#,
            r#"flash.get_object("world.x.sPWord")"#,
            r#"flash.get_object("world.x.strPass")"#,
            r#"flash.get_object(" mcLogin.pi.text")"#,
            r#"flash.get_object("ui.mcPopup")"#,
            r#"flash.get_object("stage.frameRate")"#,
            r#"flash.get_object("world.stage.focus.text")"#,
            r#"flash.call("getGameObject", "world.rootClass.stage.focus.text")"#,
            r#"flash.call("login", "someone", "pw-HUNTER-2")"#,
            r#"flash.call("relogin")"#,
            r#"flash.call("connectServer", "Artix")"#,
            r#"flash.call("clickServer", "Artix")"#,
            r#"flash.call("resetServers")"#,
            r#"flash.call("setGameObject", "mcLogin.pi.text", "x")"#,
            r#"flash.call("callGameFunction", "world.rootClass.login", "a", "b")"#,
            r#"flash.call("callGameFunction0", "world.rootClass.relogin")"#,
            r#"flash.call("getGameObject")"#,
            r#"flash.call("getGameObject", "world.a", "world.b")"#,
            r#"flash.call("isLoggedIn ")"#,
        ] {
            let (count, value): (i64, String) = lua
                .load(format!("return select('#', {probe}), {probe}"))
                .eval()
                .unwrap_or_else(|e| panic!("{probe}: {e}"));
            assert_eq!((count, value.as_str()), (1, ""), "{probe} answered");
        }
        let refused = bot.logs.debug_lines().iter().filter(|l| l.contains("[Plugin:narrow-test] refused")).count();
        assert!(refused >= 20, "the refusals left {refused} log lines");
        let calls = game.calls.lock().clone();
        for (name, args) in &calls {
            assert!(
                !matches!(
                    name.as_str(),
                    "login" | "relogin" | "connectServer" | "clickServer" | "resetServers" | "setGameObject"
                        | "callGameFunction" | "callGameFunction0"
                ),
                "{name} reached the game: {calls:?}"
            );
            let lower = args.to_ascii_lowercase();
            assert!(
                !(lower.contains("login") || lower.contains("pass") || lower.contains("pword") || lower.contains("token") || lower.contains("focus")),
                "{name} {args} reached the game"
            );
        }
        bot.shutdown();
    }

    /// A refused call answers like a call that returned nothing: one value, "". A second
    /// value would be taken as `tonumber`'s base or `table.insert`'s position and raise.
    #[test]
    fn refused_calls_return_one_value_like_any_other_call() {
        let game = Arc::new(SecretGame::default());
        let (bot, lua) = plugin_on(&game);
        let (counts, inserted, numbers, formatted): (String, i64, bool, String) = lua
            .load(
                r##"
                local t = {}
                table.insert(t, flash.call("login", "someone", "x"))
                table.insert(t, flash.get_object("mcLogin.pi.text"))
                table.insert(t, flash.call("attackMonster", "Frogzard"))
                local n = tonumber(flash.get_object("stage.frameRate"))
                local m = tonumber(flash.call("relogin"))
                local f = tonumber(flash.get_object("world.stage.focus.text"))
                local counts = table.concat({
                    select("#", flash.call("login")),
                    select("#", flash.get_object("ui.mcPopup")),
                    select("#", flash.call("isLoggedIn")),
                    select("#", flash.get_object("world.myAvatar.objData.intGold")),
                }, ",")
                return counts, #t, n == nil and m == nil and f == nil,
                    string.format("[%s][%s]", flash.call("relogin"), flash.get_object("ui.mcPopup"))
                "##,
            )
            .eval()
            .expect("refused calls keep working in tonumber, table.insert and string.format");
        assert_eq!((counts.as_str(), inserted, numbers, formatted.as_str()), ("1,1,1,1", 3, true, "[][]"));
        bot.shutdown();
    }

    /// The text rule (`%`, `<`, `>`, control characters) keeps a control client without raw
    /// packets from building a game message; a plugin already sends raw packets
    /// (`packet.send_server`) and passes any text through `player.*`, so for a plugin the rule
    /// would guard nothing and only break calls. It still holds for a path.
    #[test]
    fn plugins_pass_any_text_to_allowlisted_calls_but_not_to_paths() {
        let game = Arc::new(SecretGame::default());
        let (bot, lua) = plugin_on(&game);
        lua.load(
            r##"
            flash.call("equipItem", "Item <Rare>")
            flash.call("hasItem", "100% Mana Potion", 1)
            flash.call("joinMap", "battleon\n")
            "##,
        )
        .exec()
        .unwrap();
        assert!(game.saw("equipItem", "Item <Rare>"));
        assert!(game.saw("hasItem", "100% Mana Potion"));
        assert!(!game.saw("joinMap", "battleon"), "joinMap with control char must be refused");
        for path in ["world.myAvatar%xt", "world.<x>", "world.my\u{0}Avatar"] {
            let value: String = lua
                .load(format!("return flash.get_object({path:?})"))
                .eval()
                .unwrap();
            assert_eq!(value, "", "{path:?}");
        }
        assert!(!game.saw("getGameObject", "world."), "a path with unsafe text reached the game");
        bot.shutdown();
    }

    #[test]
    fn plugins_keep_every_allowlisted_call_and_read() {
        let game = Arc::new(SecretGame::default());
        let (bot, lua) = plugin_on(&game);
        let (logged_in, gold, attack, why): (String, String, String, Option<String>) = lua
            .load(
                r#"
                local logged_in = flash.call("isLoggedIn")
                local gold = flash.get_object("world.myAvatar.objData.intGold")
                local attack, why = flash.call("attackMonster", "Frogzard")
                return logged_in, gold, attack, why
                "#,
            )
            .eval()
            .expect("allowlisted calls run");
        assert_eq!((logged_in.as_str(), gold.as_str(), attack.as_str(), why), ("true", "1234", "", None));
        // A call that went ahead returns one value, as before the allowlist.
        let (count, inserted): (i64, String) = lua
            .load(
                r##"
                local t = {}
                table.insert(t, flash.call("isLoggedIn"))
                table.insert(t, flash.get_object("world.myAvatar.objData.intGold"))
                return select("#", flash.call("isLoggedIn")), table.concat(t, ",")
                "##,
            )
            .eval()
            .expect("one return value");
        assert_eq!((count, inserted.as_str()), (1, "true,1234"));
        assert!(game.saw("isLoggedIn", ""));
        assert!(game.saw("getGameObject", "world.myAvatar.objData.intGold"));
        assert!(game.saw("attackMonster", "Frogzard"));
        // The listed extra paths outside `world.` stay readable, as for a script helper.
        let _: String = lua.load(r#"return flash.get_object("uoPref.bWhisper")"#).eval().unwrap();
        assert!(game.saw("getGameObject", "uoPref.bWhisper"));
        // Nothing a plugin had is taken away: buying stays (the shop guard still checks it).
        let (_, why): (String, Option<String>) =
            lua.load(r#"return flash.call("buyItemQty", 1, 5, 7)"#).eval().unwrap();
        assert_eq!(why, None);
        assert!(game.saw("buyItemQty", ""));

        // The account email is never read, and a parent object comes back without it.
        let email: String = lua.load(r#"return flash.get_object("world.myAvatar.objData.strEmail")"#).eval().unwrap();
        assert_eq!(email, "");
        assert!(!game.saw("getGameObject", "strEmail"), "the email read reached the game");
        let parent: String = lua.load(r#"return flash.get_object("world.myAvatar.objData")"#).eval().unwrap();
        assert!(parent.contains("Hero"), "{parent}");
        assert!(!parent.contains("someone@example.com") && !parent.contains(SECRET), "{parent}");
        bot.shutdown();
    }

    #[test]
    fn a_refused_call_is_one_log_line_naming_the_plugin_and_never_a_value() {
        let game = Arc::new(SecretGame::default());
        let (bot, lua) = plugin_on(&game);
        lua.load(
            r#"
            flash.get_object("mcLogin.pi.text")
            flash.get_object("mcLogin.pi.text")
            flash.call("login", "someone", "pw-HUNTER-2")
            flash.get_object("world.mcLogin\nsecond line")
            "#,
        )
        .exec()
        .expect("refused calls do not raise");
        let ours: Vec<String> =
            bot.logs.debug_lines().into_iter().filter(|l| l.contains("[Plugin:narrow-test]")).collect();
        let naming = |what: &str| ours.iter().filter(|l| l.contains(what)).count();
        assert_eq!(naming("refused game read `mcLogin.pi.text`"), 1, "{ours:?}");
        assert_eq!(naming("refused game call `login`"), 1, "{ours:?}");
        assert_eq!(naming("refused game read `world.mcLogin second line`"), 1, "{ours:?}");
        assert_eq!(ours.len(), 3, "{ours:?}");
        for line in bot.logs.debug_lines() {
            assert!(!line.contains(SECRET) && !line.contains("someone"), "a value reached the log: {line}");
            assert!(!line.contains('\n'), "{line:?}");
        }
        bot.shutdown();
    }

    #[test]
    fn a_plugin_asking_every_tick_cannot_flood_the_log() {
        let game = Arc::new(SecretGame::default());
        let (bot, lua) = plugin_on(&game);
        lua.load(
            r#"
            for i = 1, 200 do flash.get_object("mcLogin.pi.text") end
            for i = 1, 200 do flash.get_object("world.pass" .. i) end
            "#,
        )
        .exec()
        .unwrap();
        let ours: Vec<String> =
            bot.logs.debug_lines().into_iter().filter(|l| l.contains("[Plugin:narrow-test]")).collect();
        assert_eq!(ours.len(), REFUSALS_LOGGED_MAX + 1, "{ours:?}");
        assert!(ours.last().unwrap().contains("further refusals are not logged"));
        bot.shutdown();
    }

    /// Nothing in this file outside `PluginDoor` takes the bot's own `Flash` or builds one, so
    /// every game call here, whatever its shape and however its name or path was built, is the
    /// door's call, checked when it is made (`the_door_checks_every_call_when_it_is_made`).
    #[test]
    fn every_game_call_in_this_file_goes_through_the_door() {
        let src = include_str!("api.rs");
        let shipped = &src[..src.find("#[cfg(test)]\nmod tests").expect("test module")];
        let start = shipped.find("impl PluginDoor {").expect("the door");
        let end = start + shipped[start..].find("\n}\n").expect("the end of the door");
        let door = &shipped[start..end];
        assert!(door.contains("flash_allow::plugin_refusal(name, args)"), "the door checks each call");
        for outside in [&shipped[..start], &shipped[end..]] {
            for banned in [".flash()", "Flash::new", ".host", "GuardedHost", "call_game_function"] {
                assert!(!outside.contains(banned), "`{banned}` outside the door reaches the game around the allowlist");
            }
        }
        assert!(shipped.matches(".game()").count() >= 17, "the typed functions ask the door");
    }

    /// The door checks each call when it is made, through every `Flash` method: a path built at
    /// run time, `Flash::get`, `Flash::set`, the reflection bridge and a name built at run time
    /// are all refused before the game, each with a Debug line.
    #[test]
    fn the_door_checks_every_call_when_it_is_made() {
        let game = Arc::new(SecretGame::default());
        let bot = Bot::new();
        bot.set_host(game.clone());
        let door = Arc::new(PluginDoor {
            bot: bot.clone(),
            plugin: "door-test".into(),
            gate: PluginGate::for_test(),
            refusals: RefusalLog::default(),
        });
        let f = door.game().expect("a game is loaded");
        for x in ["rootClass.mcLogin.pi.text", "stage.focus.text", "loginInfo.strPassword"] {
            let built = format!("world.{x}");
            assert!(f.call_str("getGameObject", &[FlashArg::from(built.as_str())]).is_err(), "{built}");
            assert!(f.get::<String>(&built).is_err(), "{built}");
        }
        assert!(f.set("world.myAvatar.objData.intGold", FlashArg::from(1)).is_err());
        assert!(f.call_game_function("world.rootClass.login", &[]).is_err());
        assert!(f.call_bool(&format!("{}gin", "lo"), &[]).is_err());
        assert!(game.calls.lock().is_empty(), "{:?}", game.calls.lock());
        let refused: Vec<String> =
            bot.logs.debug_lines().into_iter().filter(|l| l.contains("[Plugin:door-test] refused")).collect();
        assert_eq!(refused.len(), 6, "{refused:?}");
        // An allowed call goes ahead, scrubbed as `flash.call` is.
        let gold = f.call_str("getGameObject", &[FlashArg::from("world.myAvatar.objData.intGold")]);
        assert_eq!(gold.ok().as_deref(), Some("1234"));
        let parent = f.call_str("getGameObject", &[FlashArg::from("world.myAvatar.objData")]).unwrap();
        assert!(parent.contains("Hero") && !parent.contains(SECRET), "{parent}");
        bot.shutdown();
    }

    /// Every typed `player` function still reaches the game, now through the door.
    #[test]
    fn typed_player_functions_reach_the_game_through_the_door() {
        let game = Arc::new(SecretGame::default());
        let (bot, lua) = plugin_on(&game);
        lua.load(
            r#"
            player.class_name(); player.has_target(); player.position()
            player.join_map("battleon"); player.walk_to(1, 2); player.set_spawn_point()
            player.attack("Frogzard"); player.use_skill("1"); player.skill_available("1")
            player.get_aura(true, "Focus"); player.has_item("Potion", 1); player.is_equipped("Sword")
            player.equip_item("Sword"); player.equip_potion("Potion")
            "#,
        )
        .exec()
        .expect("typed functions run");
        for name in [
            "getGameObject", "hasTarget", "getPosition", "joinMap", "walkTo", "setSpawnPoint", "attackMonster",
            "useSkill", "skillAvailable", "getAurasValue", "hasItem", "isEquipped", "equipItem",
        ] {
            assert!(game.saw(name, ""), "{name} did not reach the game");
        }
        assert!(game.saw("getGameObject", "world.myAvatar.items"), "equip_potion looks up the potion");
        // The app commands `equip_potion`, `accept_quest` and `complete_quest` run on the door's
        // `Flash` too; every game function they call today is on the allowlist (a potion's
        // description may hold `%`, which a plugin may pass).
        for (name, arg) in [
            ("isEquipped", "Potion"), ("equipPotion", "Restores 30% <HP>"), ("isMapLoading", ""),
            ("isQuestInProgress", ""), ("isQuestLoaded", ""), ("loadQuest", ""), ("isQuestCompletedOnce", ""),
            ("acceptQuest", ""), ("canCompleteQuest", ""), ("completeQuest", ""), ("cancelTarget", ""),
            ("moveToCell", "Enter"),
        ] {
            assert_eq!(flash_allow::plugin_refusal(name, &[FlashArg::from(arg)]), None, "{name}");
        }
        bot.shutdown();
    }

    #[test]
    fn registers_auto_attack_api_and_loads_message_taunter_example() {
        let bot = Bot::new();
        let lua = crate::plugins::plugin_lua().expect("plugin lua");
        let gate = PluginGate::for_test();
        let state = Arc::new(RwLock::new(PluginSharedState::default()));
        register_api(&lua, bot, "test".into(), gate, state, None).expect("register lua api");

        let src = include_str!("../../../plugins/examples/message_taunter.lua");
        lua.load(src).exec().expect("load message_taunter.lua");
        let ui_fn: mlua::Function = lua.globals().get("ui").expect("ui() function");
        let _nodes: mlua::Table = ui_fn.call(()).expect("call ui()");

        let silencer_src = include_str!("../../../plugins/examples/silencer.lua");
        lua.load(silencer_src).exec().expect("load silencer.lua");
        let silencer_ui: mlua::Function = lua.globals().get("ui").expect("silencer ui() function");
        let _silencer_nodes: mlua::Table = silencer_ui.call(()).expect("call silencer ui()");

        let is_aa: bool = lua
            .load("return player.is_auto_attack()")
            .eval()
            .expect("eval player.is_auto_attack");
        assert!(!is_aa);

        lua.load("player.set_auto_attack(false)")
            .exec()
            .expect("call player.set_auto_attack");
    }

    #[test]
    fn storage_persists_welcomer_list_across_vm_restarts() {
        let unique = format!(
            "grimlite_welcomer_storage_test_{}_{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let storage_path = std::env::temp_dir().join(unique);
        let _ = std::fs::remove_file(&storage_path);
        let src = include_str!("../../../plugins/examples/welcomer.lua");

        // Session 1: add a custom message, reorder it to #1, switch mode to Random.
        {
            let bot = Bot::new();
            let lua = crate::plugins::plugin_lua().expect("plugin lua");
            let gate = PluginGate::for_test();
            let state = Arc::new(RwLock::new(PluginSharedState::default()));
            register_api(
                &lua,
                bot,
                "welcomer".into(),
                gate,
                state,
                Some(storage_path.clone()),
            )
            .expect("register lua api");
            lua.load(src).exec().expect("load welcomer.lua");

            lua.load(
                r#"
                ui_state.set("new_msg", "Hello {PLAYER} from disk!")
                on_add_msg()
                on_reorder_msgs(4, 1)
                on_mode_changed("Random")
                "#,
            )
            .exec()
            .expect("mutate welcomer state");
        }

        // Session 2 (fresh VM, simulating app restart): verify saved list order & pick_mode.
        {
            let bot = Bot::new();
            let lua = crate::plugins::plugin_lua().expect("plugin lua");
            let gate = PluginGate::for_test();
            let state = Arc::new(RwLock::new(PluginSharedState::default()));
            register_api(
                &lua,
                bot,
                "welcomer".into(),
                gate,
                state,
                Some(storage_path.clone()),
            )
            .expect("register lua api");
            lua.load(src).exec().expect("reload welcomer.lua");

            let (count, first, mode): (usize, String, String) = lua
                .load(
                    r#"
                    local saved = storage.get("messages")
                    return #saved, saved[1], storage.get("pick_mode")
                    "#,
                )
                .eval()
                .expect("read persisted welcomer state");
            assert_eq!(count, 4);
            assert_eq!(first, "Hello {PLAYER} from disk!");
            assert_eq!(mode, "Random");

            let ui_fn: mlua::Function = lua.globals().get("ui").expect("ui() function");
            let _nodes: mlua::Table = ui_fn.call(()).expect("call ui()");
        }

        let _ = std::fs::remove_file(&storage_path);
    }
}
