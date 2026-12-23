//! Skua's rule text, read the way Skua's runtime parser reads it (RF 5.2).
//!
//! BeastQuest reproduces Skua's reading, quirks included, because rotations were tuned under it.
//! Where Skua drops something silently, BeastQuest lists it with the step number; where Skua's
//! reading differs from what the text plainly means, BeastQuest says so and [`meant`] offers the
//! text that does what was meant.
//!
//! The reading, in short: the whole text is lowercased; it is split at every `|`; a step is a
//! slot digit (0 to 5; BeastQuest refuses 6 to 9) and rule text scanned left to right, where at
//! each position the first match wins in the order `ma`, `ph`, `h`, `m`, `a`, `w`, `s`, blank,
//! and anything else is dropped. The skip flag is the step's last character being `s`; the `or`
//! word (on its own, outside quotes) makes the step hold when any rule holds. Every multi-aura
//! check joins one group, placed after the step's other rules, joined by the last `&` or `:`.

use super::model::{
    AuraCheck, AuraMatch, Join, MAX_NAME_CHARS, MAX_SLOT, MAX_WAIT_MS, Op, Rule, Step, Unit, Who,
    cap_text,
};

/// Most steps read from one rotation; the rest are left out and listed.
pub const MAX_STEPS: usize = 64;
/// Longest piece of rule text quoted in a note.
const MAX_FRAGMENT_CHARS: usize = 60;

/// Whether a step's rule text says `or`: the word on its own (blank or text edge on both sides),
/// in any case, outside quoted names. Reimplemented from the behaviour of Skua's `HasOr`.
pub fn has_or(rules: &str) -> bool {
    !or_words(&rules.chars().collect::<Vec<_>>()).is_empty()
}

/// Start positions of every standalone `or` word outside quotes.
fn or_words(c: &[char]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut quoted = false;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if quoted && ch == '\\' && c.get(i + 1) == Some(&'"') {
            i += 2;
            continue;
        }
        if ch == '"' {
            quoted = !quoted;
            i += 1;
            continue;
        }
        if !quoted
            && matches!(ch, 'o' | 'O')
            && matches!(c.get(i + 1), Some('r' | 'R'))
            && (i == 0 || c[i - 1].is_whitespace())
            && c.get(i + 2).is_none_or(|n| n.is_whitespace())
        {
            out.push(i);
        }
        i += 1;
    }
    out
}

/// One step's rule text as Skua reads it.
struct Scan<'a> {
    /// The text lowercased, which is what Skua scans.
    low: &'a [char],
    /// The same text as written, for notes (the lowercased text when lowercasing changed its
    /// length).
    disp: &'a [char],
    pos: usize,
    rules: Vec<Rule>,
    group: Vec<AuraCheck>,
    join: Join,
    notes: Vec<String>,
    /// Characters dropped one at a time since this position.
    dropped_from: Option<usize>,
    /// A quirk note already explains what is dropped until the next rule that is read.
    explained: bool,
    /// Where `&` makes the text mean what it plainly says.
    fixes: Vec<usize>,
}

