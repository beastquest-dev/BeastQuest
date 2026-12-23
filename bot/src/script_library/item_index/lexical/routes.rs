//! Static travel hints for the discovery catalog. Only literal arguments at one call may
//! form a map/room/monster tuple. Never cross-product the item index's independent lists.
use super::*;

const MAX_ROOM_BYTES: usize = 1024;
const MAX_ROUTE_RECORDS: usize = 50_000;
const MAX_ROUTE_BYTES: usize = 4 * 1024 * 1024;
const MAX_CALLS_PER_METHOD: usize = 512;

#[derive(Clone, Debug, Default, Eq, PartialEq, Hash)]
pub(crate) struct Stop {
    pub map: String,
    pub cell: String,
    pub monster: String,
}

impl Stop {
    pub fn new(map: &str, cell: &str, monster: &str) -> Option<Self> {
        let map = clean_map(map)?;
        if matches!(map.as_str(), "none" | "null" | "current" | "map") {
            return None;
        }
        // A retained room can be reused for every command in a script.
        let cell = if cell.len() <= MAX_ROOM_BYTES { cell.trim() } else { "" };
        let cell = if cell.len() <= MAX_NAME_CHARS && cell.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            cell.to_ascii_lowercase()
        } else {
            String::new()
        };
        let room = !matches!(cell.as_str(), "enter" | "spawn" | "none" | "null");
        let monster = clean_monster(monster)
            .filter(|s| !s.contains(['$', '%', '{', '}', '*']) && !s.eq_ignore_ascii_case("none"))
            .unwrap_or_default();
        Some(Self {
            map,
            cell: if room { cell } else { String::new() },
            monster,
        })
    }
}

#[derive(Default)]
pub(crate) struct File {
    pub includes: Vec<String>,
    pub methods: Vec<Body>,
}

#[derive(Default)]
pub(crate) struct Body {
    pub class: String,
    pub name: String,
    pub stops: Vec<Stop>,
    pub quests: BTreeSet<i64>,
    /// Pairs of declared receiver type and method name, resolved only in this file's
    /// include closure. Ambiguous overloads are deliberately left unresolved.
    pub calls: Vec<(String, String)>,
    /// The body is empty or only calls `Core.RunCore()`, Skua's way of saying "nothing here".
    pub idle: bool,
}

/// Whether the method spanning `span` does nothing: see [`Body::idle`]. Comments are not tokens.
fn is_idle(p: &Parsed, span: (usize, usize)) -> bool {
    let Some(open) = (span.0..span.1).find(|k| p.p(*k, "{") || p.p(*k, "=>")) else {
        return false;
    };
    let from = open + 1;
    let mut to = if p.p(open, "{") { p.pair[open] } else { span.1 };
    if to == NONE || to < from {
        return false;
    }
    while to > from && p.p(to - 1, ";") {
        to -= 1;
    }
    // `Core.RunCore()`, or `RunCore()` inside the core file itself.
    let call = if p.id(from) == Some("Core") && p.p(from + 1, ".") { from + 2 } else { from };
    to == from
        || (to == call + 3 && p.id(call) == Some("RunCore") && p.p(call + 1, "(") && p.p(call + 2, ")"))
}

fn literal_route(cx: &Cx<'_>, method: &str, i: usize) -> Option<Stop> {
    let (map, cell, monster) = match method {
        "Join" | "JoinMap" => (0, Some(1), None),
        "KillMonster" => (0, Some(1), Some(3)),
        "HuntMonster" | "HuntMonsterMulti" => (0, None, Some(1)),
        "KillQuest" | "HuntMonsterQuest" => (1, None, Some(2)),
        "MapItemQuest" => (1, None, None),
        "GetMapItem" => (2, None, None),
        "HuntMonsterMapID" => (0, None, None),
        _ => return None,
    };
    let args = cx.args(i + 1);
    let value = |idx: usize, names: &[&str]| {
        let arg = args
            .iter()
            .find(|a| {
                a.name
                    .as_ref()
                    .is_some_and(|n| names.iter().any(|s| n.eq_ignore_ascii_case(s)))
            })
            .or_else(|| args.get(idx).filter(|a| a.name.is_none()))?;
        if arg.by_ref {
            return None;
        }
        match cx.p.literal(arg.span.0, arg.span.1)? {
            Lit::Str(s) => Some(s),
            _ => None,
        }
    };
    Stop::new(
        &value(map, &["map", "mapName"])?,
        &cell
            .and_then(|n| value(n, &["cell", "cellName"]))
            .unwrap_or_default(),
        &monster
            .and_then(|n| value(n, &["monster", "monsterName"]))
            .unwrap_or_default(),
    )
}

