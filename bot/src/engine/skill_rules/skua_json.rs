//! Skua's JSON rule files (`AdvancedSkills.json`, `UserAdvancedSkills.json`), read and written
//! (RF 5.3).
//!
//! Skua runs a JSON step by first writing it as rule text and then reading that text, so a step
//! means exactly what its text means. Import does the same: each step is written as Skua writes it
//! (aura checks after the other rules, several single aura checks folded into one group, a
//! single aura check in a multi-aura step and a multi-aura check in any other step left out, the
//! `Skip` type left to `skipOnMatch`), and the text is read by [`parse_steps`]. Every rule Skua
//! leaves out is listed with its step number. Export writes the same shape, the timeout in ticks.

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value, json};
use std::fmt;

use super::model::{
    AuraCheck, AuraMatch, ClassMode, DEFAULT_TIMEOUT_MS, Join, Loop, MAX_NAME_CHARS, Note, Op,
    Rotation, Rule, Step, TICK_MS, Unit, Who, cap_text,
};
use super::parse::{MAX_STEPS, parse_steps};
use super::text::{number_text, ticks_of};

/// Most classes read from one file; the rest are left out and listed.
pub const MAX_CLASSES: usize = 4_000;
/// Most notes kept from one file.
pub const MAX_NOTES: usize = 500;
const MAX_FRAGMENT_CHARS: usize = 60;

/// A read rule file: every rotation in file order, and the notes that belong to no rotation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuleFile {
    pub rotations: Vec<Rotation>,
    pub notes: Vec<Note>,
}

impl RuleFile {
    /// Every note: the file's, then each rotation's.
    pub fn all_notes(&self) -> impl Iterator<Item = &Note> {
        self.notes
            .iter()
            .chain(self.rotations.iter().flat_map(|r| r.notes.iter()))
    }
}

/// A class's modes in file order, each a mode name and its JSON.
type ModeList = Vec<(String, Value)>;

/// A class's modes in file order (Skua takes a class's first mode when the requested one is
/// missing, so the order matters), or the value that stood where they should be.
struct Modes(Result<ModeList, Value>);

impl<'de> Deserialize<'de> for Modes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Modes;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of class modes")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Modes, A::Error> {
                let mut out = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Value>()? {
                    out.push((k, v));
                }
                Ok(Modes(Ok(out)))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Modes, A::Error> {
                let mut out = Vec::new();
                while let Some(v) = seq.next_element::<Value>()? {
                    out.push(v);
                }
                Ok(Modes(Err(Value::Array(out))))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Modes, E> {
                Ok(Modes(Err(Value::String(v.to_string()))))
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Modes, E> {
                Ok(Modes(Err(Value::Bool(v))))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Modes, E> {
                Ok(Modes(Err(json!(v))))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Modes, E> {
                Ok(Modes(Err(json!(v))))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Modes, E> {
                Ok(Modes(Err(json!(v))))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Modes, E> {
                Ok(Modes(Err(Value::Null)))
            }
        }
        d.deserialize_any(V)
    }
}

/// A JSON object whose values are objects read in file order: serde_json's own object type
/// sorts its keys, so the modes are read straight from the text.
struct OrderedClasses(Vec<(String, Result<ModeList, Value>)>);

impl<'de> Deserialize<'de> for OrderedClasses {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = OrderedClasses;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of classes")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OrderedClasses, A::Error> {
                let mut out = Vec::new();
                while let Some(k) = map.next_key::<String>()? {
                    let modes: Modes = map.next_value()?;
                    out.push((k, modes.0));
                }
                Ok(OrderedClasses(out))
            }
        }
        d.deserialize_map(V)
    }
}

fn describe(v: &Value) -> String {
    cap_text(&v.to_string(), MAX_FRAGMENT_CHARS)
}

/// A number as C# writes a `float` into text (`70.5`, `50`, `0.25`); empty for none.
fn cs_float(v: Option<&Value>) -> String {
    match v.and_then(Value::as_f64) {
        None => String::new(),
        Some(f) => {
            let f = f as f32;
            if f.fract() == 0.0 && f.abs() < 1.0e9 {
                format!("{}", f as i64)
            } else {
                format!("{f}")
            }
        }
    }
}