impl Scan<'_> {
    fn at(&self, i: usize) -> Option<char> {
        self.low.get(i).copied()
    }

    fn frag(&self, start: usize, end: usize) -> String {
        let end = end.min(self.disp.len());
        let text: String = self.disp[start.min(end)..end].iter().collect();
        format!("\"{}\"", cap_text(text.trim(), MAX_FRAGMENT_CHARS))
    }

    fn flush_dropped(&mut self) {
        if let Some(start) = self.dropped_from.take()
            && !self.explained
        {
            let f = self.frag(start, self.pos);
            self.notes
                .push(format!("{f} is not understood; Skua leaves it out"));
        }
    }

    fn read_ok(&mut self) {
        self.explained = false;
    }

    /// Spaces only (Skua skips the space character here, not every blank).
    fn spaces(&mut self) {
        while self.at(self.pos) == Some(' ') {
            self.pos += 1;
        }
    }

    /// `>` (at least), `<` (at most) or nothing (at most).
    fn cmp(&mut self) -> bool {
        match self.at(self.pos) {
            Some('>') => {
                self.pos += 1;
                true
            }
            Some('<') => {
                self.pos += 1;
                false
            }
            _ => false,
        }
    }

    fn digits(&mut self) -> Option<(usize, usize)> {
        let start = self.pos;
        while self.at(self.pos).is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        (self.pos > start).then_some((start, self.pos))
    }

    fn text_of(&self, start: usize, end: usize) -> String {
        self.low[start..end].iter().collect()
    }

    /// `h`, `m` or `ph`: `[<>]digits[%#]`.
    fn number_rule(&mut self, start: usize, key: &str) {
        let greater = self.cmp();
        let Some((a, b)) = self.digits() else {
            self.flush_dropped();
            // A unit sign left behind is dropped too (it starts no rule); one note covers both.
            if matches!(self.at(self.pos), Some('%' | '#')) {
                self.pos += 1;
            }
            let f = self.frag(start, self.pos);
            self.notes
                .push(format!("{f}: {key} needs a number; Skua leaves it out"));
            return;
        };
        let mut unit = Unit::Pct;
        match self.at(self.pos) {
            Some('#') => {
                unit = Unit::Abs;
                self.pos += 1;
            }
            Some('%') => self.pos += 1,
            _ => {}
        }
        let Ok(value) = self.text_of(a, b).parse::<i32>() else {
            let f = self.frag(start, self.pos);
            self.notes
                .push(format!("{f}: the number is too large; Skua cannot read it"));
            return;
        };
        let op = Op::from_skua_greater(greater);
        let value = f64::from(value);
        self.rules.push(match key {
            "H" => Rule::Hp { op, value, unit },
            "M" => Rule::Mp { op, value, unit },
            _ => Rule::PartyHp { op, value, unit },
        });
        self.read_ok();
    }

    /// A quoted name: the text up to the closing quote, `\"` for a quote, trimmed. Skua reads an
    /// unclosed quote to the end of the text.
    fn quoted_name(&mut self) -> String {
        self.pos += 1;
        let start = self.pos;
        while let Some(c) = self.at(self.pos) {
            if c == '"' {
                break;
            }
            if c == '\\' && self.at(self.pos + 1) == Some('"') {
                self.pos += 2;
            } else {
                self.pos += 1;
            }
        }
        let raw = self.text_of(start, self.pos.min(self.low.len()));
        if self.at(self.pos) == Some('"') {
            self.pos += 1;
        }
        raw.replace("\\\"", "\"").trim().to_string()
    }

    /// The value after an aura name: a run of digits and dots read as a decimal, 0 when absent or
    /// unreadable.
    fn aura_value(&mut self) -> f64 {
        self.spaces();
        let start = self.pos;
        while self
            .at(self.pos)
            .is_some_and(|c| c.is_ascii_digit() || c == '.')
        {
            self.pos += 1;
        }
        if self.pos == start {
            return 0.0;
        }
        let raw = self.text_of(start, self.pos);
        match raw.parse::<f32>() {
            Ok(v) if v.is_finite() => f64::from(v),
            _ => {
                let f = self.frag(start, self.pos);
                self.notes
                    .push(format!("{f} is not a number; Skua reads the value as 0"));
                0.0
            }
        }
    }

    /// The letters after an aura value: Skua reads them as the target word whatever they are.
    /// Returns whether they name the target, and the word with where it started.
    fn target_word(&mut self) -> (bool, String, usize) {
        self.spaces();
        let start = self.pos;
        while self.at(self.pos).is_some_and(char::is_alphabetic) {
            self.pos += 1;
        }
        let word = self.text_of(start, self.pos);
        (word.contains("target"), word, start)
    }

    /// Notes a word Skua swallowed as a target word when it was plainly something else.
    fn swallowed(&mut self, word: &str, word_start: usize, multi: bool) {
        if word.is_empty() || word.contains("target") || word == "self" || word == "or" {
            return;
        }
        if word == "s" && word_start + 1 == self.low.len() {
            return;
        }
        let lost_end = (word_start..self.low.len())
            .find(|&i| self.low[i].is_whitespace())
            .unwrap_or(self.low.len());
        let lost = self.frag(word_start, lost_end);
        let after = self.at(word_start + word.chars().count());
        let aura_word = (word == "a" || word == "ma") && matches!(after, Some('<' | '>'));
        if aura_word && multi {
            self.notes.push(
                "Skua reads only the first aura check here. Put & (all) or : (any) right after \
                 each value except the last."
                    .to_string(),
            );
            if word == "ma" {
                self.fixes.push(word_start);
            }
        } else if aura_word {
            self.notes.push(
                "Skua reads only the first aura check here. Write them as multi-aura checks (MA) \
                 with & (all) or : (any) after each value except the last."
                    .to_string(),
            );
        } else if matches!(
            word.chars().next(),
            Some('h' | 'm' | 'a' | 'w')
        ) || word.starts_with("ph")
        {
            self.notes.push(format!(
                "Skua ignores {lost} here because it follows an aura. Put aura checks last."
            ));
        } else {
            self.notes.push(format!(
                "Skua reads {lost} after the aura value as its target word and ignores it."
            ));
        }
        self.explained = true;
    }

    fn check_name(&mut self, name: &str, start: usize) -> bool {
        if name.chars().count() > MAX_NAME_CHARS {
            let f = self.frag(start, self.pos);
            self.notes.push(format!(
                "{f}: aura names longer than {MAX_NAME_CHARS} characters are not read"
            ));
            return false;
        }
        true
    }

    /// `ma[<>]"name" [value] [word] [&|:]`.
    fn multi_aura(&mut self, start: usize) {
        self.pos += 2;
        let greater = self.cmp();
        let name = if self.at(self.pos) == Some('"') {
            self.quoted_name()
        } else {
            String::new()
        };
        let value = self.aura_value();
        let (target, word, word_start) = self.target_word();
        self.spaces();
        if let Some(c @ ('&' | ':')) = self.at(self.pos) {
            self.join = if c == ':' { Join::Or } else { Join::And };
            self.pos += 1;
        }
        if name.is_empty() {
            self.flush_dropped();
            let f = self.frag(start, self.pos);
            self.notes.push(format!(
                "{f}: multi-aura names need quotes; Skua leaves this check out"
            ));
            self.explained = true;
            return;
        }
        if !self.check_name(&name, start) {
            return;
        }
        self.group.push(AuraCheck {
            who: if target { Who::Target } else { Who::Me },
            op: Op::from_skua_greater(greater),
            name,
            value,
            matching: AuraMatch::Exact,
        });
        self.read_ok();
        self.swallowed(&word, word_start, true);
    }

    /// `a[<>]("name"|name) [value] [word]`.
    fn single_aura(&mut self, start: usize) {
        self.pos += 1;
        let greater = self.cmp();
        let name = if self.at(self.pos) == Some('"') {
            self.quoted_name()
        } else {
            let s = self.pos;
            while self
                .at(self.pos)
                .is_some_and(|c| c != ' ' && !c.is_numeric() && c != '.')
            {
                self.pos += 1;
            }
            self.text_of(s, self.pos)
        };
        let value = self.aura_value();
        let (target, word, word_start) = self.target_word();
        if name.is_empty() {
            self.flush_dropped();
            let f = self.frag(start, self.pos);
            self.notes
                .push(format!("{f}: an aura check needs a name; Skua leaves it out"));
            self.explained = true;
            return;
        }
        if !self.check_name(&name, start) {
            return;
        }
        self.rules.push(Rule::Aura(AuraCheck {
            who: if target { Who::Target } else { Who::Me },
            op: Op::from_skua_greater(greater),
            name,
            value,
            matching: AuraMatch::Exact,
        }));
        self.read_ok();
        self.swallowed(&word, word_start, false);
    }

    /// `w[w]digits`: milliseconds.
    fn wait(&mut self, start: usize) {
        self.pos += 1;
        if self.at(self.pos) == Some('w') {
            self.pos += 1;
        }
        let Some((a, b)) = self.digits() else {
            self.flush_dropped();
            let f = self.frag(start, self.pos);
            self.notes
                .push(format!("{f}: W needs a number; Skua leaves it out"));
            return;
        };
        let Ok(ms) = self.text_of(a, b).parse::<u32>() else {
            let f = self.frag(start, self.pos);
            self.notes
                .push(format!("{f}: the number is too large; Skua cannot read it"));
            return;
        };
        if ms > MAX_WAIT_MS {
            let f = self.frag(start, self.pos);
            self.notes.push(format!(
                "{f}: BeastQuest waits at most {} seconds",
                MAX_WAIT_MS / 1000
            ));
        }
        self.rules.push(Rule::Wait { ms });
        self.read_ok();
    }
}

