//! Rules back to Skua's text, and Skua's one-line rotation form (`Mode = Class = steps = end`).
//!
//! Export writes what Skua's parser reads back into the same rules: rules in their order with the
//! aura group last, each multi-aura operator glued to its value except the last's (the way Skua
//! writes them), the skip flag glued at the end. A self aura check that another rule follows gets
//! the word `SELF` after it: Skua reads the letters after an aura value as its target word, and
//! `SELF` is a word that names no target, so the next rule is not swallowed. Rules with no Skua
//! form are left out and listed.

use super::model::{
    AuraCheck, AuraMatch, ClassMode, DEFAULT_TIMEOUT_MS, Join, Loop, MAX_NAME_CHARS, Note, Op,
    Rotation, Rule, Step, TICK_MS, Unit, Who, cap_text,
};
use super::parse::parse_steps;

const MAX_FRAGMENT_CHARS: usize = 60;

/// A number as Skua's parser reads it back: whole numbers without a point, others in the
/// shortest single-precision form.
pub(crate) fn number_text(v: f64) -> String {
    let f = v as f32;
    if f.fract() == 0.0 && f.abs() < 1.0e7 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

fn op_char(op: Op, what: &str, notes: &mut Vec<String>) -> Option<char> {
    let c = op.skua_char();
    if c.is_none() {
        notes.push(format!(
            "{what} compares with {op:?}, which Skua cannot write (only at most and at least); left out"
        ));
    }
    c
}

fn name_ok(name: &str, notes: &mut Vec<String>) -> bool {
    if name.contains('|') {
        notes.push(format!(
            "the aura name \"{}\" holds |, which Skua reads as the end of the step; left out",
            cap_text(name, MAX_FRAGMENT_CHARS)
        ));
        return false;
    }
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        notes.push(format!(
            "an aura name must have 1 to {MAX_NAME_CHARS} characters; left out"
        ));
        return false;
    }
    true
}

fn check_text(prefix: &str, a: &AuraCheck, notes: &mut Vec<String>) -> Option<String> {
    let c = op_char(a.op, "an aura check", notes)?;
    if !name_ok(&a.name, notes) {
        return None;
    }
    if !(a.value.is_finite() && a.value >= 0.0) {
        notes.push(format!(
            "the aura check on \"{}\" has a value Skua cannot read; left out",
            cap_text(&a.name, MAX_FRAGMENT_CHARS)
        ));
        return None;
    }
    if a.matching == AuraMatch::Loose {
        notes.push(format!(
            "the aura check on \"{}\" matches names loosely; Skua matches the full name",
            cap_text(&a.name, MAX_FRAGMENT_CHARS)
        ));
    }
    Some(format!(
        "{prefix}{c}\"{}\" {}{}",
        a.name.replace('"', "\\\""),
        number_text(a.value),
        if a.who == Who::Target { " TARGET" } else { "" }
    ))
}

fn number_rule_text(key: &str, op: Op, value: f64, unit: Unit, notes: &mut Vec<String>) -> Option<String> {
    let c = op_char(op, key, notes)?;
    if !(value.is_finite() && value >= 0.0 && value <= f64::from(i32::MAX)) {
        notes.push(format!("{key} has a value Skua cannot read; left out"));
        return None;
    }
    if value.fract() != 0.0 {
        notes.push(format!("{key} {} is written as a whole number", number_text(value)));
    }
    Some(format!(
        "{key}{c}{}{}",
        value.trunc() as i64,
        if unit == Unit::Pct { '%' } else { '#' }
    ))
}