/// The script's includes and methods, or `None` when it is over a limit and could not be read.
pub(crate) fn parse(text: &str) -> Option<File> {
    let p = Parsed::new(text, false)?;
    let mut records = MAX_ROUTE_RECORDS;
    let mut bytes = MAX_ROUTE_BYTES;
    let cx = Cx {
        p: &p,
        includes: &[],
        tables: &NoTables,
    };
    let mut file = File {
        includes: Reader::directives(text, true)?,
        methods: Vec::new(),
    };
    // Restrict property types to the class that declares them. An alias with conflicting
    // declarations is intentionally unusable. No inference from the file's name.
    let mut bindings = HashMap::new();
    if file.includes.len() > MAX_INCLUDES {
        return None;
    }
    for k in 0..p.toks.len() {
        let Some(id) = p.innermost_type(k) else { continue };
        let (Some(class), Some(name)) = (p.id(k), p.id(k + 1)) else {
            continue;
        };
        if !(p.p(k + 2, "{") || p.p(k + 2, "=") || p.p(k + 2, "=>") || p.p(k + 2, ";")) {
            continue;
        }
        records = records.checked_sub(1)?;
        bindings
            .entry((id, name))
            .and_modify(|prev| {
                if *prev != class {
                    *prev = "";
                }
            })
            .or_insert(class);
    }
    // A local function counts as part of the method around it, which may pass it on by name
    // without calling it. Each token still has one owner.
    let mut outermost = Vec::with_capacity(p.methods.len());
    let mut around = 0;
    for (k, m) in p.methods.iter().enumerate() {
        let o = &p.methods[around];
        if !(o.ty == m.ty && o.span.0 <= m.span.0 && m.span.1 <= o.span.1) {
            around = k;
        }
        outermost.push(around);
    }
    let mut bodies = Vec::with_capacity(p.methods.len());
    for m in &p.methods {
        let Some(id) = m.ty else {
            bodies.push(None);
            continue;
        };
        let class = p.types[id].name.as_str();
        records = records.checked_sub(1)?;
        bytes = bytes.checked_sub(class.len() + m.name.len())?;
        bodies.push(Some(file.methods.len()));
        file.methods.push(Body {
            class: class.to_owned(),
            name: m.name.clone(),
            idle: is_idle(&p, m.span),
            ..Default::default()
        });
    }
    for i in 0..p.toks.len() {
        if p.budget.failed.get() {
            return None;
        }
        let Some(owner) = p.innermost_method(i).map(|m| outermost[m]) else { continue };
        let (Some(index), Some(id)) = (bodies[owner], p.methods[owner].ty) else { continue };
        let body = &mut file.methods[index];
        let class = p.types[id].name.as_str();
        let Some(name) = p.id(i) else { continue };
        if !p.p(i + 1, "(")
            || p.pair[i + 1] == NONE
            || p.decl_names.contains(&i)
            || is_statement_word(name)
        {
            continue;
        }
        if let Some(stop) = literal_route(&cx, name, i) {
            if matches!(name, "KillQuest" | "MapItemQuest" | "HuntMonsterQuest")
                && let Some(arg) = cx.args(i + 1).into_iter().next()
                && arg
                    .name
                    .as_ref()
                    .is_none_or(|n| n.eq_ignore_ascii_case("questID"))
                && let Some(Lit::Int(id)) = p.literal(arg.span.0, arg.span.1)
                && id > 0
            {
                body.quests.insert(id);
            }
            records = records.checked_sub(1)?;
            bytes = bytes.checked_sub(stop.map.len() + stop.cell.len() + stop.monster.len())?;
            body.stops.push(stop);
            continue;
        }
        // Avoid flowing through generic framework services. A shared option setter,
        // inventory check or bank routine is not a destination of this script.
        let receiver = if i >= 2 && (p.p(i - 1, ".") || p.p(i - 1, "?.")) {
            let Some(alias) = p.id(i - 2) else { continue };
            match alias {
                "this" => class,
                "Bot" | "bot" => continue,
                _ => bindings.get(&(id, alias)).copied().unwrap_or(alias),
            }
        } else {
            class
        };
        if !matches!(receiver, "" | "CoreBots" | "CoreStory" | "IScriptInterface") {
            if body.calls.len() >= MAX_CALLS_PER_METHOD {
                continue;
            }
            records = records.checked_sub(1)?;
            bytes = bytes.checked_sub(receiver.len() + name.len())?;
            body.calls.push((receiver.to_owned(), name.to_owned()));
        }
    }
    (!p.budget.failed.get()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods_share_one_limit_for_copied_receiver_names() {
        let name = "A".repeat(MAX_IDENTIFIER_BYTES);
        let calls = "Go();".repeat(MAX_CALLS_PER_METHOD);
        let method = format!("void Run() {{ {calls} }}");
        let count = MAX_ROUTE_BYTES / (name.len() * MAX_CALLS_PER_METHOD) + 1;
        let text = format!("class {name} {{ {} }}", method.repeat(count));
        assert!(parse(&text).is_none());
    }

    #[test]
    fn calls_past_the_limit_are_left_out_and_later_stops_are_kept() {
        let calls = "Go();".repeat(MAX_CALLS_PER_METHOD + 1);
        let file = parse(&format!("class A {{ void Run() {{ {calls} Join(\"town\"); }} }}")).unwrap();
        assert_eq!(file.methods[0].calls.len(), MAX_CALLS_PER_METHOD);
        assert_eq!(file.methods[0].stops.len(), 1);
    }

    #[test]
    fn literal_stops_share_the_file_record_limit() {
        let joins = "Join(\"town\");".repeat(MAX_ROUTE_RECORDS + 1);
        let text = format!("class Map {{ void Run() {{ {joins} }} }}");
        assert!(parse(&text).is_none());
    }
}