/// Reads one step's rule text (everything after the slot digit). Returns the rules, the skip
/// flag, the notes and where `&` would make the text mean what it plainly says.
fn parse_rules(low: &[char], disp: &[char]) -> (Vec<Rule>, bool, Vec<String>, Vec<usize>) {
    if low.iter().all(|c| c.is_whitespace()) {
        return (Vec::new(), false, Vec::new(), Vec::new());
    }
    let skip = low.last() == Some(&'s');
    let ors = or_words(low);
    let mut s = Scan {
        low,
        disp: if disp.len() == low.len() { disp } else { low },
        pos: 0,
        rules: Vec::new(),
        group: Vec::new(),
        join: Join::And,
        notes: Vec::new(),
        dropped_from: None,
        explained: false,
        fixes: Vec::new(),
    };
    while s.pos < low.len() {
        let c = low[s.pos];
        let start = s.pos;
        if c.is_whitespace() {
            s.flush_dropped();
            s.pos += 1;
        } else if ors.contains(&s.pos) {
            s.flush_dropped();
            s.pos += 2;
        } else if c == 'm' && s.at(s.pos + 1) == Some('a') {
            s.flush_dropped();
            s.multi_aura(start);
        } else if c == 'p' && s.at(s.pos + 1) == Some('h') {
            s.flush_dropped();
            s.pos += 2;
            s.number_rule(start, "PH");
        } else if c == 'h' {
            s.flush_dropped();
            s.pos += 1;
            s.number_rule(start, "H");
        } else if c == 'm' {
            s.flush_dropped();
            s.pos += 1;
            s.number_rule(start, "M");
        } else if c == 'a' {
            s.flush_dropped();
            s.single_aura(start);
        } else if c == 'w' {
            s.flush_dropped();
            s.wait(start);
        } else if c == 's' {
            s.flush_dropped();
            if s.pos + 1 != low.len() && !s.explained {
                s.notes.push(
                    "S counts only as the step's last character; Skua ignores this one"
                        .to_string(),
                );
            }
            s.pos += 1;
        } else {
            if s.dropped_from.is_none() {
                s.dropped_from = Some(s.pos);
            }
            s.pos += 1;
        }
    }
    s.flush_dropped();
    if skip {
        let before = low.len().checked_sub(2).map(|i| low[i]);
        let word_end = low.iter().rev().skip(1).take_while(|c| c.is_alphabetic()).count();
        let ends_word: String = low[low.len() - 1 - word_end..].iter().collect();
        if before.is_some_and(char::is_alphabetic) && !ends_word.ends_with("targets") {
            s.notes.push(format!(
                "the step ends in \"{ends_word}\": Skua reads its last S as skip if not ready"
            ));
        }
    }
    let mut rules = s.rules;
    if !s.group.is_empty() {
        rules.push(Rule::AuraGroup {
            join: s.join,
            checks: s.group,
        });
    }
    (rules, skip, s.notes, s.fixes)
}

