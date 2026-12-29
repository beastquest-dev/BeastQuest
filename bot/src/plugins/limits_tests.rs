//! What a plugin may use up: memory, window size, saved data, log lines and packets.

use super::*;
use crate::plugins::api::register_api;
use crate::plugins::limits::{MAX_QUEUED_BYTES, MAX_STORAGE, Store, to_json};
use mlua::Value;
use serde_json::json;
use std::sync::atomic::AtomicUsize;

/// A plugin's Lua with its limits and its functions, without a worker thread.
struct Bench {
    lua: Lua,
    bot: Arc<Bot>,
    state: Arc<RwLock<PluginSharedState>>,
}

impl Bench {
    fn new(storage: Option<PathBuf>) -> Self {
        let lua = plugin_lua().unwrap();
        let bot = Bot::new();
        let state = Arc::new(RwLock::new(PluginSharedState::default()));
        let gate = PluginGate::for_test();
        register_api(
            &lua,
            bot.clone(),
            "limits".into(),
            gate,
            state.clone(),
            storage,
        )
        .unwrap();
        Self { lua, bot, state }
    }

    fn error(&self, code: &str) -> String {
        self.lua
            .load(code)
            .exec()
            .expect_err("is refused")
            .to_string()
    }

    fn run(&self, code: &str) {
        self.lua.load(code).exec().unwrap();
    }

