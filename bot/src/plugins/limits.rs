//! How much a plugin may use: memory, saved data, window values and log lines. A plugin that
//! goes over gets a plain error, and nothing it already had is lost.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, Result as LuaResult, Value};
use serde_json::{Map as JsonMap, Value as JsonValue};

use super::{PluginSharedState, UiValue};
use crate::script_library::files::{read_text_limited, replace_file};

/// Memory one plugin's Lua may hold.
pub(super) const LUA_MEMORY: usize = 64 * 1024 * 1024;
/// Bytes a plugin may keep in its storage file.
pub(super) const MAX_STORAGE: usize = 4 * 1024 * 1024;
/// Largest storage file that is read. Above [`MAX_STORAGE`], so a file that was saved can
/// always be read again.
const MAX_STORAGE_FILE: u64 = 2 * MAX_STORAGE as u64;
/// Entries and bytes of text in one value handed to `storage.set`.
pub(super) const MAX_VALUE_NODES: usize = 100_000;
const MAX_VALUE_DEPTH: usize = 16;

/// Values a plugin's window may hold, and the size of one id, one value and all of them.
pub(super) const MAX_UI_VALUES: usize = 2_000;
const MAX_UI_ID: usize = 200;
const MAX_UI_TEXT: usize = 64 * 1024;
const MAX_UI_TOTAL: usize = 1024 * 1024;

/// Log lines a plugin may write each second, and the length of one.
pub(super) const LOG_LINES: usize = 100;
const LOG_LINE_CHARS: usize = 500;

/// Bytes of game messages a plugin may have waiting.
pub(super) const MAX_QUEUED_BYTES: usize = 16 * 1024 * 1024;

/// Text from raw bytes, cut to `most` characters.
pub(super) fn clip(bytes: &[u8], most: usize) -> String {
    let head = &bytes[..bytes.len().min(most.saturating_mul(4))];
    String::from_utf8_lossy(head).chars().take(most).collect()
}

/// Caps the state's memory and makes `load` accept source text only: precompiled Lua is not
/// checked by the interpreter and could reach outside it.
pub(super) fn apply(lua: &Lua) -> LuaResult<()> {
    lua.set_memory_limit(LUA_MEMORY)?;
    let text_only: Function = lua
        .load(
            r#"
            local load, type, find = load, type, string.find
            return function(chunk, name, mode, ...)
                if mode ~= nil and (type(mode) ~= "string" or not find(mode, "t", 1, true)) then
                    return nil, "a plugin can load Lua source text only"
                end
                return load(chunk, name, "t", ...)
            end
            "#,
        )
        .set_name("=load")
        .eval()?;
    lua.globals().raw_set("load", text_only)
}

/// A plugin's log: one line per call, cut to a readable length, and only so many a second.
pub(super) struct LineLimit {
    since: Instant,
    lines: usize,
}

impl LineLimit {
    pub(super) fn new() -> Self {
        Self {
            since: Instant::now(),
            lines: 0,
        }
    }

    /// The line to write, or None when this second already has its share.
    pub(super) fn line(&mut self, text: &[u8], now: Instant) -> Option<String> {
        if now.saturating_duration_since(self.since) >= Duration::from_secs(1) {
            self.since = now;
            self.lines = 0;
        }
        self.lines += 1;
        if self.lines > LOG_LINES {
            return (self.lines == LOG_LINES + 1)
                .then(|| "Too many log lines; the rest of this second is left out.".to_string());
        }
        let line = clip(text, LOG_LINE_CHARS);
        Some(
            line.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect(),
        )
    }
}

fn ui_size(value: &UiValue) -> usize {
    match value {
        UiValue::Text(text) => text.len(),
        UiValue::Bool(_) | UiValue::Number(_) => 8,
    }
}

impl PluginSharedState {
    /// Sets one of the window's values, within the plugin's share.
    pub(super) fn put_value(&mut self, id: String, value: UiValue) -> Result<(), String> {
        let size = ui_size(&value);
        if id.len() > MAX_UI_ID || size > MAX_UI_TEXT {
            return Err("a window value is too large".to_string());
        }
        if !self.values.contains_key(&id) && self.values.len() >= MAX_UI_VALUES {
            return Err(format!("the window has more than {MAX_UI_VALUES} values"));
        }
        let others: usize = self
            .values
            .iter()
            .filter(|(k, _)| **k != id)
            .map(|(k, v)| k.len() + ui_size(v))
            .sum();
        if others + id.len() + size > MAX_UI_TOTAL {
            return Err("the window's values add up to more than 1 MB".to_string());
        }
        self.values.insert(id, value);
        Ok(())
    }
}

/// What a plugin saved with `storage`, and the file it lives in.
pub(super) struct Store {
    map: JsonMap<String, JsonValue>,
    path: Option<PathBuf>,
}