/// One `|` piece read: the step (or why there is none), its notes and its fixes.
struct Piece {
    step: Option<Step>,
    notes: Vec<String>,
    /// Character positions in the piece (as written, untrimmed) where `&` goes.
    fixes: Vec<usize>,
}

fn parse_piece(orig: &str, low: &str) -> Piece {
    let lead = low.chars().take_while(|c| c.is_whitespace()).count();
    let lt = low.trim();
    let ot = orig.trim();
    let mut out = Piece {
        step: None,
        notes: Vec::new(),
        fixes: Vec::new(),
    };
    if lt.is_empty() {
        return out;
    }
    let low_chars: Vec<char> = lt.chars().collect();
    let disp_chars: Vec<char> = ot.chars().collect();
    let Some(slot) = low_chars[0].to_digit(10).filter(|_| low_chars[0].is_ascii_digit()) else {
        out.notes.push(format!(
            "\"{}\" does not start with a skill number; Skua leaves it out",
            cap_text(ot, MAX_FRAGMENT_CHARS)
        ));
        return out;
    };
    let slot = slot as usize;
    if slot > MAX_SLOT {
        out.notes.push(format!("slot {slot} does not exist; the step is left out"));
        return out;
    }
    if low_chars.len() <= 1 {
        out.step = Some(Step {
            slot,
            ..Step::default()
        });
        return out;
    }
    let rest_low = &low_chars[1..];
    let rest_disp = if disp_chars.len() == low_chars.len() {
        &disp_chars[1..]
    } else {
        rest_low
    };
    let any = has_or(&rest_low.iter().collect::<String>());
    let (rules, skip, notes, fixes) = parse_rules(rest_low, rest_disp);
    out.notes = notes;
    out.fixes = fixes.into_iter().map(|f| f + 1 + lead).collect();
    out.step = Some(Step {
        slot,
        any,
        skip,
        rules,
    });
    out
}

