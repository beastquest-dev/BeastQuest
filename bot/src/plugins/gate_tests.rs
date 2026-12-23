//! Unloading a plugin, or taking its approval back, ends it while its code is still running.

use super::*;
use crate::control::permit::{Right, Rights, take_back_script};
use std::sync::atomic::AtomicUsize;

/// A bot and a plugin file of its own. Every test uses bytes nobody else does, because an
/// approval is taken back by the hash of the file.
struct Rig {
    bot: Arc<Bot>,
    dir: PathBuf,
    path: PathBuf,
    source: String,
}

impl Rig {
    fn new(name: &str, source: &str) -> Self {
        static RIGS: AtomicUsize = AtomicUsize::new(0);
        let n = RIGS.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("bq-plugin-end-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = format!("-- {name} {n}\n{source}");
        Self {
            bot: Bot::new(),
            path: dir.join(format!("{name}.lua")),
            dir,
            source,
        }
    }

    fn load(&self) -> Result<String, String> {
        self.bot.plugins.load_approved_plugin(
            self.bot.clone(),
            self.path.clone(),
            self.source.as_bytes(),
        )
    }

    /// Auto attack only runs for a character that is in the game.
    fn log_in(&self) {
        self.bot.state.update_player(crate::state::PlayerSnapshot {
            logged_in: true,
            username: "Hero".into(),
            hp: 100,
            max_hp: 100,
            alive: true,
            ..Default::default()
        });
        assert!(self.bot.is_logged_in());
    }

    fn withdraw(&self) {
        let key = plugin_key(self.source.as_bytes());
        take_back_script(&key, Rights::of(&[Right::Plugins]));
    }

    fn logged(&self, text: &str) -> usize {
        self.bot
            .logs
            .debug_snapshot()
            .lines
            .iter()
            .filter(|line| line.contains(text))
            .count()
    }

    fn wait_for(&self, text: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while self.logged(text) == 0 {
            assert!(Instant::now() < end, "never logged {text:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.bot.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Ways to keep running that a plain error would not end.
const BUSY: [(&str, &str); 3] = [
    ("plain", "while true do end"),
    (
        "caught",
        "while true do pcall(function() while true do end end) end",
    ),
    (
        "coroutine",
        "while true do coroutine.resume(coroutine.create(function() while true do end end)) end",
    ),
];

#[test]
fn unloading_ends_a_plugin_that_never_returns() {
    for (name, code) in BUSY {
        let rig = Rig::new(
            name,
            &format!(
                "function on_load() log('busy') {code} end\nfunction on_unload() log('bye') end\n"
            ),
        );
        let id = rig.load().expect("loads");
        rig.wait_for("busy");
        rig.bot.plugins.unload_plugin(&id);
        rig.wait_for("bye");
    }
}

#[test]
fn taking_the_approval_back_ends_a_running_plugin() {
    for (name, code) in BUSY {
        let rig = Rig::new(
            name,
            &format!(
                "function on_load() log('busy') {code} end\nfunction on_unload() log('bye') end\n"
            ),
        );
        rig.load().expect("loads");
        rig.wait_for("busy");
        rig.withdraw();
        rig.wait_for("bye");
    }
}

#[test]
fn a_reload_is_refused_once_the_approval_was_taken_back() {
    let rig = Rig::new("again", "function on_load() log('here') end\n");
    let id = rig.load().expect("loads");
    rig.wait_for("here");
    let plugins = &rig.bot.plugins;
    plugins
        .reload_plugin(rig.bot.clone(), &id)
        .expect("still allowed");
    rig.withdraw();
    let refused = plugins.reload_plugin(rig.bot.clone(), &id).unwrap_err();
    assert!(refused.contains("not approved"), "{refused}");
}

#[test]
fn a_plugin_that_only_waits_ends_when_its_approval_is_taken_back() {
    let rig = Rig::new(
        "idle",
        "function on_load() log('here') end\nfunction on_unload() log('bye') end\n",
    );
    rig.load().expect("loads");
    rig.wait_for("here");
    rig.withdraw();
    rig.wait_for("bye");
}

#[test]
fn a_plugin_that_is_over_cannot_reach_the_game() {
    let rig = Rig::new(
        "leftover",
        "local set = player.set_auto_attack\n\
         function on_load() log('here') end\n\
         function on_unload()\n\
           log('answer ' .. tostring(set(true)))\n\
           log('jump ' .. tostring(player.jump('Enter', 'Spawn')))\n\
         end\n",
    );
    let id = rig.load().expect("loads");
    rig.wait_for("here");
    rig.bot.plugins.unload_plugin(&id);
    rig.wait_for("answer nil");
    rig.wait_for("jump nil");
    assert!(
        !rig.bot.auto_attack.is_running(),
        "on_unload cannot start fighting"
    );
}

#[test]
fn an_on_unload_that_never_returns_is_stopped() {
    let gate = PluginGate::for_test();
    let lua = plugin_lua().unwrap();
    gate.watch(&lua).unwrap();
    lua.load("function on_unload() while true do pcall(function() while true do end end) end end")
        .exec()
        .unwrap();
    gate.shut();
    let begun = Instant::now();
    gate.say_goodbye(&lua);
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_file_that_never_ends_is_refused_instead_of_hanging() {
    let rig = Rig::new("forever", "while true do end\n");
    let begun = Instant::now();
    let refused = rig.load().unwrap_err();
    assert!(refused.contains("took longer than 5 seconds"), "{refused}");
    assert!(begun.elapsed() < LOAD_LIMIT + Duration::from_secs(3));
    assert!(rig.bot.plugins.loaded_meta("forever").is_none());
}

#[test]
fn a_plugin_file_runs_once_per_load() {
    let rig = Rig::new("once", "log('top level')\nplugin = { name = 'Once' }\n");
    let id = rig.load().expect("loads");
    assert_eq!(rig.bot.plugins.loaded_meta(&id).unwrap().name, "Once");
    assert_eq!(rig.logged("top level"), 1);
}

#[test]
fn a_file_that_sleeps_first_does_not_hold_up_its_load() {
    let rig = Rig::new("sleepy", "sleep(4000)\n");
    let begun = Instant::now();
    rig.load().expect("loads");
    assert!(begun.elapsed() < Duration::from_secs(2));
}

#[test]
fn auto_attack_a_plugin_started_ends_with_it() {
    for withdrawn in [false, true] {
        let rig = Rig::new(
            "fighter",
            "function on_load() player.set_auto_attack(true) log('on') end\n",
        );
        rig.log_in();
        let id = rig.load().expect("loads");
        rig.wait_for("on");
        assert!(rig.bot.auto_attack.is_running(), "the plugin turned it on");
        if withdrawn {
            rig.withdraw();
        } else {
            rig.bot.plugins.unload_plugin(&id);
        }
        let end = Instant::now() + Duration::from_secs(5);
        while rig.bot.auto_attack.is_running() {
            assert!(
                Instant::now() < end,
                "still fighting (withdrawn: {withdrawn})"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn unloading_leaves_the_owners_auto_attack_alone() {
    let rig = Rig::new(
        "bystander",
        "function on_load() player.set_auto_attack(true) log('on') end\n",
    );
    rig.log_in();
    rig.bot.auto_attack.start(rig.bot.clone());
    let id = rig.load().expect("loads");
    rig.wait_for("on");
    rig.bot.plugins.unload_plugin(&id);
    assert!(
        rig.bot.auto_attack.is_running(),
        "the owner started this one"
    );
    rig.bot.auto_attack.stop(rig.bot.clone());
}

#[test]
fn code_that_would_run_unwatched_is_refused() {
    let rig = Rig::new(
        "finalizer",
        "setmetatable({}, { __gc = function() while true do end end })\n",
    );
    let refused = rig.load().unwrap_err();
    assert!(refused.contains("__gc is not available"), "{refused}");
}

/// Every function a plugin gets goes through its gate, and only the gate asks for a permit
/// without a character.
#[test]
fn the_gate_is_the_only_way_in() {
    let shipped = |source: &'static str| source.split("#[cfg(test)]\nmod tests").next().unwrap();
    let api = shipped(include_str!("api.rs"));
    assert!(
        !api.contains("create_function"),
        "use gate.own, gate.look or gate.game"
    );
    fn visit(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                visit(&path, found);
            } else if name.ends_with(".rs") && !name.contains("test") {
                let source = std::fs::read_to_string(&path).unwrap();
                let source = source.split("#[cfg(test)]\nmod tests").next().unwrap();
                if source.contains("account: None") {
                    found.push(
                        path.strip_prefix(env!("CARGO_MANIFEST_DIR"))
                            .unwrap()
                            .display()
                            .to_string(),
                    );
                }
            }
        }
    }
    let mut found = Vec::new();
    visit(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert_eq!(found, ["src/plugins/gate.rs"]);
}

/// The gate itself refuses, not only the hook that ends the plugin's code.
#[test]
fn a_binding_asks_the_gate_at_every_call() {
    let key = sha256_hex(b"-- a_binding_asks_the_gate_at_every_call");
    let gate = PluginGate::open("asks", &key, permit::ticket()).unwrap();
    let lua = plugin_lua().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let (looked, acted) = (calls.clone(), calls.clone());
    let look = gate
        .look(
            &lua,
            move |_, ()| Ok(looked.fetch_add(1, Ordering::Relaxed)),
        )
        .unwrap();
    let game = gate
        .game(&lua, move |_, ()| Ok(acted.fetch_add(1, Ordering::Relaxed)))
        .unwrap();
    look.call::<usize>(()).unwrap();
    game.call::<usize>(()).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 2);

    take_back_script(&key, Rights::of(&[Right::Plugins]));
    for binding in [&look, &game] {
        let refused = binding.call::<usize>(()).unwrap_err().to_string();
        assert!(refused.contains("This plugin was unloaded."), "{refused}");
    }
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

const SETS_OPTIONS: &str = "function on_load() options.set_infinite_range(true) options.set_walk_speed(20) options.set_low_resource(true) log('set') end\n";

/// Infinite range, walk speed, walk speed on, low resource.
fn options_of(bot: &Bot) -> (bool, i32, bool, bool) {
    let o = bot.options.own();
    (o.infinite_range, o.walk_speed, o.walk_speed_enabled, bot.options.is_low_resource_mode())
}

#[test]
fn ending_a_plugin_puts_its_options_back() {
    for ending in ["unload", "reload", "withdraw"] {
        let rig = Rig::new("opts", SETS_OPTIONS);
        let before = options_of(&rig.bot);
        let id = rig.load().expect("loads");
        rig.wait_for("set");
        assert_eq!(options_of(&rig.bot), (true, 20, true, true), "{ending}");
        match ending {
            "unload" => rig.bot.plugins.unload_plugin(&id),
            "reload" => {
                rig.bot.plugins.reload_plugin(rig.bot.clone(), &id).expect("reloads");
                rig.bot.plugins.unload_plugin(&id);
            }
            _ => rig.withdraw(),
        }
        let end = Instant::now() + Duration::from_secs(5);
        while options_of(&rig.bot) != before {
            assert!(Instant::now() < end, "{ending}: {:?}", options_of(&rig.bot));
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn a_plugin_that_fails_to_load_puts_its_options_back() {
    let rig = Rig::new("broken", "options.set_infinite_range(true) log('set') error('boom')\n");
    // The file runs on the worker, so its error arrives after the load returns.
    let _ = rig.load();
    rig.wait_for("set");
    let end = Instant::now() + Duration::from_secs(5);
    while rig.bot.options.own().infinite_range {
        assert!(Instant::now() < end, "still on");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_option_changed_since_by_the_owner_stays() {
    let rig = Rig::new("opts", SETS_OPTIONS);
    let id = rig.load().expect("loads");
    rig.wait_for("set");
    rig.bot.change_options(|o| o.walk_speed = 30);
    rig.bot.plugins.unload_plugin(&id);
    let after = options_of(&rig.bot);
    assert_eq!((after.0, after.1, after.3), (false, 30, false));
}
