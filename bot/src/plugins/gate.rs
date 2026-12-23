//! What a loaded plugin may still do.
//!
//! Every load gets a permit tied to the exact bytes that were approved. Each function a plugin
//! can call asks it again at every use, so unloading the plugin or taking its approval back ends
//! its reach into the game at once, also while its code is still running. Code that runs on is
//! stopped by a counter hook that `pcall` can't swallow and coroutines inherit.

use super::option_changes;
use crate::Bot;
use crate::control::permit::{Issue, IssuedBy, Permit, Right, Rights, Ticket};
use crate::engine::options::{BotOptions, OptionField};
use mlua::{
    FromLuaMulti, Function, IntoLuaMulti, Lua, MultiValue, Result as LuaResult, Table, Value, ffi,
};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::os::raw::c_int;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

/// How long `on_unload` may take.
const UNLOAD_LIMIT: Duration = Duration::from_secs(2);
/// How many Lua instructions run between two looks at the gate.
const HOOK_EVERY: c_int = 10_000;
pub(super) const STOPPED: &str = "This plugin was unloaded.";

/// What the thread that runs a plugin tells the one that waits for it to load.
pub(super) enum Load {
    /// The whole file ran.
    Ready,
    /// The file is still running but already sleeps or uses the game, which can take a while.
    Acting,
    Failed(String),
}

pub(super) struct PluginGate {
    /// Tells this load from every other one.
    load: u64,
    permit: Arc<Permit>,
    alive: Arc<AtomicBool>,
    /// Set while `on_unload` runs: when it has to be done.
    closing: Mutex<Option<Instant>>,
    /// The bot whose auto attack this plugin turned on.
    auto_attack: Mutex<Option<Weak<Bot>>>,
    /// Who waits for the plugin to load, until the first answer.
    loading: Mutex<Option<mpsc::Sender<Load>>>,
}

thread_local! {
    /// The gate of the plugin this thread runs. A plugin worker runs one.
    static WATCHED: RefCell<Option<Arc<PluginGate>>> = const { RefCell::new(None) };
}

impl PluginGate {
    /// The permit for one load of the bytes whose hash is `key`. `ticket` is from before their
    /// approval was checked, so an approval taken back since then refuses the load.
    ///
    /// This is the only place that asks for a permit without a character: a plugin is loaded for
    /// a tab, also before anyone has logged in.
    pub(super) fn open(id: &str, key: &str, ticket: Ticket) -> Option<Arc<Self>> {
        static LOADS: AtomicU64 = AtomicU64::new(0);
        let load = LOADS.fetch_add(1, Ordering::Relaxed);
        let run_id = format!("plugin:{id}:{load}");
        let permit = Permit::issue(Issue {
            ticket,
            run_id: &run_id,
            keys: &[key],
            account: None,
            by: IssuedBy::Owner,
            rights: Rights::of(&[Right::Plugins]),
        })
        .ok()?;
        Some(Arc::new(Self {
            load,
            permit,
            alive: Arc::new(AtomicBool::new(true)),
            closing: Mutex::new(None),
            auto_attack: Mutex::new(None),
            loading: Mutex::new(None),
        }))
    }

    #[cfg(test)]
    pub(super) fn for_test() -> Arc<Self> {
        Self::open("test", "a plugin under test", crate::control::permit::ticket()).expect("a permit")
    }

    /// `waiting` gets the first thing the plugin's thread has to say about the load.
    pub(super) fn begin_load(&self, waiting: mpsc::Sender<Load>) {
        *self.loading.lock() = Some(waiting);
    }

    pub(super) fn tell(&self, what: Load) {
        if let Some(waiting) = self.loading.lock().take() {
            let _ = waiting.send(what);
        }
    }

    /// Whether the plugin is loaded and still approved.
    pub(super) fn is_open(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.permit.ask(Right::Plugins, "").is_ok()
    }

    /// Whether nobody unloaded the plugin yet. An approval taken back doesn't clear this.
    pub(super) fn is_loaded(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// The cancel flag for helpers that wait between their calls.
    pub(super) fn flag(&self) -> Arc<AtomicBool> {
        self.alive.clone()
    }

    /// Ends the plugin's rights for good, leaves auto attack off if the plugin turned it on and
    /// puts back the game options it changed.
    pub(super) fn shut(&self) {
        self.permit.end();
        self.alive.store(false, Ordering::Release);
        let bot = self.auto_attack.lock().take().and_then(|bot| bot.upgrade());
        if let Some(bot) = bot {
            bot.auto_attack.stop(bot.clone());
        }
        option_changes::restore(self.load);
    }

    /// Changes `fields` of the tab's options for the plugin.
    pub(super) fn set_options(
        &self,
        bot: &Arc<Bot>,
        fields: &'static [OptionField],
        change: impl FnOnce(&mut BotOptions),
    ) {
        option_changes::set(self.load, || self.is_open(), bot, fields, change);
    }

    pub(super) fn set_low_resource(&self, bot: &Arc<Bot>, enabled: bool) {
        option_changes::set_low_resource(self.load, || self.is_open(), bot, enabled);
    }

    /// Switches auto attack for the plugin, remembering when it was the one to start it.
    pub(super) fn set_auto_attack(&self, bot: &Arc<Bot>, on: bool) {
        let mut mine = self.auto_attack.lock();
        if !self.is_open() {
            return;
        }
        if on {
            let before = bot.auto_attack.is_running();
            bot.auto_attack.start(bot.clone());
            if !before && bot.auto_attack.is_running() {
                *mine = Some(Arc::downgrade(bot));
            }
        } else {
            bot.auto_attack.stop(bot.clone());
            *mine = None;
        }
    }

    /// A function that acts on the game or the bot. Once the plugin is over it raises an error,
    /// and inside `on_unload` it does nothing and answers nil, so the rest of a plugin's own
    /// clean-up still runs.
    pub(super) fn game<F, A, R>(self: &Arc<Self>, lua: &Lua, f: F) -> LuaResult<Function>
    where
        F: Fn(&Lua, A) -> LuaResult<R> + Send + 'static,
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        let gate = self.clone();
        self.look(lua, move |lua, args: A| {
            gate.tell(Load::Acting);
            f(lua, args)
        })
    }