fn cs_int(v: Option<&Value>) -> String {
    v.and_then(Value::as_i64).map(|n| n.to_string()).unwrap_or_default()
}

fn cmp_char(rule: &Map<String, Value>) -> char {
    if rule.get("comparison").and_then(Value::as_str) == Some("greater") {
        '>'
    } else {
        '<'
    }
}

fn aura_text(prefix: &str, rule: &Map<String, Value>, suffix: &str) -> String {
    format!(
        "{prefix}{}\"{}\" {}{}{suffix}",
        cmp_char(rule),
        rule.get("auraName").and_then(Value::as_str).unwrap_or(""),
        cs_float(rule.get("value")),
        if rule.get("auraTarget").and_then(Value::as_str) == Some("target") {
            " TARGET"
        } else {
            ""
        }
    )
}

/// One step's rule text as Skua writes it (`ConvertRulesToString`), with what it leaves out.
fn rules_text(rules: &[Value], multi: bool, multi_op: Option<&str>, any: bool, notes: &mut Vec<String>) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut group: Vec<&Map<String, Value>> = Vec::new();
    let mut singles: Vec<&Map<String, Value>> = Vec::new();
    let mut others: Vec<&Map<String, Value>> = Vec::new();
    for rule in rules {
        let Some(obj) = rule.as_object() else {
            notes.push(format!("{} is not a rule; Skua cannot read it", describe(rule)));
            continue;
        };
        for k in obj.keys() {
            if !matches!(
                k.as_str(),
                "type" | "value" | "comparison" | "auraName" | "auraTarget" | "timeout" | "isPercentage"
            ) {
                notes.push(format!("the unknown field \"{}\" is left out", cap_text(k, 32)));
            }
        }
        let kind = match obj.get("type") {
            None => "None",
            Some(Value::String(s)) => s.as_str(),
            Some(other) => {
                notes.push(format!("rule type {} is not known; Skua leaves it out", describe(other)));
                continue;
            }
        };
        match kind {
            "MultiAura" if multi => group.push(obj),
            "MultiAura" => notes.push(
                "Skua ignores this multi-aura check because the step is not a multi-aura step"
                    .to_string(),
            ),
            "Aura" if !multi => singles.push(obj),
            "Aura" => notes.push(
                "Skua ignores this aura check because the step is a multi-aura step".to_string(),
            ),
            "Skip" | "None" => {}
            "Health" | "Mana" | "PartyHealth" | "Wait" => others.push(obj),
            other => notes.push(format!(
                "rule type \"{}\" is not known; Skua leaves it out",
                cap_text(other, 32)
            )),
        }
    }
    for rule in others {
        let pct = rule
            .get("isPercentage")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let unit = if pct { '%' } else { '#' };
        let kind = rule.get("type").and_then(Value::as_str).unwrap_or("");
        let key = match kind {
            "Health" => "H",
            "Mana" => "M",
            "PartyHealth" => "PH",
            _ => {
                parts.push(format!("WW{}", cs_int(rule.get("timeout"))));
                continue;
            }
        };
        let value = cs_float(rule.get("value"));
        if value.contains(['.', 'E', 'e']) {
            notes.push(format!(
                "{key} {value}: Skua reads only the whole number before the point"
            ));
        }
        parts.push(format!("{key}{}{value}{unit}", cmp_char(rule)));
    }
    let name_has_bar = |r: &&Map<String, Value>| {
        r.get("auraName")
            .and_then(Value::as_str)
            .is_some_and(|n| n.contains(['|', '"']))
    };
    if group.iter().chain(singles.iter()).any(name_has_bar) {
        notes.push(
            "an aura name holds | or \", which Skua's text cannot hold; Skua reads it differently"
                .to_string(),
        );
    }
    if multi && !group.is_empty() {
        let op = if multi_op == Some("OR") { ":" } else { "&" };
        let last = group.len() - 1;
        parts.push(
            group
                .iter()
                .enumerate()
                .map(|(i, r)| aura_text("MA", r, if i < last { op } else { "" }))
                .collect::<Vec<_>>()
                .join(" "),
        );
    } else if singles.len() > 1 {
        let op = if any { ":" } else { "&" };
        let last = singles.len() - 1;
        parts.push(
            singles
                .iter()
                .enumerate()
                .map(|(i, r)| aura_text("MA", r, if i < last { op } else { "" }))
                .collect::<Vec<_>>()
                .join(" "),
        );
    } else if let Some(r) = singles.first() {
        parts.push(aura_text("A", r, ""));
    }
    parts.join(if any { " OR " } else { " " })
}

