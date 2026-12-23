//! Reads what a plugin's `ui()` returned, and what it says about itself, with limits.
//!
//! Every field is read raw, so reading never runs the plugin's own code (a metamethod could
//! change the table while it is being walked). The whole tree has one budget, so a table that
//! contains itself, or a very large one, ends with a plain message and the window keeps the
//! controls it already had.

use mlua::{FromLua, Lua, Table, Value};

use super::{PluginMeta, UiNode, UiValue};

/// How deep cards, rows and lists may sit inside each other.
pub(super) const MAX_DEPTH: usize = 16;
/// Entries one `ui()` call may return, options and unknown entries included.
pub(super) const MAX_ENTRIES: usize = 5_000;
/// Bytes of text one `ui()` call may return.
pub(super) const MAX_TEXT: usize = 1024 * 1024;

const MAX_META_NAME: usize = 200;
const MAX_META_DESCRIPTION: usize = 2_000;

/// What one `ui()` call describes: the controls, and the value each one starts with.
#[derive(Debug)]
pub(super) struct UiTree {
    pub nodes: Vec<UiNode>,
    pub defaults: Vec<(String, UiValue)>,
}

/// Reads the table `ui()` returned.
pub(super) fn read(lua: &Lua, tbl: &Table) -> Result<UiTree, String> {
    let mut reader = Reader {
        lua,
        entries: 0,
        text: 0,
        defaults: Vec::new(),
    };
    let nodes = reader.nodes(tbl, 1)?;
    Ok(UiTree {
        nodes,
        defaults: reader.defaults,
    })
}

struct Reader<'a> {
    lua: &'a Lua,
    entries: usize,
    text: usize,
    defaults: Vec<(String, UiValue)>,
}