/// Pieces of `text` at every `|`, as written and lowercased. Skua splits at every `|`, inside
/// quotes too; lowercasing never adds or removes one, so the two splits line up.
fn pieces(text: &str) -> Vec<(String, String)> {
    let low = text.to_lowercase();
    text.split('|')
        .map(str::to_string)
        .zip(low.split('|').map(str::to_string))
        .collect()
}

/// Reads a rotation's rule text (`1 | 2 H<50% | 3 A>"Focus" 2 TARGET | 4 WW500 | 5S`). Returns the
/// steps and the notes with the number of the `|` piece each belongs to (from 1).
pub fn parse_steps(text: &str) -> (Vec<Step>, Vec<(usize, String)>) {
    let mut steps = Vec::new();
    let mut notes = Vec::new();
    for (n, (orig, low)) in pieces(text).iter().enumerate() {
        let number = n + 1;
        let piece = parse_piece(orig, low);
        notes.extend(piece.notes.into_iter().map(|t| (number, t)));
        if let Some(step) = piece.step {
            if steps.len() >= MAX_STEPS {
                notes.push((number, format!("more than {MAX_STEPS} steps; the rest are left out")));
                break;
            }
            steps.push(step);
        }
    }
    (steps, notes)
}

/// "Use what was meant": the text with `&` put between multi-aura checks that have no operator
/// between them, so every check counts. `None` when the text already reads as written.
pub fn meant(text: &str) -> Option<String> {
    let mut changed = false;
    let fixed: Vec<String> = pieces(text)
        .iter()
        .map(|(orig, low)| {
            let piece = parse_piece(orig, low);
            if piece.fixes.is_empty() {
                return orig.clone();
            }
            changed = true;
            // Fix positions count characters of the lowercased piece; use it when lowercasing
            // changed the length.
            let base = if orig.chars().count() == low.chars().count() { orig } else { low };
            let mut out = String::new();
            for (i, c) in base.chars().enumerate() {
                if piece.fixes.contains(&i) {
                    out.push_str("& ");
                }
                out.push(c);
            }
            out
        })
        .collect();
    changed.then(|| fixed.join("|"))
}