/// One step as Skua writes it (`ConvertSkillsToString`), or why it is left out.
fn step_text(step: &Value, notes: &mut Vec<String>) -> Option<String> {
    let Some(obj) = step.as_object() else {
        notes.push(format!("{} is not a step; it is left out", describe(step)));
        return None;
    };
    for k in obj.keys() {
        if !matches!(
            k.as_str(),
            "skillId" | "rules" | "skipOnMatch" | "isMultiAura" | "multiAuraOperator" | "ruleOperator"
        ) {
            notes.push(format!("the unknown field \"{}\" is left out", cap_text(k, 32)));
        }
    }
    let slot = match obj.get("skillId").map(|v| (v, v.as_i64())) {
        None => 0,
        Some((_, Some(n))) if (0..=9).contains(&n) => n,
        Some((v, _)) => {
            notes.push(format!(
                "skill {} is not a slot from 0 to 5; the step is left out",
                describe(v)
            ));
            return None;
        }
    };
    let mut text = slot.to_string();
    match obj.get("rules") {
        None | Some(Value::Null) => {}
        Some(Value::Array(rules)) if rules.is_empty() => {}
        Some(Value::Array(rules)) => {
            let multi = obj.get("isMultiAura").and_then(Value::as_bool).unwrap_or(false);
            let multi_op = obj.get("multiAuraOperator").and_then(Value::as_str);
            let any = obj.get("ruleOperator").and_then(Value::as_str) == Some("OR");
            text.push(' ');
            text.push_str(&rules_text(rules, multi, multi_op, any, notes));
        }
        Some(other) => notes.push(format!("rules {} is not a list", describe(other))),
    }
    if obj.get("skipOnMatch").and_then(Value::as_bool).unwrap_or(false) {
        text.push('S');
    }
    Some(text)
}

/// A mode's steps as Skua's rule text, and for each `|` piece of it the JSON step (from 1) it came
/// from. Notes are numbered by JSON step.
pub fn skua_text(skills: &[Value]) -> (String, Vec<usize>, Vec<(usize, String)>) {
    let mut texts = Vec::new();
    let mut piece_step = Vec::new();
    let mut notes = Vec::new();
    for (i, step) in skills.iter().enumerate() {
        let mut step_notes = Vec::new();
        if let Some(t) = step_text(step, &mut step_notes) {
            for _ in 0..=t.matches('|').count() {
                piece_step.push(i + 1);
            }
            texts.push(t);
        }
        notes.extend(step_notes.into_iter().map(|n| (i + 1, n)));
    }
    (texts.join(" | "), piece_step, notes)
}