impl Reader<'_> {
    fn entry(&mut self) -> Result<(), String> {
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(format!("the window has more than {MAX_ENTRIES} entries"));
        }
        Ok(())
    }

    /// Text or a number as text; anything else is None. Its size is counted before it is copied.
    fn text_of(&mut self, value: Value) -> Result<Option<String>, String> {
        if let Value::String(s) = &value {
            self.text = self.text.saturating_add(s.as_bytes().len());
            if self.text > MAX_TEXT {
                return Err("the window has more than 1 MB of text".to_string());
            }
        }
        Ok(String::from_lua(value, self.lua).ok())
    }

    fn text(&mut self, item: &Table, key: &str) -> Result<Option<String>, String> {
        match item.raw_get::<Value>(key) {
            Ok(value) => self.text_of(value),
            Err(_) => Ok(None),
        }
    }

    fn string(&mut self, item: &Table, key: &str) -> Result<String, String> {
        Ok(self.text(item, key)?.unwrap_or_default())
    }

    fn string_or(&mut self, item: &Table, key: &str, or: &str) -> Result<String, String> {
        Ok(self.text(item, key)?.unwrap_or_else(|| or.to_string()))
    }

    fn start_with(&mut self, id: &str, value: UiValue) {
        if !id.is_empty() {
            self.defaults.push((id.to_string(), value));
        }
    }

    fn children(&mut self, item: &Table, depth: usize) -> Result<Vec<UiNode>, String> {
        match item.raw_get::<Table>("items") {
            Ok(items) => self.nodes(&items, depth + 1),
            Err(_) => Ok(Vec::new()),
        }
    }

    fn nodes(&mut self, tbl: &Table, depth: usize) -> Result<Vec<UiNode>, String> {
        if depth > MAX_DEPTH {
            return Err(format!(
                "the window's parts sit more than {MAX_DEPTH} levels inside each other"
            ));
        }
        let mut out = Vec::new();
        for pair in tbl.pairs::<Value, Value>() {
            self.entry()?;
            let Ok((Value::Integer(_), Value::Table(item))) = pair else {
                continue;
            };
            if let Some(node) = self.node(&item, depth)? {
                out.push(node);
            }
        }
        Ok(out)
    }

    fn node(&mut self, item: &Table, depth: usize) -> Result<Option<UiNode>, String> {
        let flag = |key: &str, or: bool| item.raw_get::<bool>(key).unwrap_or(or);
        let size = |key: &str| item.raw_get::<f32>(key).ok();
        let kind = self.string(item, "type")?;
        Ok(Some(match kind.as_str() {
            "card" => UiNode::Card {
                title: self.string(item, "title")?,
                items: self.children(item, depth)?,
            },
            "row" => UiNode::Row {
                items: self.children(item, depth)?,
            },
            "label" => UiNode::Label {
                text: self.string(item, "text")?,
                muted: flag("muted", false),
                strong: flag("strong", false),
                color: item.raw_get::<Table>("color").ok().and_then(|c| {
                    Some([c.raw_get(1).ok()?, c.raw_get(2).ok()?, c.raw_get(3).ok()?])
                }),
            },
            "input" => {
                let id = self.string(item, "id")?;
                let default = self.string(item, "default")?;
                self.start_with(&id, UiValue::Text(default));
                UiNode::Input {
                    id,
                    hint: self.string(item, "hint")?,
                    width: size("width"),
                }
            }
            "checkbox" => {
                let id = self.string(item, "id")?;
                self.start_with(&id, UiValue::Bool(flag("default", false)));
                UiNode::Checkbox {
                    id,
                    label: self.string(item, "label")?,
                    on_change: self.text(item, "on_change")?,
                }
            }
            "toggle" => {
                let id = self.string(item, "id")?;
                self.start_with(&id, UiValue::Bool(flag("default", false)));
                UiNode::Toggle {
                    id,
                    label_off: self.string_or(item, "label_off", "Off")?,
                    label_on: self.string_or(item, "label_on", "On")?,
                    on_change: self.text(item, "on_change")?,
                    full_width: flag("full_width", true),
                }
            }
            "segmented" => self.segmented(item)?,
            "button" => UiNode::Button {
                label: self.string_or(item, "label", "Button")?,
                primary: flag("primary", false),
                danger: flag("danger", false),
                on_click: self.string(item, "on_click")?,
                width: size("width"),
            },
            "slider" => {
                let id = self.string(item, "id")?;
                let min = item.raw_get::<f64>("min").unwrap_or(0.0);
                self.start_with(
                    &id,
                    UiValue::Number(item.raw_get::<f64>("default").unwrap_or(min)),
                );
                UiNode::Slider {
                    id,
                    label: self.string(item, "label")?,
                    min,
                    max: item.raw_get::<f64>("max").unwrap_or(100.0),
                    on_change: self.text(item, "on_change")?,
                }
            }
            "separator" => UiNode::Separator,
            "list" => UiNode::List {
                id: self.string(item, "id")?,
                height: size("height"),
                on_reorder: self.text(item, "on_reorder")?,
                items: self.children(item, depth)?,
            },
            _ => return Ok(None),
        }))
    }

    /// Several options to pick one from, or an on/off pair when it names none.
    fn segmented(&mut self, item: &Table) -> Result<UiNode, String> {
        let id = self.string(item, "id")?;
        let mut options = Vec::new();
        if let Ok(list) = item.raw_get::<Table>("options") {
            for at in 1..=MAX_ENTRIES + 1 {
                let value = list.raw_get::<Value>(at).unwrap_or(Value::Nil);
                if value.is_nil() {
                    break;
                }
                self.entry()?;
                options.extend(self.text_of(value)?);
            }
        }
        let bool_mode = options.is_empty();
        if bool_mode {
            options = vec![
                self.string_or(item, "left", "Off")?,
                self.string_or(item, "right", "On")?,
            ];
            self.start_with(&id, UiValue::Bool(flag_default(item)));
        } else {
            let default = self
                .text(item, "default")?
                .filter(|s| options.contains(s))
                .unwrap_or_else(|| options[0].clone());
            self.start_with(&id, UiValue::Text(default));
        }
        Ok(UiNode::Segmented {
            id,
            options,
            bool_mode,
            on_change: self.text(item, "on_change")?,
            width: item.raw_get::<f32>("width").ok(),
        })
    }
}

fn flag_default(item: &Table) -> bool {
    item.raw_get::<bool>("default").unwrap_or(false)
}

/// Reads the plugin's own `plugin` table. A long name or description is cut, not refused.
pub(super) fn read_meta(lua: &Lua, fallback_id: &str) -> PluginMeta {
    let mut meta = PluginMeta {
        name: fallback_id.to_string(),
        ..PluginMeta::default()
    };
    let Ok(tbl) = lua.globals().raw_get::<Table>("plugin") else {
        return meta;
    };
    let short = |key: &str, most: usize| -> Option<String> {
        match tbl.raw_get::<Value>(key).ok()? {
            Value::String(s) => Some(super::limits::clip(&s.as_bytes(), most)),
            number @ (Value::Integer(_) | Value::Number(_)) => String::from_lua(number, lua).ok(),
            _ => None,
        }
    };
    if let Some(name) = short("name", MAX_META_NAME).filter(|n| !n.trim().is_empty()) {
        meta.name = name;
    }
    if let Some(author) = short("author", MAX_META_NAME) {
        meta.author = author;
    }
    if let Some(version) = short("version", MAX_META_NAME) {
        meta.version = version;
    }
    if let Some(description) = short("description", MAX_META_DESCRIPTION) {
        meta.description = description;
    }
    if let Ok(ms) = tbl.raw_get::<u64>("tick_ms") {
        meta.tick_ms = ms.clamp(100, 10_000);
    }
    meta
}