    /// Like [`Self::game`], for a function that only reads what the bot already knows.
    pub(super) fn look<F, A, R>(self: &Arc<Self>, lua: &Lua, f: F) -> LuaResult<Function>
    where
        F: Fn(&Lua, A) -> LuaResult<R> + Send + 'static,
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        let gate = self.clone();
        lua.create_function(move |lua, args: A| {
            if gate.closing.lock().is_some() {
                return Ok(MultiValue::from_iter([Value::Nil]));
            }
            if !gate.is_open() {
                return Err(mlua::Error::runtime(STOPPED));
            }
            f(lua, args)?.into_lua_multi(lua)
        })
    }

    /// A function that only touches the plugin's own things: its log lines, its window values and
    /// its saved data. It also works inside `on_unload`.
    pub(super) fn own<F, A, R>(self: &Arc<Self>, lua: &Lua, f: F) -> LuaResult<Function>
    where
        F: Fn(&Lua, A) -> LuaResult<R> + Send + 'static,
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        let gate = self.clone();
        lua.create_function(move |lua, args: A| {
            if gate.must_stop() {
                return Err(mlua::Error::runtime(STOPPED));
            }
            f(lua, args)
        })
    }

    /// Whether the code that runs now has to end.
    pub(super) fn must_stop(&self) -> bool {
        match *self.closing.lock() {
            Some(until) => Instant::now() >= until,
            None => !self.is_open(),
        }
    }

    /// Makes this thread's Lua state stop by itself once the plugin is over.
    pub(super) fn watch(self: &Arc<Self>, lua: &Lua) -> LuaResult<()> {
        WATCHED.with(|gate| *gate.borrow_mut() = Some(self.clone()));
        no_finalizers(lua)?;
        set_hook(lua)
    }

    /// Runs the plugin's `on_unload`, for a short time and without the game.
    pub(super) fn say_goodbye(&self, lua: &Lua) {
        *self.closing.lock() = Some(Instant::now() + UNLOAD_LIMIT);
        // The hook that ended the last call looks at every instruction: back to the normal pace.
        if set_hook(lua).is_err() {
            return;
        }
        if let Ok(on_unload) = lua.globals().raw_get::<Function>("on_unload") {
            let _ = on_unload.call::<()>(());
        }
    }
}

/// Lua runs `__gc` functions with hooks off, so one that never ends could not be stopped.
fn no_finalizers(lua: &Lua) -> LuaResult<()> {
    let globals = lua.globals();
    let set: Function = globals.raw_get("setmetatable")?;
    globals.raw_set(
        "setmetatable",
        lua.create_function(move |_, (table, meta): (Table, Option<Table>)| {
            if let Some(meta) = &meta
                && !meta.raw_get::<Value>("__gc")?.is_nil()
            {
                return Err(mlua::Error::runtime("__gc is not available in plugins"));
            }
            set.call::<Table>((table, meta))
        })?,
    )
}

fn set_hook(lua: &Lua) -> LuaResult<()> {
    // SAFETY: the call leaves the stack as it was, and `stop_when_over` is a plain function that
    // stays valid for as long as the program runs. mlua sets no hook of its own here.
    unsafe {
        lua.exec_raw::<()>((), |state| {
            ffi::lua_sethook(state, Some(stop_when_over), ffi::LUA_MASKCOUNT, HOOK_EVERY);
        })
    }
}

/// The counter hook. Lua gives a new coroutine the hook of the one that makes it.
unsafe extern "C-unwind" fn stop_when_over(state: *mut ffi::lua_State, _: *mut ffi::lua_Debug) {
    let over = WATCHED.with(|gate| gate.borrow().as_ref().is_some_and(|gate| gate.must_stop()));
    if over {
        // SAFETY: `state` is the running coroutine. Nothing in this frame needs dropping when
        // `lua_error` leaves it. From now on the hook runs at every instruction, so code that
        // catches the error is stopped again at its next step.
        unsafe {
            ffi::lua_sethook(state, Some(stop_when_over), ffi::LUA_MASKCOUNT, 1);
            ffi::lua_pushlstring(state, STOPPED.as_ptr().cast(), STOPPED.len());
            ffi::lua_error(state);
        }
    }
}