fn mode_rotation(class_name: &str, mode: ClassMode, body: &Value) -> Rotation {
    let mut rotation = Rotation {
        class_name: class_name.to_string(),
        mode,
        loop_kind: Loop::UseIfAvailable,
        timeout_ms: DEFAULT_TIMEOUT_MS,
        reset_on_target: false,
        steps: Vec::new(),
        notes: Vec::new(),
    };
    let note = |step: Option<usize>, text: String| Note {
        class: class_name.to_string(),
        mode: mode.name().to_string(),
        step,
        text,
    };
    let Some(obj) = body.as_object() else {
        rotation
            .notes
            .push(note(None, format!("{} is not a rotation", describe(body))));
        return rotation;
    };
    for k in obj.keys() {
        if !matches!(
            k.as_str(),
            "skillUseMode" | "skillTimeout" | "skillTimeoutMs" | "resetComboOnTargetChange" | "skills"
        ) {
            rotation.notes.push(note(
                None,
                format!("the unknown field \"{}\" is left out", cap_text(k, 32)),
            ));
        }
    }
    // Skua: exactly "UseIfAvailable" (the default when absent); anything else waits for cooldowns.
    let use_mode = match obj.get("skillUseMode") {
        None => Some("UseIfAvailable"),
        Some(v) => v.as_str(),
    };
    if use_mode != Some("UseIfAvailable") {
        rotation.loop_kind = Loop::WaitForCooldown;
        if use_mode != Some("WaitForCooldown") {
            rotation.notes.push(note(
                None,
                format!(
                    "use mode {} read as WaitForCooldown, as Skua reads it",
                    obj.get("skillUseMode").map_or_else(String::new, describe)
                ),
            ));
        }
    }
    let ticks = obj.get("skillTimeout").and_then(Value::as_i64).unwrap_or(100);
    let timeout = match obj.get("skillTimeoutMs").and_then(Value::as_i64) {
        Some(ms) => ms,
        None => ticks.saturating_mul(i64::from(TICK_MS)),
    };
    rotation.timeout_ms = u32::try_from(timeout.max(0)).unwrap_or(u32::MAX);
    rotation.reset_on_target = obj
        .get("resetComboOnTargetChange")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let skills: &[Value] = match obj.get("skills") {
        Some(Value::Array(steps)) => steps,
        None | Some(Value::Null) => &[],
        Some(other) => {
            rotation
                .notes
                .push(note(None, format!("skills {} is not a list", describe(other))));
            &[]
        }
    };
    if skills.len() > MAX_STEPS {
        rotation.notes.push(note(
            Some(MAX_STEPS + 1),
            format!("more than {MAX_STEPS} steps; the rest are left out"),
        ));
    }
    let skills = &skills[..skills.len().min(MAX_STEPS)];
    let (text, piece_step, json_notes) = skua_text(skills);
    let (steps, text_notes) = parse_steps(&text);
    rotation.steps = steps;
    rotation
        .notes
        .extend(json_notes.into_iter().map(|(n, t)| note(Some(n), t)));
    rotation.notes.extend(
        text_notes
            .into_iter()
            .map(|(p, t)| note(piece_step.get(p - 1).copied(), t)),
    );
    rotation
}

/// Reads a Skua rule file.
pub fn parse_json(text: &str) -> Result<RuleFile, String> {
    let classes: OrderedClasses =
        serde_json::from_str(text).map_err(|e| format!("not a Skua rule file: {e}"))?;
    let mut file = RuleFile::default();
    for (n, (class, modes)) in classes.0.into_iter().enumerate() {
        let class_name = class.trim();
        let file_note = |text: String| Note {
            class: cap_text(class_name, MAX_NAME_CHARS),
            mode: String::new(),
            step: None,
            text,
        };
        if n >= MAX_CLASSES {
            file.notes.push(file_note(format!(
                "more than {MAX_CLASSES} classes; the rest are left out"
            )));
            break;
        }
        if class_name.is_empty() || class_name.chars().count() > MAX_NAME_CHARS {
            file.notes.push(file_note(format!(
                "a class name must have 1 to {MAX_NAME_CHARS} characters"
            )));
            continue;
        }
        let modes = match modes {
            Ok(m) => m,
            Err(v) => {
                file.notes
                    .push(file_note(format!("{} is not a list of class modes", describe(&v))));
                continue;
            }
        };
        for (mode_name, body) in modes {
            match ClassMode::parse(&mode_name) {
                Some(mode) => {
                    // A later entry for the same class and mode replaces the earlier one.
                    file.rotations
                        .retain(|r| !(r.mode == mode && r.class_name == class_name));
                    file.rotations.push(mode_rotation(class_name, mode, &body));
                }
                None => file.notes.push(Note {
                    class: class_name.to_string(),
                    mode: cap_text(&mode_name, 32),
                    step: None,
                    text: "not a class mode; the rotation is left out".to_string(),
                }),
            }
        }
    }
    file.notes.truncate(MAX_NOTES);
    for r in &mut file.rotations {
        r.notes.truncate(MAX_NOTES);
    }
    Ok(file)
}

// ---------------------------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------------------------

/// A number written as its shortest single-precision text, whole numbers without a point.
fn json_num(v: f64) -> Value {
    serde_json::from_str(&number_text(v)).unwrap_or_else(|_| json!(v))
}

fn comparison(op: Op) -> Option<&'static str> {
    match op {
        Op::Ge => Some("greater"),
        Op::Le => Some("less"),
        _ => None,
    }
}