    fn ui(&self, code: &str) -> Result<ui_tree::UiTree, String> {
        let table: mlua::Table = self.lua.load(code).eval().unwrap();
        ui_tree::read(&self.lua, &table)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.bot.shutdown();
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static FOLDERS: AtomicUsize = AtomicUsize::new(0);
        let n = FOLDERS.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("bq-plugin-limits-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_plugin_cannot_take_all_the_memory() {
    let bench = Bench::new(None);
    let error = bench.error("local s = string.rep('x', 200 * 1024 * 1024) return #s");
    assert!(error.contains("memory"), "{error}");
    bench.run("local s = string.rep('x', 1024 * 1024) assert(#s == 1024 * 1024)");
}

#[test]
fn a_plugin_loads_lua_source_text_only() {
    let bench = Bench::new(None);
    bench.run(
        "local code = string.dump(function() return 1 end)
         for _, mode in ipairs({ 'b', 'bt', 't' }) do
           local f, why = load(code, 'x', mode)
           assert(f == nil and why ~= nil, mode)
         end
         assert(load(code) == nil)
         assert(load(function() local c = code; code = nil; return c end) == nil)
         assert(load('return 7')() == 7)
         local env = { y = 5 }
         assert(load('return y', 'x', 't', env)() == 5)",
    );
}

#[test]
fn a_precompiled_plugin_file_is_refused() {
    let lua = plugin_lua().unwrap();
    let code: mlua::String = lua
        .load("return string.dump(function() end)")
        .eval()
        .unwrap();
    let folder = Folder::new();
    let path = folder.file("compiled.lua");
    std::fs::write(&path, code.as_bytes()).unwrap();
    let bot = Bot::new();
    let loaded = bot
        .plugins
        .load_approved_plugin(bot.clone(), path, &code.as_bytes());
    assert!(loaded.is_err());
    assert!(!bot.plugins.any_loaded());
    bot.shutdown();
}

#[test]
fn a_window_that_never_ends_is_refused() {
    let bench = Bench::new(None);
    let inside_itself = bench.ui("local t = { type = 'card' } t.items = { t } return { t }");
    assert!(
        inside_itself
            .unwrap_err()
            .contains("levels inside each other")
    );
    let nested = |levels: u32| {
        bench.ui(&format!(
            "local t = {{ type = 'label', text = 'x' }}
             for i = 1, {levels} do t = {{ type = 'card', items = {{ t }} }} end return {{ t }}"
        ))
    };
    assert!(nested(10).is_ok());
    assert!(nested(20).unwrap_err().contains("levels inside each other"));
    let long = bench
        .ui("local t = {} for i = 1, 6000 do t[i] = { type = 'label', text = 'x' } end return t");
    assert!(long.unwrap_err().contains("more than 5000 entries"));
    let wide = bench.ui("local s = string.rep('x', 300 * 1024)
         local t = {} for i = 1, 5 do t[i] = { type = 'label', text = s } end return t");
    assert!(wide.unwrap_err().contains("more than 1 MB of text"));
    // The same card many times over, at two levels, is small in Lua and huge once it is read.
    let copies = bench.ui(
        "local leaf = {} for i = 1, 100 do leaf[i] = { type = 'label', text = 'x' } end
         local card = { type = 'card', items = leaf }
         local t = {} for i = 1, 100 do t[i] = card end return t",
    );
    assert!(copies.unwrap_err().contains("more than 5000 entries"));
}

#[test]
fn reading_a_window_never_runs_the_plugins_code() {
    let bench = Bench::new(None);
    let tree = bench.ui(
        "ran = false
         local t = { { type = 'label', text = 'x' } }
         return setmetatable(t, { __index = function() ran = true end, __len = function() ran = true return 9 end })",
    );
    assert_eq!(tree.unwrap().nodes.len(), 1);
    let _ = bench.ui(
        "return { setmetatable({ type = 'label' }, { __index = function() ran = true return 'y' end }) }",
    );
    assert!(!bench.lua.globals().get::<bool>("ran").unwrap());
}

#[test]
fn window_values_have_a_limit() {
    let bench = Bench::new(None);
    let error = bench.error("ui_state.set('a', string.rep('x', 100 * 1024))");
    assert!(error.contains("a window value is too large"), "{error}");
    let error = bench.error("for i = 1, 3000 do ui_state.set('v' .. i, i) end");
    assert!(error.contains("more than 2000 values"), "{error}");
    assert_eq!(bench.state.read().values.len(), 2000);
    bench.run("ui_state.set('v1', 5) assert(ui_state.get('v1') == 5)");

    let bench = Bench::new(None);
    let error = bench
        .error("local s = string.rep('x', 60000) for i = 1, 40 do ui_state.set('t' .. i, s) end");
    assert!(error.contains("add up to more than 1 MB"), "{error}");
}

#[test]
fn full_storage_keeps_what_was_saved() {
    let folder = Folder::new();
    let path = folder.file("full.json");
    let bench = Bench::new(Some(path.clone()));
    bench.run("storage.set('kept', 'first')");
    let error = bench.error("storage.set('kept', string.rep('x', 5 * 1024 * 1024))");
    assert!(error.contains("too large to store"), "{error}");
    bench.run("assert(storage.get('kept') == 'first')");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved, json!({ "kept": "first" }));
    // Many small values count together.
    let error = bench
        .error("local s = string.rep('x', 900000) for i = 1, 9 do storage.set('k' .. i, s) end");
    assert!(error.contains("storage is full"), "{error}");
    assert!(std::fs::metadata(&path).unwrap().len() <= MAX_STORAGE as u64 * 2);
}

#[test]
fn a_huge_storage_file_is_refused_and_left_alone() {
    let folder = Folder::new();
    let path = folder.file("huge.json");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(64 * 1024 * 1024).unwrap();
    let error = Store::open(Some(path.clone())).err().expect("is refused");
    assert!(error.contains("can't be read"), "{error}");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 64 * 1024 * 1024);
}

#[cfg(unix)]
#[test]
fn storage_never_follows_a_link() {
    let folder = Folder::new();
    let (outside, link) = (folder.file("outside.json"), folder.file("link.json"));
    std::fs::write(&outside, r#"{"private":"text"}"#).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    if let Ok(mut store) = Store::open(Some(link)) {
        assert!(store.get("private").is_none());
        let _ = store.set("new".into(), json!(1));
    }
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        r#"{"private":"text"}"#
    );
    // A link put in its place while the plugin runs is replaced, never written through.
    let later = folder.file("later.json");
    let mut store = Store::open(Some(later.clone())).unwrap();
    std::os::unix::fs::symlink(&outside, &later).unwrap();
    let _ = store.set("new".into(), json!(1));
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        r#"{"private":"text"}"#
    );
}