impl Store {
    /// Opens the file. A missing or damaged one starts empty; one that is too large, or can't
    /// be read, is an error, so it is never replaced by an empty one.
    pub(super) fn open(path: Option<PathBuf>) -> Result<Self, String> {
        let map = match &path {
            None => JsonMap::new(),
            Some(file) => match read_text_limited(file, MAX_STORAGE_FILE) {
                Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                    ) =>
                {
                    JsonMap::new()
                }
                Err(e) => {
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    return Err(format!(
                        "The plugin's saved data ({name}) can't be read: {e}"
                    ));
                }
            },
        };
        Ok(Self { map, path })
    }

    pub(super) fn get(&self, key: &str) -> Option<&JsonValue> {
        self.map.get(key)
    }

    /// Saves a value, or refuses it and keeps what was there.
    pub(super) fn set(&mut self, key: String, value: JsonValue) -> Result<(), String> {
        let before = self.map.insert(key.clone(), value);
        let json = self.json();
        if json.len() > MAX_STORAGE {
            match before {
                Some(old) => self.map.insert(key, old),
                None => self.map.remove(&key),
            };
            return Err("This plugin's storage is full (4 MB). Nothing was changed.".to_string());
        }
        self.write(&json);
        Ok(())
    }

    pub(super) fn remove(&mut self, key: &str) {
        if self.map.remove(key).is_some() {
            self.write(&self.json());
        }
    }

    pub(super) fn clear(&mut self) {
        self.map.clear();
        self.write(&self.json());
    }

    fn json(&self) -> String {
        serde_json::to_string_pretty(&self.map).unwrap_or_else(|_| "{}".to_string())
    }

    fn write(&self, json: &str) {
        let Some(path) = &self.path else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = replace_file(path, json.as_bytes());
    }
}

/// A Lua value as it is stored, or None for what can't be stored (a function, a value nested
/// too deep). One budget covers the whole value, so a table that holds itself can't grow.
pub(super) fn to_json(value: Value) -> LuaResult<Option<JsonValue>> {
    Budget {
        nodes: MAX_VALUE_NODES,
        bytes: MAX_STORAGE,
    }
    .read(value, 0)
}

struct Budget {
    nodes: usize,
    bytes: usize,
}

fn too_large() -> mlua::Error {
    mlua::Error::RuntimeError("This value is too large to store. Nothing was changed.".to_string())
}

impl Budget {
    fn node(&mut self) -> LuaResult<()> {
        self.nodes = self.nodes.checked_sub(1).ok_or_else(too_large)?;
        Ok(())
    }

    fn text(&mut self, s: &mlua::String) -> LuaResult<String> {
        self.bytes = self
            .bytes
            .checked_sub(s.as_bytes().len())
            .ok_or_else(too_large)?;
        Ok(s.to_str()?.to_string())
    }

    fn read(&mut self, value: Value, depth: usize) -> LuaResult<Option<JsonValue>> {
        self.node()?;
        if depth >= MAX_VALUE_DEPTH {
            return Ok(None);
        }
        Ok(match value {
            Value::Boolean(b) => Some(JsonValue::Bool(b)),
            Value::Integer(n) => Some(JsonValue::from(n)),
            Value::Number(n) => serde_json::Number::from_f64(n).map(JsonValue::Number),
            Value::String(s) => Some(JsonValue::String(self.text(&s)?)),
            Value::Table(tbl) => Some(self.table(&tbl, depth)?),
            _ => None,
        })
    }

    /// A list when the keys are 1 to n, else an object.
    fn table(&mut self, tbl: &mlua::Table, depth: usize) -> LuaResult<JsonValue> {
        let mut list: Vec<(i64, JsonValue)> = Vec::new();
        let mut named: JsonMap<String, JsonValue> = JsonMap::new();
        let mut only_list = true;
        for pair in tbl.pairs::<Value, Value>() {
            let (key, value) = pair?;
            let Some(value) = self.read(value, depth + 1)? else {
                continue;
            };
            match key {
                Value::Integer(i) if i >= 1 => {
                    list.push((i, value));
                    continue;
                }
                Value::String(s) => {
                    named.insert(self.text(&s)?, value);
                }
                Value::Integer(i) => {
                    named.insert(i.to_string(), value);
                }
                Value::Number(n) => {
                    named.insert(n.to_string(), value);
                }
                _ => {}
            }
            only_list = false;
        }
        if list.is_empty() && named.is_empty() {
            return Ok(JsonValue::Array(Vec::new()));
        }
        list.sort_by_key(|(i, _)| *i);
        if only_list && list.iter().zip(1..).all(|((i, _), at)| *i == at) {
            return Ok(JsonValue::Array(list.into_iter().map(|(_, v)| v).collect()));
        }
        named.extend(list.into_iter().map(|(i, v)| (i.to_string(), v)));
        Ok(JsonValue::Object(named))
    }
}