fn aura_json(kind: &str, a: &AuraCheck, notes: &mut Vec<String>) -> Option<Value> {
    let Some(cmp) = comparison(a.op) else {
        notes.push(format!(
            "the aura check on \"{}\" compares with {:?}, which Skua cannot hold; left out",
            cap_text(&a.name, MAX_FRAGMENT_CHARS),
            a.op
        ));
        return None;
    };
    if a.matching == AuraMatch::Loose {
        notes.push(format!(
            "the aura check on \"{}\" matches names loosely; Skua matches the full name",
            cap_text(&a.name, MAX_FRAGMENT_CHARS)
        ));
    }
    // Skua writes the name between quotes in its rule text, where a quote needs a backslash.
    Some(json!({
        "type": kind,
        "auraName": a.name.replace('"', "\\\""),
        "value": json_num(a.value),
        "comparison": cmp,
        "auraTarget": if a.who == Who::Target { "target" } else { "self" },
    }))
}

fn number_json(kind: &str, op: Op, value: f64, unit: Unit, notes: &mut Vec<String>) -> Option<Value> {
    let Some(cmp) = comparison(op) else {
        notes.push(format!(
            "{kind} compares with {op:?}, which Skua cannot hold; left out"
        ));
        return None;
    };
    Some(json!({
        "type": kind,
        "value": json_num(value),
        "comparison": cmp,
        "isPercentage": unit == Unit::Pct,
    }))
}

/// One step as Skua's JSON, with what could not be written.
pub fn step_json(step: &Step, notes: &mut Vec<String>) -> Value {
    let mut rules = Vec::new();
    let mut group: Option<(Join, &[AuraCheck])> = None;
    let singles = step.rules.iter().filter(|r| matches!(r, Rule::Aura(_))).count();
    let groups = step
        .rules
        .iter()
        .filter(|r| matches!(r, Rule::AuraGroup { .. }))
        .count();
    if let Some(aura_at) = step.rules.iter().position(Rule::is_aura)
        && step.rules[aura_at..].iter().any(Rule::is_wait)
    {
        notes.push(
            "Skua's file keeps aura checks after the other rules, so a wait written after an aura \
             check moves before it"
                .to_string(),
        );
    }
    if groups > 0 && singles > 0 {
        notes.push(
            "Skua's file cannot hold a single aura check beside an aura group in one step; the \
             single check is left out"
                .to_string(),
        );
    }
    if groups > 1 {
        notes.push("Skua's file holds one aura group per step; the second is left out".to_string());
    }
    if singles > 1 && groups == 0 {
        notes.push(
            "Skua's file folds several single aura checks into one group, which reads the same"
                .to_string(),
        );
    }
    for rule in &step.rules {
        match rule {
            Rule::Hp { op, value, unit } => rules.extend(number_json("Health", *op, *value, *unit, notes)),
            Rule::Mp { op, value, unit } => rules.extend(number_json("Mana", *op, *value, *unit, notes)),
            Rule::PartyHp { op, value, unit } => {
                rules.extend(number_json("PartyHealth", *op, *value, *unit, notes));
            }
            Rule::Wait { ms } => rules.push(json!({"type": "Wait", "timeout": ms})),
            Rule::Aura(a) if groups == 0 => rules.extend(aura_json("Aura", a, notes)),
            Rule::Aura(_) => {}
            Rule::AuraGroup { join, checks } => {
                if group.is_none() {
                    group = Some((*join, checks));
                }
            }
            Rule::Counter { .. } => notes.push("counter rules have no Skua form; left out".into()),
            Rule::SkillReady { .. } => {
                notes.push("skill ready rules have no Skua form; left out".into());
            }
            Rule::AuraSecsLeft { .. } => notes.push(
                "aura seconds-left rules are BeastQuest only and have no Skua form; left out"
                    .into(),
            ),
        }
    }
    let mut obj = Map::new();
    obj.insert("skillId".into(), json!(step.slot));
    if let Some((join, checks)) = group {
        for c in checks {
            rules.extend(aura_json("MultiAura", c, notes));
        }
        obj.insert("isMultiAura".into(), json!(true));
        obj.insert(
            "multiAuraOperator".into(),
            json!(if join == Join::Or { "OR" } else { "AND" }),
        );
    }
    if !rules.is_empty() {
        obj.insert("rules".into(), Value::Array(rules));
    }
    if step.skip {
        obj.insert("skipOnMatch".into(), json!(true));
    }
    if step.any {
        obj.insert("ruleOperator".into(), json!("OR"));
    }
    Value::Object(obj)
}