#[test]
fn a_stored_table_that_contains_itself_ends() {
    let lua = plugin_lua().unwrap();
    let value: Value = lua
        .load("local t = { a = 1 } t.me = t return t")
        .eval()
        .unwrap();
    // Too deep parts are left out, so this is small.
    let saved = to_json(value).unwrap().unwrap();
    assert_eq!(saved["a"], json!(1));
    let levels = std::iter::successors(Some(&saved), |level| level.get("me")).count();
    assert!((2..=17).contains(&levels), "{levels}");
    let value: Value = lua
        .load("local t = {} for i = 1, 10 do t[i] = t end return t")
        .eval()
        .unwrap();
    let error = to_json(value).unwrap_err().to_string();
    assert!(error.contains("too large to store"), "{error}");
}

#[test]
fn a_flood_of_log_lines_is_cut() {
    let bench = Bench::new(None);
    let lines = || {
        let log = bench.bot.logs.debug_snapshot();
        log.lines
            .iter()
            .filter(|line| line.contains("[Plugin:limits]"))
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
    };
    bench.run("log('one\\nfake line\\27[2J')");
    let first = lines();
    assert_eq!(first.len(), 1);
    assert!(!first[0].chars().any(char::is_control), "{:?}", first[0]);
    bench.run("log(string.rep('y', 1000000))");
    assert!(lines()[1].len() < 1_000);
    bench.run("for i = 1, 20000 do log('flood') end");
    let all = lines();
    // The loop may run into the next second or two, never into fifty.
    assert!(all.len() < 5_000, "{} lines", all.len());
    assert!(all.iter().any(|line| line.contains("Too many log lines")));
}

#[test]
fn large_packets_do_not_pile_up() {
    let folder = Folder::new();
    let path = folder.file("bigpackets.lua");
    let source = "function on_packet() local x = 0 for i = 1, 30000000 do x = x + i end end";
    std::fs::write(&path, source).unwrap();
    let bot = Bot::new();
    bot.plugins
        .load_approved_plugin(bot.clone(), path, source.as_bytes())
        .expect("loads");
    let big = "x".repeat(1024 * 1024);
    for _ in 0..40 {
        bot.plugins.intercept(&mut MessageInfo::new(&big), false);
        let loaded = bot.plugins.loaded.read();
        let packets = &loaded.values().next().expect("loaded").packets;
        assert!(packets.bytes.load(Ordering::Acquire) <= MAX_QUEUED_BYTES);
        assert!(packets.queued.load(Ordering::Acquire) < 40);
    }
    // 40 MiB were offered against a 16 MiB queue, so some were skipped. The worker clears the
    // count each time it takes a packet and logs what it cleared, so how fast it runs decides
    // where the count is: look in both, waiting for the log line rather than a moment.
    let reported = || {
        bot.logs
            .debug_snapshot()
            .lines
            .iter()
            .any(|line| line.contains("fell behind the packets: skipped"))
    };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        let waiting = {
            let loaded = bot.plugins.loaded.read();
            loaded.values().next().expect("loaded").packets.skipped.load(Ordering::Acquire)
        };
        if waiting > 0 || reported() {
            break;
        }
        assert!(std::time::Instant::now() < end, "no packet was skipped");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    bot.shutdown();
}

#[test]
fn a_huge_plugin_file_is_not_read() {
    let folder = Folder::new();
    let path = folder.file("huge.lua");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(crate::script_library::files::MAX_SCRIPT_BYTES + 1)
        .unwrap();
    let bot = Bot::new();
    let error = bot.plugins.load_plugin(bot.clone(), path).unwrap_err();
    assert!(error.contains("too large"), "{error}");
    bot.shutdown();
}