/// One step as Skua text, with what could not be written.
pub fn step_text(step: &Step, notes: &mut Vec<String>) -> String {
    // (text, whether it is a self aura check that would swallow a following rule)
    let mut parts: Vec<(String, bool)> = Vec::new();
    let mut group: Option<String> = None;
    for rule in &step.rules {
        match rule {
            Rule::Hp { op, value, unit } => {
                if let Some(t) = number_rule_text("H", *op, *value, *unit, notes) {
                    parts.push((t, false));
                }
            }
            Rule::Mp { op, value, unit } => {
                if let Some(t) = number_rule_text("M", *op, *value, *unit, notes) {
                    parts.push((t, false));
                }
            }
            Rule::PartyHp { op, value, unit } => {
                if let Some(t) = number_rule_text("PH", *op, *value, *unit, notes) {
                    parts.push((t, false));
                }
            }
            Rule::Wait { ms } => parts.push((format!("WW{ms}"), false)),
            Rule::Aura(a) => {
                if let Some(t) = check_text("A", a, notes) {
                    parts.push((t, a.who == Who::Me));
                }
            }
            Rule::AuraGroup { join, checks } => {
                if group.is_some() {
                    notes.push(
                        "Skua reads one aura group per step; the second is left out".to_string(),
                    );
                    continue;
                }
                let texts: Vec<String> = checks
                    .iter()
                    .filter_map(|c| check_text("MA", c, notes))
                    .collect();
                let op = if *join == Join::Or { ":" } else { "&" };
                let last = texts.len().saturating_sub(1);
                let joined = texts
                    .iter()
                    .enumerate()
                    .map(|(i, t)| if i < last { format!("{t}{op}") } else { t.clone() })
                    .collect::<Vec<_>>()
                    .join(" ");
                if !joined.is_empty() {
                    group = Some(joined);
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
    if let Some(g) = group {
        parts.push((g, false));
    }
    let count = parts.len();
    let texts: Vec<String> = parts
        .into_iter()
        .enumerate()
        .map(|(i, (t, swallows))| {
            if swallows && i + 1 < count {
                format!("{t} SELF")
            } else {
                t
            }
        })
        .collect();
    let mut out = step.slot.to_string();
    let joined = texts.join(if step.any { " OR " } else { " " });
    if step.any && count < 2 {
        // Skua reads OR from the word itself; with fewer than two rules the word stands alone.
        out.push_str(" OR");
        if !joined.is_empty() {
            out.push(' ');
            out.push_str(&joined);
        }
    } else if !joined.is_empty() {
        out.push(' ');
        out.push_str(&joined);
    }
    if step.skip {
        if out.ends_with("OR") {
            out.push(' ');
        }
        out.push('S');
    }
    out
}

/// The steps as Skua text (`1 | 2 H<50% | 3S`), with the notes and the number of the step each
/// belongs to.
pub fn steps_text(steps: &[Step]) -> (String, Vec<(usize, String)>) {
    let mut all = Vec::new();
    let text = steps
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut notes = Vec::new();
            let t = step_text(s, &mut notes);
            all.extend(notes.into_iter().map(|n| (i + 1, n)));
            t
        })
        .collect::<Vec<_>>()
        .join(" | ");
    (text, all)
}

/// Skua's timeout in ticks of 100 ms, rounded up; 0 stays 0 (no limit).
pub fn ticks_of(ms: u32) -> u32 {
    ms.div_ceil(TICK_MS)
}

fn notes_for(class: &str, mode: &str, step_notes: Vec<(usize, String)>) -> Vec<Note> {
    step_notes
        .into_iter()
        .map(|(n, text)| Note {
            class: class.to_string(),
            mode: mode.to_string(),
            step: Some(n),
            text,
        })
        .collect()
}

impl Rotation {
    /// A rotation from Skua text.
    pub fn from_text(
        class_name: &str,
        mode: ClassMode,
        loop_kind: Loop,
        timeout_ms: u32,
        steps_text: &str,
    ) -> Self {
        let class_name = cap_text(class_name.trim(), MAX_NAME_CHARS);
        let (steps, notes) = parse_steps(steps_text);
        Self {
            notes: notes_for(&class_name, mode.name(), notes),
            class_name,
            mode,
            loop_kind,
            timeout_ms,
            reset_on_target: false,
            steps,
        }
    }

    /// The steps as Skua text, with what could not be written.
    pub fn steps_text(&self) -> (String, Vec<Note>) {
        let (text, notes) = steps_text(&self.steps);
        (text, notes_for(&self.class_name, self.mode.name(), notes))
    }

    /// Skua's one-line form, `Mode = Class = steps = Use if Available` or `... = ticks`.
    pub fn to_line(&self) -> (String, Vec<Note>) {
        let (steps, mut notes) = self.steps_text();
        let last = match self.loop_kind {
            Loop::WaitForCooldown => ticks_of(self.timeout_ms).to_string(),
            Loop::UseIfAvailable => "Use if Available".to_string(),
            other => {
                notes.push(Note {
                    class: self.class_name.clone(),
                    mode: self.mode.name().to_string(),
                    step: None,
                    text: format!("the {other:?} loop has no Skua form; written as Use if Available"),
                });
                "Use if Available".to_string()
            }
        };
        (
            format!("{} = {} = {steps} = {last}", self.mode.name(), self.class_name),
            notes,
        )
    }
}

fn split_outside_quotes(text: &str, sep: char, max_parts: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted && c == '\\' && chars.peek() == Some(&'"') {
            current.push(c);
            current.push(chars.next().unwrap_or('"'));
            continue;
        }
        if c == '"' {
            quoted = !quoted;
        }
        if c == sep && !quoted && parts.len() + 1 < max_parts {
            parts.push(std::mem::take(&mut current));
            continue;
        }
        current.push(c);
    }
    parts.push(current);
    parts
}

/// Reads one line `Mode = Class = steps [= ticks | Use if Available]`.
pub fn parse_line(line: &str) -> Result<Rotation, String> {
    let parts = split_outside_quotes(line.trim(), '=', 4);
    if parts.len() < 3 {
        return Err(format!(
            "\"{}\" is not a rotation line (mode = class = steps)",
            cap_text(line.trim(), MAX_FRAGMENT_CHARS)
        ));
    }
    let Some(mode) = ClassMode::parse(&parts[0]) else {
        return Err(format!(
            "\"{}\" is not a class mode",
            cap_text(parts[0].trim(), MAX_FRAGMENT_CHARS)
        ));
    };
    let class_name = parts[1].trim();
    if class_name.is_empty() || class_name.chars().count() > MAX_NAME_CHARS {
        return Err(format!(
            "\"{}\" is not a class name of 1 to {MAX_NAME_CHARS} characters",
            cap_text(class_name, MAX_FRAGMENT_CHARS)
        ));
    }
    let mut loop_kind = Loop::UseIfAvailable;
    let mut timeout_ms = DEFAULT_TIMEOUT_MS;
    let mut extra = Vec::new();
    if let Some(last) = parts.get(3) {
        let last = last.trim();
        let compact = last.split_whitespace().collect::<Vec<_>>().join(" ");
        if !compact.eq_ignore_ascii_case("use if available") {
            match last.parse::<i64>() {
                Ok(ticks) => {
                    loop_kind = Loop::WaitForCooldown;
                    timeout_ms = u32::try_from(ticks.max(0).saturating_mul(i64::from(TICK_MS)))
                        .unwrap_or(u32::MAX);
                }
                Err(_) => extra.push(format!(
                    "\"{}\" is neither a timeout nor Use if Available; read as Use if Available",
                    cap_text(last, MAX_FRAGMENT_CHARS)
                )),
            }
        }
    }
    let mut r = Rotation::from_text(class_name, mode, loop_kind, timeout_ms, &parts[2]);
    r.notes.extend(extra.into_iter().map(|text| Note {
        class: r.class_name.clone(),
        mode: mode.name().to_string(),
        step: None,
        text,
    }));
    Ok(r)
}

/// Reads rotation lines, one per line, blank lines left out.
pub fn parse_lines(text: &str) -> (Vec<Rotation>, Vec<Note>) {
    let mut rotations = Vec::new();
    let mut notes = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match parse_line(line) {
            Ok(r) => rotations.push(r),
            Err(e) => notes.push(Note {
                class: String::new(),
                mode: String::new(),
                step: None,
                text: format!("line {}: {e}", n + 1),
            }),
        }
    }
    (rotations, notes)
}