/// One rotation as a Skua mode entry, with what could not be written.
pub fn rotation_json(r: &Rotation) -> (Value, Vec<Note>) {
    let mut notes = Vec::new();
    let note = |step: Option<usize>, text: String| Note {
        class: r.class_name.clone(),
        mode: r.mode.name().to_string(),
        step,
        text,
    };
    let use_mode = match r.loop_kind {
        Loop::WaitForCooldown => "WaitForCooldown",
        Loop::UseIfAvailable => "UseIfAvailable",
        other => {
            notes.push(note(
                None,
                format!("the {other:?} loop has no Skua form; written as UseIfAvailable"),
            ));
            "UseIfAvailable"
        }
    };
    let skills: Vec<Value> = r
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut step_notes = Vec::new();
            let v = step_json(s, &mut step_notes);
            notes.extend(step_notes.into_iter().map(|t| note(Some(i + 1), t)));
            v
        })
        .collect();
    let mut obj = Map::new();
    obj.insert("skillUseMode".into(), json!(use_mode));
    obj.insert("skillTimeout".into(), json!(ticks_of(r.timeout_ms)));
    if r.timeout_ms > 0 && !r.timeout_ms.is_multiple_of(TICK_MS) {
        obj.insert("skillTimeoutMs".into(), json!(r.timeout_ms));
    }
    if r.reset_on_target {
        obj.insert("resetComboOnTargetChange".into(), json!(true));
    }
    obj.insert("skills".into(), Value::Array(skills));
    (Value::Object(obj), notes)
}

/// Rotations as a Skua rule file (classes and modes in the order given), with what could not be
/// written.
pub fn to_json(rotations: &[Rotation]) -> (String, Vec<Note>) {
    let mut classes: Vec<(String, Vec<(String, Value)>)> = Vec::new();
    let mut notes = Vec::new();
    for r in rotations {
        let (v, n) = rotation_json(r);
        notes.extend(n);
        match classes.iter_mut().find(|(c, _)| *c == r.class_name) {
            Some((_, modes)) => {
                modes.retain(|(m, _)| m != r.mode.name());
                modes.push((r.mode.name().to_string(), v));
            }
            None => classes.push((r.class_name.clone(), vec![(r.mode.name().to_string(), v)])),
        }
    }
    // Written by hand so the classes and modes keep their order without serde_json's
    // order-keeping feature.
    let mut out = String::from("{\n");
    for (ci, (class, modes)) in classes.iter().enumerate() {
        out.push_str(&format!("  {}: {{\n", json!(class)));
        for (mi, (mode, v)) in modes.iter().enumerate() {
            let body = serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".into());
            let body = body.replace('\n', "\n    ");
            out.push_str(&format!("    {}: {body}", json!(mode)));
            out.push_str(if mi + 1 < modes.len() { ",\n" } else { "\n" });
        }
        out.push_str("  }");
        out.push_str(if ci + 1 < classes.len() { ",\n" } else { "\n" });
    }
    out.push('}');
    (out, notes)
}

/// How an incoming rotation compares with the ones already kept (the import preview).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeKind {
    New,
    Changed,
    Same,
}

/// For each incoming rotation: whether it is new, changes a kept one (same class, any case, and
/// mode) or is the same as it.
pub fn merge_preview(kept: &[Rotation], incoming: &[Rotation]) -> Vec<(String, ClassMode, MergeKind)> {
    incoming
        .iter()
        .map(|r| {
            let same_slot = kept.iter().find(|k| {
                k.mode == r.mode && k.class_name.to_lowercase() == r.class_name.to_lowercase()
            });
            let kind = match same_slot {
                None => MergeKind::New,
                Some(k)
                    if k.steps == r.steps
                        && k.loop_kind == r.loop_kind
                        && k.timeout_ms == r.timeout_ms
                        && k.reset_on_target == r.reset_on_target =>
                {
                    MergeKind::Same
                }
                Some(_) => MergeKind::Changed,
            };
            (r.class_name.clone(), r.mode, kind)
        })
        .collect()
}
